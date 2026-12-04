use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::codec::{
    BvidHeader, BvidStats, BvidWriter, BVID_HEADER_SIZE, BVID_VERSION, BVID_VERSION_V2,
    DEFAULT_KEYFRAME_INTERVAL,
};
use crate::dsl::{
    validate_output_path, DitherKind, MAX_FPS, MAX_FRAMES, MAX_HEIGHT, MAX_PIXELS, MAX_WIDTH,
    MIN_HEIGHT, MIN_WIDTH,
};
use crate::quantize::quantize_luma_into;
use crate::render::TILE_W;
use crate::{CodecVersion, Error, Result};

/// Configuration for `bitframe ingest`.
#[derive(Debug, Clone, PartialEq)]
pub struct IngestConfig {
    pub fps: u32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frames: Option<u32>,
    pub dither: DitherKind,
    pub codec: CodecVersion,
    pub hysteresis: f32,
    pub contrast: f32,
    pub raw_gray: bool,
    pub looping: bool,
}

impl Default for IngestConfig {
    fn default() -> Self {
        Self {
            fps: 30,
            width: None,
            height: None,
            frames: None,
            dither: DitherKind::Blue,
            codec: CodecVersion::V2,
            hysteresis: 0.05,
            contrast: 1.0,
            raw_gray: false,
            looping: false,
        }
    }
}

impl IngestConfig {
    pub fn validate(&self) -> Result<()> {
        if self.fps == 0 || self.fps > MAX_FPS {
            return Err(Error::Cli(format!("fps must be in 1..={MAX_FPS}")));
        }
        if !self.hysteresis.is_finite() || !(0.0..=0.45).contains(&self.hysteresis) {
            return Err(Error::Cli("hysteresis must be in [0.0, 0.45]".into()));
        }
        if !self.contrast.is_finite() || !(0.1..=8.0).contains(&self.contrast) {
            return Err(Error::Cli("contrast must be in [0.1, 8.0]".into()));
        }
        if let Some(f) = self.frames {
            if f == 0 || f > MAX_FRAMES {
                return Err(Error::Cli(format!("--frames must be in 1..={MAX_FRAMES}")));
            }
        }
        if self.raw_gray && (self.width.is_none() || self.height.is_none()) {
            return Err(Error::Cli(
                "--raw-gray requires both --width W and --height H".into(),
            ));
        }
        if let (Some(w), Some(h)) = (self.width, self.height) {
            validate_frame_dims(w, h)?;
        } else if let Some(w) = self.width {
            if !(MIN_WIDTH..=MAX_WIDTH).contains(&w) || !w.is_multiple_of(64) {
                return Err(Error::Cli(format!(
                    "width {w} must be a multiple of 64 in {MIN_WIDTH}..={MAX_WIDTH}"
                )));
            }
        } else if let Some(h) = self.height {
            if !(MIN_HEIGHT..=MAX_HEIGHT).contains(&h) {
                return Err(Error::Cli(format!(
                    "height {h} must be in {MIN_HEIGHT}..={MAX_HEIGHT}"
                )));
            }
        }
        Ok(())
    }
}

fn validate_frame_dims(width: u32, height: u32) -> Result<()> {
    if !(MIN_WIDTH..=MAX_WIDTH).contains(&width) || !width.is_multiple_of(64) {
        return Err(Error::Codec(format!(
            "frame width {width} must be a multiple of 64 in {MIN_WIDTH}..={MAX_WIDTH}"
        )));
    }
    if !(MIN_HEIGHT..=MAX_HEIGHT).contains(&height) {
        return Err(Error::Codec(format!(
            "frame height {height} must be in {MIN_HEIGHT}..={MAX_HEIGHT}"
        )));
    }
    if (width as u64) * (height as u64) > MAX_PIXELS {
        return Err(Error::Codec(format!(
            "frame pixels {}x{} exceed MAX_PIXELS ({MAX_PIXELS})",
            width, height
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NetpbmKind {
    P5Gray,
    P6Rgb,
}

/// Read one ASCII token from a Netpbm header, stopping right after the single separating whitespace byte.
fn read_netpbm_token<R: Read>(r: &mut R) -> Result<Option<String>> {
    let mut byte = [0u8; 1];
    // Skip leading whitespace and '#' comments.
    loop {
        match r.read(&mut byte) {
            Ok(0) => return Ok(None),
            Ok(_) => {
                let b = byte[0];
                if b == b'#' {
                    loop {
                        match r.read(&mut byte) {
                            Ok(0) => return Ok(None),
                            Ok(_) if byte[0] == b'\n' || byte[0] == b'\r' => break,
                            Ok(_) => {}
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e.into()),
                        }
                    }
                    continue;
                }
                if !b.is_ascii_whitespace() {
                    let mut tok = Vec::with_capacity(16);
                    tok.push(b);
                    loop {
                        match r.read(&mut byte) {
                            Ok(0) => break,
                            Ok(_) => {
                                let c = byte[0];
                                if c.is_ascii_whitespace() {
                                    break;
                                }
                                if tok.len() >= 32 {
                                    return Err(Error::Codec(
                                        "Netpbm header token exceeds maximum length".into(),
                                    ));
                                }
                                tok.push(c);
                            }
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e.into()),
                        }
                    }
                    let s = String::from_utf8(tok)
                        .map_err(|_| Error::Codec("invalid UTF-8 in Netpbm header".into()))?;
                    return Ok(Some(s));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

struct NetpbmHeader {
    kind: NetpbmKind,
    width: u32,
    height: u32,
    maxval: u32,
}

fn read_netpbm_header<R: Read>(r: &mut R) -> Result<Option<NetpbmHeader>> {
    let Some(magic) = read_netpbm_token(r)? else {
        return Ok(None);
    };
    let kind = match magic.as_str() {
        "P5" => NetpbmKind::P5Gray,
        "P6" => NetpbmKind::P6Rgb,
        _ => {
            return Err(Error::Codec(format!(
                "unsupported Netpbm magic '{magic}' (expected P5 or P6)"
            )));
        }
    };
    let w_tok = read_netpbm_token(r)?
        .ok_or_else(|| Error::Codec("truncated Netpbm header (missing width)".into()))?;
    let h_tok = read_netpbm_token(r)?
        .ok_or_else(|| Error::Codec("truncated Netpbm header (missing height)".into()))?;
    let mv_tok = read_netpbm_token(r)?
        .ok_or_else(|| Error::Codec("truncated Netpbm header (missing maxval)".into()))?;

    let width = w_tok
        .parse::<u32>()
        .map_err(|_| Error::Codec(format!("invalid Netpbm width '{w_tok}'")))?;
    let height = h_tok
        .parse::<u32>()
        .map_err(|_| Error::Codec(format!("invalid Netpbm height '{h_tok}'")))?;
    let maxval = mv_tok
        .parse::<u32>()
        .map_err(|_| Error::Codec(format!("invalid Netpbm maxval '{mv_tok}'")))?;

    validate_frame_dims(width, height)?;
    if maxval == 0 || maxval > 65535 {
        return Err(Error::Codec(format!("invalid Netpbm maxval {maxval}")));
    }

    Ok(Some(NetpbmHeader {
        kind,
        width,
        height,
        maxval,
    }))
}

fn read_netpbm_pixels_into<R: Read>(
    r: &mut R,
    hdr: &NetpbmHeader,
    contrast: f32,
    scratch_bytes: &mut Vec<u8>,
    luma_out: &mut Vec<f32>,
) -> Result<()> {
    let pixels = (hdr.width as usize) * (hdr.height as usize);
    let channels = match hdr.kind {
        NetpbmKind::P5Gray => 1usize,
        NetpbmKind::P6Rgb => 3usize,
    };
    let sample_bytes = if hdr.maxval > 255 { 2usize } else { 1usize };
    let byte_len = pixels
        .checked_mul(channels)
        .and_then(|v| v.checked_mul(sample_bytes))
        .ok_or_else(|| Error::Codec("Netpbm payload byte count overflow".into()))?;

    scratch_bytes.resize(byte_len, 0);
    r.read_exact(scratch_bytes)?;

    luma_out.resize(pixels, 0.0);
    let inv_max = 1.0 / (hdr.maxval as f32);
    fill_luma_from_samples(
        hdr.kind,
        sample_bytes,
        inv_max,
        contrast,
        scratch_bytes,
        luma_out,
    );
    Ok(())
}

fn fill_luma_from_samples(
    kind: NetpbmKind,
    sample_bytes: usize,
    inv_max: f32,
    contrast: f32,
    raw: &[u8],
    luma_out: &mut [f32],
) {
    match (kind, sample_bytes) {
        (NetpbmKind::P5Gray, 1) => {
            for (dst, &b) in luma_out.iter_mut().zip(raw.iter()) {
                let y = (b as f32) * inv_max;
                *dst = ((y - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
            }
        }
        (NetpbmKind::P5Gray, 2) => {
            for (dst, &[hi, lo]) in luma_out.iter_mut().zip(raw.as_chunks::<2>().0) {
                let v = u16::from_be_bytes([hi, lo]) as f32 * inv_max;
                *dst = ((v - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
            }
        }
        (NetpbmKind::P6Rgb, 1) => {
            for (dst, &[r, g, b]) in luma_out.iter_mut().zip(raw.as_chunks::<3>().0) {
                let y = (0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)) * inv_max;
                *dst = ((y - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
            }
        }
        (NetpbmKind::P6Rgb, 2) => {
            for (dst, px) in luma_out.iter_mut().zip(raw.as_chunks::<6>().0) {
                let r = u16::from_be_bytes([px[0], px[1]]) as f32 * inv_max;
                let g = u16::from_be_bytes([px[2], px[3]]) as f32 * inv_max;
                let b = u16::from_be_bytes([px[4], px[5]]) as f32 * inv_max;
                let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                *dst = ((y - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
            }
        }
        _ => unreachable!("sample_bytes is always 1 or 2"),
    }
}

fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<bool> {
    let mut read_total = 0usize;
    while read_total < buf.len() {
        match r.read(&mut buf[read_total..]) {
            Ok(0) => {
                if read_total == 0 {
                    return Ok(false);
                }
                return Err(Error::Codec(format!(
                    "truncated raw frame: expected {} bytes, got {}",
                    buf.len(),
                    read_total
                )));
            }
            Ok(n) => read_total += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

fn collect_sorted_frame_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = fs::read_dir(dir)?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if ext.eq_ignore_ascii_case("pgm") || ext.eq_ignore_ascii_case("ppm") {
            paths.push(path);
        }
    }
    paths.sort();
    if paths.is_empty() {
        return Err(Error::Cli(format!(
            "no .pgm or .ppm frame files found in {}",
            dir.display()
        )));
    }
    if paths.len() > MAX_FRAMES as usize {
        return Err(Error::Codec(format!(
            "input frame count {} exceeds MAX_FRAMES ({MAX_FRAMES})",
            paths.len()
        )));
    }
    Ok(paths)
}

fn make_ingest_header(
    width: u32,
    height: u32,
    frame_count: u32,
    cfg: &IngestConfig,
) -> Result<BvidHeader> {
    let h = BvidHeader {
        version: match cfg.codec {
            CodecVersion::V1 => BVID_VERSION,
            CodecVersion::V2 => BVID_VERSION_V2,
        },
        flags: u16::from(cfg.looping),
        width,
        height,
        fps: cfg.fps,
        frame_count,
        keyframe_interval: DEFAULT_KEYFRAME_INTERVAL,
        reserved: 0,
    };
    h.validate()?;
    Ok(h)
}

fn check_cfg_dims(cfg: &IngestConfig, width: u32, height: u32) -> Result<()> {
    if let Some(ew) = cfg.width {
        if ew != width {
            return Err(Error::Codec(format!(
                "frame width {width} != expected --width {ew}"
            )));
        }
    }
    if let Some(eh) = cfg.height {
        if eh != height {
            return Err(Error::Codec(format!(
                "frame height {height} != expected --height {eh}"
            )));
        }
    }
    Ok(())
}

fn stream_dir_frames<W: Write>(
    mut writer: BvidWriter<W>,
    paths: &[PathBuf],
    width: u32,
    height: u32,
    cfg: &IngestConfig,
    scratch: &mut Vec<u8>,
    luma: &mut Vec<f32>,
) -> Result<BvidStats> {
    let words = (width as usize / TILE_W) * (height as usize);
    let mut prev = vec![0u64; words];
    let mut curr = vec![0u64; words];

    quantize_luma_into(width, height, cfg.dither, cfg.hysteresis, luma, None, &mut curr);
    writer.write_frame(0, &curr, &prev)?;
    std::mem::swap(&mut prev, &mut curr);

    for (idx, path) in paths.iter().enumerate().skip(1) {
        let mut r = BufReader::new(File::open(path)?);
        let hdr = read_netpbm_header(&mut r)?
            .ok_or_else(|| Error::Codec(format!("empty Netpbm file {}", path.display())))?;
        if hdr.width != width || hdr.height != height {
            return Err(Error::Codec(format!(
                "frame {} ({}) dimensions {}x{} mismatch expected {}x{}",
                idx,
                path.display(),
                hdr.width,
                hdr.height,
                width,
                height
            )));
        }
        read_netpbm_pixels_into(&mut r, &hdr, cfg.contrast, scratch, luma)?;
        quantize_luma_into(
            width,
            height,
            cfg.dither,
            cfg.hysteresis,
            luma,
            Some(&prev),
            &mut curr,
        );
        writer.write_frame(idx as u32, &curr, &prev)?;
        std::mem::swap(&mut prev, &mut curr);
    }

    writer.finish()
}

/// Stream a directory of sorted `.pgm`/`.ppm` images into `.bvid` (file or stdout `-`) in O(1) RAM.
pub fn ingest_dir_to_path_or_stdout(
    dir: &Path,
    out_path: &Path,
    to_stdout: bool,
    cfg: &IngestConfig,
) -> Result<BvidStats> {
    cfg.validate()?;
    if cfg.raw_gray {
        return Err(Error::Cli(
            "--raw-gray is only valid when reading raw bytes from stdin '-'".into(),
        ));
    }
    if !to_stdout {
        validate_output_path(out_path)?;
    }

    let paths = collect_sorted_frame_files(dir)?;
    let frame_count = paths.len() as u32;

    let mut scratch = Vec::new();
    let mut luma = Vec::new();

    // Probe frame 0 for geometry while already loading its pixels into RAM cleanly.
    let mut f0 = BufReader::new(File::open(&paths[0])?);
    let h0 = read_netpbm_header(&mut f0)?
        .ok_or_else(|| Error::Codec(format!("empty Netpbm file {}", paths[0].display())))?;
    check_cfg_dims(cfg, h0.width, h0.height)?;
    read_netpbm_pixels_into(&mut f0, &h0, cfg.contrast, &mut scratch, &mut luma)?;

    let width = h0.width;
    let height = h0.height;
    let header = make_ingest_header(width, height, frame_count, cfg)?;

    if to_stdout {
        let stdout = io::stdout();
        let lock = stdout.lock();
        let writer = BvidWriter::new(lock, header)?;
        stream_dir_frames(writer, &paths, width, height, cfg, &mut scratch, &mut luma)
    } else {
        let writer = BvidWriter::create(out_path, header)?;
        stream_dir_frames(writer, &paths, width, height, cfg, &mut scratch, &mut luma)
    }
}

/// Stream concatenated Netpbm (`P5`/`P6`) or `--raw-gray` frames from `reader` (`stdin`) into `.bvid`.
pub fn ingest_stream_to_path_or_stdout<R: Read>(
    reader: R,
    out_path: &Path,
    to_stdout: bool,
    cfg: &IngestConfig,
) -> Result<BvidStats> {
    cfg.validate()?;
    if !to_stdout {
        validate_output_path(out_path)?;
        if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
    }

    let mut input = BufReader::new(reader);
    let mut scratch = Vec::new();
    let mut luma = Vec::new();

    // Determine initial geometry + first frame.
    let (width, height) = if cfg.raw_gray {
        let w = cfg.width.expect("validated");
        let h = cfg.height.expect("validated");
        scratch.resize((w as usize) * (h as usize), 0);
        if !read_exact_or_eof(&mut input, &mut scratch)? {
            return Err(Error::Codec("empty stdin --raw-gray stream".into()));
        }
        luma.resize(scratch.len(), 0.0);
        fill_luma_from_samples(NetpbmKind::P5Gray, 1, 1.0 / 255.0, cfg.contrast, &scratch, &mut luma);
        (w, h)
    } else {
        let hdr = read_netpbm_header(&mut input)?
            .ok_or_else(|| Error::Codec("empty Netpbm stdin stream".into()))?;
        check_cfg_dims(cfg, hdr.width, hdr.height)?;
        read_netpbm_pixels_into(&mut input, &hdr, cfg.contrast, &mut scratch, &mut luma)?;
        (hdr.width, hdr.height)
    };

    // Temp path used only when piping stdin -> stdout without knowing --frames upfront.
    let temp_spool: Option<PathBuf> = if to_stdout && cfg.frames.is_none() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Some(std::env::temp_dir().join(format!("bitframe_ingest_{}_{stamp}.bvid", std::process::id())))
    } else {
        None
    };

    let init_frames = cfg.frames.unwrap_or(1);
    let header = make_ingest_header(width, height, init_frames, cfg)?;
    let words = (width as usize / TILE_W) * (height as usize);
    let mut prev = vec![0u64; words];
    let mut curr = vec![0u64; words];

    let mut process_into = |mut writer: BvidWriter<Box<dyn Write>>| -> Result<(u32, BvidStats)> {
        quantize_luma_into(width, height, cfg.dither, cfg.hysteresis, &luma, None, &mut curr);
        writer.write_frame(0, &curr, &prev)?;
        std::mem::swap(&mut prev, &mut curr);
        let mut count = 1u32;

        loop {
            if let Some(limit) = cfg.frames {
                if count >= limit {
                    break;
                }
            }
            if cfg.raw_gray {
                if !read_exact_or_eof(&mut input, &mut scratch)? {
                    break;
                }
                fill_luma_from_samples(
                    NetpbmKind::P5Gray,
                    1,
                    1.0 / 255.0,
                    cfg.contrast,
                    &scratch,
                    &mut luma,
                );
            } else {
                let Some(hdr) = read_netpbm_header(&mut input)? else {
                    break;
                };
                if hdr.width != width || hdr.height != height {
                    return Err(Error::Codec(format!(
                        "stream frame {} dimensions {}x{} mismatch expected {}x{}",
                        count, hdr.width, hdr.height, width, height
                    )));
                }
                read_netpbm_pixels_into(&mut input, &hdr, cfg.contrast, &mut scratch, &mut luma)?;
            }

            if count >= MAX_FRAMES {
                return Err(Error::Codec(format!(
                    "stream frame count exceeds MAX_FRAMES ({MAX_FRAMES})"
                )));
            }
            quantize_luma_into(
                width,
                height,
                cfg.dither,
                cfg.hysteresis,
                &luma,
                Some(&prev),
                &mut curr,
            );
            writer.write_frame(count, &curr, &prev)?;
            std::mem::swap(&mut prev, &mut curr);
            count += 1;
        }

        if let Some(expected) = cfg.frames {
            if count != expected {
                return Err(Error::Codec(format!(
                    "expected --frames {expected} from stdin, received {count}"
                )));
            }
        }

        let stats = writer.finish()?;
        Ok((count, stats))
    };

    if to_stdout && temp_spool.is_none() {
        let stdout = io::stdout();
        let sink: Box<dyn Write> = Box::new(stdout.lock());
        let writer = BvidWriter::new(sink, header)?;
        let (_, stats) = process_into(writer)?;
        return Ok(stats);
    }

    let disk_target = temp_spool.as_deref().unwrap_or(out_path);
    let file = File::create(disk_target)?;
    let sink: Box<dyn Write> = Box::new(file);
    let writer = BvidWriter::new(sink, header)?;
    let (actual_frames, mut stats) = process_into(writer)?;

    if actual_frames != init_frames {
        let mut f = fs::OpenOptions::new().write(true).open(disk_target)?;
        if BVID_HEADER_SIZE >= 24 {
            f.seek(SeekFrom::Start(20))?;
            f.write_all(&actual_frames.to_le_bytes())?;
            f.flush()?;
        }
        stats.raw_bytes_total = (header.raw_frame_bytes() as u64) * (actual_frames as u64);
        stats.compression_ratio = if stats.total_bytes > 0 {
            (stats.raw_bytes_total as f64) / (stats.total_bytes as f64)
        } else {
            1.0
        };
    }

    if let Some(spool) = temp_spool {
        let copy_res = (|| -> Result<()> {
            let mut src = BufReader::new(File::open(&spool)?);
            let stdout = io::stdout();
            let mut out = BufWriter::new(stdout.lock());
            io::copy(&mut src, &mut out)?;
            out.flush()?;
            Ok(())
        })();
        let _ = fs::remove_file(&spool);
        copy_res?;
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::inspect_bvid_file;

    #[test]
    fn ingest_directory_of_pgm_and_ppm_streams_to_lossless_bvid() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("bitframe_ingest_dir_{stamp}"));
        let in_dir = dir.join("frames");
        fs::create_dir_all(&in_dir).unwrap();

        let w = 64u32;
        let h = 16u32;
        // Write 4 alternating P5 PGM and P6 PPM frames cleanly.
        for f in 0..4u8 {
            if f % 2 == 0 {
                let path = in_dir.join(format!("frame_{f:04}.pgm"));
                let mut data = format!("P5\n# test comment\n{w} {h}\n255\n").into_bytes();
                for y in 0..h {
                    for x in 0..w {
                        // Make sure value can hit 0x20 / 0x0a to test header boundary handling!
                        let v = ((x * 4 + (f as u32) * 17 + y) % 256) as u8;
                        data.push(v);
                    }
                }
                fs::write(path, data).unwrap();
            } else {
                let path = in_dir.join(format!("frame_{f:04}.ppm"));
                let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
                for y in 0..h {
                    for x in 0..w {
                        let r = ((x * 3 + y * 5 + (f as u32) * 19) % 256) as u8;
                        let g = ((x * 2 + y * 7) % 256) as u8;
                        let b = ((x + y * 11) % 256) as u8;
                        data.extend_from_slice(&[r, g, b]);
                    }
                }
                fs::write(path, data).unwrap();
            }
        }

        let out_bvid = dir.join("out.bvid");
        let cfg = IngestConfig::default();
        let stats = ingest_dir_to_path_or_stdout(&in_dir, &out_bvid, false, &cfg).unwrap();
        assert_eq!(stats.keyframe_count, 1);
        assert_eq!(stats.delta_count, 3);

        let report = inspect_bvid_file(&out_bvid).unwrap();
        assert_eq!(report.header.width, 64);
        assert_eq!(report.header.height, 16);
        assert_eq!(report.header.frame_count, 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn netpbm_header_preserves_whitespace_byte_values_in_first_pixel() {
        // First pixel is 0x0A ('\n') followed by 0x20 (' ') - must NOT be consumed as whitespace!
        let mut payload = b"P5\n64 8\n255\n".to_vec();
        payload.push(0x0A);
        payload.push(0x20);
        payload.resize(payload.len() + (64 * 8 - 2), 180);

        let mut cursor = io::Cursor::new(payload);
        let hdr = read_netpbm_header(&mut cursor).unwrap().unwrap();
        let mut scratch = Vec::new();
        let mut luma = Vec::new();
        read_netpbm_pixels_into(&mut cursor, &hdr, 1.0, &mut scratch, &mut luma).unwrap();
        assert_eq!(scratch[0], 0x0A);
        assert_eq!(scratch[1], 0x20);
        assert_eq!(luma.len(), 64 * 8);
    }

    #[test]
    fn raw_gray_stream_rejects_truncated_frame() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_bvid = std::env::temp_dir().join(format!("bitframe_ingest_trunc_{stamp}.bvid"));
        let mut bytes = vec![128u8; 64 * 8];
        bytes.extend_from_slice(&[55u8; 10]); // partial 2nd frame
        let cfg = IngestConfig {
            width: Some(64),
            height: Some(8),
            raw_gray: true,
            ..Default::default()
        };
        let res = ingest_stream_to_path_or_stdout(io::Cursor::new(bytes), &out_bvid, false, &cfg);
        assert!(res.is_err());
        let _ = fs::remove_file(&out_bvid);
    }
}

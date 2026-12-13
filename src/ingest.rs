use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::codec::{
    BvidHeader, BvidStats, BvidWriter, BVID_HEADER_SIZE, BVID_VERSION, BVID_VERSION_V2,
    DEFAULT_KEYFRAME_INTERVAL,
};
use crate::color::{ColorFrame, MaterialTag};
use crate::dsl::{
    validate_output_path, DitherKind, MAX_FPS, MAX_FRAMES, MAX_HEIGHT, MAX_PIXELS, MAX_WIDTH,
    MIN_HEIGHT, MIN_WIDTH,
};
use crate::gif::GifColorWriter;
use crate::post::box_blur_separable;
use crate::present::{detect_sync_support, FramePacer, Presenter, TerminalGuard};
use crate::quantize::quantize_luma_into;
use crate::render::TILE_W;
use crate::{CodecVersion, Error, PresentMode, Result, SyncMode};

/// Optional temporal/spatial filter applied during `nullcast ingest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IngestFilter {
    None,
    Painterly,
}

impl IngestFilter {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "none" => Ok(Self::None),
            "painterly" => Ok(Self::Painterly),
            _ => Err(Error::Cli(format!(
                "unknown filter '{s}' (expected none|painterly)"
            ))),
        }
    }
}

/// Configuration for `nullcast ingest`.
#[derive(Debug, Clone, PartialEq)]
pub struct IngestConfig {
    pub fps: u32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frames: Option<u32>,
    pub dither: DitherKind,
    pub codec: CodecVersion,
    pub filter: IngestFilter,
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
            filter: IngestFilter::None,
            hysteresis: 0.05,
            contrast: 1.0,
            raw_gray: false,
            looping: false,
        }
    }
}

impl IngestConfig {
    pub fn validate(&self) -> Result<()> {
        self.validate_with_mode(false)
    }

    /// Validates ingest parameters; when `color_target` is true, allows even widths `>= 16`
    /// without requiring `% 64 == 0` alignment.
    pub fn validate_with_mode(&self, color_target: bool) -> Result<()> {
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
        if color_target {
            if let (Some(w), Some(h)) = (self.width, self.height) {
                validate_color_dims(w, h)?;
            } else if let Some(w) = self.width {
                if !(16..=MAX_WIDTH).contains(&w) || !w.is_multiple_of(2) {
                    return Err(Error::Cli(format!(
                        "color width {w} must be an even integer in 16..={MAX_WIDTH}"
                    )));
                }
            } else if let Some(h) = self.height {
                if !(16..=MAX_HEIGHT).contains(&h) || !h.is_multiple_of(2) {
                    return Err(Error::Cli(format!(
                        "color height {h} must be an even integer in 16..={MAX_HEIGHT}"
                    )));
                }
            }
            return Ok(());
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

fn validate_color_dims(width: u32, height: u32) -> Result<()> {
    if !(16..=MAX_WIDTH).contains(&width) || !width.is_multiple_of(2) {
        return Err(Error::Codec(format!(
            "color frame width {width} must be even and in 16..={MAX_WIDTH}"
        )));
    }
    if !(16..=MAX_HEIGHT).contains(&height) || !height.is_multiple_of(2) {
        return Err(Error::Codec(format!(
            "color frame height {height} must be even and in 16..={MAX_HEIGHT}"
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
    read_netpbm_header_with_mode(r, false)
}

fn read_netpbm_header_with_mode<R: Read>(
    r: &mut R,
    allow_color_dims: bool,
) -> Result<Option<NetpbmHeader>> {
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

    if allow_color_dims {
        validate_color_dims(width, height)?;
    } else {
        validate_frame_dims(width, height)?;
    }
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

/// Load a single Netpbm (`P5` grayscale or `P6` RGB) image into dense sRGB `[u8; 4]` RGBA pixels.
/// Accepts arbitrary bounded positive sprite dimensions (`1..=MAX_WIDTH`, `1..=MAX_HEIGHT`).
pub fn load_netpbm_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let Some(magic) = read_netpbm_token(&mut reader)? else {
        return Err(Error::Codec(format!("empty Netpbm file {}", path.display())));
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
    let w_tok = read_netpbm_token(&mut reader)?
        .ok_or_else(|| Error::Codec("truncated Netpbm header (missing width)".into()))?;
    let h_tok = read_netpbm_token(&mut reader)?
        .ok_or_else(|| Error::Codec("truncated Netpbm header (missing height)".into()))?;
    let mv_tok = read_netpbm_token(&mut reader)?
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

    if width == 0
        || height == 0
        || width > MAX_WIDTH
        || height > MAX_HEIGHT
        || (width as u64) * (height as u64) > MAX_PIXELS
    {
        return Err(Error::Codec(format!(
            "Netpbm dimensions {width}x{height} out of safe bounds"
        )));
    }
    if maxval == 0 || maxval > 65535 {
        return Err(Error::Codec(format!("invalid Netpbm maxval {maxval}")));
    }

    let pixels = (width as usize) * (height as usize);
    let channels = match kind {
        NetpbmKind::P5Gray => 1usize,
        NetpbmKind::P6Rgb => 3usize,
    };
    let sample_bytes = if maxval > 255 { 2usize } else { 1usize };
    let byte_len = pixels
        .checked_mul(channels)
        .and_then(|v| v.checked_mul(sample_bytes))
        .ok_or_else(|| Error::Codec("Netpbm payload byte count overflow".into()))?;
    let mut raw = vec![0u8; byte_len];
    reader.read_exact(&mut raw)?;

    let mut rgba = vec![255u8; pixels * 4];
    let to_u8 = |v: u16| -> u8 {
        if maxval == 255 {
            v as u8
        } else {
            (((v as u32) * 255 + (maxval / 2)) / maxval).min(255) as u8
        }
    };
    match (kind, sample_bytes) {
        (NetpbmKind::P5Gray, 1) => {
            for (i, &b) in raw.iter().enumerate() {
                let g = to_u8(b as u16);
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[g, g, g, 255]);
            }
        }
        (NetpbmKind::P5Gray, 2) => {
            for (i, &[hi, lo]) in raw.as_chunks::<2>().0.iter().enumerate() {
                let g = to_u8(u16::from_be_bytes([hi, lo]));
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[g, g, g, 255]);
            }
        }
        (NetpbmKind::P6Rgb, 1) => {
            for (i, &[r, g, b]) in raw.as_chunks::<3>().0.iter().enumerate() {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[
                    to_u8(r as u16),
                    to_u8(g as u16),
                    to_u8(b as u16),
                    255,
                ]);
            }
        }
        (NetpbmKind::P6Rgb, 2) => {
            for (i, px) in raw.as_chunks::<6>().0.iter().enumerate() {
                let r = to_u8(u16::from_be_bytes([px[0], px[1]]));
                let g = to_u8(u16::from_be_bytes([px[2], px[3]]));
                let b = to_u8(u16::from_be_bytes([px[4], px[5]]));
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        _ => unreachable!(),
    }
    Ok((width, height, rgba))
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

#[inline]
fn srgb_unit_to_linear(v: f32) -> f32 {
    let c = v.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_unit_to_srgb(v: f32) -> f32 {
    let c = v.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Reusable temporal trail accumulator + separable box-blur state for `ingest --filter painterly`.
struct ColorIngestState {
    curr_rgb: Vec<[f32; 3]>,
    trail_rgb: Vec<[f32; 3]>,
    blur_tmp: Vec<[f32; 3]>,
    has_prev: bool,
    frame: ColorFrame,
}

impl ColorIngestState {
    fn new(width: u32, height: u32) -> Self {
        let px = (width as usize) * (height as usize);
        Self {
            curr_rgb: vec![[0.0; 3]; px],
            trail_rgb: vec![[0.0; 3]; px],
            blur_tmp: vec![[0.0; 3]; px],
            has_prev: false,
            frame: ColorFrame::new(width, height),
        }
    }

    fn process_raw_frame(
        &mut self,
        kind: NetpbmKind,
        sample_bytes: usize,
        inv_max: f32,
        contrast: f32,
        filter: IngestFilter,
        raw: &[u8],
    ) {
        let w = self.frame.w;
        let h = self.frame.h;
        match (kind, sample_bytes) {
            (NetpbmKind::P5Gray, 1) => {
                for (dst, &b) in self.curr_rgb.iter_mut().zip(raw.iter()) {
                    let s = (((b as f32) * inv_max - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
                    let lin = srgb_unit_to_linear(s);
                    *dst = [lin, lin, lin];
                }
            }
            (NetpbmKind::P5Gray, 2) => {
                for (dst, &[hi, lo]) in self.curr_rgb.iter_mut().zip(raw.as_chunks::<2>().0) {
                    let v = u16::from_be_bytes([hi, lo]) as f32 * inv_max;
                    let s = ((v - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
                    let lin = srgb_unit_to_linear(s);
                    *dst = [lin, lin, lin];
                }
            }
            (NetpbmKind::P6Rgb, 1) => {
                for (dst, &[r, g, b]) in self.curr_rgb.iter_mut().zip(raw.as_chunks::<3>().0) {
                    let sr = (((r as f32) * inv_max - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
                    let sg = (((g as f32) * inv_max - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
                    let sb = (((b as f32) * inv_max - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
                    *dst = [
                        srgb_unit_to_linear(sr),
                        srgb_unit_to_linear(sg),
                        srgb_unit_to_linear(sb),
                    ];
                }
            }
            (NetpbmKind::P6Rgb, 2) => {
                for (dst, px) in self.curr_rgb.iter_mut().zip(raw.as_chunks::<6>().0) {
                    let sr = ((u16::from_be_bytes([px[0], px[1]]) as f32 * inv_max - 0.5)
                        * contrast
                        + 0.5)
                        .clamp(0.0, 1.0);
                    let sg = ((u16::from_be_bytes([px[2], px[3]]) as f32 * inv_max - 0.5)
                        * contrast
                        + 0.5)
                        .clamp(0.0, 1.0);
                    let sb = ((u16::from_be_bytes([px[4], px[5]]) as f32 * inv_max - 0.5)
                        * contrast
                        + 0.5)
                        .clamp(0.0, 1.0);
                    *dst = [
                        srgb_unit_to_linear(sr),
                        srgb_unit_to_linear(sg),
                        srgb_unit_to_linear(sb),
                    ];
                }
            }
            _ => unreachable!("sample_bytes is always 1 or 2"),
        }

        match filter {
            IngestFilter::None => {
                self.frame.rgb.copy_from_slice(&self.curr_rgb);
            }
            IngestFilter::Painterly => {
                if !self.has_prev {
                    self.trail_rgb.copy_from_slice(&self.curr_rgb);
                    self.has_prev = true;
                } else {
                    for (acc, &cur) in self.trail_rgb.iter_mut().zip(self.curr_rgb.iter()) {
                        acc[0] = cur[0] * 0.35 + acc[0] * 0.65;
                        acc[1] = cur[1] * 0.35 + acc[1] * 0.65;
                        acc[2] = cur[2] * 0.35 + acc[2] * 0.65;
                    }
                }
                box_blur_separable(
                    &self.trail_rgb,
                    w as usize,
                    h as usize,
                    1,
                    &mut self.blur_tmp,
                    &mut self.frame.rgb,
                );
            }
        }

        for (tag, &rgb) in self.frame.tags.iter_mut().zip(self.frame.rgb.iter()) {
            let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
            *tag = if luma > 0.85 {
                MaterialTag::Firefly as u8
            } else {
                MaterialTag::Solid as u8
            };
        }
    }

    fn write_luma_into(&self, luma_out: &mut Vec<f32>) {
        luma_out.resize(self.frame.rgb.len(), 0.0);
        for (dst, &rgb) in luma_out.iter_mut().zip(self.frame.rgb.iter()) {
            let sr = linear_unit_to_srgb(rgb[0]);
            let sg = linear_unit_to_srgb(rgb[1]);
            let sb = linear_unit_to_srgb(rgb[2]);
            *dst = (0.2126 * sr + 0.7152 * sg + 0.0722 * sb).clamp(0.0, 1.0);
        }
    }
}

fn read_raw_netpbm_frame_bytes<R: Read>(
    r: &mut R,
    hdr: &NetpbmHeader,
    scratch_bytes: &mut Vec<u8>,
) -> Result<(usize, f32)> {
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
    Ok((sample_bytes, 1.0 / (hdr.maxval as f32)))
}

fn process_netpbm_with_filter<R: Read>(
    r: &mut R,
    hdr: &NetpbmHeader,
    cfg: &IngestConfig,
    color_state: &mut ColorIngestState,
    scratch: &mut Vec<u8>,
    luma_out: &mut Vec<f32>,
) -> Result<()> {
    if cfg.filter == IngestFilter::Painterly {
        let (sample_bytes, inv_max) = read_raw_netpbm_frame_bytes(r, hdr, scratch)?;
        color_state.process_raw_frame(
            hdr.kind,
            sample_bytes,
            inv_max,
            cfg.contrast,
            cfg.filter,
            scratch,
        );
        color_state.write_luma_into(luma_out);
        Ok(())
    } else {
        read_netpbm_pixels_into(r, hdr, cfg.contrast, scratch, luma_out)
    }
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

#[allow(clippy::too_many_arguments)]
fn stream_dir_frames<W: Write>(
    mut writer: BvidWriter<W>,
    paths: &[PathBuf],
    width: u32,
    height: u32,
    cfg: &IngestConfig,
    color_state: &mut ColorIngestState,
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
        process_netpbm_with_filter(&mut r, &hdr, cfg, color_state, scratch, luma)?;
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
    let width = h0.width;
    let height = h0.height;
    let mut color_state = ColorIngestState::new(width, height);
    process_netpbm_with_filter(&mut f0, &h0, cfg, &mut color_state, &mut scratch, &mut luma)?;

    let header = make_ingest_header(width, height, frame_count, cfg)?;

    if to_stdout {
        let stdout = io::stdout();
        let lock = stdout.lock();
        let writer = BvidWriter::new(lock, header)?;
        stream_dir_frames(
            writer,
            &paths,
            width,
            height,
            cfg,
            &mut color_state,
            &mut scratch,
            &mut luma,
        )
    } else {
        let writer = BvidWriter::create(out_path, header)?;
        stream_dir_frames(
            writer,
            &paths,
            width,
            height,
            cfg,
            &mut color_state,
            &mut scratch,
            &mut luma,
        )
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
    let (width, height, mut color_state) = if cfg.raw_gray {
        let w = cfg.width.expect("validated");
        let h = cfg.height.expect("validated");
        scratch.resize((w as usize) * (h as usize), 0);
        if !read_exact_or_eof(&mut input, &mut scratch)? {
            return Err(Error::Codec("empty stdin --raw-gray stream".into()));
        }
        let mut st = ColorIngestState::new(w, h);
        if cfg.filter == IngestFilter::Painterly {
            st.process_raw_frame(
                NetpbmKind::P5Gray,
                1,
                1.0 / 255.0,
                cfg.contrast,
                cfg.filter,
                &scratch,
            );
            st.write_luma_into(&mut luma);
        } else {
            luma.resize(scratch.len(), 0.0);
            fill_luma_from_samples(
                NetpbmKind::P5Gray,
                1,
                1.0 / 255.0,
                cfg.contrast,
                &scratch,
                &mut luma,
            );
        }
        (w, h, st)
    } else {
        let hdr = read_netpbm_header_with_mode(&mut input, true)?
            .ok_or_else(|| Error::Codec("empty Netpbm stdin stream".into()))?;
        check_cfg_dims(cfg, hdr.width, hdr.height)?;
        let mut st = ColorIngestState::new(hdr.width, hdr.height);
        process_netpbm_with_filter(&mut input, &hdr, cfg, &mut st, &mut scratch, &mut luma)?;
        (hdr.width, hdr.height, st)
    };

    // Temp path used only when piping stdin -> stdout without knowing --frames upfront.
    let temp_spool: Option<PathBuf> = if to_stdout && cfg.frames.is_none() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Some(std::env::temp_dir().join(format!("nullcast_ingest_{}_{stamp}.bvid", std::process::id())))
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
                if cfg.filter == IngestFilter::Painterly {
                    color_state.process_raw_frame(
                        NetpbmKind::P5Gray,
                        1,
                        1.0 / 255.0,
                        cfg.contrast,
                        cfg.filter,
                        &scratch,
                    );
                    color_state.write_luma_into(&mut luma);
                } else {
                    fill_luma_from_samples(
                        NetpbmKind::P5Gray,
                        1,
                        1.0 / 255.0,
                        cfg.contrast,
                        &scratch,
                        &mut luma,
                    );
                }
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
                process_netpbm_with_filter(&mut input, &hdr, cfg, &mut color_state, &mut scratch, &mut luma)?;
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

trait ColorFrameSink {
    fn start(&mut self, w: u32, h: u32) -> Result<()>;
    fn push(&mut self, frame: &ColorFrame) -> Result<bool>;
}

struct GifColorSink<'a> {
    out_gif: &'a Path,
    fps: u32,
    scale: u32,
    looping: bool,
    writer: Option<GifColorWriter<BufWriter<File>>>,
}

impl ColorFrameSink for GifColorSink<'_> {
    fn start(&mut self, w: u32, h: u32) -> Result<()> {
        self.writer = Some(GifColorWriter::create(
            self.out_gif,
            w,
            h,
            self.fps,
            self.scale,
            self.looping,
        )?);
        Ok(())
    }

    fn push(&mut self, frame: &ColorFrame) -> Result<bool> {
        if let Some(ref mut w) = self.writer {
            w.write_color_frame(frame)?;
        }
        Ok(true)
    }
}

struct LiveColorSink {
    mode: PresentMode,
    sync: SyncMode,
    pacer: FramePacer,
    guard: Option<TerminalGuard>,
    presenter: Option<Presenter>,
}

impl ColorFrameSink for LiveColorSink {
    fn start(&mut self, w: u32, h: u32) -> Result<()> {
        self.guard = Some(TerminalGuard::enter()?);
        self.presenter = Some(Presenter::new_with_sync(
            w,
            h,
            self.mode,
            detect_sync_support(self.sync),
        ));
        Ok(())
    }

    fn push(&mut self, frame: &ColorFrame) -> Result<bool> {
        if let Some(ref mut p) = self.presenter {
            p.present_color(frame)?;
            self.pacer.pace();
        }
        Ok(true)
    }
}

/// Streams RGB/grayscale Netpbm frames (from a directory or stdin) through an optional
/// `IngestFilter::Painterly` trail+blur pass into `sink` cleanly without duplicating decode logic.
fn stream_color_ingest<R: Read, S: ColorFrameSink>(
    input_dir: Option<&Path>,
    stdin_reader: Option<R>,
    allow_dir_loop: bool,
    cfg: &IngestConfig,
    sink: &mut S,
) -> Result<(u32, u32, u32)> {
    cfg.validate_with_mode(true)?;
    let mut scratch = Vec::new();

    if let Some(dir) = input_dir {
        if cfg.raw_gray {
            return Err(Error::Cli(
                "--raw-gray is only valid when reading raw bytes from stdin '-'".into(),
            ));
        }
        let paths = collect_sorted_frame_files(dir)?;
        let mut f0 = BufReader::new(File::open(&paths[0])?);
        let h0 = read_netpbm_header_with_mode(&mut f0, true)?
            .ok_or_else(|| Error::Codec(format!("empty Netpbm file {}", paths[0].display())))?;
        check_cfg_dims(cfg, h0.width, h0.height)?;
        validate_color_dims(h0.width, h0.height)?;
        let (w, h) = (h0.width, h0.height);
        let (sb0, inv0) = read_raw_netpbm_frame_bytes(&mut f0, &h0, &mut scratch)?;
        let mut state = ColorIngestState::new(w, h);
        state.process_raw_frame(h0.kind, sb0, inv0, cfg.contrast, cfg.filter, &scratch);

        sink.start(w, h)?;
        let mut count = 0u32;
        if !sink.push(&state.frame)? {
            return Ok((w, h, 1));
        }
        count += 1;

        'outer: loop {
            for (i, path) in paths.iter().enumerate() {
                if count == 1 && i == 0 {
                    continue;
                }
                if let Some(limit) = cfg.frames {
                    if count >= limit {
                        break 'outer;
                    }
                }
                if count >= MAX_FRAMES {
                    return Err(Error::Codec(format!(
                        "stream frame count exceeds MAX_FRAMES ({MAX_FRAMES})"
                    )));
                }
                let mut r = BufReader::new(File::open(path)?);
                let hdr = read_netpbm_header_with_mode(&mut r, true)?
                    .ok_or_else(|| Error::Codec(format!("empty Netpbm file {}", path.display())))?;
                if hdr.width != w || hdr.height != h {
                    return Err(Error::Codec(format!(
                        "frame {} ({}) dimensions {}x{} mismatch expected {}x{}",
                        i,
                        path.display(),
                        hdr.width,
                        hdr.height,
                        w,
                        h
                    )));
                }
                let (sb, inv) = read_raw_netpbm_frame_bytes(&mut r, &hdr, &mut scratch)?;
                state.process_raw_frame(hdr.kind, sb, inv, cfg.contrast, cfg.filter, &scratch);
                if !sink.push(&state.frame)? {
                    count += 1;
                    break 'outer;
                }
                count += 1;
            }
            if !(allow_dir_loop && cfg.looping) {
                break;
            }
        }
        return Ok((w, h, count));
    }

    let reader = stdin_reader
        .ok_or_else(|| Error::Cli("expected directory path or stdin reader for ingest".into()))?;
    let mut input = BufReader::new(reader);

    let (w, h, mut state) = if cfg.raw_gray {
        let w = cfg.width.expect("validated");
        let h = cfg.height.expect("validated");
        validate_color_dims(w, h)?;
        scratch.resize((w as usize) * (h as usize), 0);
        if !read_exact_or_eof(&mut input, &mut scratch)? {
            return Err(Error::Codec("empty stdin --raw-gray stream".into()));
        }
        let mut st = ColorIngestState::new(w, h);
        st.process_raw_frame(
            NetpbmKind::P5Gray,
            1,
            1.0 / 255.0,
            cfg.contrast,
            cfg.filter,
            &scratch,
        );
        (w, h, st)
    } else {
        let hdr = read_netpbm_header_with_mode(&mut input, true)?
            .ok_or_else(|| Error::Codec("empty Netpbm stdin stream".into()))?;
        check_cfg_dims(cfg, hdr.width, hdr.height)?;
        validate_color_dims(hdr.width, hdr.height)?;
        let (sb0, inv0) = read_raw_netpbm_frame_bytes(&mut input, &hdr, &mut scratch)?;
        let mut st = ColorIngestState::new(hdr.width, hdr.height);
        st.process_raw_frame(hdr.kind, sb0, inv0, cfg.contrast, cfg.filter, &scratch);
        (hdr.width, hdr.height, st)
    };

    sink.start(w, h)?;
    let mut count = 1u32;
    if !sink.push(&state.frame)? {
        return Ok((w, h, count));
    }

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
            if count >= MAX_FRAMES {
                return Err(Error::Codec(format!(
                    "stream frame count exceeds MAX_FRAMES ({MAX_FRAMES})"
                )));
            }
            state.process_raw_frame(
                NetpbmKind::P5Gray,
                1,
                1.0 / 255.0,
                cfg.contrast,
                cfg.filter,
                &scratch,
            );
        } else {
            let Some(hdr) = read_netpbm_header_with_mode(&mut input, true)? else {
                break;
            };
            if hdr.width != w || hdr.height != h {
                return Err(Error::Codec(format!(
                    "stream frame {} dimensions {}x{} mismatch expected {}x{}",
                    count, hdr.width, hdr.height, w, h
                )));
            }
            if count >= MAX_FRAMES {
                return Err(Error::Codec(format!(
                    "stream frame count exceeds MAX_FRAMES ({MAX_FRAMES})"
                )));
            }
            let (sb, inv) = read_raw_netpbm_frame_bytes(&mut input, &hdr, &mut scratch)?;
            state.process_raw_frame(hdr.kind, sb, inv, cfg.contrast, cfg.filter, &scratch);
        }
        let cont = sink.push(&state.frame)?;
        count += 1;
        if !cont {
            break;
        }
    }

    if let Some(expected) = cfg.frames {
        if count != expected {
            return Err(Error::Codec(format!(
                "expected --frames {expected} from stdin, received {count}"
            )));
        }
    }

    Ok((w, h, count))
}

/// Streams a directory or stdin Netpbm source directly into a 256-color GIF89a file.
pub fn ingest_to_color_gif<R: Read>(
    input_dir: Option<&Path>,
    stdin_reader: Option<R>,
    out_gif: &Path,
    scale: u32,
    cfg: &IngestConfig,
) -> Result<(u32, u32, u32, u64)> {
    validate_output_path(out_gif)?;
    let mut sink = GifColorSink {
        out_gif,
        fps: cfg.fps,
        scale,
        looping: cfg.looping,
        writer: None,
    };
    let (w, h, frames) = stream_color_ingest(input_dir, stdin_reader, false, cfg, &mut sink)?;
    if let Some(w) = sink.writer.take() {
        w.finish()?;
    }
    let bytes = fs::metadata(out_gif)?.len();
    Ok((w * scale, h * scale, frames, bytes))
}

/// Streams a directory or stdin Netpbm source live to the terminal in truecolor mode (`ascii-rgb`/`half`/`kitty`).
pub fn ingest_to_live_color<R: Read>(
    input_dir: Option<&Path>,
    stdin_reader: Option<R>,
    mode: PresentMode,
    sync: SyncMode,
    cfg: &IngestConfig,
) -> Result<(u32, u32, u32)> {
    let mut sink = LiveColorSink {
        mode,
        sync,
        pacer: FramePacer::new(cfg.fps),
        guard: None,
        presenter: None,
    };
    stream_color_ingest(input_dir, stdin_reader, true, cfg, &mut sink)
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
        let dir = std::env::temp_dir().join(format!("nullcast_ingest_dir_{stamp}"));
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
        let out_bvid = std::env::temp_dir().join(format!("nullcast_ingest_trunc_{stamp}.bvid"));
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

    #[test]
    fn painterly_temporal_trail_blends_35_65_and_softens() {
        let w = 16u32;
        let h = 16u32;
        let mut state = ColorIngestState::new(w, h);
        // Frame 0: uniform bright white (255,255,255 -> linear 1.0)
        let f0 = vec![255u8; (w * h * 3) as usize];
        state.process_raw_frame(
            NetpbmKind::P6Rgb,
            1,
            1.0 / 255.0,
            1.0,
            IngestFilter::Painterly,
            &f0,
        );
        let c0 = state.frame.get_rgb(8, 8);
        assert!((c0.r - 1.0).abs() < 1e-3);

        // Frame 1: uniform pure black (0,0,0 -> linear 0.0); EMA should produce 0.65 exactly!
        let f1 = vec![0u8; (w * h * 3) as usize];
        state.process_raw_frame(
            NetpbmKind::P6Rgb,
            1,
            1.0 / 255.0,
            1.0,
            IngestFilter::Painterly,
            &f1,
        );
        let c1 = state.frame.get_rgb(8, 8);
        assert!((c1.r - 0.65).abs() < 1e-3, "expected 0.65 trail, got {}", c1.r);
        assert!((c1.g - 0.65).abs() < 1e-3);
        assert!((c1.b - 0.65).abs() < 1e-3);
    }

    #[test]
    fn ingest_directory_to_color_gif_with_painterly_filter() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nullcast_ingest_gif_{stamp}"));
        let in_dir = dir.join("frames");
        fs::create_dir_all(&in_dir).unwrap();

        let w = 160u32;
        let h = 90u32;
        for f in 0..3u8 {
            let path = in_dir.join(format!("frame_{f:04}.ppm"));
            let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
            for y in 0..h {
                for x in 0..w {
                    let r = ((x * 2 + (f as u32) * 35) % 256) as u8;
                    let g = ((y * 3 + 40) % 256) as u8;
                    let b = (((x + y) + (f as u32) * 20) % 256) as u8;
                    data.extend_from_slice(&[r, g, b]);
                }
            }
            fs::write(path, data).unwrap();
        }

        let out_gif = dir.join("painterly.gif");
        let cfg = IngestConfig {
            fps: 24,
            filter: IngestFilter::Painterly,
            looping: true,
            ..Default::default()
        };
        let (ow, oh, frames, bytes) =
            ingest_to_color_gif(Some(&in_dir), None::<io::Empty>, &out_gif, 1, &cfg).unwrap();
        assert_eq!(ow, 160);
        assert_eq!(oh, 90);
        assert_eq!(frames, 3);
        assert!(bytes > 800);

        let raw = fs::read(&out_gif).unwrap();
        assert_eq!(&raw[0..6], b"GIF89a");
        assert_eq!(raw[raw.len() - 1], 0x3B);

        let _ = fs::remove_dir_all(&dir);
    }
}

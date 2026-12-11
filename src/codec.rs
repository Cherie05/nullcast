use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::accel::SceneAccel;
use crate::dsl::{
    validate_output_path, SceneSpec, MAX_FPS, MAX_FRAMES, MAX_HEIGHT, MAX_PIXELS, MAX_WIDTH,
    MIN_HEIGHT, MIN_WIDTH,
};
use crate::render::{render_temporal_frame, TemporalState, TILE_W};
use crate::{CodecVersion, Error, Result};

pub const BVID_MAGIC: &[u8; 4] = b"BVID";
pub const BVIX_MAGIC: &[u8; 4] = b"BVIX";
pub const BVID_VERSION: u16 = 1;
pub const BVID_VERSION_V2: u16 = 2;
pub const BVID_HEADER_SIZE: usize = 32;
pub const DEFAULT_KEYFRAME_INTERVAL: u32 = 60;

const PACKET_I: u8 = 0x01;
const PACKET_P: u8 = 0x02;
const PACKET_RAW: u8 = 0x03;
const PACKET_P_V2: u8 = 0x04;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BvidHeader {
    pub version: u16,
    pub flags: u16,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frame_count: u32,
    pub keyframe_interval: u32,
    pub reserved: u32,
}

impl BvidHeader {
    pub fn from_scene(spec: &SceneSpec) -> Self {
        Self::from_scene_with_codec(spec, CodecVersion::V2)
    }

    pub fn from_scene_with_codec(spec: &SceneSpec, codec: CodecVersion) -> Self {
        Self {
            version: match codec {
                CodecVersion::V1 => BVID_VERSION,
                CodecVersion::V2 => BVID_VERSION_V2,
            },
            flags: u16::from(spec.render.looping),
            width: spec.render.width,
            height: spec.render.height,
            fps: spec.render.fps,
            frame_count: spec.frame_count(),
            keyframe_interval: DEFAULT_KEYFRAME_INTERVAL,
            reserved: 0,
        }
    }

    pub fn tiles_x(&self) -> usize {
        (self.width as usize) / 8
    }

    pub fn tiles_y(&self) -> usize {
        (self.height as usize).div_ceil(8)
    }

    pub fn tile_mask_bytes(&self) -> usize {
        (self.tiles_x() * self.tiles_y()).div_ceil(8)
    }

    pub fn max_v2_raw_bytes(&self) -> usize {
        self.tile_mask_bytes() + self.tiles_x() * self.tiles_y() * 8
    }

    pub fn looping(&self) -> bool {
        (self.flags & 1) != 0
    }

    pub fn stride_words(&self) -> usize {
        (self.width as usize) / 64
    }

    pub fn frame_words(&self) -> usize {
        self.stride_words() * (self.height as usize)
    }

    pub fn raw_frame_bytes(&self) -> usize {
        self.frame_words() * 8
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != BVID_VERSION && self.version != BVID_VERSION_V2 {
            return Err(Error::Codec(format!(
                "unsupported .bvid version {}",
                self.version
            )));
        }
        if self.width < MIN_WIDTH || self.width > MAX_WIDTH || !self.width.is_multiple_of(64) {
            return Err(Error::Codec(format!("invalid .bvid width {}", self.width)));
        }
        if self.height < MIN_HEIGHT || self.height > MAX_HEIGHT {
            return Err(Error::Codec(format!(
                "invalid .bvid height {}",
                self.height
            )));
        }
        if (self.width as u64) * (self.height as u64) > MAX_PIXELS {
            return Err(Error::Codec("pixel count exceeds safety cap".into()));
        }
        if self.fps == 0 || self.fps > MAX_FPS {
            return Err(Error::Codec(format!("invalid .bvid fps {}", self.fps)));
        }
        if self.frame_count == 0 || self.frame_count > MAX_FRAMES {
            return Err(Error::Codec(format!(
                "invalid .bvid frame_count {}",
                self.frame_count
            )));
        }
        if self.keyframe_interval == 0 {
            return Err(Error::Codec("keyframe_interval cannot be 0".into()));
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> [u8; BVID_HEADER_SIZE] {
        let mut buf = [0u8; BVID_HEADER_SIZE];
        buf[0..4].copy_from_slice(BVID_MAGIC);
        buf[4..6].copy_from_slice(&self.version.to_le_bytes());
        buf[6..8].copy_from_slice(&self.flags.to_le_bytes());
        buf[8..12].copy_from_slice(&self.width.to_le_bytes());
        buf[12..16].copy_from_slice(&self.height.to_le_bytes());
        buf[16..20].copy_from_slice(&self.fps.to_le_bytes());
        buf[20..24].copy_from_slice(&self.frame_count.to_le_bytes());
        buf[24..28].copy_from_slice(&self.keyframe_interval.to_le_bytes());
        buf[28..32].copy_from_slice(&self.reserved.to_le_bytes());
        buf
    }

    pub fn from_bytes(buf: &[u8; BVID_HEADER_SIZE]) -> Result<Self> {
        if &buf[0..4] != BVID_MAGIC {
            return Err(Error::Codec("invalid .bvid magic header".into()));
        }
        let h = Self {
            version: u16::from_le_bytes([buf[4], buf[5]]),
            flags: u16::from_le_bytes([buf[6], buf[7]]),
            width: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
            height: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
            fps: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
            frame_count: u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
            keyframe_interval: u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]),
            reserved: u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]),
        };
        h.validate()?;
        Ok(h)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeekEntry {
    pub frame_index: u32,
    pub byte_offset: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct BvidStats {
    pub total_bytes: u64,
    pub raw_bytes_total: u64,
    pub keyframe_count: u32,
    pub delta_count: u32,
    pub compression_ratio: f64,
}

/// Adaptive zero-skip + run + literal RLE encoder:
/// - `0x00..=0x7F`: `n = tag + 1` (`1..=128`) consecutive `0x00` bytes.
/// - `0x80..=0xBF`: `n = (tag & 0x3F) + 2` (`2..=65`) repetitions of the next byte.
/// - `0xC0..=0xFF`: `n = (tag & 0x3F) + 1` (`1..=64`) literal bytes following.
pub fn compress_rle(src: &[u8], dst: &mut Vec<u8>) {
    dst.clear();
    let n = src.len();
    let mut i = 0usize;

    while i < n {
        if src[i] == 0 {
            let mut run = 1usize;
            while i + run < n && run < 128 && src[i + run] == 0 {
                run += 1;
            }
            dst.push((run - 1) as u8);
            i += run;
            continue;
        }

        // Check non-zero repeat run (>= 2 identical bytes, or >= 3 to avoid breaking literals).
        let b = src[i];
        let mut rep = 1usize;
        while i + rep < n && rep < 65 && src[i + rep] == b {
            rep += 1;
        }
        if rep >= 2 {
            dst.push(0x80 | ((rep - 2) as u8));
            dst.push(b);
            i += rep;
            continue;
        }

        // Collect literal bytes until a zero or >= 2-byte repeat appears (or max 64 bytes).
        let lit_start = i;
        i += 1;
        while i < n && (i - lit_start) < 64 {
            if src[i] == 0 {
                break;
            }
            if i + 1 < n && src[i] == src[i + 1] {
                break;
            }
            i += 1;
        }
        let lit_len = i - lit_start;
        dst.push(0xC0 | ((lit_len - 1) as u8));
        dst.extend_from_slice(&src[lit_start..i]);
    }
}

/// Bounds-checked adaptive RLE decoder returning exact `dst.len() <= max_len`.
pub fn decompress_rle_bounded(src: &[u8], max_len: usize, dst: &mut Vec<u8>) -> Result<()> {
    dst.clear();
    let mut i = 0usize;

    while i < src.len() {
        let tag = src[i];
        i += 1;
        if tag < 0x80 {
            let count = (tag as usize) + 1;
            if dst.len().saturating_add(count) > max_len {
                return Err(Error::Codec("RLE zero-run overflowed frame buffer".into()));
            }
            dst.resize(dst.len() + count, 0);
        } else if tag < 0xC0 {
            let count = ((tag & 0x3F) as usize) + 2;
            if i >= src.len() {
                return Err(Error::Codec("truncated RLE repeat packet".into()));
            }
            let val = src[i];
            i += 1;
            if dst.len().saturating_add(count) > max_len {
                return Err(Error::Codec("RLE repeat overflowed frame buffer".into()));
            }
            dst.resize(dst.len() + count, val);
        } else {
            let count = ((tag & 0x3F) as usize) + 1;
            if i.saturating_add(count) > src.len() {
                return Err(Error::Codec("truncated RLE literal packet".into()));
            }
            if dst.len().saturating_add(count) > max_len {
                return Err(Error::Codec("RLE literal overflowed frame buffer".into()));
            }
            dst.extend_from_slice(&src[i..i + count]);
            i += count;
        }
    }

    Ok(())
}

/// Bounds-checked adaptive RLE decoder. Ensures exact expected output byte count.
pub fn decompress_rle(src: &[u8], expected_len: usize, dst: &mut Vec<u8>) -> Result<()> {
    decompress_rle_bounded(src, expected_len, dst)?;
    if dst.len() != expected_len {
        return Err(Error::Codec(format!(
            "decoded RLE length {} != expected {}",
            dst.len(),
            expected_len
        )));
    }
    Ok(())
}

/// Streaming O(1)-RAM `.bvid` writer (supports v1 and v2 8x8 tile-mask encoding).
pub struct BvidWriter<W: Write> {
    writer: BufWriter<W>,
    header: BvidHeader,
    raw_buf: Vec<u8>,
    v2_buf: Vec<u8>,
    comp_buf: Vec<u8>,
    alt_comp_buf: Vec<u8>,
    seek_table: Vec<SeekEntry>,
    bytes_written: u64,
    keyframe_count: u32,
    delta_count: u32,
}

impl BvidWriter<File> {
    pub fn create(path: &Path, header: BvidHeader) -> Result<Self> {
        validate_output_path(path)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let file = File::create(path)?;
        Self::new(file, header)
    }
}

impl<W: Write> BvidWriter<W> {
    pub fn new(inner: W, header: BvidHeader) -> Result<Self> {
        header.validate()?;
        let raw_len = header.raw_frame_bytes();
        let v2_cap = if header.version == BVID_VERSION_V2 {
            header.max_v2_raw_bytes()
        } else {
            0
        };
        let mut writer = BufWriter::new(inner);
        writer.write_all(&header.to_bytes())?;
        Ok(Self {
            writer,
            header,
            raw_buf: vec![0u8; raw_len],
            v2_buf: Vec::with_capacity(v2_cap),
            comp_buf: Vec::with_capacity(raw_len.max(v2_cap) + 64),
            alt_comp_buf: Vec::with_capacity(if header.version == BVID_VERSION_V2 {
                raw_len + 64
            } else {
                0
            }),
            seek_table: Vec::with_capacity(
                (header.frame_count / header.keyframe_interval.max(1)) as usize + 1,
            ),
            bytes_written: BVID_HEADER_SIZE as u64,
            keyframe_count: 0,
            delta_count: 0,
        })
    }

    fn write_packet(&mut self, pkt_type: u8, payload: &[u8]) -> Result<()> {
        let payload_len = u32::try_from(payload.len())
            .map_err(|_| Error::Codec("compressed packet exceeds u32".into()))?;
        self.writer.write_all(&[pkt_type])?;
        self.writer.write_all(&payload_len.to_le_bytes())?;
        self.writer.write_all(payload)?;
        self.bytes_written += 5 + (payload_len as u64);
        Ok(())
    }

    fn encode_keyframe_bytes(&mut self, curr: &[u64]) {
        for (i, &w) in curr.iter().enumerate() {
            self.raw_buf[i * 8..(i + 1) * 8].copy_from_slice(&w.to_be_bytes());
        }
    }

    fn write_keyframe_or_raw(&mut self, frame_idx: u32, curr: &[u64], record_seek: bool) -> Result<()> {
        if record_seek {
            self.seek_table.push(SeekEntry {
                frame_index: frame_idx,
                byte_offset: self.bytes_written,
            });
            self.keyframe_count += 1;
        }
        self.encode_keyframe_bytes(curr);
        compress_rle(&self.raw_buf, &mut self.comp_buf);
        if self.header.version == BVID_VERSION_V2 && self.comp_buf.len() >= self.raw_buf.len() {
            let payload = std::mem::take(&mut self.raw_buf);
            let res = self.write_packet(PACKET_RAW, &payload);
            self.raw_buf = payload;
            res
        } else {
            let payload = std::mem::take(&mut self.comp_buf);
            let res = self.write_packet(PACKET_I, &payload);
            self.comp_buf = payload;
            res
        }
    }

    pub fn write_frame(&mut self, frame_idx: u32, curr: &[u64], prev: &[u64]) -> Result<()> {
        let words = self.header.frame_words();
        if curr.len() != words || prev.len() != words {
            return Err(Error::Codec("frame buffer length mismatch".into()));
        }

        let is_key = frame_idx.is_multiple_of(self.header.keyframe_interval);
        if is_key {
            return self.write_keyframe_or_raw(frame_idx, curr, true);
        }

        self.delta_count += 1;

        if self.header.version == BVID_VERSION {
            for (i, (&cw, &pw)) in curr.iter().zip(prev.iter()).enumerate() {
                self.raw_buf[i * 8..(i + 1) * 8].copy_from_slice(&(cw ^ pw).to_be_bytes());
            }
            compress_rle(&self.raw_buf, &mut self.comp_buf);
            let payload = std::mem::take(&mut self.comp_buf);
            let res = self.write_packet(PACKET_P, &payload);
            self.comp_buf = payload;
            return res;
        }

        // v2: evaluate both v1 scanline XOR-delta RLE (alt_comp_buf) and v2 8x8 tile-mask + RLE
        // (comp_buf), plus keyframe/raw fallback, emitting the strictly smallest representation.
        for (i, (&cw, &pw)) in curr.iter().zip(prev.iter()).enumerate() {
            self.raw_buf[i * 8..(i + 1) * 8].copy_from_slice(&(cw ^ pw).to_be_bytes());
        }
        compress_rle(&self.raw_buf, &mut self.alt_comp_buf);

        let stride_words = self.header.stride_words();
        let tiles_x = self.header.tiles_x();
        let tiles_y = self.header.tiles_y();
        let mask_bytes = self.header.tile_mask_bytes();
        let height = self.header.height as usize;

        self.v2_buf.clear();
        self.v2_buf.resize(mask_bytes, 0);

        for ty8 in 0..tiles_y {
            let y0 = ty8 * 8;
            let tile_rows = (height - y0).min(8);
            for tx8 in 0..tiles_x {
                let word_col = tx8 / 8;
                let byte_in_word = tx8 % 8;
                let shift = 56 - byte_in_word * 8;

                let mut changed = false;
                let mut tile_xor = [0u8; 8];
                for (dy, slot) in tile_xor.iter_mut().enumerate().take(tile_rows) {
                    let idx = (y0 + dy) * stride_words + word_col;
                    let b = (((curr[idx] ^ prev[idx]) >> shift) & 0xFF) as u8;
                    *slot = b;
                    if b != 0 {
                        changed = true;
                    }
                }
                if changed {
                    let tile_idx = ty8 * tiles_x + tx8;
                    self.v2_buf[tile_idx >> 3] |= 1u8 << (tile_idx & 7);
                    self.v2_buf.extend_from_slice(&tile_xor);
                }
            }
        }

        compress_rle(&self.v2_buf, &mut self.comp_buf);
        let use_v2 = self.comp_buf.len() <= self.alt_comp_buf.len();
        let best_delta_len = if use_v2 {
            self.comp_buf.len()
        } else {
            self.alt_comp_buf.len()
        };

        if best_delta_len >= self.raw_buf.len() {
            self.write_keyframe_or_raw(frame_idx, curr, false)
        } else if use_v2 {
            let payload = std::mem::take(&mut self.comp_buf);
            let res = self.write_packet(PACKET_P_V2, &payload);
            self.comp_buf = payload;
            res
        } else {
            let payload = std::mem::take(&mut self.alt_comp_buf);
            let res = self.write_packet(PACKET_P, &payload);
            self.alt_comp_buf = payload;
            res
        }
    }

    pub fn finish(mut self) -> Result<BvidStats> {
        let seek_offset = self.bytes_written;
        for entry in &self.seek_table {
            self.writer.write_all(&entry.frame_index.to_le_bytes())?;
            self.writer.write_all(&entry.byte_offset.to_le_bytes())?;
            self.bytes_written += 12;
        }

        let entry_count = u32::try_from(self.seek_table.len())
            .map_err(|_| Error::Codec("seek table count overflow".into()))?;
        self.writer.write_all(&seek_offset.to_le_bytes())?;
        self.writer.write_all(&entry_count.to_le_bytes())?;
        self.writer.write_all(BVIX_MAGIC)?;
        self.bytes_written += 16;
        self.writer.flush()?;

        let raw_bytes_total =
            (self.header.raw_frame_bytes() as u64) * (self.header.frame_count as u64);
        let compression_ratio = if self.bytes_written > 0 {
            (raw_bytes_total as f64) / (self.bytes_written as f64)
        } else {
            1.0
        };
        Ok(BvidStats {
            total_bytes: self.bytes_written,
            raw_bytes_total,
            keyframe_count: self.keyframe_count,
            delta_count: self.delta_count,
            compression_ratio,
        })
    }
}

/// Streaming O(1)-RAM `.bvid` sequential decoder works on any `Read` (files or stdin pipes).
pub struct BvidStreamReader<R: Read> {
    reader: BufReader<R>,
    pub header: BvidHeader,
    next_frame_idx: u32,
    require_keyframe: bool,
    raw_buf: Vec<u8>,
    comp_buf: Vec<u8>,
}

/// Summary produced by `inspect-bvid` across all frames of a `.bvid` file or stdin stream.
#[derive(Debug, Clone)]
pub struct BvidInspectReport {
    pub header: BvidHeader,
    pub keyframe_count: u32,
    pub delta_v1_count: u32,
    pub delta_v2_count: u32,
    pub raw_count: u32,
    pub payload_bytes: u64,
    pub has_seek_table: bool,
    pub seek_entries: usize,
    pub decoded_sha256: String,
}

impl<R: Read> BvidStreamReader<R> {
    pub fn from_reader(inner: R) -> Result<Self> {
        let mut reader = BufReader::new(inner);
        let mut hdr_bytes = [0u8; BVID_HEADER_SIZE];
        reader.read_exact(&mut hdr_bytes)?;
        let header = BvidHeader::from_bytes(&hdr_bytes)?;
        let raw_len = header.raw_frame_bytes();
        let max_v2 = header.max_v2_raw_bytes();
        Ok(Self {
            reader,
            header,
            next_frame_idx: 0,
            require_keyframe: true,
            raw_buf: Vec::with_capacity(raw_len),
            comp_buf: Vec::with_capacity(raw_len.max(max_v2) + 64),
        })
    }

    pub fn next_frame(&mut self, curr: &mut [u64], prev: &[u64]) -> Result<Option<u32>> {
        self.next_frame_meta(curr, prev)
            .map(|opt| opt.map(|(idx, _, _)| idx))
    }

    fn next_frame_meta(
        &mut self,
        curr: &mut [u64],
        prev: &[u64],
    ) -> Result<Option<(u32, u8, usize)>> {
        if self.next_frame_idx >= self.header.frame_count {
            return Ok(None);
        }
        let words = self.header.frame_words();
        if curr.len() != words || prev.len() != words {
            return Err(Error::Codec("decode frame buffer mismatch".into()));
        }

        let mut pkt_hdr = [0u8; 5];
        self.reader.read_exact(&mut pkt_hdr)?;
        let pkt_type = pkt_hdr[0];
        let payload_len = u32::from_le_bytes([pkt_hdr[1], pkt_hdr[2], pkt_hdr[3], pkt_hdr[4]]) as usize;
        let raw_len = self.header.raw_frame_bytes();
        let max_payload = raw_len
            .max(self.header.max_v2_raw_bytes())
            .checked_mul(2)
            .and_then(|v| v.checked_add(1024))
            .ok_or_else(|| Error::Codec("packet payload ceiling overflow".into()))?;
        if payload_len > max_payload {
            return Err(Error::Codec(format!(
                "packet payload_len {} exceeds max {}",
                payload_len, max_payload
            )));
        }

        self.comp_buf.resize(payload_len, 0);
        self.reader.read_exact(&mut self.comp_buf)?;

        match pkt_type {
            PACKET_I => {
                decompress_rle(&self.comp_buf, raw_len, &mut self.raw_buf)?;
                for (i, slot) in curr.iter_mut().enumerate() {
                    let bytes: [u8; 8] = self.raw_buf[i * 8..(i + 1) * 8].try_into().unwrap();
                    *slot = u64::from_be_bytes(bytes);
                }
            }
            PACKET_RAW => {
                if payload_len != raw_len {
                    return Err(Error::Codec(format!(
                        "raw packet length {} != expected {}",
                        payload_len, raw_len
                    )));
                }
                for (i, slot) in curr.iter_mut().enumerate() {
                    let bytes: [u8; 8] = self.comp_buf[i * 8..(i + 1) * 8].try_into().unwrap();
                    *slot = u64::from_be_bytes(bytes);
                }
            }
            PACKET_P => {
                if self.next_frame_idx == 0 || self.require_keyframe {
                    return Err(Error::Codec(
                        "delta packet invalid without preceding keyframe".into(),
                    ));
                }
                decompress_rle(&self.comp_buf, raw_len, &mut self.raw_buf)?;
                for i in 0..words {
                    let bytes: [u8; 8] = self.raw_buf[i * 8..(i + 1) * 8].try_into().unwrap();
                    curr[i] = prev[i] ^ u64::from_be_bytes(bytes);
                }
            }
            PACKET_P_V2 => {
                if self.header.version < BVID_VERSION_V2 {
                    return Err(Error::Codec("v2 delta packet in v1 .bvid stream".into()));
                }
                if self.next_frame_idx == 0 || self.require_keyframe {
                    return Err(Error::Codec(
                        "v2 delta packet invalid without preceding keyframe".into(),
                    ));
                }
                let max_v2 = self.header.max_v2_raw_bytes();
                decompress_rle_bounded(&self.comp_buf, max_v2, &mut self.raw_buf)?;
                let mask_bytes = self.header.tile_mask_bytes();
                if self.raw_buf.len() < mask_bytes {
                    return Err(Error::Codec("truncated v2 tile mask".into()));
                }
                let tiles_x = self.header.tiles_x();
                let tiles_y = self.header.tiles_y();
                let num_tiles = tiles_x
                    .checked_mul(tiles_y)
                    .ok_or_else(|| Error::Codec("v2 tile count overflow".into()))?;
                let stride_words = self.header.stride_words();
                let height = self.header.height as usize;

                let mut changed_count = 0usize;
                for tile_idx in 0..num_tiles {
                    if ((self.raw_buf[tile_idx >> 3] >> (tile_idx & 7)) & 1) != 0 {
                        changed_count += 1;
                    }
                }
                // Check unused trailing mask bits are zero
                for extra_bit in num_tiles..(mask_bytes * 8) {
                    if ((self.raw_buf[extra_bit >> 3] >> (extra_bit & 7)) & 1) != 0 {
                        return Err(Error::Codec("corrupt trailing bits in v2 tile mask".into()));
                    }
                }
                let expected_v2_len = changed_count
                    .checked_mul(8)
                    .and_then(|v| mask_bytes.checked_add(v))
                    .ok_or_else(|| Error::Codec("v2 tile size overflow".into()))?;
                if self.raw_buf.len() != expected_v2_len {
                    return Err(Error::Codec(format!(
                        "v2 delta payload len {} != expected {}",
                        self.raw_buf.len(),
                        expected_v2_len
                    )));
                }

                curr.copy_from_slice(prev);
                let mut delta_off = mask_bytes;
                for tile_idx in 0..num_tiles {
                    if ((self.raw_buf[tile_idx >> 3] >> (tile_idx & 7)) & 1) == 0 {
                        continue;
                    }
                    let ty8 = tile_idx / tiles_x;
                    let tx8 = tile_idx % tiles_x;
                    let y0 = ty8 * 8;
                    let tile_rows = (height - y0).min(8);
                    let word_col = tx8 / 8;
                    let byte_in_word = tx8 % 8;
                    let shift = 56 - byte_in_word * 8;
                    for dy in 0..tile_rows {
                        let xor_byte = self.raw_buf[delta_off + dy] as u64;
                        curr[(y0 + dy) * stride_words + word_col] ^= xor_byte << shift;
                    }
                    delta_off += 8;
                }
            }
            other => {
                return Err(Error::Codec(format!("unknown packet type 0x{other:02x}")));
            }
        }

        let decoded_idx = self.next_frame_idx;
        self.next_frame_idx += 1;
        self.require_keyframe = false;
        Ok(Some((decoded_idx, pkt_type, payload_len)))
    }
}

/// Streaming O(1)-RAM `.bvid` file reader with validated O(1) trailing keyframe seek table.
pub struct BvidReader {
    stream: BvidStreamReader<File>,
    pub header: BvidHeader,
    pub seek_table: Vec<SeekEntry>,
}

impl BvidReader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < BVID_HEADER_SIZE as u64 {
            return Err(Error::Codec("truncated .bvid file".into()));
        }

        let mut hdr_bytes = [0u8; BVID_HEADER_SIZE];
        file.read_exact(&mut hdr_bytes)?;
        let header = BvidHeader::from_bytes(&hdr_bytes)?;

        let mut seek_table: Vec<SeekEntry> = Vec::new();
        if file_len >= (BVID_HEADER_SIZE as u64) + 16 {
            file.seek(SeekFrom::End(-16))?;
            let mut footer = [0u8; 16];
            file.read_exact(&mut footer)?;
            if &footer[12..16] == BVIX_MAGIC {
                let table_off = u64::from_le_bytes(footer[0..8].try_into().unwrap());
                let count = u32::from_le_bytes(footer[8..12].try_into().unwrap()) as usize;
                let max_entries = (MAX_FRAMES as usize) + 1;
                if count > max_entries {
                    return Err(Error::Codec("BVIX seek table count exceeds limit".into()));
                }
                let table_bytes = (count as u64)
                    .checked_mul(12)
                    .ok_or_else(|| Error::Codec("BVIX seek table size overflow".into()))?;
                let expected_end = table_off
                    .checked_add(table_bytes)
                    .ok_or_else(|| Error::Codec("BVIX seek table offset overflow".into()))?;
                if table_off < BVID_HEADER_SIZE as u64 || expected_end != file_len - 16 {
                    return Err(Error::Codec("invalid BVIX seek table bounds".into()));
                }
                file.seek(SeekFrom::Start(table_off))?;
                seek_table.reserve(count);
                let mut rec = [0u8; 12];
                for i in 0..count {
                    file.read_exact(&mut rec)?;
                    let frame_index = u32::from_le_bytes(rec[0..4].try_into().unwrap());
                    let byte_offset = u64::from_le_bytes(rec[4..12].try_into().unwrap());
                    if frame_index >= header.frame_count
                        || byte_offset < BVID_HEADER_SIZE as u64
                        || byte_offset.saturating_add(5) > table_off
                    {
                        return Err(Error::Codec("out-of-bounds BVIX seek entry".into()));
                    }
                    if frame_index == 0 && byte_offset != BVID_HEADER_SIZE as u64 {
                        return Err(Error::Codec("BVIX frame 0 offset mismatch".into()));
                    }
                    if i > 0 {
                        let prev_entry = seek_table[i - 1];
                        if frame_index <= prev_entry.frame_index
                            || byte_offset <= prev_entry.byte_offset
                        {
                            return Err(Error::Codec("non-monotonic BVIX seek entry".into()));
                        }
                    }
                    seek_table.push(SeekEntry {
                        frame_index,
                        byte_offset,
                    });
                }
            }
        }

        file.seek(SeekFrom::Start(BVID_HEADER_SIZE as u64))?;
        let raw_len = header.raw_frame_bytes();
        let max_v2 = header.max_v2_raw_bytes();
        let stream = BvidStreamReader {
            reader: BufReader::new(file),
            header,
            next_frame_idx: 0,
            require_keyframe: true,
            raw_buf: Vec::with_capacity(raw_len),
            comp_buf: Vec::with_capacity(raw_len.max(max_v2) + 64),
        };
        Ok(Self {
            stream,
            header,
            seek_table,
        })
    }

    pub fn rewind(&mut self) -> Result<()> {
        self.stream
            .reader
            .seek(SeekFrom::Start(BVID_HEADER_SIZE as u64))?;
        self.stream.next_frame_idx = 0;
        self.stream.require_keyframe = true;
        Ok(())
    }

    pub fn next_frame(&mut self, curr: &mut [u64], prev: &[u64]) -> Result<Option<u32>> {
        self.stream.next_frame(curr, prev)
    }

    /// Seek cleanly to any frame in `[0, frame_count)` using the trailing keyframe seek table.
    pub fn seek_frame(
        &mut self,
        target_frame: u32,
        curr: &mut [u64],
        prev: &mut [u64],
    ) -> Result<()> {
        if target_frame >= self.header.frame_count {
            return Err(Error::Codec(format!(
                "seek frame {} out of range [0..{})",
                target_frame, self.header.frame_count
            )));
        }
        let pos = self
            .seek_table
            .partition_point(|e| e.frame_index <= target_frame);
        if pos > 0 {
            let key = self.seek_table[pos - 1];
            self.stream.reader.seek(SeekFrom::Start(key.byte_offset))?;
            self.stream.next_frame_idx = key.frame_index;
            self.stream.require_keyframe = true;
        } else {
            self.rewind()?;
        }

        loop {
            let Some(idx) = self.next_frame(curr, prev)? else {
                return Err(Error::Codec("unexpected EOF during seek".into()));
            };
            if idx == target_frame {
                return Ok(());
            }
            prev.copy_from_slice(curr);
        }
    }
}

/// Inspect every frame in a sequential `.bvid` stream (`stdin` or file) in O(1) RAM.
pub fn inspect_bvid_stream<R: Read>(inner: R) -> Result<BvidInspectReport> {
    let mut stream = BvidStreamReader::from_reader(inner)?;
    let header = stream.header;
    let words = header.frame_words();
    let mut prev = vec![0u64; words];
    let mut curr = vec![0u64; words];
    let mut hasher = Sha256::new();

    let mut keyframe_count = 0u32;
    let mut delta_v1_count = 0u32;
    let mut delta_v2_count = 0u32;
    let mut raw_count = 0u32;
    let mut payload_bytes = 0u64;

    while let Some((_, pkt_type, plen)) = stream.next_frame_meta(&mut curr, &prev)? {
        match pkt_type {
            PACKET_I => keyframe_count += 1,
            PACKET_P => delta_v1_count += 1,
            PACKET_P_V2 => delta_v2_count += 1,
            PACKET_RAW => raw_count += 1,
            _ => {}
        }
        payload_bytes = payload_bytes.saturating_add(plen as u64);
        for &w in &curr {
            hasher.update(&w.to_be_bytes());
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    Ok(BvidInspectReport {
        header,
        keyframe_count,
        delta_v1_count,
        delta_v2_count,
        raw_count,
        payload_bytes,
        has_seek_table: false,
        seek_entries: 0,
        decoded_sha256: hasher.finalize_hex(),
    })
}

/// Inspect a `.bvid` file on disk (verifying both the BVIX seek table and every frame payload).
pub fn inspect_bvid_file(path: &Path) -> Result<BvidInspectReport> {
    let mut reader = BvidReader::open(path)?;
    let header = reader.header;
    let has_seek_table = !reader.seek_table.is_empty();
    let seek_entries = reader.seek_table.len();
    let words = header.frame_words();
    let mut prev = vec![0u64; words];
    let mut curr = vec![0u64; words];
    let mut hasher = Sha256::new();

    let mut keyframe_count = 0u32;
    let mut delta_v1_count = 0u32;
    let mut delta_v2_count = 0u32;
    let mut raw_count = 0u32;
    let mut payload_bytes = 0u64;

    while let Some((_, pkt_type, plen)) = reader.stream.next_frame_meta(&mut curr, &prev)? {
        match pkt_type {
            PACKET_I => keyframe_count += 1,
            PACKET_P => delta_v1_count += 1,
            PACKET_P_V2 => delta_v2_count += 1,
            PACKET_RAW => raw_count += 1,
            _ => {}
        }
        payload_bytes = payload_bytes.saturating_add(plen as u64);
        for &w in &curr {
            hasher.update(&w.to_be_bytes());
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    Ok(BvidInspectReport {
        header,
        keyframe_count,
        delta_v1_count,
        delta_v2_count,
        raw_count,
        payload_bytes,
        has_seek_table,
        seek_entries,
        decoded_sha256: hasher.finalize_hex(),
    })
}

/// Stream-render and encode a `.bscene` directly into any `Write` sink (`stdout` or file).
pub fn bake_scene_to_writer_with<W: Write>(
    spec: &SceneSpec,
    out: W,
    threads: usize,
    codec: CodecVersion,
) -> Result<BvidStats> {
    spec.validate()?;
    let header = BvidHeader::from_scene_with_codec(spec, codec);
    let accel = SceneAccel::compile(spec);
    let mut writer = BvidWriter::new(out, header)?;
    let mut state = TemporalState::new(spec.render.width, spec.render.height);

    for frame in 0..header.frame_count {
        let cam = render_temporal_frame(spec, &accel, frame, threads, &mut state);
        writer.write_frame(frame, &state.curr_bits, &state.prev_bits)?;
        state.advance(cam);
    }

    writer.finish()
}

/// Stream-render and encode a `.bscene` directly to `.bvid` in O(1) memory (< 32 MB RSS).
pub fn bake_scene_to_bvid(spec: &SceneSpec, out_path: &Path, threads: usize) -> Result<BvidStats> {
    bake_scene_to_bvid_with(spec, out_path, threads, CodecVersion::V2)
}

/// Stream-render and encode a `.bscene` with explicit `.bvid` codec version (`V1` or `V2`).
pub fn bake_scene_to_bvid_with(
    spec: &SceneSpec,
    out_path: &Path,
    threads: usize,
    codec: CodecVersion,
) -> Result<BvidStats> {
    spec.validate()?;
    let header = BvidHeader::from_scene_with_codec(spec, codec);
    let accel = SceneAccel::compile(spec);
    let mut writer = BvidWriter::create(out_path, header)?;
    let mut state = TemporalState::new(spec.render.width, spec.render.height);

    for frame in 0..header.frame_count {
        let cam = render_temporal_frame(spec, &accel, frame, threads, &mut state);
        writer.write_frame(frame, &state.curr_bits, &state.prev_bits)?;
        state.advance(cam);
    }

    writer.finish()
}

/// Export a 1-bit MSB-first packed `u64` framebuffer to Netpbm `P4` binary `.pbm`.
pub fn write_pbm_p4(
    path: &Path,
    width: u32,
    height: u32,
    bits: &[u64],
    invert_bright: bool,
) -> Result<()> {
    validate_output_path(path)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(path)?;
    let mut w = BufWriter::new(file);
    writeln!(w, "P4\n{} {}", width, height)?;

    let stride_words = (width as usize) / TILE_W;
    let row_bytes = (width as usize).div_ceil(8);
    let mut row_buf = vec![0u8; row_bytes];

    for y in 0..(height as usize) {
        let row_words = &bits[y * stride_words..(y + 1) * stride_words];
        for (wi, &word) in row_words.iter().enumerate() {
            let effective = if invert_bright { !word } else { word };
            let bytes = effective.to_be_bytes();
            let base = wi * 8;
            let take = (row_bytes - base).min(8);
            row_buf[base..base + take].copy_from_slice(&bytes[..take]);
        }
        w.write_all(&row_buf)?;
    }
    w.flush()?;
    Ok(())
}

/// Export a 1-bit MSB-first packed `u64` framebuffer to ASCII Netpbm `P1` `.pbm`.
pub fn write_pbm_p1(
    path: &Path,
    width: u32,
    height: u32,
    bits: &[u64],
    invert_bright: bool,
) -> Result<()> {
    validate_output_path(path)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(path)?;
    let mut w = BufWriter::new(file);
    writeln!(w, "P1\n{} {}", width, height)?;

    let stride_words = (width as usize) / TILE_W;
    let mut line = Vec::with_capacity((width as usize) * 2 + 1);
    for y in 0..(height as usize) {
        line.clear();
        let row_words = &bits[y * stride_words..(y + 1) * stride_words];
        for x in 0..(width as usize) {
            let word = row_words[x / 64];
            let bit = ((word >> (63 - (x % 64))) & 1) != 0;
            let ink = if invert_bright { !bit } else { bit };
            line.push(if ink { b'1' } else { b'0' });
            line.push(if x + 1 == width as usize { b'\n' } else { b' ' });
        }
        w.write_all(&line)?;
    }
    w.flush()?;
    Ok(())
}

/// Pack normalized float buffer `[0.0, 1.0]` with 4x4 Bayer or hard threshold (`inspect` depth/luma).
pub fn pack_diagnostic_bayer(width: u32, height: u32, values: &[f32], dither: bool) -> Vec<u64> {
    const BAYER4: [[f32; 4]; 4] = [
        [0.0 / 16.0, 8.0 / 16.0, 2.0 / 16.0, 10.0 / 16.0],
        [12.0 / 16.0, 4.0 / 16.0, 14.0 / 16.0, 6.0 / 16.0],
        [3.0 / 16.0, 11.0 / 16.0, 1.0 / 16.0, 9.0 / 16.0],
        [15.0 / 16.0, 7.0 / 16.0, 13.0 / 16.0, 5.0 / 16.0],
    ];
    let w = width as usize;
    let h = height as usize;
    let stride_words = w / 64;
    let mut out = vec![0u64; stride_words * h];
    for y in 0..h {
        for tx in 0..stride_words {
            let mut word = 0u64;
            for lx in 0..64 {
                let x = tx * 64 + lx;
                let v = values[y * w + x];
                let thresh = if dither {
                    (BAYER4[y & 3][x & 3] + 0.5 / 16.0).clamp(0.02, 0.98)
                } else {
                    0.5
                };
                if v >= thresh {
                    word |= 1u64 << (63 - lx);
                }
            }
            out[y * stride_words + tx] = word;
        }
    }
    out
}

/// Pure-Rust FIPS 180-4 SHA-256 streaming hasher (zero external crates).
pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    bit_len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            bit_len: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.bit_len = self.bit_len.wrapping_add((data.len() as u64) * 8);
        let mut idx = 0usize;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            idx += take;
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress_block(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while idx + 64 <= data.len() {
            let block: &[u8; 64] = data[idx..idx + 64].try_into().unwrap();
            Self::compress_block(&mut self.state, block);
            idx += 64;
        }
        if idx < data.len() {
            let rem = data.len() - idx;
            self.buf[..rem].copy_from_slice(&data[idx..]);
            self.buf_len = rem;
        }
    }

    pub fn finalize_hex(mut self) -> String {
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            Self::compress_block(&mut self.state, &block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&self.bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress_block(&mut self.state, &block);

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }

    fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (i, &word_i) in w.iter().enumerate() {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(word_i);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::parse_scene;
    use crate::math::{pcg_hash32, splitmix64};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scoped_tmp_dir(name: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nullcast_{name}_{stamp}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        let mut h_empty = Sha256::new();
        h_empty.update(b"");
        assert_eq!(
            h_empty.finalize_hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        let mut h_abc = Sha256::new();
        h_abc.update(b"abc");
        assert_eq!(
            h_abc.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn rle_roundtrip_handles_zeros_repeats_and_random_noise() {
        let mut patterns = Vec::new();
        patterns.push(vec![0u8; 500]);
        patterns.push(vec![0xFFu8; 300]);
        let mut mixed = Vec::with_capacity(1024);
        for i in 0..1024u32 {
            if i % 7 < 3 {
                mixed.push(0);
            } else {
                mixed.push((pcg_hash32(i) & 0xFF) as u8);
            }
        }
        patterns.push(mixed);

        let mut comp = Vec::new();
        let mut decomp = Vec::new();
        for pat in patterns {
            compress_rle(&pat, &mut comp);
            decompress_rle(&comp, pat.len(), &mut decomp).unwrap();
            assert_eq!(pat, decomp);
        }
    }

    #[test]
    fn lossless_900_frame_codec_roundtrip_and_seek() {
        let dir = scoped_tmp_dir("codec_900");
        let path = dir.join("test900.bvid");

        let header = BvidHeader {
            version: BVID_VERSION,
            flags: 1,
            width: 64,
            height: 32,
            fps: 30,
            frame_count: 900,
            keyframe_interval: 60,
            reserved: 0,
        };
        let words = header.frame_words();

        let frame_words_for = |f: u32| -> Vec<u64> {
            (0..words)
                .map(|wi| {
                    // Sparse animated pattern resembling moving 1-bit silhouettes
                    let base = splitmix64(((wi as u64) & 7) | (((f / 8) as u64) << 8));
                    if wi < 12 {
                        0
                    } else {
                        base ^ ((f as u64).wrapping_mul(0x0101))
                    }
                })
                .collect()
        };

        {
            let mut writer = BvidWriter::create(&path, header).unwrap();
            let mut prev = vec![0u64; words];
            for f in 0..900u32 {
                let curr = frame_words_for(f);
                writer.write_frame(f, &curr, &prev).unwrap();
                prev = curr;
            }
            let stats = writer.finish().unwrap();
            assert_eq!(stats.keyframe_count, 15);
            assert_eq!(stats.delta_count, 885);
        }

        {
            let mut reader = BvidReader::open(&path).unwrap();
            assert_eq!(reader.seek_table.len(), 15);
            let mut curr = vec![0u64; words];
            let mut prev = vec![0u64; words];

            for f in 0..900u32 {
                let got_idx = reader.next_frame(&mut curr, &prev).unwrap().unwrap();
                assert_eq!(got_idx, f);
                assert_eq!(curr, frame_words_for(f), "frame {f} mismatch");
                prev.copy_from_slice(&curr);
            }
            assert!(reader.next_frame(&mut curr, &prev).unwrap().is_none());

            // Random access seek using trailing seek table
            reader.seek_frame(479, &mut curr, &mut prev).unwrap();
            assert_eq!(curr, frame_words_for(479));
            reader.seek_frame(60, &mut curr, &mut prev).unwrap();
            assert_eq!(curr, frame_words_for(60));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bake_determinism_t1_matches_t4_sha256_identically() {
        let dir = scoped_tmp_dir("det_sha256");
        let p1 = dir.join("t1.bvid");
        let p4 = dir.join("t4.bvid");

        let spec = parse_scene(
            r#"
            render { width 64 height 32 fps 30 duration 1.0 loop false dither blue hysteresis 0.08 }
            camera { path walk pos 0 1.6 0 target 0 1.4 -5 speed 1.6 }
            biome { kind forest seed 1337 density 0.85 wind 0.5 }
        "#,
        )
        .unwrap();

        bake_scene_to_bvid(&spec, &p1, 1).unwrap();
        bake_scene_to_bvid(&spec, &p4, 4).unwrap();

        let h1 = sha256_file(&p1).unwrap();
        let h4 = sha256_file(&p4).unwrap();
        assert_eq!(h1, h4, "determinism mismatch: -t 1 ({h1}) != -t 4 ({h4})");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v2_codec_roundtrip_and_v1_backward_compat_across_all_canonical_scenes() {
        use crate::dsl::load_scene_file;
        use crate::CliOverrides;

        let dir = scoped_tmp_dir("v1_v2_roundtrip");
        let scenes = [
            "archive/scenes/v0.1/forest_walk_30s.bscene",
            "archive/scenes/v0.1/loop_rain_4s.bscene",
            "archive/scenes/v0.1/loop_tunnel_4s.bscene",
            "archive/scenes/v0.1/monolith_orbit_10s.bscene",
            "archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene",
            "archive/scenes/v0.4/citadel_short_film_12s.bscene",
            "archive/scenes/v0.4/kinetic_array_orbit_8s.bscene",
        ];

        for (idx, scene_path) in scenes.iter().enumerate() {
            let mut spec = load_scene_file(Path::new(scene_path)).unwrap();
            // Shorten duration to 0.5s (= 15 frames) for fast unit verification across all 4 scenes.
            spec.render.duration = 0.5;
            spec.apply_overrides(&CliOverrides::default()).unwrap();

            let p_v1 = dir.join(format!("s{idx}_v1.bvid"));
            let p_v2 = dir.join(format!("s{idx}_v2.bvid"));
            let s1 = bake_scene_to_bvid_with(&spec, &p_v1, 2, CodecVersion::V1).unwrap();
            let s2 = bake_scene_to_bvid_with(&spec, &p_v2, 2, CodecVersion::V2).unwrap();
            assert!(s1.total_bytes > 32 && s2.total_bytes > 32);

            let mut r1 = BvidReader::open(&p_v1).unwrap();
            let mut r2 = BvidReader::open(&p_v2).unwrap();
            assert_eq!(r1.header.version, 1);
            assert_eq!(r2.header.version, 2);

            let words = r1.header.frame_words();
            let (mut c1, mut pv1) = (vec![0u64; words], vec![0u64; words]);
            let (mut c2, mut pv2) = (vec![0u64; words], vec![0u64; words]);
            for f in 0..r1.header.frame_count {
                assert_eq!(r1.next_frame(&mut c1, &pv1).unwrap(), Some(f));
                assert_eq!(r2.next_frame(&mut c2, &pv2).unwrap(), Some(f));
                assert_eq!(c1, c2, "v1 vs v2 decoded frame {f} mismatch on {scene_path}");
                pv1.copy_from_slice(&c1);
                pv2.copy_from_slice(&c2);
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }
}

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::dsl::{validate_output_path, MAX_HEIGHT, MAX_WIDTH};
use crate::{Error, Result};

const GIF_MIN_CODE_SIZE: u8 = 2;
const CLEAR_CODE: u16 = 4;
const EOI_CODE: u16 = 5;
const FIRST_DICT_CODE: u16 = 6;
const MAX_DICT_CODES: usize = 4096;
const EMPTY_ENTRY: u16 = u16::MAX;

/// Flat 16 KB LZW dictionary for 2-bit-min-code-size binary (`0`/`1`) GIF streams.
/// Avoids per-frame `HashMap` allocations and performs O(1) prefix+symbol lookups.
struct BinaryLzwEncoder {
    children: Vec<[u16; 2]>,
    next_code: u16,
    code_bits: u8,
    bit_acc: u32,
    bit_count: u8,
    sub_block: [u8; 255],
    sub_len: usize,
}

impl BinaryLzwEncoder {
    fn new() -> Self {
        Self {
            children: vec![[EMPTY_ENTRY; 2]; MAX_DICT_CODES],
            next_code: FIRST_DICT_CODE,
            code_bits: GIF_MIN_CODE_SIZE + 1,
            bit_acc: 0,
            bit_count: 0,
            sub_block: [0; 255],
            sub_len: 0,
        }
    }

    fn reset_dict(&mut self) {
        self.children.fill([EMPTY_ENTRY; 2]);
        self.next_code = FIRST_DICT_CODE;
        self.code_bits = GIF_MIN_CODE_SIZE + 1;
    }

    #[inline]
    fn write_code<W: Write>(&mut self, w: &mut W, code: u16) -> Result<()> {
        self.bit_acc |= (code as u32) << self.bit_count;
        self.bit_count += self.code_bits;
        while self.bit_count >= 8 {
            let byte = (self.bit_acc & 0xFF) as u8;
            self.bit_acc >>= 8;
            self.bit_count -= 8;
            self.push_sub_byte(w, byte)?;
        }
        Ok(())
    }

    #[inline]
    fn push_sub_byte<W: Write>(&mut self, w: &mut W, byte: u8) -> Result<()> {
        self.sub_block[self.sub_len] = byte;
        self.sub_len += 1;
        if self.sub_len == 255 {
            w.write_all(&[255])?;
            w.write_all(&self.sub_block)?;
            self.sub_len = 0;
        }
        Ok(())
    }

    fn encode_frame<W: Write>(&mut self, w: &mut W, pixels: &[u8]) -> Result<()> {
        self.reset_dict();
        self.bit_acc = 0;
        self.bit_count = 0;
        self.sub_len = 0;

        self.write_code(w, CLEAR_CODE)?;
        if pixels.is_empty() {
            self.write_code(w, EOI_CODE)?;
            self.finish_stream(w)?;
            return Ok(());
        }

        let mut prefix = (pixels[0] & 1) as u16;
        for &px in &pixels[1..] {
            let sym = (px & 1) as usize;
            let next = self.children[prefix as usize][sym];
            if next != EMPTY_ENTRY {
                prefix = next;
            } else {
                self.write_code(w, prefix)?;
                if (self.next_code as usize) < MAX_DICT_CODES {
                    let assigned = self.next_code;
                    self.children[prefix as usize][sym] = assigned;
                    self.next_code += 1;
                    // Step bit width after inserting code 2^code_bits (encoder is 1 insertion ahead of decoder).
                    if (assigned as usize) == (1usize << self.code_bits) && self.code_bits < 12 {
                        self.code_bits += 1;
                    }
                } else {
                    self.write_code(w, CLEAR_CODE)?;
                    self.reset_dict();
                }
                prefix = sym as u16;
            }
        }

        self.write_code(w, prefix)?;
        self.write_code(w, EOI_CODE)?;
        self.finish_stream(w)
    }

    fn finish_stream<W: Write>(&mut self, w: &mut W) -> Result<()> {
        if self.bit_count > 0 {
            let rem = (self.bit_acc & 0xFF) as u8;
            self.push_sub_byte(w, rem)?;
        }
        if self.sub_len > 0 {
            w.write_all(&[self.sub_len as u8])?;
            w.write_all(&self.sub_block[..self.sub_len])?;
            self.sub_len = 0;
        }
        w.write_all(&[0x00])?; // Block terminator
        Ok(())
    }
}

/// Streaming pure-Rust GIF89a 1-bit animated writer (O(1) RAM).
pub struct GifWriter<W: Write> {
    writer: BufWriter<W>,
    scaled_w: u16,
    scaled_h: u16,
    scale: usize,
    delay_cs: u16,
    pixel_buf: Vec<u8>,
    lzw: BinaryLzwEncoder,
    finished: bool,
}

impl GifWriter<File> {
    pub fn create(
        path: &Path,
        src_width: u32,
        src_height: u32,
        fps: u32,
        scale: u32,
        looping: bool,
    ) -> Result<Self> {
        validate_output_path(path)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let file = File::create(path)?;
        Self::new(file, src_width, src_height, fps, scale, looping)
    }
}

impl<W: Write> GifWriter<W> {
    pub fn new(
        inner: W,
        src_width: u32,
        src_height: u32,
        fps: u32,
        scale: u32,
        looping: bool,
    ) -> Result<Self> {
        if !(1..=3).contains(&scale) {
            return Err(Error::Validation(format!(
                "GIF --scale must be 1, 2, or 3 (got {scale})"
            )));
        }
        if src_width == 0 || !src_width.is_multiple_of(64) || src_height == 0 {
            return Err(Error::Validation("invalid source dimensions for GIF".into()));
        }
        let sw = src_width
            .checked_mul(scale)
            .ok_or_else(|| Error::Validation("GIF width overflow".into()))?;
        let sh = src_height
            .checked_mul(scale)
            .ok_or_else(|| Error::Validation("GIF height overflow".into()))?;
        if sw > MAX_WIDTH || sh > MAX_HEIGHT {
            return Err(Error::Validation(format!(
                "scaled GIF dimensions {}x{} exceed {}x{} cap",
                sw, sh, MAX_WIDTH, MAX_HEIGHT
            )));
        }

        let scaled_w = sw as u16;
        let scaled_h = sh as u16;
        let delay_cs = (100.0 / (fps.max(1) as f64)).round().clamp(1.0, 65535.0) as u16;

        let mut writer = BufWriter::new(inner);
        // Header
        writer.write_all(b"GIF89a")?;
        // Logical Screen Descriptor: 2-color Global Color Table (size=0 => 2^(0+1)=2)
        writer.write_all(&scaled_w.to_le_bytes())?;
        writer.write_all(&scaled_h.to_le_bytes())?;
        writer.write_all(&[0x80, 0x00, 0x00])?;
        // Global Color Table: idx 0 = #0c1010 (dark), idx 1 = #e8f5ec (bright)
        writer.write_all(&[12, 16, 16, 232, 245, 236])?;

        if looping {
            // Netscape 2.0 Application Extension (infinite loop = 0)
            writer.write_all(&[0x21, 0xFF, 0x0B])?;
            writer.write_all(b"NETSCAPE2.0")?;
            writer.write_all(&[0x03, 0x01, 0x00, 0x00, 0x00])?;
        }

        Ok(Self {
            writer,
            scaled_w,
            scaled_h,
            scale: scale as usize,
            delay_cs,
            pixel_buf: vec![0u8; (scaled_w as usize) * (scaled_h as usize)],
            lzw: BinaryLzwEncoder::new(),
            finished: false,
        })
    }

    /// Encode one 1-bit MSB-first packed frame directly to the GIF stream.
    pub fn write_frame(&mut self, bits: &[u64], src_width: u32, src_height: u32) -> Result<()> {
        let stride_words = (src_width as usize) / 64;
        if bits.len() != stride_words * (src_height as usize) {
            return Err(Error::Codec("GIF frame buffer size mismatch".into()));
        }

        let sw = self.scaled_w as usize;
        let scale = self.scale;

        // Nearest-neighbor 1-bit expansion into reusable `pixel_buf`
        for y in 0..(src_height as usize) {
            let row_words = &bits[y * stride_words..(y + 1) * stride_words];
            let first_row_off = (y * scale) * sw;
            for (wi, &word) in row_words.iter().enumerate() {
                let base_x = wi * 64;
                for lx in 0..64 {
                    let bit = ((word >> (63 - lx)) & 1) as u8;
                    let dst_x = (base_x + lx) * scale;
                    for sx in 0..scale {
                        self.pixel_buf[first_row_off + dst_x + sx] = bit;
                    }
                }
            }
            for sy in 1..scale {
                let dst_off = (y * scale + sy) * sw;
                self.pixel_buf
                    .copy_within(first_row_off..first_row_off + sw, dst_off);
            }
        }

        // Graphic Control Extension (disposal=2 restore to bg, delay in centiseconds)
        self.writer.write_all(&[0x21, 0xF9, 0x04, 0x08])?;
        self.writer.write_all(&self.delay_cs.to_le_bytes())?;
        self.writer.write_all(&[0x00, 0x00])?;

        // Image Descriptor
        self.writer.write_all(&[0x2C, 0x00, 0x00, 0x00, 0x00])?;
        self.writer.write_all(&self.scaled_w.to_le_bytes())?;
        self.writer.write_all(&self.scaled_h.to_le_bytes())?;
        self.writer.write_all(&[0x00])?;

        // LZW Minimum Code Size + Sub-blocks
        self.writer.write_all(&[GIF_MIN_CODE_SIZE])?;
        self.lzw.encode_frame(&mut self.writer, &self.pixel_buf)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        self.writer.write_all(&[0x3B])?; // GIF Trailer
        self.writer.flush()?;
        self.finished = true;
        Ok(())
    }
}

impl<W: Write> Drop for GifWriter<W> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.writer.write_all(&[0x3B]);
            let _ = self.writer.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::splitmix64;

    /// Minimal LZW decoder in unit tests to verify lossless GIF89a bitstreams + 4096 resets.
    fn decode_gif_lzw_frame(stream: &[u8], expected_pixels: usize) -> Vec<u8> {
        let mut bit_pos = 0usize;
        let read_code = |bit_pos: &mut usize, width: u8| -> u16 {
            let mut val = 0u32;
            for b in 0..width {
                let idx = *bit_pos + (b as usize);
                let byte = stream[idx >> 3];
                let bit = (byte >> (idx & 7)) & 1;
                val |= (bit as u32) << b;
            }
            *bit_pos += width as usize;
            val as u16
        };

        let mut dict: Vec<Vec<u8>> = Vec::with_capacity(4096);
        let init_dict = |dict: &mut Vec<Vec<u8>>| {
            dict.clear();
            for i in 0..4u8 {
                dict.push(vec![i]);
            }
            dict.push(vec![]); // CLEAR = 4
            dict.push(vec![]); // EOI = 5
        };

        init_dict(&mut dict);
        let mut code_bits = 3u8;
        let mut out = Vec::with_capacity(expected_pixels);
        let mut prev_seq: Option<Vec<u8>> = None;

        loop {
            let code = read_code(&mut bit_pos, code_bits);
            if code == CLEAR_CODE {
                init_dict(&mut dict);
                code_bits = 3;
                prev_seq = None;
                continue;
            }
            if code == EOI_CODE {
                break;
            }

            let entry = if (code as usize) < dict.len() {
                dict[code as usize].clone()
            } else if (code as usize) == dict.len() {
                let mut s = prev_seq.as_ref().expect("valid KwKwK").clone();
                s.push(s[0]);
                s
            } else {
                panic!("invalid LZW code {code} >= dict len {}", dict.len());
            };

            out.extend_from_slice(&entry);
            if let Some(prev) = &prev_seq {
                if dict.len() < 4096 {
                    let mut new_entry = prev.clone();
                    new_entry.push(entry[0]);
                    dict.push(new_entry);
                    if dict.len() == (1usize << code_bits) && code_bits < 12 {
                        code_bits += 1;
                    }
                }
            }
            prev_seq = Some(entry);
        }

        out
    }

    fn extract_image_subblocks(gif: &[u8]) -> (usize, Vec<u8>) {
        let mut i = 6 + 7 + 6; // GIF89a + LSD + 2-color GCT
        if gif[i] == 0x21 && gif[i + 1] == 0xFF {
            // Skip Netscape extension
            i += 3 + 11 + 5;
        }
        let mut frame_count = 0usize;
        let mut first_payload = Vec::new();
        while i < gif.len() && gif[i] != 0x3B {
            if gif[i] == 0x21 && gif[i + 1] == 0xF9 {
                i += 8; // GCE
            }
            assert_eq!(gif[i], 0x2C, "expected Image Descriptor at offset {i}");
            i += 10;
            assert_eq!(gif[i], GIF_MIN_CODE_SIZE);
            i += 1;
            let mut payload = Vec::new();
            while gif[i] != 0 {
                let len = gif[i] as usize;
                i += 1;
                payload.extend_from_slice(&gif[i..i + len]);
                i += len;
            }
            i += 1; // terminator
            if frame_count == 0 {
                first_payload = payload;
            }
            frame_count += 1;
        }
        assert_eq!(gif[i], 0x3B, "missing GIF trailer 0x3B");
        (frame_count, first_payload)
    }

    #[test]
    fn gif89a_header_netscape_loop_and_4096_lzw_reset_roundtrip() {
        // 192x128 = 24,576 noisy pixels -> forces multiple LZW 4096-entry dictionary resets!
        let w = 192u32;
        let h = 128u32;
        let words = (w as usize / 64) * (h as usize);
        let frame0: Vec<u64> = (0..words).map(|i| splitmix64(i as u64 + 99)).collect();
        let frame1: Vec<u64> = (0..words).map(|i| splitmix64(i as u64 + 777)).collect();

        let mut buf = Vec::new();
        {
            let mut writer = GifWriter::new(&mut buf, w, h, 30, 1, true).unwrap();
            writer.write_frame(&frame0, w, h).unwrap();
            writer.write_frame(&frame1, w, h).unwrap();
            writer.finish().unwrap();
        }

        assert!(buf.starts_with(b"GIF89a"));
        assert!(buf.windows(11).any(|win| win == b"NETSCAPE2.0"));
        assert_eq!(buf.last(), Some(&0x3B));

        let (frame_count, payload0) = extract_image_subblocks(&buf);
        assert_eq!(frame_count, 2);

        let decoded = decode_gif_lzw_frame(&payload0, (w * h) as usize);
        assert_eq!(decoded.len(), (w * h) as usize);
        for y in 0..(h as usize) {
            for x in 0..(w as usize) {
                let word = frame0[y * (w as usize / 64) + (x / 64)];
                let expected = ((word >> (63 - (x % 64))) & 1) as u8;
                assert_eq!(decoded[y * (w as usize) + x], expected, "mismatch at ({x},{y})");
            }
        }
    }

    #[test]
    fn gif_writer_rejects_oversized_scale_and_traversal() {
        let mut sink = Vec::new();
        assert!(GifWriter::new(&mut sink, 1024, 1024, 30, 3, false).is_err());
        assert!(GifWriter::new(&mut sink, 64, 32, 30, 4, false).is_err());
        assert!(GifWriter::create(Path::new("../bad.gif"), 64, 32, 30, 1, false).is_err());
    }
}

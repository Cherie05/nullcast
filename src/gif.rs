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

mod color_writer {
    use crate::color::ColorFrame;
    use crate::dsl::{MAX_HEIGHT, MAX_WIDTH};
    use crate::quantize::BAYER_4X4;
    use crate::{Error, Result};
    use std::fs::File;
    use std::io::{BufWriter, Write};
    use std::path::Path;

    const GIF_COLOR_MIN_CODE_SIZE: u8 = 8;
    const COLOR_CLEAR_CODE: u16 = 256;
    const COLOR_EOI_CODE: u16 = 257;
    const COLOR_FIRST_CODE: u16 = 258;
    const MAX_DICT_CODES: u16 = 4096;
    const LZW_HASH_SIZE: usize = 16384;
    const LZW_HASH_MASK: usize = LZW_HASH_SIZE - 1;
    const LZW_EMPTY: u32 = u32::MAX;

    /// Intermediate neutral gray stops occupying palette slots `252..=255` to bridge `6x7x6`
    /// R/B (`51`-step) vs G (`42.5`-step) mismatches cleanly in misty/foggy highlights.
    const EXTRA_GRAYS: [u8; 4] = [76, 102, 153, 192];

    /// Builds the fixed 256-entry perceptual RGB palette (`6x7x6` cube + 4 extra neutral grays).
    fn build_perceptual_palette() -> [u8; 768] {
        let mut gct = [0u8; 768];
        let mut idx = 0usize;
        for ri in 0..6u16 {
            let r = (ri * 51) as u8;
            for gi in 0..7u16 {
                let g = ((gi * 255 + 3) / 6) as u8;
                for bi in 0..6u16 {
                    let b = (bi * 51) as u8;
                    let off = idx * 3;
                    gct[off] = r;
                    gct[off + 1] = g;
                    gct[off + 2] = b;
                    idx += 1;
                }
            }
        }
        for (i, &gray) in EXTRA_GRAYS.iter().enumerate() {
            let off = (252 + i) * 3;
            gct[off] = gray;
            gct[off + 1] = gray;
            gct[off + 2] = gray;
        }
        gct
    }

    #[inline]
    fn palette_rgb(index: u8) -> (i32, i32, i32) {
        if index < 252 {
            let i = index as usize;
            let ri = (i / 42) as i32;
            let gi = ((i / 6) % 7) as i32;
            let bi = (i % 6) as i32;
            (ri * 51, (gi * 255 + 3) / 6, bi * 51)
        } else {
            let g = EXTRA_GRAYS[(index - 252) as usize] as i32;
            (g, g, g)
        }
    }

    /// Maps an sRGB triple (optionally Bayer-perturbed) to the nearest index in the fixed
    /// 256-entry perceptual palette in constant time.
    #[inline]
    fn quantize_to_palette(r: f32, g: f32, b: f32) -> u8 {
        let rc = r.clamp(0.0, 255.0);
        let gc = g.clamp(0.0, 255.0);
        let bc = b.clamp(0.0, 255.0);

        let ri = ((rc * 5.0 / 255.0) + 0.5).floor().clamp(0.0, 5.0) as usize;
        let gi = ((gc * 6.0 / 255.0) + 0.5).floor().clamp(0.0, 6.0) as usize;
        let bi = ((bc * 5.0 / 255.0) + 0.5).floor().clamp(0.0, 5.0) as usize;
        let mut best_idx = (ri * 42 + gi * 6 + bi) as u8;

        let rf = rc as i32;
        let gf = gc as i32;
        let bf = bc as i32;
        let (pr, pg, pb) = palette_rgb(best_idx);
        let mut best_dist = (rf - pr) * (rf - pr) + (gf - pg) * (gf - pg) + (bf - pb) * (bf - pb);

        if (rf - gf).abs() <= 22 && (gf - bf).abs() <= 22 {
            for (slot, &gray) in EXTRA_GRAYS.iter().enumerate() {
                let gv = gray as i32;
                let d = (rf - gv) * (rf - gv) + (gf - gv) * (gf - gv) + (bf - gv) * (bf - gv);
                if d < best_dist {
                    best_dist = d;
                    best_idx = 252 + slot as u8;
                }
            }
        }
        best_idx
    }

    struct ColorLzwEncoder {
        bit_buf: u32,
        bit_count: u8,
        sub_block: [u8; 255],
        sub_len: usize,
        code_bits: u8,
        next_code: u16,
        hash_keys: Vec<u32>,
        hash_vals: Vec<u16>,
    }

    impl ColorLzwEncoder {
        fn new() -> Self {
            Self {
                bit_buf: 0,
                bit_count: 0,
                sub_block: [0u8; 255],
                sub_len: 0,
                code_bits: GIF_COLOR_MIN_CODE_SIZE + 1,
                next_code: COLOR_FIRST_CODE,
                hash_keys: vec![LZW_EMPTY; LZW_HASH_SIZE],
                hash_vals: vec![0u16; LZW_HASH_SIZE],
            }
        }

        fn reset_table(&mut self) {
            self.hash_keys.fill(LZW_EMPTY);
            self.code_bits = GIF_COLOR_MIN_CODE_SIZE + 1;
            self.next_code = COLOR_FIRST_CODE;
        }

        #[inline]
        fn lookup(&self, key: u32) -> Option<(u16, usize)> {
            let mut slot = ((key.wrapping_mul(0x9E37_79B1)) >> 18) as usize & LZW_HASH_MASK;
            loop {
                let entry = self.hash_keys[slot];
                if entry == key {
                    return Some((self.hash_vals[slot], slot));
                }
                if entry == LZW_EMPTY {
                    return None;
                }
                slot = (slot + 1) & LZW_HASH_MASK;
            }
        }

        #[inline]
        fn insert(&mut self, key: u32, code: u16) {
            let mut slot = ((key.wrapping_mul(0x9E37_79B1)) >> 18) as usize & LZW_HASH_MASK;
            while self.hash_keys[slot] != LZW_EMPTY {
                slot = (slot + 1) & LZW_HASH_MASK;
            }
            self.hash_keys[slot] = key;
            self.hash_vals[slot] = code;
        }

        fn write_code<W: Write>(&mut self, code: u16, bits: u8, w: &mut W) -> Result<()> {
            self.bit_buf |= (code as u32) << self.bit_count;
            self.bit_count += bits;
            while self.bit_count >= 8 {
                let b = (self.bit_buf & 0xFF) as u8;
                self.push_sub_byte(b, w)?;
                self.bit_buf >>= 8;
                self.bit_count -= 8;
            }
            Ok(())
        }

        fn push_sub_byte<W: Write>(&mut self, b: u8, w: &mut W) -> Result<()> {
            self.sub_block[self.sub_len] = b;
            self.sub_len += 1;
            if self.sub_len == 255 {
                w.write_all(&[255u8])?;
                w.write_all(&self.sub_block)?;
                self.sub_len = 0;
            }
            Ok(())
        }

        fn encode<W: Write>(&mut self, indices: &[u8], w: &mut W) -> Result<()> {
            self.bit_buf = 0;
            self.bit_count = 0;
            self.sub_len = 0;
            self.reset_table();

            w.write_all(&[GIF_COLOR_MIN_CODE_SIZE])?;
            self.write_code(COLOR_CLEAR_CODE, self.code_bits, w)?;

            if indices.is_empty() {
                self.write_code(COLOR_EOI_CODE, self.code_bits, w)?;
                return self.finish_stream(w);
            }

            let mut prefix = indices[0] as u16;
            for &sym in &indices[1..] {
                let key = ((prefix as u32) << 8) | (sym as u32);
                if let Some((hit, _)) = self.lookup(key) {
                    prefix = hit;
                } else {
                    self.write_code(prefix, self.code_bits, w)?;
                    if self.next_code < MAX_DICT_CODES {
                        let code = self.next_code;
                        self.insert(key, code);
                        self.next_code += 1;
                        if self.next_code > (1u16 << self.code_bits) && self.code_bits < 12 {
                            self.code_bits += 1;
                        }
                    } else {
                        self.write_code(COLOR_CLEAR_CODE, self.code_bits, w)?;
                        self.reset_table();
                    }
                    prefix = sym as u16;
                }
            }

            self.write_code(prefix, self.code_bits, w)?;
            if self.next_code == (1u16 << self.code_bits) && self.code_bits < 12 {
                self.code_bits += 1;
            }
            self.write_code(COLOR_EOI_CODE, self.code_bits, w)?;
            self.finish_stream(w)
        }

        fn finish_stream<W: Write>(&mut self, w: &mut W) -> Result<()> {
            if self.bit_count > 0 {
                let b = (self.bit_buf & 0xFF) as u8;
                self.push_sub_byte(b, w)?;
                self.bit_buf = 0;
                self.bit_count = 0;
            }
            if self.sub_len > 0 {
                w.write_all(&[self.sub_len as u8])?;
                w.write_all(&self.sub_block[..self.sub_len])?;
                self.sub_len = 0;
            }
            w.write_all(&[0x00])?;
            Ok(())
        }
    }

    /// Zero-dependency animated 256-color GIF89a writer using a fixed perceptual `6x7x6 + 4 grays`
    /// Global Color Table, `4x4` Bayer RGB dithering, and pre-allocated hash-table LZW encoding.
    pub struct GifColorWriter<W: Write> {
        writer: W,
        src_width: u32,
        src_height: u32,
        scale: u32,
        out_width: u16,
        out_height: u16,
        delay_cs: u16,
        indices: Vec<u8>,
        lzw: ColorLzwEncoder,
        finished: bool,
    }

    impl GifColorWriter<BufWriter<File>> {
        /// Creates a new animated 256-color GIF89a file on disk with buffered writes.
        pub fn create(
            path: &Path,
            src_width: u32,
            src_height: u32,
            fps: u32,
            scale: u32,
            looping: bool,
        ) -> Result<Self> {
            let file = File::create(path)?;
            Self::new(
                BufWriter::with_capacity(64 * 1024, file),
                src_width,
                src_height,
                fps,
                scale,
                looping,
            )
        }
    }

    impl<W: Write> GifColorWriter<W> {
        /// Initializes a GIF89a header + 256-color Global Color Table over `writer`.
        pub fn new(
            mut writer: W,
            src_width: u32,
            src_height: u32,
            fps: u32,
            scale: u32,
            looping: bool,
        ) -> Result<Self> {
            if !(1..=3).contains(&scale) {
                return Err(Error::Cli(format!(
                    "gif scale must be 1, 2, or 3 (got {scale})"
                )));
            }
            if src_width < 16
                || src_height < 16
                || !src_width.is_multiple_of(2)
                || !src_height.is_multiple_of(2)
                || src_width > MAX_WIDTH
                || src_height > MAX_HEIGHT
            {
                return Err(Error::Cli(format!(
                    "gif color dimensions {src_width}x{src_height} must be even and within 16..={MAX_WIDTH} x 16..={MAX_HEIGHT}"
                )));
            }
            let out_w = src_width
                .checked_mul(scale)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| Error::Cli("gif output width overflows u16".into()))?;
            let out_h = src_height
                .checked_mul(scale)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| Error::Cli("gif output height overflows u16".into()))?;

            let fps_clamped = fps.max(1);
            let delay_cs = ((100 + fps_clamped / 2) / fps_clamped).max(1) as u16;

            writer.write_all(b"GIF89a")?;
            writer.write_all(&out_w.to_le_bytes())?;
            writer.write_all(&out_h.to_le_bytes())?;
            writer.write_all(&[0xF7, 0x00, 0x00])?;

            let gct = build_perceptual_palette();
            writer.write_all(&gct)?;

            if looping {
                writer.write_all(&[0x21, 0xFF, 0x0B])?;
                writer.write_all(b"NETSCAPE2.0")?;
                writer.write_all(&[0x03, 0x01, 0x00, 0x00, 0x00])?;
            }

            let px_count = (out_w as usize) * (out_h as usize);
            Ok(Self {
                writer,
                src_width,
                src_height,
                scale,
                out_width: out_w,
                out_height: out_h,
                delay_cs,
                indices: vec![0u8; px_count],
                lzw: ColorLzwEncoder::new(),
                finished: false,
            })
        }

        /// Quantizes `frame` with `4x4` ordered Bayer RGB dithering and appends it as an LZW-coded GIF frame.
        pub fn write_color_frame(&mut self, frame: &ColorFrame) -> Result<()> {
            if frame.w != self.src_width || frame.h != self.src_height {
                return Err(Error::Cli(format!(
                    "color gif frame size {}x{} does not match writer {}x{}",
                    frame.w, frame.h, self.src_width, self.src_height
                )));
            }

            let sw = self.src_width as usize;
            let sh = self.src_height as usize;
            let scale = self.scale as usize;
            let ow = self.out_width as usize;

            for y in 0..sh {
                let row_rgb = &frame.rgb[y * sw..(y + 1) * sw];
                let bayer_row = (y & 3) * 4;
                let base_oy = y * scale;
                for x in 0..sw {
                    let c = crate::color::Rgb::from_arr(row_rgb[x]);
                    let [sr, sg, sb] = c.to_srgb_u8();
                    let rank = BAYER_4X4[bayer_row + (x & 3)] as f32;
                    let dither = ((rank + 0.5) / 16.0 - 0.5) * 14.0;
                    let q = quantize_to_palette(
                        sr as f32 + dither,
                        sg as f32 + dither,
                        sb as f32 + dither,
                    );
                    let base_ox = x * scale;
                    for dy in 0..scale {
                        let row_start = (base_oy + dy) * ow + base_ox;
                        for dx in 0..scale {
                            self.indices[row_start + dx] = q;
                        }
                    }
                }
            }

            self.writer.write_all(&[0x21, 0xF9, 0x04, 0x04])?;
            self.writer.write_all(&self.delay_cs.to_le_bytes())?;
            self.writer.write_all(&[0x00, 0x00])?;

            self.writer.write_all(&[0x2C])?;
            self.writer.write_all(&0u16.to_le_bytes())?;
            self.writer.write_all(&0u16.to_le_bytes())?;
            self.writer.write_all(&self.out_width.to_le_bytes())?;
            self.writer.write_all(&self.out_height.to_le_bytes())?;
            self.writer.write_all(&[0x00])?;

            self.lzw.encode(&self.indices, &mut self.writer)?;
            Ok(())
        }

        /// Writes the GIF89a trailer (`0x3B`) and flushes the underlying stream.
        pub fn finish(mut self) -> Result<()> {
            self.writer.write_all(&[0x3B])?;
            self.writer.flush()?;
            self.finished = true;
            Ok(())
        }
    }

    impl<W: Write> Drop for GifColorWriter<W> {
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

        fn decode_color_lzw_frame(stream: &[u8], expected_len: usize) -> Vec<u8> {
            assert!(!stream.is_empty());
            let min_code_size = stream[0];
            assert_eq!(min_code_size, 8);
            let clear_code = 1u16 << min_code_size;
            let eoi_code = clear_code + 1;

            let mut bytes = Vec::new();
            let mut pos = 1usize;
            while pos < stream.len() {
                let len = stream[pos] as usize;
                pos += 1;
                if len == 0 {
                    break;
                }
                bytes.extend_from_slice(&stream[pos..pos + len]);
                pos += len;
            }

            let mut bit_pos = 0usize;
            let read_code = |bit_pos: &mut usize, bits: u8| -> u16 {
                let mut val = 0u32;
                for b in 0..bits as usize {
                    let byte_idx = (*bit_pos + b) >> 3;
                    let bit_idx = (*bit_pos + b) & 7;
                    let bit = ((bytes[byte_idx] >> bit_idx) & 1) as u32;
                    val |= bit << b;
                }
                *bit_pos += bits as usize;
                val as u16
            };

            let mut dict: Vec<Vec<u8>> = Vec::with_capacity(4096);
            let init_dict = |dict: &mut Vec<Vec<u8>>| {
                dict.clear();
                for sym in 0..=255u8 {
                    dict.push(vec![sym]);
                }
                dict.push(Vec::new()); // 256 CLEAR
                dict.push(Vec::new()); // 257 EOI
            };
            init_dict(&mut dict);
            let mut code_bits = min_code_size + 1;
            let mut out = Vec::with_capacity(expected_len);
            let mut prev: Option<Vec<u8>> = None;

            loop {
                let code = read_code(&mut bit_pos, code_bits);
                if code == clear_code {
                    init_dict(&mut dict);
                    code_bits = min_code_size + 1;
                    prev = None;
                    continue;
                }
                if code == eoi_code {
                    break;
                }
                let entry = if (code as usize) < dict.len() {
                    dict[code as usize].clone()
                } else if (code as usize) == dict.len() {
                    let p = prev.as_ref().expect("valid prev");
                    let mut s = p.clone();
                    s.push(p[0]);
                    s
                } else {
                    panic!("invalid LZW color code {code} (dict len {})", dict.len());
                };
                out.extend_from_slice(&entry);
                if let Some(p) = prev {
                    if dict.len() < 4096 {
                        let mut next = p;
                        next.push(entry[0]);
                        dict.push(next);
                        if dict.len() == (1usize << code_bits) && code_bits < 12 {
                            code_bits += 1;
                        }
                    }
                }
                prev = Some(entry);
            }
            out
        }

        #[test]
        fn gif89a_256_color_lzw_roundtrip_and_4096_resets() {
            // Craft a 160x90 frame with high-entropy gradients + hash noise so LZW hits
            // multiple 4096-entry dictionary resets within a single frame.
            let w = 160u32;
            let h = 90u32;
            let mut frame = ColorFrame::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let hval = crate::math::hash2i(x as i32, y as i32, 0x51A7);
                    let r = ((x as f32 / w as f32) * 0.7 + ((hval & 255) as f32 / 255.0) * 0.3)
                        .clamp(0.0, 1.0);
                    let g = ((y as f32 / h as f32) * 0.7 + (((hval >> 8) & 255) as f32 / 255.0) * 0.3)
                        .clamp(0.0, 1.0);
                    let b = (((hval >> 16) & 255) as f32 / 255.0).clamp(0.0, 1.0);
                    frame.rgb[(y * w + x) as usize] = [r, g, b];
                }
            }

            let mut buf = Vec::new();
            let mut writer = GifColorWriter::new(&mut buf, w, h, 30, 1, true).unwrap();
            writer.write_color_frame(&frame).unwrap();
            let expected_indices = writer.indices.clone();
            writer.finish().unwrap();

            assert_eq!(&buf[0..6], b"GIF89a");
            assert_eq!(buf[10], 0xF7); // 256-color Global Color Table
            assert_eq!(buf[buf.len() - 1], 0x3B);

            // Header (13) + GCT (768) + NETSCAPE2.0 (19) + GCE (8) + Image Desc (10) = 818.
            assert_eq!(buf[800], 0x21);
            assert_eq!(buf[808], 0x2C);
            let lzw_stream = &buf[818..buf.len() - 1];
            let decoded = decode_color_lzw_frame(lzw_stream, (w * h) as usize);
            assert_eq!(decoded.len(), expected_indices.len());
            assert_eq!(decoded, expected_indices);

            // Also verify EOI boundary right when encoder could hit a 512/1024/2048 code bump.
            for n in 250..600usize {
                let seq: Vec<u8> = (0..n).map(|i| ((i * 37 + i / 7) & 255) as u8).collect();
                let mut enc = ColorLzwEncoder::new();
                let mut stream = Vec::new();
                enc.encode(&seq, &mut stream).unwrap();
                let roundtrip = decode_color_lzw_frame(&stream, n);
                assert_eq!(roundtrip, seq, "failed at length {n}");
            }
        }
    }
}

pub use color_writer::GifColorWriter;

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

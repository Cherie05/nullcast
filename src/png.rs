use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::color::{ColorFrame, Rgb};
use crate::dsl::validate_output_path;
use crate::{Error, Result};

pub const MAX_PNG_DIM: u32 = 2048;
pub const MAX_PNG_PIXELS: u64 = 2_000_000;
pub const MAX_PNG_FILE_BYTES: usize = 16 * 1024 * 1024;

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
const STORED_BLOCK_MAX: usize = 65_535;

/// Standard IEEE 802.3 CRC-32 lookup table generated cleanly at compile time.
const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if (c & 1) != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = build_crc32_table();

/// Streaming IEEE 802.3 CRC-32 accumulator used for PNG chunk verification & emission.
#[derive(Debug, Clone, Copy)]
pub struct Crc32 {
    state: u32,
}

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub const fn new() -> Self {
        Self { state: 0xFFFF_FFFF }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        let mut s = self.state;
        for &b in bytes {
            let idx = ((s ^ (b as u32)) & 0xFF) as usize;
            s = CRC32_TABLE[idx] ^ (s >> 8);
        }
        self.state = s;
    }

    pub const fn finish(self) -> u32 {
        self.state ^ 0xFFFF_FFFF
    }
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(bytes);
    c.finish()
}

/// Streaming RFC 1950 Adler-32 checksum accumulator for zlib streams inside PNG `IDAT`.
#[derive(Debug, Clone, Copy)]
pub struct Adler32 {
    s1: u32,
    s2: u32,
}

impl Default for Adler32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Adler32 {
    pub const fn new() -> Self {
        Self { s1: 1, s2: 0 }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        const MOD: u32 = 65_521;
        // Batch up to 5552 bytes before modulo to avoid overflow while cutting division overhead.
        for chunk in bytes.chunks(5552) {
            let mut s1 = self.s1;
            let mut s2 = self.s2;
            for &b in chunk {
                s1 += b as u32;
                s2 += s1;
            }
            self.s1 = s1 % MOD;
            self.s2 = s2 % MOD;
        }
    }

    pub const fn finish(self) -> u32 {
        (self.s2 << 16) | self.s1
    }
}

fn write_png_chunk<W: Write>(w: &mut W, chunk_type: [u8; 4], payload: &[u8]) -> Result<()> {
    let len: u32 = payload
        .len()
        .try_into()
        .map_err(|_| Error::Codec("PNG chunk payload length overflow".into()))?;
    w.write_all(&len.to_be_bytes())?;
    w.write_all(&chunk_type)?;
    if !payload.is_empty() {
        w.write_all(payload)?;
    }
    let mut c = Crc32::new();
    c.update(&chunk_type);
    c.update(payload);
    w.write_all(&c.finish().to_be_bytes())?;
    Ok(())
}

fn write_png_chunk_parts<W: Write>(
    w: &mut W,
    chunk_type: [u8; 4],
    head: &[u8],
    body: &[u8],
    tail: &[u8],
) -> Result<()> {
    let total = head
        .len()
        .checked_add(body.len())
        .and_then(|v| v.checked_add(tail.len()))
        .ok_or_else(|| Error::Codec("PNG chunk size overflow".into()))?;
    let len: u32 = total
        .try_into()
        .map_err(|_| Error::Codec("PNG chunk length overflow".into()))?;
    w.write_all(&len.to_be_bytes())?;
    w.write_all(&chunk_type)?;
    if !head.is_empty() {
        w.write_all(head)?;
    }
    if !body.is_empty() {
        w.write_all(body)?;
    }
    if !tail.is_empty() {
        w.write_all(tail)?;
    }
    let mut c = Crc32::new();
    c.update(&chunk_type);
    c.update(head);
    c.update(body);
    c.update(tail);
    w.write_all(&c.finish().to_be_bytes())?;
    Ok(())
}

/// Core streaming uncompressed-DEFLATE PNG writer (`~64 KB` peak staging buffer regardless of resolution).
fn write_png_rows_to_writer<W: Write, F>(
    w: &mut W,
    width: u32,
    height: u32,
    scale: u32,
    has_alpha: bool,
    mut fill_src_row: F,
) -> Result<(u32, u32)>
where
    F: FnMut(u32, &mut [u8]),
{
    if !(1..=3).contains(&scale) {
        return Err(Error::Cli(format!(
            "PNG --scale must be 1, 2, or 3 (got {scale})"
        )));
    }
    let out_w = width
        .checked_mul(scale)
        .ok_or_else(|| Error::Validation("scaled PNG width overflow".into()))?;
    let out_h = height
        .checked_mul(scale)
        .ok_or_else(|| Error::Validation("scaled PNG height overflow".into()))?;
    if width == 0
        || height == 0
        || out_w > MAX_PNG_DIM
        || out_h > MAX_PNG_DIM
        || (out_w as u64) * (out_h as u64) > MAX_PNG_PIXELS
    {
        return Err(Error::Validation(format!(
            "PNG output dimensions {out_w}x{out_h} exceed safe bounds"
        )));
    }

    let bpp = if has_alpha { 4usize } else { 3usize };
    let color_type = if has_alpha { 6u8 } else { 2u8 };
    let src_row_bytes = (width as usize) * bpp;
    let out_row_bytes = (out_w as usize) * bpp;
    let scanline_bytes = 1 + out_row_bytes;
    let total_raw: usize = (out_h as usize)
        .checked_mul(scanline_bytes)
        .ok_or_else(|| Error::Validation("PNG raw stream size overflow".into()))?;

    w.write_all(&PNG_MAGIC)?;
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&out_w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&out_h.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = color_type;
    ihdr[10] = 0; // compression method 0 (zlib)
    ihdr[11] = 0; // filter method 0
    ihdr[12] = 0; // non-interlaced
    write_png_chunk(w, *b"IHDR", &ihdr)?;

    let mut src_row = vec![0u8; src_row_bytes];
    let mut scanline = vec![0u8; scanline_bytes];
    let mut block_buf: Vec<u8> = Vec::with_capacity(STORED_BLOCK_MAX);
    let mut adler = Adler32::new();
    let mut remaining = total_raw;
    let mut sent_zlib_hdr = false;

    for sy in 0..height {
        fill_src_row(sy, &mut src_row);
        scanline[0] = 0; // PNG filter type 0 (None)
        if scale == 1 {
            scanline[1..].copy_from_slice(&src_row);
        } else {
            let s = scale as usize;
            let dst_pixels = &mut scanline[1..];
            for sx in 0..(width as usize) {
                let px = &src_row[sx * bpp..(sx + 1) * bpp];
                for k in 0..s {
                    let off = (sx * s + k) * bpp;
                    dst_pixels[off..off + bpp].copy_from_slice(px);
                }
            }
        }

        for _ in 0..scale {
            adler.update(&scanline);
            let mut off = 0usize;
            while off < scanline.len() {
                let space = STORED_BLOCK_MAX - block_buf.len();
                let take = space.min(scanline.len() - off);
                block_buf.extend_from_slice(&scanline[off..off + take]);
                off += take;
                remaining -= take;

                if block_buf.len() == STORED_BLOCK_MAX || remaining == 0 {
                    let is_final = remaining == 0;
                    let len_u16 = block_buf.len() as u16;
                    let nlen_u16 = !len_u16;
                    let mut head = [0u8; 7];
                    let head_slice = if !sent_zlib_hdr {
                        sent_zlib_hdr = true;
                        head[0] = 0x78; // CMF: DEFLATE, 32K window
                        head[1] = 0x01; // FLG: no preset dict, FCHECK valid ((0x78*256 + 1) % 31 == 0)
                        head[2] = if is_final { 0x01 } else { 0x00 };
                        head[3..5].copy_from_slice(&len_u16.to_le_bytes());
                        head[5..7].copy_from_slice(&nlen_u16.to_le_bytes());
                        &head[..7]
                    } else {
                        head[0] = if is_final { 0x01 } else { 0x00 };
                        head[1..3].copy_from_slice(&len_u16.to_le_bytes());
                        head[3..5].copy_from_slice(&nlen_u16.to_le_bytes());
                        &head[..5]
                    };
                    let adler_be = adler.finish().to_be_bytes();
                    let tail_slice: &[u8] = if is_final { &adler_be } else { &[] };
                    write_png_chunk_parts(w, *b"IDAT", head_slice, &block_buf, tail_slice)?;
                    block_buf.clear();
                }
            }
        }
    }

    write_png_chunk(w, *b"IEND", &[])?;
    w.flush()?;
    Ok((out_w, out_h))
}

/// Encode a `ColorFrame` cleanly into an in-memory 24-bit RGB PNG byte vector.
pub fn encode_color_frame_png_bytes(frame: &ColorFrame, scale: u32) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(
        (frame.w as usize) * (frame.h as usize) * (scale as usize) * (scale as usize) * 3 + 512,
    );
    let w = frame.w as usize;
    write_png_rows_to_writer(&mut out, frame.w, frame.h, scale, false, |sy, row| {
        let base = (sy as usize) * w;
        for x in 0..w {
            let srgb = Rgb::from_arr(frame.rgb[base + x]).to_srgb_u8();
            row[x * 3] = srgb[0];
            row[x * 3 + 1] = srgb[1];
            row[x * 3 + 2] = srgb[2];
        }
    })?;
    Ok(out)
}

/// Write a `ColorFrame` cleanly to disk as a lossless 24-bit RGB PNG (or stdout via `out = "-"`).
pub fn write_color_frame_png(frame: &ColorFrame, out: &Path, scale: u32) -> Result<(u32, u32)> {
    let w = frame.w as usize;
    write_png_via_path_or_stdout(out, frame.w, frame.h, scale, false, |sy, row| {
        let base = (sy as usize) * w;
        for x in 0..w {
            let srgb = Rgb::from_arr(frame.rgb[base + x]).to_srgb_u8();
            row[x * 3] = srgb[0];
            row[x * 3 + 1] = srgb[1];
            row[x * 3 + 2] = srgb[2];
        }
    })
}

/// Write a packed 1-bit framebuffer (`bits` MSB-first per 64-bit word) to PNG.
pub fn write_onebit_png(
    bits: &[u64],
    width: u32,
    height: u32,
    scale: u32,
    out: &Path,
) -> Result<(u32, u32)> {
    let words_per_row = (width as usize).div_ceil(64);
    let expected = words_per_row.saturating_mul(height as usize);
    if bits.len() < expected {
        return Err(Error::Codec("1-bit PNG source slice smaller than dimensions".into()));
    }
    let w = width as usize;
    write_png_via_path_or_stdout(out, width, height, scale, false, |sy, row| {
        let row_base = (sy as usize) * words_per_row;
        for x in 0..w {
            let word = bits[row_base + (x >> 6)];
            let on = ((word >> (63 - (x & 63))) & 1) != 0;
            let [r, g, b] = if on { [245, 245, 242] } else { [17, 17, 17] };
            row[x * 3] = r;
            row[x * 3 + 1] = g;
            row[x * 3 + 2] = b;
        }
    })
}

/// Write raw sRGB RGBA (`width * height * 4`) pixels cleanly to a 32-bit PNG file.
pub fn write_rgba_png(
    rgba: &[u8],
    width: u32,
    height: u32,
    scale: u32,
    out: &Path,
) -> Result<(u32, u32)> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| Error::Validation("RGBA buffer size overflow".into()))?;
    if rgba.len() != expected {
        return Err(Error::Validation(format!(
            "RGBA length {} does not match {}x{}x4",
            rgba.len(),
            width,
            height
        )));
    }
    let row_bytes = (width as usize) * 4;
    write_png_via_path_or_stdout(out, width, height, scale, true, |sy, row| {
        let base = (sy as usize) * row_bytes;
        row.copy_from_slice(&rgba[base..base + row_bytes]);
    })
}

fn write_png_via_path_or_stdout<F>(
    out: &Path,
    width: u32,
    height: u32,
    scale: u32,
    has_alpha: bool,
    fill_src_row: F,
) -> Result<(u32, u32)>
where
    F: FnMut(u32, &mut [u8]),
{
    if out.as_os_str() == "-" {
        let stdout = io::stdout();
        let mut writer = BufWriter::new(stdout.lock());
        write_png_rows_to_writer(&mut writer, width, height, scale, has_alpha, fill_src_row)
    } else {
        validate_output_path(out)?;
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let file = File::create(out)?;
        let mut writer = BufWriter::new(file);
        write_png_rows_to_writer(&mut writer, width, height, scale, has_alpha, fill_src_row)
    }
}

/// Bounded LSB-first bit reader for RFC 1951 DEFLATE streams.
struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn ensure_bits(&mut self, n: u8) -> Result<()> {
        while self.bit_count < n {
            if self.byte_pos >= self.data.len() {
                return Err(Error::Codec("unexpected EOF in DEFLATE bitstream".into()));
            }
            self.bit_buf |= (self.data[self.byte_pos] as u32) << self.bit_count;
            self.byte_pos += 1;
            self.bit_count += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u8) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure_bits(n)?;
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bit_count % 8;
        self.bit_buf >>= drop;
        self.bit_count -= drop;
    }

    fn read_aligned_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        self.align_byte();
        let buffered_bytes = (self.bit_count / 8) as usize;
        self.byte_pos -= buffered_bytes;
        self.bit_buf = 0;
        self.bit_count = 0;
        let end = self
            .byte_pos
            .checked_add(n)
            .ok_or_else(|| Error::Codec("DEFLATE aligned read overflow".into()))?;
        if end > self.data.len() {
            return Err(Error::Codec("truncated DEFLATE stored block".into()));
        }
        let slice = &self.data[self.byte_pos..end];
        self.byte_pos = end;
        Ok(slice)
    }
}

const MAX_CODE_BITS: usize = 15;

struct HuffTree {
    counts: [u16; MAX_CODE_BITS + 1],
    symbols: Vec<u16>,
}

impl HuffTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u16; MAX_CODE_BITS + 1];
        for &len in lengths {
            if (len as usize) > MAX_CODE_BITS {
                return Err(Error::Codec("DEFLATE code length exceeds 15 bits".into()));
            }
            if len > 0 {
                counts[len as usize] = counts[len as usize]
                    .checked_add(1)
                    .ok_or_else(|| Error::Codec("Huffman count overflow".into()))?;
            }
        }
        // Check Kraft inequality so invalid Huffman tables cannot hang or produce nonsense.
        let mut left = 1i32;
        for &count in counts.iter().take(MAX_CODE_BITS + 1).skip(1) {
            left <<= 1;
            left -= count as i32;
            if left < 0 {
                return Err(Error::Codec("over-subscribed Huffman tree in DEFLATE".into()));
            }
        }

        let mut offsets = [0u16; MAX_CODE_BITS + 1];
        for bits in 1..MAX_CODE_BITS {
            offsets[bits + 1] = offsets[bits] + counts[bits];
        }

        let total: usize = offsets[MAX_CODE_BITS] as usize + counts[MAX_CODE_BITS] as usize;
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let pos = offsets[len as usize] as usize;
                offsets[len as usize] += 1;
                symbols[pos] = sym as u16;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, r: &mut BitReader<'_>) -> Result<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=MAX_CODE_BITS {
            code |= r.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                let idx = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(idx)
                    .copied()
                    .ok_or_else(|| Error::Codec("corrupt DEFLATE Huffman symbol index".into()));
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(Error::Codec("invalid Huffman code in DEFLATE stream".into()))
    }
}

fn inflate_zlib_bounded(zlib: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    if zlib.len() < 6 {
        return Err(Error::Codec("zlib stream too short".into()));
    }
    let cmf = zlib[0];
    let flg = zlib[1];
    if (cmf & 0x0F) != 8 || (cmf >> 4) > 7 {
        return Err(Error::Codec("unsupported zlib compression header".into()));
    }
    if !((cmf as u16) * 256 + (flg as u16)).is_multiple_of(31) {
        return Err(Error::Codec("invalid zlib FCHECK header checksum".into()));
    }
    if (flg & 0x20) != 0 {
        return Err(Error::Codec("unsupported zlib preset dictionary".into()));
    }

    let deflate_slice = &zlib[2..zlib.len() - 4];
    let trailer_adler = u32::from_be_bytes([
        zlib[zlib.len() - 4],
        zlib[zlib.len() - 3],
        zlib[zlib.len() - 2],
        zlib[zlib.len() - 1],
    ]);

    let mut reader = BitReader::new(deflate_slice);
    let mut out = Vec::with_capacity(expected_len);

    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                let hdr = reader.read_aligned_bytes(4)?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
                let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                if (len as u16) != !nlen {
                    return Err(Error::Codec("DEFLATE stored block NLEN mismatch".into()));
                }
                if out.len() + len > expected_len {
                    return Err(Error::Codec("DEFLATE output exceeds expected PNG size".into()));
                }
                let raw = reader.read_aligned_bytes(len)?;
                out.extend_from_slice(raw);
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    let mut lit_len = [0u8; 288];
                    lit_len[..=143].fill(8);
                    lit_len[144..=255].fill(9);
                    lit_len[256..=279].fill(7);
                    lit_len[280..=287].fill(8);
                    let dist_len = [5u8; 32];
                    (
                        HuffTree::from_lengths(&lit_len)?,
                        HuffTree::from_lengths(&dist_len)?,
                    )
                } else {
                    let hlit = reader.read_bits(5)? as usize + 257;
                    let hdist = reader.read_bits(5)? as usize + 1;
                    let hclen = reader.read_bits(4)? as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return Err(Error::Codec("invalid HLIT/HDIST in dynamic DEFLATE".into()));
                    }
                    let mut cl_len = [0u8; 19];
                    for &slot in CL_ORDER.iter().take(hclen) {
                        cl_len[slot] = reader.read_bits(3)? as u8;
                    }
                    let cl_tree = HuffTree::from_lengths(&cl_len)?;
                    let total_codes = hlit + hdist;
                    let mut lengths = Vec::with_capacity(total_codes);
                    while lengths.len() < total_codes {
                        let sym = cl_tree.decode(&mut reader)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths.last().ok_or_else(|| {
                                    Error::Codec("DEFLATE code-length repeat at index 0".into())
                                })?;
                                let rep = reader.read_bits(2)? as usize + 3;
                                if lengths.len() + rep > total_codes {
                                    return Err(Error::Codec("DEFLATE code lengths overrun".into()));
                                }
                                lengths.resize(lengths.len() + rep, prev);
                            }
                            17 => {
                                let rep = reader.read_bits(3)? as usize + 3;
                                if lengths.len() + rep > total_codes {
                                    return Err(Error::Codec("DEFLATE code lengths overrun".into()));
                                }
                                lengths.resize(lengths.len() + rep, 0);
                            }
                            18 => {
                                let rep = reader.read_bits(7)? as usize + 11;
                                if lengths.len() + rep > total_codes {
                                    return Err(Error::Codec("DEFLATE code lengths overrun".into()));
                                }
                                lengths.resize(lengths.len() + rep, 0);
                            }
                            _ => return Err(Error::Codec("invalid CL symbol".into())),
                        }
                    }
                    (
                        HuffTree::from_lengths(&lengths[..hlit])?,
                        HuffTree::from_lengths(&lengths[hlit..])?,
                    )
                };

                loop {
                    let sym = lit_tree.decode(&mut reader)?;
                    match sym {
                        0..=255 => {
                            if out.len() >= expected_len {
                                return Err(Error::Codec(
                                    "DEFLATE decoded literal past expected PNG length".into(),
                                ));
                            }
                            out.push(sym as u8);
                        }
                        256 => break,
                        257..=285 => {
                            let lidx = (sym - 257) as usize;
                            let length =
                                LEN_BASE[lidx] as usize + reader.read_bits(LEN_EXTRA[lidx])? as usize;
                            let dsym = dist_tree.decode(&mut reader)? as usize;
                            if dsym >= DIST_BASE.len() {
                                return Err(Error::Codec("invalid DEFLATE distance code".into()));
                            }
                            let dist = DIST_BASE[dsym] as usize
                                + reader.read_bits(DIST_EXTRA[dsym])? as usize;
                            if dist == 0 || dist > out.len() {
                                return Err(Error::Codec("invalid DEFLATE lookback distance".into()));
                            }
                            if out.len() + length > expected_len {
                                return Err(Error::Codec(
                                    "DEFLATE match extends past expected PNG length".into(),
                                ));
                            }
                            for _ in 0..length {
                                let b = out[out.len() - dist];
                                out.push(b);
                            }
                        }
                        _ => return Err(Error::Codec("invalid literal/length DEFLATE symbol".into())),
                    }
                }
            }
            _ => return Err(Error::Codec("reserved DEFLATE block type 3".into())),
        }

        if bfinal == 1 {
            break;
        }
    }

    if out.len() != expected_len {
        return Err(Error::Codec(format!(
            "PNG decoded {} bytes, expected {}",
            out.len(),
            expected_len
        )));
    }
    let mut check = Adler32::new();
    check.update(&out);
    if check.finish() != trailer_adler {
        return Err(Error::Codec("PNG zlib Adler-32 checksum mismatch".into()));
    }
    Ok(out)
}

#[inline]
fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let c = c as i32;
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

/// Bounded pure-Rust PNG decoder returning `(width, height, rgba_u8)` for non-interlaced 8-bit PNGs.
pub fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.len() > MAX_PNG_FILE_BYTES {
        return Err(Error::Codec("PNG file exceeds maximum byte cap".into()));
    }
    if bytes.len() < 8 || bytes[..8] != PNG_MAGIC {
        return Err(Error::Codec("invalid PNG signature".into()));
    }

    let mut off = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut color_type = 0u8;
    let mut seen_ihdr = false;
    let mut seen_iend = false;
    let mut plte: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();

    while off + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
            as usize;
        let kind: [u8; 4] = [
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ];
        let payload_start = off + 8;
        let payload_end = payload_start
            .checked_add(len)
            .ok_or_else(|| Error::Codec("PNG chunk length overflow".into()))?;
        let crc_end = payload_end
            .checked_add(4)
            .ok_or_else(|| Error::Codec("PNG chunk CRC overflow".into()))?;
        if crc_end > bytes.len() {
            return Err(Error::Codec("truncated PNG chunk".into()));
        }
        let payload = &bytes[payload_start..payload_end];
        let expected_crc = u32::from_be_bytes([
            bytes[payload_end],
            bytes[payload_end + 1],
            bytes[payload_end + 2],
            bytes[payload_end + 3],
        ]);
        let mut c = Crc32::new();
        c.update(&kind);
        c.update(payload);
        if c.finish() != expected_crc {
            return Err(Error::Codec(format!(
                "CRC-32 mismatch in PNG chunk '{}'",
                String::from_utf8_lossy(&kind)
            )));
        }

        match &kind {
            b"IHDR" => {
                if seen_ihdr || payload.len() != 13 {
                    return Err(Error::Codec("malformed or duplicate PNG IHDR".into()));
                }
                width = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                height = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
                let bit_depth = payload[8];
                color_type = payload[9];
                let comp = payload[10];
                let filt = payload[11];
                let interlace = payload[12];

                if width == 0
                    || height == 0
                    || width > MAX_PNG_DIM
                    || height > MAX_PNG_DIM
                    || (width as u64) * (height as u64) > MAX_PNG_PIXELS
                {
                    return Err(Error::Codec(format!(
                        "PNG dimensions {width}x{height} out of bounds"
                    )));
                }
                if bit_depth != 8 || !matches!(color_type, 0 | 2 | 3 | 4 | 6) {
                    return Err(Error::Codec(format!(
                        "unsupported PNG bit_depth={bit_depth} color_type={color_type}"
                    )));
                }
                if comp != 0 || filt != 0 || interlace != 0 {
                    return Err(Error::Codec(
                        "unsupported PNG compression, filter, or interlacing mode".into(),
                    ));
                }
                seen_ihdr = true;
            }
            b"PLTE" => {
                if !seen_ihdr || !payload.len().is_multiple_of(3) || payload.len() > 256 * 3 {
                    return Err(Error::Codec("malformed PNG PLTE chunk".into()));
                }
                plte.clear();
                for rgb in payload.as_chunks::<3>().0 {
                    plte.push(*rgb);
                }
            }
            b"tRNS" => {
                trns.clear();
                trns.extend_from_slice(payload);
            }
            b"IDAT" => {
                if !seen_ihdr {
                    return Err(Error::Codec("PNG IDAT before IHDR".into()));
                }
                if idat.len() + payload.len() > MAX_PNG_FILE_BYTES {
                    return Err(Error::Codec("PNG IDAT exceeds safe cap".into()));
                }
                idat.extend_from_slice(payload);
            }
            b"IEND" => {
                seen_iend = true;
                break;
            }
            _ => {}
        }
        off = crc_end;
    }

    if !seen_ihdr || !seen_iend || idat.is_empty() {
        return Err(Error::Codec("incomplete PNG stream (missing IHDR/IDAT/IEND)".into()));
    }
    if color_type == 3 && plte.is_empty() {
        return Err(Error::Codec("indexed PNG missing PLTE palette".into()));
    }

    let src_bpp = match color_type {
        0 | 3 => 1usize,
        2 => 3usize,
        4 => 2usize,
        6 => 4usize,
        _ => unreachable!(),
    };
    let row_bytes = (width as usize) * src_bpp;
    let raw_expected = (height as usize) * (1 + row_bytes);
    let raw = inflate_zlib_bounded(&idat, raw_expected)?;

    let mut prev_row = vec![0u8; row_bytes];
    let mut curr_row = vec![0u8; row_bytes];
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];

    for y in 0..(height as usize) {
        let scan_off = y * (1 + row_bytes);
        let filt = raw[scan_off];
        let src = &raw[scan_off + 1..scan_off + 1 + row_bytes];

        for i in 0..row_bytes {
            let left = if i >= src_bpp { curr_row[i - src_bpp] } else { 0 };
            let up = prev_row[i];
            let up_left = if i >= src_bpp { prev_row[i - src_bpp] } else { 0 };
            curr_row[i] = match filt {
                0 => src[i],
                1 => src[i].wrapping_add(left),
                2 => src[i].wrapping_add(up),
                3 => src[i].wrapping_add((((left as u16) + (up as u16)) / 2) as u8),
                4 => src[i].wrapping_add(paeth_predictor(left, up, up_left)),
                _ => {
                    return Err(Error::Codec(format!("invalid PNG scanline filter {filt}")));
                }
            };
        }

        let dst_row = &mut rgba[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
        match color_type {
            0 => {
                for x in 0..(width as usize) {
                    let g = curr_row[x];
                    dst_row[x * 4..x * 4 + 4].copy_from_slice(&[g, g, g, 255]);
                }
            }
            2 => {
                for x in 0..(width as usize) {
                    dst_row[x * 4..x * 4 + 4].copy_from_slice(&[
                        curr_row[x * 3],
                        curr_row[x * 3 + 1],
                        curr_row[x * 3 + 2],
                        255,
                    ]);
                }
            }
            3 => {
                for x in 0..(width as usize) {
                    let idx = curr_row[x] as usize;
                    let rgb = plte
                        .get(idx)
                        .copied()
                        .ok_or_else(|| Error::Codec("PNG palette index out of range".into()))?;
                    let a = trns.get(idx).copied().unwrap_or(255);
                    dst_row[x * 4..x * 4 + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                }
            }
            4 => {
                for x in 0..(width as usize) {
                    let g = curr_row[x * 2];
                    let a = curr_row[x * 2 + 1];
                    dst_row[x * 4..x * 4 + 4].copy_from_slice(&[g, g, g, a]);
                }
            }
            6 => dst_row.copy_from_slice(&curr_row),
            _ => unreachable!(),
        }
        prev_row.copy_from_slice(&curr_row);
    }

    Ok((width, height, rgba))
}

/// Load a local `.png` file and decode into `(width, height, rgba_u8)`.
pub fn load_png_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_PNG_FILE_BYTES as u64 {
        return Err(Error::Codec(format!(
            "PNG file {} exceeds {} byte cap",
            path.display(),
            MAX_PNG_FILE_BYTES
        )));
    }
    let bytes = std::fs::read(path)?;
    decode_png_rgba(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::MaterialTag;

    #[test]
    fn png_roundtrips_color_frame_losslessly_at_scale1_and_scale2() {
        let mut frame = ColorFrame::new(34, 18);
        for y in 0..18usize {
            for x in 0..34usize {
                let col = Rgb::new(
                    (x as f32) / 33.0,
                    (y as f32) / 17.0,
                    (((x * 7 + y * 13) % 29) as f32) / 28.0,
                );
                frame.set_cell(x, y, col, MaterialTag::Solid);
            }
        }

        let png1 = encode_color_frame_png_bytes(&frame, 1).expect("encode scale=1");
        let (w1, h1, rgba1) = decode_png_rgba(&png1).expect("decode scale=1");
        assert_eq!((w1, h1), (34, 18));
        for y in 0..18usize {
            for x in 0..34usize {
                let srgb = frame.get_rgb(x, y).to_srgb_u8();
                let off = (y * 34 + x) * 4;
                assert_eq!(&rgba1[off..off + 4], &[srgb[0], srgb[1], srgb[2], 255]);
            }
        }

        let png2 = encode_color_frame_png_bytes(&frame, 2).expect("encode scale=2");
        let (w2, h2, rgba2) = decode_png_rgba(&png2).expect("decode scale=2");
        assert_eq!((w2, h2), (68, 36));
        let top_left = &rgba2[0..4];
        let next_x = &rgba2[4..8];
        let next_y = &rgba2[68 * 4..68 * 4 + 4];
        assert_eq!(top_left, next_x);
        assert_eq!(top_left, next_y);
    }

    #[test]
    fn png_rejects_corrupt_signature_crc_and_overflow_bounds() {
        let frame = ColorFrame::new(16, 16);
        let mut valid = encode_color_frame_png_bytes(&frame, 1).expect("encode");
        assert!(decode_png_rgba(&valid[..4]).is_err());

        let mut bad_sig = valid.clone();
        bad_sig[0] = b'X';
        assert!(decode_png_rgba(&bad_sig).is_err());

        // Corrupt a byte inside IDAT CRC trailer.
        let n = valid.len();
        valid[n - 15] ^= 0xFF;
        assert!(decode_png_rgba(&valid).is_err());

        assert!(encode_color_frame_png_bytes(&frame, 4).is_err());
    }
}

#![forbid(unsafe_code)]

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use nullcast::codec::{
    decompress_rle, decompress_rle_bounded, inspect_bvid_file, inspect_bvid_stream, BvidHeader,
    BvidReader, BvidStreamReader, BvidWriter, BVIX_MAGIC, BVID_HEADER_SIZE, BVID_VERSION,
    BVID_VERSION_V2,
};

fn make_temp_path(label: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "nullcast_harden_{label}_{}_{stamp}.bvid",
        std::process::id()
    ))
}

fn valid_header(version: u16, frame_count: u32) -> BvidHeader {
    BvidHeader {
        version,
        flags: 0,
        width: 128,
        height: 16,
        fps: 30,
        frame_count,
        keyframe_interval: 2,
        reserved: 0,
    }
}

fn build_valid_stream(version: u16, frame_count: u32) -> Vec<u8> {
    let hdr = valid_header(version, frame_count);
    let words = hdr.frame_words();
    let mut buf = Vec::new();
    let mut writer = BvidWriter::new(&mut buf, hdr).unwrap();
    let mut prev = vec![0u64; words];
    let mut curr = vec![0u64; words];
    for f in 0..frame_count {
        for (i, w) in curr.iter_mut().enumerate() {
            *w = 0xAA00_5500_FF00_00FFu64.wrapping_add((f as u64) * 31 + (i as u64) * 7);
        }
        writer.write_frame(f, &curr, &prev).unwrap();
        prev.copy_from_slice(&curr);
    }
    writer.finish().unwrap();
    buf
}

#[test]
fn rejects_truncated_headers_and_bad_magic_or_versions() {
    for len in 0..BVID_HEADER_SIZE {
        let trunc = vec![0u8; len];
        assert!(inspect_bvid_stream(Cursor::new(trunc)).is_err());
    }

    let mut hdr = valid_header(BVID_VERSION_V2, 2).to_bytes();
    hdr[0..4].copy_from_slice(b"NOPE");
    assert!(BvidHeader::from_bytes(&hdr).is_err());

    for bad_ver in [0u16, 3u16, u16::MAX] {
        let mut h = valid_header(BVID_VERSION_V2, 2).to_bytes();
        h[4..6].copy_from_slice(&bad_ver.to_le_bytes());
        assert!(BvidHeader::from_bytes(&h).is_err());
    }
}

#[test]
fn rejects_overflowing_dimensions_fps_and_frame_counts() {
    let cases: &[(usize, u32)] = &[
        (8, 0),          // width = 0
        (8, 100),        // width not multiple of 64
        (8, u32::MAX),   // width overflow
        (12, 0),         // height = 0
        (12, u32::MAX),  // height overflow
        (16, 0),         // fps = 0
        (16, 9999),      // fps > MAX_FPS
        (20, 0),         // frame_count = 0
        (20, u32::MAX),  // frame_count = u32::MAX
        (24, 0),         // keyframe_interval = 0
    ];

    for &(offset, val) in cases {
        let mut hdr = valid_header(BVID_VERSION_V2, 4).to_bytes();
        hdr[offset..offset + 4].copy_from_slice(&val.to_le_bytes());
        assert!(
            BvidHeader::from_bytes(&hdr).is_err(),
            "offset {offset} val {val} should fail validation"
        );
    }

    // Also reject width=2048 * height=1080 (> MAX_PIXELS = 2_000_000)
    let mut huge_px = valid_header(BVID_VERSION_V2, 1).to_bytes();
    huge_px[8..12].copy_from_slice(&2048u32.to_le_bytes());
    huge_px[12..16].copy_from_slice(&1080u32.to_le_bytes());
    assert!(BvidHeader::from_bytes(&huge_px).is_err());
}

#[test]
fn rejects_oversized_packets_delta_at_frame0_and_corrupt_v2_masks() {
    let hdr = valid_header(BVID_VERSION_V2, 2);

    // 1. u32::MAX packet length must fail BEFORE allocating
    let mut oversized = hdr.to_bytes().to_vec();
    oversized.push(0x01); // PACKET_I
    oversized.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(inspect_bvid_stream(Cursor::new(oversized)).is_err());

    // 2. Delta packet on frame 0 must fail cleanly
    for pkt in [0x02u8, 0x04u8] {
        let mut delta0 = hdr.to_bytes().to_vec();
        delta0.push(pkt);
        delta0.extend_from_slice(&1u32.to_le_bytes());
        delta0.push(0x00);
        assert!(inspect_bvid_stream(Cursor::new(delta0)).is_err());
    }

    // 3. v2 packet inside v1 stream must fail cleanly
    let mut v1_hdr = valid_header(BVID_VERSION, 2).to_bytes().to_vec();
    // Valid I-frame 0 (zeros)
    let frame_bytes = hdr.raw_frame_bytes();
    v1_hdr.push(0x03); // wait: use PACKET_I with RLE zero-runs
    let mut i_rle = Vec::new();
    nullcast::codec::compress_rle(&vec![0u8; frame_bytes], &mut i_rle);
    v1_hdr.extend_from_slice(&(i_rle.len() as u32).to_le_bytes());
    v1_hdr.extend_from_slice(&i_rle);
    // Corrupt v2 packet on frame 1 in a v1 stream
    v1_hdr.push(0x04);
    v1_hdr.extend_from_slice(&4u32.to_le_bytes());
    v1_hdr.extend_from_slice(&[0x03 | 0xC0, 0, 0, 0]);
    assert!(inspect_bvid_stream(Cursor::new(v1_hdr)).is_err());

    // 4. Corrupt v2 tile mask: nonzero trailing bit or mismatched tile count
    let mut v2_bad = valid_header(BVID_VERSION_V2, 2).to_bytes().to_vec();
    v2_bad.push(0x01);
    v2_bad.extend_from_slice(&(i_rle.len() as u32).to_le_bytes());
    v2_bad.extend_from_slice(&i_rle);
    // For 128x16: tiles_x=16, tiles_y=2 -> 32 tiles -> mask=4 bytes exact; claim 1 tile set but supply 0 tile bytes
    let mut bad_v2_payload = Vec::new();
    nullcast::codec::compress_rle(&[0x01, 0x00, 0x00, 0x00], &mut bad_v2_payload);
    v2_bad.push(0x04);
    v2_bad.extend_from_slice(&(bad_v2_payload.len() as u32).to_le_bytes());
    v2_bad.extend_from_slice(&bad_v2_payload);
    assert!(inspect_bvid_stream(Cursor::new(v2_bad)).is_err());
}

#[test]
fn rejects_corrupt_rle_sequences() {
    let mut out = Vec::new();
    // Truncated repeat
    assert!(decompress_rle(&[0x80], 16, &mut out).is_err());
    // Truncated literal
    assert!(decompress_rle(&[0xC5, 1, 2], 16, &mut out).is_err());
    // Zero-run overflows max_len
    assert!(decompress_rle_bounded(&[0x7F], 64, &mut out).is_err());
    // Decoded shorter than expected_len
    assert!(decompress_rle(&[0x01], 64, &mut out).is_err());
}

#[test]
fn rejects_malformed_bvix_seek_tables_and_delta_seek_targets() {
    let base = build_valid_stream(BVID_VERSION_V2, 6);
    assert_eq!(&base[base.len() - 4..], BVIX_MAGIC);

    // Helper: mutate last 16 bytes footer or seek entry and write to file
    let check_file_err = |label: &str, bytes: &[u8]| {
        let p = make_temp_path(label);
        fs::write(&p, bytes).unwrap();
        let res = inspect_bvid_file(&p);
        let _ = fs::remove_file(&p);
        assert!(res.is_err(), "{label} should fail BVIX validation");
    };

    // 1. Out-of-bounds table_off / count mismatch
    let mut bad_count = base.clone();
    let end = bad_count.len();
    bad_count[end - 8..end - 4].copy_from_slice(&u32::MAX.to_le_bytes());
    check_file_err("bvix_huge_count", &bad_count);

    // 2. table_off overflow against count * 12
    let mut bad_off = base.clone();
    bad_off[end - 16..end - 8].copy_from_slice(&(u64::MAX - 4).to_le_bytes());
    bad_off[end - 8..end - 4].copy_from_slice(&1u32.to_le_bytes());
    check_file_err("bvix_off_overflow", &bad_off);

    // 3. Entry pointing past table_off or before BVID_HEADER_SIZE
    let count = u32::from_le_bytes(base[end - 8..end - 4].try_into().unwrap()) as usize;
    let table_off = u64::from_le_bytes(base[end - 16..end - 8].try_into().unwrap()) as usize;
    assert!(count >= 2);
    let mut bad_entry_off = base.clone();
    bad_entry_off[table_off + 4..table_off + 12].copy_from_slice(&0u64.to_le_bytes());
    check_file_err("bvix_entry_before_hdr", &bad_entry_off);

    // 4. Non-monotonic frame index in seek table
    let mut bad_mono = base.clone();
    bad_mono[table_off + 12..table_off + 16].copy_from_slice(&0u32.to_le_bytes());
    check_file_err("bvix_nonmono", &bad_mono);

    // 5. Point seek entry at frame 1's P-packet offset -> seek_frame MUST fail instead of XORing garbage
    let p = make_temp_path("bvix_delta_target");
    let mut bad_target = base;
    // Discover actual byte offset of packet 1 by skipping packet 0
    let pkt0_len = u32::from_le_bytes(
        bad_target[BVID_HEADER_SIZE + 1..BVID_HEADER_SIZE + 5]
            .try_into()
            .unwrap(),
    ) as u64;
    let pkt1_off = (BVID_HEADER_SIZE as u64) + 5 + pkt0_len;
    bad_target[table_off + 12..table_off + 16].copy_from_slice(&1u32.to_le_bytes());
    bad_target[table_off + 16..table_off + 24].copy_from_slice(&pkt1_off.to_le_bytes());
    fs::write(&p, &bad_target).unwrap();
    let mut rdr = BvidReader::open(&p).unwrap();
    let words = rdr.header.frame_words();
    let mut curr = vec![0u64; words];
    let mut prev = vec![0u64; words];
    let seek_res = rdr.seek_frame(1, &mut curr, &mut prev);
    let _ = fs::remove_file(&p);
    assert!(seek_res.is_err(), "seeking onto a P-packet must fail");
}

#[test]
fn deterministic_mutation_corpus_never_panics() {
    for ver in [BVID_VERSION, BVID_VERSION_V2] {
        let corpus = build_valid_stream(ver, 8);
        let words = valid_header(ver, 8).frame_words();
        let mut curr = vec![0u64; words];
        let mut prev = vec![0u64; words];

        let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ (ver as u64);
        for case in 0..300usize {
            let mut mutated = corpus.clone();
            let mutations = 1 + (case % 4);
            for _ in 0..mutations {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let pos = (seed as usize) % mutated.len();
                let mask = ((seed >> 24) as u8).max(1);
                mutated[pos] ^= mask;
            }
            if case % 5 == 0 && mutated.len() > 36 {
                let trunc_at = 32 + ((seed as usize) % (mutated.len() - 32));
                mutated.truncate(trunc_at);
            }

            if let Ok(mut rdr) = BvidStreamReader::from_reader(Cursor::new(&mutated)) {
                let req_words = rdr.header.frame_words();
                curr.resize(req_words, 0);
                prev.resize(req_words, 0);
                while let Ok(Some(_)) = rdr.next_frame(&mut curr, &prev) {
                    std::mem::swap(&mut prev, &mut curr);
                }
            }
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What decoding takes, measured: a copy of this test program decodes one picture and says how far
//! its address space grew (Linux), which is held against the least room [`open`] takes it with.

use super::*;
use image::ImageEncoder as _;
use std::io::Write as _;
use std::process::Command;

const KINDS: &[ImageFormat] = &[ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP, ImageFormat::Ico];
const SIDE: u32 = 16_384;
const MB: u64 = 1024 * 1024;

fn opens(bytes: &[u8], room: u64) -> bool {
    open(bytes, KINDS, SIDE, room).is_some()
}

/// The least room, to the megabyte, `bytes` opens with.
fn least(bytes: &[u8]) -> u64 {
    let (mut no, mut yes) = (0, 1 << 14);
    assert!(opens(bytes, yes * MB), "opens with 16 GB");
    while yes - no > 1 {
        let mid = (no + yes) / 2;
        if opens(bytes, mid * MB) { yes = mid } else { no = mid }
    }
    yes
}

/// The megabytes decoding `bytes` with `room` megabytes takes at its peak.
fn peak(name: &str, bytes: &[u8], room: u64) -> u64 {
    let file = std::env::temp_dir().join(format!("mailcraft-decode-{}-{name}", std::process::id()));
    std::fs::write(&file, bytes).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "decode::tests::one_picture", "--ignored", "--test-threads=1", "--nocapture"])
        .env("MAILCRAFT_PICTURE", &file)
        .env("MAILCRAFT_ROOM", room.to_string())
        .env("MALLOC_ARENA_MAX", "1")
        .env("MALLOC_MMAP_THRESHOLD_", "131072")
        .output()
        .unwrap();
    std::fs::remove_file(&file).unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let grew = said.split("grew ").nth(1).and_then(|s| s.split_whitespace().next()).unwrap_or_else(|| panic!("{name}: {said}{out:?}"));
    grew.parse::<u64>().unwrap().div_ceil(1024)
}

fn status(what: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status.lines().find(|l| l.starts_with(what)).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
#[ignore = "run by `peak`, in a copy of this program"]
fn one_picture() {
    let Some(file) = std::env::var_os("MAILCRAFT_PICTURE") else { return };
    let bytes = std::fs::read(file).unwrap();
    let before = status("VmSize:");
    let room: u64 = std::env::var("MAILCRAFT_ROOM").unwrap().parse().unwrap();
    let whole = decode(&bytes, KINDS, SIDE, room * MB).is_some();
    println!("grew {} whole {whole}", status("VmPeak:").saturating_sub(before));
}

/// Decoding takes no more than [`open`] asks for, and what it asks for isn't far more than that.
fn holds(name: &str, bytes: &[u8], at_least: u64) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let least = least(bytes);
    let peak = peak(name, bytes, least);
    eprintln!("{name}: {} bytes, peak {peak} MB, asked for {least} MB", bytes.len());
    assert!(peak >= at_least, "{name}: {peak} MB, so this measures something else");
    assert!(peak <= least + 2, "{name}: takes {peak} MB, asked for {least}");
}

fn samples(w: u32, h: u32, each: u32) -> Vec<u8> {
    vec![0x55; (w * h * each) as usize]
}

fn riff(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = b"WEBP".to_vec();
    for chunk in chunks {
        body.extend(chunk_of(chunk));
    }
    let mut out = b"RIFF".to_vec();
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn chunk_of((name, data): &(&[u8; 4], Vec<u8>)) -> Vec<u8> {
    let mut out = name.to_vec();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// A lossless WebP of one colour, and its `VP8L` chunk.
fn lossless(w: u32, h: u32, alpha: bool) -> (Vec<u8>, Vec<u8>) {
    let (each, kind) = if alpha { (4, image::ExtendedColorType::Rgba8) } else { (3, image::ExtendedColorType::Rgb8) };
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out).write_image(&samples(w, h, each), w, h, kind).unwrap();
    let at = out.windows(4).position(|w| w == b"VP8L").unwrap();
    let size = u32::from_le_bytes(out[at + 4..at + 8].try_into().unwrap()) as usize;
    let chunk = out[at + 8..at + 8 + size].to_vec();
    (out, chunk)
}

/// A lossy frame: its headers, and nothing but zeros to decode.
fn lossy(w: u32, h: u32) -> Vec<u8> {
    lossy_of(w, h, 200_000)
}

/// The same, with `first` bytes in each of its two parts.
fn lossy_of(w: u32, h: u32, first: u32) -> Vec<u8> {
    let mut out = (((first << 5) | 0x10).to_le_bytes())[..3].to_vec();
    out.extend([0x9D, 0x01, 0x2A]);
    out.extend((w as u16).to_le_bytes());
    out.extend((h as u16).to_le_bytes());
    out.extend(vec![0; first as usize * 2]);
    out
}

fn vp8x(flags: u8, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![flags, 0, 0, 0];
    out.extend(&(w - 1).to_le_bytes()[..3]);
    out.extend(&(h - 1).to_le_bytes()[..3]);
    out
}

fn moving(w: u32, h: u32, flags: u8, frame: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut anmf = vec![0; 6];
    anmf.extend(&(w - 1).to_le_bytes()[..3]);
    anmf.extend(&(h - 1).to_le_bytes()[..3]);
    anmf.extend([10, 0, 0, 0]);
    for chunk in frame {
        anmf.extend(chunk_of(chunk));
    }
    riff(&[(b"VP8X", vp8x(flags | 2, w, h)), (b"ANIM", vec![0; 6]), (b"ANMF", anmf)])
}

#[test]
fn a_webp_takes_no_more_than_it_is_asked_room_for() {
    let (w, h) = (4000, 3000);
    let (still, chunk) = lossless(w, h, false);
    holds("webp-lossless", &still, 75);
    holds("webp-lossless-alpha", &lossless(w, h, true).0, 40);
    holds("webp-lossy", &riff(&[(b"VP8 ", lossy(w, h))]), 45);
    // (Alpha: one byte that says how it is kept, 1 for lossless, and a stream without its headers.)
    let alpha = [vec![1], chunk[5..].to_vec()].concat();
    let both = [(b"ALPH", alpha), (b"VP8 ", lossy(w, h))];
    holds("webp-lossy-alpha", &riff(&[vec![(b"VP8X", vp8x(0x10, w, h))], both.to_vec()].concat()), 100);
    holds("webp-moving", &moving(w, h, 0, &[(b"VP8L", chunk)]), 120);
    holds("webp-moving-alpha", &moving(w, h, 0x10, &both), 130);
}

/// Bits, least first, as a lossless WebP has them.
#[derive(Default)]
struct Bits(Vec<u8>, u32, u32);

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for i in 0..count {
            self.1 |= ((value >> i) & 1) << self.2;
            self.2 += 1;
            if self.2 == 8 {
                self.0.push(self.1 as u8);
                (self.1, self.2) = (0, 0);
            }
        }
    }

    /// A code of the one symbol `symbol`.
    fn single(&mut self, symbol: u32) {
        self.put(0b101, 3);
        self.put(symbol, 8);
    }
}

/// The lossless stream of a picture of 4 x 4 pixels that says it has `groups` groups of codes, each
/// written by `group`, with a colour cache of `cache` bits (0: none).
fn stream(groups: u32, cache: u32, group: impl Fn(&mut Bits)) -> Vec<u8> {
    let mut b = Bits::default();
    b.put(0x2F, 8);
    b.put(3, 14);
    b.put(3, 14);
    b.put(0, 4);
    // No transform; more than one group, for blocks of four pixels.
    b.put(0, 1);
    b.put(u32::from(cache > 0), 1);
    b.put(cache, if cache > 0 { 4 } else { 0 });
    b.put(1, 1);
    b.put(0, 3);
    // The picture that says which group: one pixel, its red and green the last group's number.
    b.put(0, 1);
    let last = groups - 1;
    for symbol in [last & 0xFF, last >> 8, 0, 0, 0] {
        b.single(symbol);
    }
    for _ in 0..groups {
        group(&mut b);
    }
    b.put(0, 32);
    b.0
}

/// Five codes, each with one of ten bits, which takes a table of 4 KB.
fn five_tables(b: &mut Bits) {
    for _ in 0..5 {
        // Lengths 1 to 10 and 10 once more, each length written as a code of four bits but for the
        // five of them (and the length zero) that fill the code.
        b.put(0, 1);
        b.put(14 - 4, 4);
        // In the order 17 18 0 1 2 3 4 5 16 6 7 8 9 10.
        for length in [0, 0, 0, 3, 3, 3, 3, 3, 0, 3, 4, 4, 4, 4] {
            b.put(length, 3);
        }
        // Eleven symbols are given.
        b.put(1, 1);
        b.put(1, 3);
        b.put(11 - 2, 4);
        let code = |length: u32| match length {
            1..=6 => (length - 1, 3),
            _ => (12 + length - 7, 4),
        };
        for length in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 10] {
            let (code, bits) = code(length);
            for i in (0..bits).rev() {
                b.put((code >> i) & 1, 1);
            }
        }
    }
}

/// With a cache of 11 bits: 2048 symbols of 11 bits, whose lengths take no bits at all, and four
/// codes of one symbol. 82 bits for some 70 KB.
fn a_table_and_a_tree(b: &mut Bits) {
    b.put(0, 1);
    b.put(15 - 4, 4);
    for length in [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1] {
        b.put(length, 3);
    }
    b.put(1, 1);
    b.put(5, 3);
    b.put(2048 - 2, 12);
    for _ in 0..4 {
        b.put(1, 4);
    }
}

fn still(stream: Vec<u8>) -> Vec<u8> {
    riff(&[(b"VP8L", stream)])
}

#[test]
fn the_code_tables_of_a_small_webp_count_too() {
    let bytes = still(stream(6000, 0, five_tables));
    assert!(bytes.len() < 400_000, "{}", bytes.len());
    holds("webp-tables", &bytes, 110);
    let bytes = still(stream(2000, 11, a_table_and_a_tree));
    assert!(bytes.len() < 21_000, "{}", bytes.len());
    holds("webp-tables-and-trees", &bytes, 100);
    // Half a megabyte that would take over 3 GB, wherever a stream is.
    let vast = stream(51_000, 11, a_table_and_a_tree);
    assert!(!opens(&still(vast.clone()), 320 * MB));
    let alpha = [vec![1], vast[5..].to_vec()].concat();
    let both = [(b"ALPH", alpha), (b"VP8 ", lossy(4, 4))];
    assert!(!opens(&riff(&[vec![(b"VP8X", vp8x(0x10, 4, 4))], both.to_vec()].concat()), 320 * MB));
    assert!(!opens(&moving(4, 4, 0, &[(b"VP8L", vast)]), 320 * MB));
    assert!(!opens(&moving(4, 4, 0x10, &both), 320 * MB));
    // The codes of a small picture in the headers: here the one of a colour table.
    let mut b = Bits::default();
    for (value, count) in [(0x2F, 8), (3, 14), (3, 14), (0, 4), (1, 1), (3, 2), (255, 8), (1, 1), (11, 4)] {
        b.put(value, count);
    }
    a_table_and_a_tree(&mut b);
    b.put(0, 32);
    let in_headers = still(b.0);
    assert!(crate::webp::beside(&in_headers, [4, 4], false, 4 * MB, &mut { ALL_ROUNDS }).is_none());
}

#[test]
fn a_moving_webp_is_charged_for_the_frame_that_is_decoded() {
    let (_, chunk) = lossless(4, 4, false);
    let vast = stream(4000, 11, a_table_and_a_tree);
    let mut moving = moving(4, 4, 0, &[(b"VP8L", chunk)]);
    let second = [vec![0; 6], vec![3, 0, 0, 3, 0, 0, 10, 0, 0, 0], chunk_of(&(b"VP8L", vast))].concat();
    moving.extend(chunk_of(&(b"ANMF", second)));
    let size = moving.len() as u32 - 8;
    moving[4..8].copy_from_slice(&size.to_le_bytes());
    assert!(opens(&moving, 2 * MB));
    assert!(!cfg!(target_os = "linux") || peak("webp-second-frame", &moving, 2) <= 4);
}

/// A lossy stream makes its decoder take room for the size it says itself, which may not be the
/// picture's: it is refused then.
#[test]
fn a_lossy_webp_of_another_size_than_the_picture_is_refused() {
    let vast = lossy(16_383, 16_383);
    for (name, webp) in [
        ("still", riff(&[(b"VP8X", vp8x(0, 64, 64)), (b"VP8 ", vast.clone())])),
        ("moving", moving(64, 64, 0, &[(b"VP8 ", vast.clone())])),
        ("moving-alpha", moving(64, 64, 0x10, &[(b"ALPH", vec![0; 1 + 64 * 64]), (b"VP8 ", vast)])),
    ] {
        let took = if cfg!(target_os = "linux") && opens(&webp, 64 * MB) { peak(name, &webp, 64) } else { 0 };
        assert!(!opens(&webp, 64 * MB), "{name}: takes {took} MB");
    }
}

/// A picture like a screenshot with a photo in it, as far as its size goes: over a megabyte.
fn honest(w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let each = if alpha { 4 } else { 3 };
    let mut seed = 7u32;
    let samples: Vec<u8> = (0..w * h * each)
        .map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (i / each % w / 8) as u8 ^ (seed >> 29) as u8
        })
        .collect();
    let kind = if alpha { image::ExtendedColorType::Rgba8 } else { image::ExtendedColorType::Rgb8 };
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out).write_image(&samples, w, h, kind).unwrap();
    assert!(out.len() > 1_000_000, "{}", out.len());
    out
}

#[test]
fn an_honest_lossless_webp_is_charged_for_what_it_takes() {
    for (name, webp) in
        [("webp-1080", honest(1920, 1080, false)), ("webp-1080-alpha", honest(1920, 1080, true)), ("webp-12-mp", honest(4000, 3000, false))]
    {
        holds(name, &webp, 7);
        // And printed.
        assert!(crate::picture::Pictures::default().add(&webp).is_some(), "{name}");
    }
    assert!(least(&honest(1920, 1080, false)) < 25);
}

/// A lossy WebP of 24 x 40 pixels, a gradient with noise on it: segments with values of their
/// own, and eight parts after the first.
fn in_parts() -> Vec<u8> {
    let hex = "52494646ee0100005745425056503820e20100005207009d012a180028003f65a8c157332c26a3a5699e6cec89ec5a0e31d568b87087f14f81ef83a1272283a122\
        1a4750345562ef0c7bf00d600f4000a0db88901b8a00008a00007900007b0000020000020000020000020000fee7cffafff1ecfd7ddffea5bb180ce9e37ce7dcce\
        d90e73bfe28a07db15cff6348cbeab2e628e23596fee81b7efd26e9eb80fa622d8f5563abd1471f38f3e8aaabadc933a1e7ff31815a7fffc35d55cd4819e21f785\
        6c55467b6c7c051f511a586dd34fddf73d9157997634974466eaba74f47625a6b34dccbca1d6e9cccb2b47f071b268d12e1b4000e77c5d81b92660fa82d87baf64\
        715c9ab2e6823a89b0592cf51a80ca8401cee7cbc57dd586d5aab3863bd939f3801f720b1aa37fdaff3effcacc93fb921449c25da1561c3c482bec3f2e48a7fbf6\
        5e56b1ff3e392975d7710dcf69ff8161e7fe029aa0d8e1ec324942ff3179693a946ba28e9d02a88a162000feed7f20ddd75bfce13e527a17f41c6d20708cfd3cdd\
        a907881aa67229f99228b8d32cb78b2550d2e0b78b2550ee58a02ac01107f14199c28e6f3de67afedd57a91c43b099dbe0e78958bf37d2849efbe8f2f73238bc57\
        fd4bc591666e75274ddb874830ec4998f9718b17a7598f15ea997dee9e4d3279e3b600000000000000000000000000";
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}

#[test]
fn a_small_lossy_webp_is_charged_for_its_own_size_and_printed() {
    let printed = |webp: &[u8]| crate::picture::Pictures::default().add(webp).map(|(_, w, h)| (w, h));
    for (w, h) in [(1, 1), (18, 18), (20, 20), (24, 24), (32, 32), (600, 1), (600, 4)] {
        let webp = riff(&[(b"VP8 ", lossy_of(w, h, 2000))]);
        assert!(least(&webp) <= 2, "{w} x {h}: {} MB", least(&webp));
        assert_eq!(printed(&webp), Some((w, h)));
    }
    assert_eq!(printed(&in_parts()), Some((24, 40)));
}

/// The decoder makes room for a part as long as it says it is before it looks whether it is there.
#[test]
fn a_lossy_webp_with_a_part_that_is_not_all_there_is_refused() {
    let whole = in_parts();
    assert!(opens(&whole, 2 * MB));
    // After the chunk's name and size and the frame's ten bytes comes the first part, then the sizes.
    let first = u32::from_le_bytes([whole[20], whole[21], whole[22], 0]) >> 5;
    for part in 0..7 {
        let mut webp = whole.clone();
        webp[30 + first as usize + part * 3 + 2] = 0xFF;
        assert!(!opens(&webp, 320 * MB), "part {part}");
    }
    let mut webp = whole;
    webp[22] = 0xFF;
    assert!(!opens(&webp, 320 * MB), "the first part");
}

/// A lossless picture of `w` x `h` pixels, with an alpha and `small` small pictures in its headers, a pixel for
/// 4 x 4 of its own: of one colour, or of two, which take a bit each.
fn with_small_pictures(w: u32, h: u32, small: u32, colours: u32) -> Vec<u8> {
    let mut b = Bits::default();
    for (value, count) in [(0x2F, 8), (w - 1, 14), (h - 1, 14), (1, 4)] {
        b.put(value, count);
    }
    for kind in 0..small {
        // (The third says which group of codes: there is one.)
        if kind < 2 {
            b.put(1 | kind << 1, 3);
        } else {
            b.put(0b100, 3);
        }
        b.put(0, 4);
        b.single(0);
        if colours == 2 {
            b.put(0b111, 3);
            b.put(0, 16);
        } else {
            b.single(0);
        }
        for _ in 0..3 {
            b.single(0);
        }
        for _ in 0..if colours == 2 { w.div_ceil(4) * h.div_ceil(4) } else { 0 } {
            b.put(0, 1);
        }
    }
    b.put(0, if small < 3 { 3 } else { 0 });
    for _ in 0..5 {
        b.single(0);
    }
    b.put(0, 32);
    still(b.0)
}

#[test]
fn looking_at_many_webps_ends_however_little_they_are() {
    let look = |webp: &[u8], rounds: &mut u64| open_counted(webp, KINDS, SIDE, 320 * MB, rounds).is_some();
    // One colour is known without going through the pixels, nine million of them here.
    let one = with_small_pictures(8000, 6000, 3, 1);
    assert!(one.len() < 80, "{}", one.len());
    let mut rounds = ALL_ROUNDS;
    assert!((0..200).all(|_| look(&one, &mut rounds)));
    assert_eq!(rounds, ALL_ROUNDS);
    // Others count, each picture's and all together.
    let two = with_small_pictures(2048, 2048, 3, 2);
    let each = 3 * 512 * 512;
    let fit = ALL_ROUNDS / each;
    for n in 0..fit {
        assert!(look(&two, &mut rounds), "{n}");
        assert_eq!(rounds, ALL_ROUNDS - (n + 1) * each);
    }
    assert!(!look(&two, &mut rounds));
    assert!(opens(&two, 320 * MB), "one that is looked at alone");
    assert!(!opens(&with_small_pictures(8000, 6000, 1, 2), 320 * MB), "too many for one");
}

/// The headers of a JPEG of three components (a tiny Huffman table and quantisation table for all),
/// its frame as `frame` says and `scanned` of them in its first scan.
fn jpeg_of(frame: u8, w: u16, h: u16, scanned: u8, before: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    out.extend(before);
    out.extend([0xFF, 0xDB, 0, 67, 0]);
    out.extend([1; 64]);
    out.extend([0xFF, frame, 0, 17, 8]);
    out.extend(h.to_be_bytes());
    out.extend(w.to_be_bytes());
    out.extend([3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
    for table in [0x00, 0x10] {
        out.extend([0xFF, 0xC4, 0, 20, table, 1]);
        out.extend([0; 15]);
        out.push(0);
    }
    out.extend([0xFF, 0xDA, 0, 6 + 2 * scanned, scanned]);
    for id in 1..=scanned {
        out.extend([id, 0]);
    }
    out.extend([0, if frame == 0xC2 { 0 } else { 63 }, 0]);
    out.extend([0; 4096]);
    out.extend([0xFF, 0xD9]);
    out
}

#[test]
fn a_jpeg_takes_no_more_than_it_is_asked_room_for() {
    let mut rows = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut rows).write_image(&samples(4000, 3000, 3), 4000, 3000, image::ExtendedColorType::Rgb8).unwrap();
    holds("jpeg-rows", &rows, 30);
    assert!(least(&rows) < 45, "a plain JPEG is not charged for what it doesn't take: {}", least(&rows));
    holds("jpeg-progressive", &jpeg_of(0xC2, 4000, 3000, 3, &[]), 90);
    holds("jpeg-a-scan-each", &jpeg_of(0xC0, 4000, 3000, 1, &[]), 90);
}

#[test]
fn a_jpegs_headers_are_believed_only_when_they_are_plain() {
    assert!(jpeg_by_rows(&jpeg_of(0xC0, 64, 64, 3, &[])).is_some());
    // What a camera says of the picture may hold a picture of its own.
    assert!(jpeg_by_rows(&jpeg_of(0xC0, 64, 64, 3, &[0xFF, 0xE1, 0, 6, 0xFF, 0xC2, 0xFF, 0xDA])).is_some());
    for odd in [&[0xFF, 0xC0, 0, 8, 8, 0, 1, 0, 1, 3][..], &[0x00], &[0xFF, 0xFF, 0xE0, 0, 2], &[0xFF, 0xDB, 0, 4, 0xFF, 0xC2], &[0xFF, 0x77, 0, 2]] {
        assert!(jpeg_by_rows(&jpeg_of(0xC0, 64, 64, 3, odd)).is_none(), "{odd:02x?}");
    }
    assert!(jpeg_by_rows(&[]).is_none());
}

/// A PNG with a colour profile of `size` zeros.
fn png_with_a_profile(size: usize) -> Vec<u8> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(&samples(3000, 3000, 4), 3000, 3000, image::ExtendedColorType::Rgba8).unwrap();
    let mut data = b"iCCPx\0\0".to_vec();
    let mut zlib = flate2::write::ZlibEncoder::new(&mut data, flate2::Compression::best());
    zlib.write_all(&vec![0; size]).unwrap();
    zlib.finish().unwrap();
    let mut crc = flate2::Crc::new();
    crc.update(&data);
    let chunk = [&((data.len() - 4) as u32).to_be_bytes()[..], &data, &crc.sum().to_be_bytes()].concat();
    // (After the signature and the header.)
    png.splice(33..33, chunk);
    png
}

#[test]
fn a_png_takes_no_more_than_it_is_asked_room_for() {
    holds("png-profile", &png_with_a_profile(4_900_000), 38);
    let vast = png_with_a_profile(300 << 20);
    let room = 64 * MB;
    assert!(!cfg!(target_os = "linux") || !opens(&vast, room) || peak("png-vast-profile", &vast, 64) <= 64);
    // In an icon, which unpacks it without a limit.
    let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    ico.extend((vast.len() as u32).to_le_bytes());
    ico.extend(22u32.to_le_bytes());
    ico.extend(&vast);
    assert!(!opens(&ico, room));
}

#[test]
fn a_gif_frame_beside_its_screen_gets_what_is_left() {
    let mut gif = b"GIF89a".to_vec();
    gif.extend([0xB8, 0x0B, 0xB8, 0x0B, 0x80, 0, 0, 0, 0, 0, 255, 255, 255, 0x2C, 1, 0, 0, 0, 0xB7, 0x0B, 0xB8, 0x0B, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
    // 3000 x 3000 is 35 MB, the frame another, and its colour numbers 9.
    assert!(!opens(&gif, 42 * MB) && opens(&gif, 44 * MB));
    if cfg!(target_os = "linux") {
        let peak = peak("gif", &gif, 87);
        assert!((70..=89).contains(&peak), "{peak}");
    }
    let (_, decoder) = open(&gif, KINDS, SIDE, 60 * MB).unwrap();
    assert!(matches!(DynamicImage::from_decoder(decoder), Err(image::ImageError::Limits(_))));
}

#[test]
fn another_kind_and_a_side_too_long_are_refused() {
    let png = png_with_a_profile(10);
    assert!(open(&png, &[ImageFormat::Gif], SIDE, 256 * MB).is_none());
    assert!(open(&png, KINDS, 2999, 256 * MB).is_none());
    assert!(decode(&png, KINDS, 3000, 256 * MB).is_some());
    assert!(decode(b"junk", KINDS, 3000, 256 * MB).is_none());
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

/// A GIF 2000 pixels wide (wide enough to be made smaller) whose only frame says it is
/// `side` x `side`.
fn gif_with_a_frame_of(side: u16) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend(2000u16.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    // (A table of two colours.)
    v.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
    v.push(0x2c);
    v.extend([0; 4]);
    v.extend(side.to_le_bytes());
    v.extend(side.to_le_bytes());
    v.extend([0, 2, 2, 0x4c, 0x01, 0, 0x3b]);
    v
}

/// 9000 x 9000 takes 324 MB, over the limit but little enough that a build without the limit
/// fails this test and not the machine; 65535 x 65535 would take 17 GB.
#[test]
fn a_gif_frame_larger_than_the_limit_is_refused_before_room_is_made_for_it() {
    let bytes = gif_with_a_frame_of(9000);
    let first = gif_frames(&bytes).unwrap().next().unwrap();
    assert!(matches!(first, Err(image::ImageError::Limits(_))), "{:?}", first.err());
    // It is left as it is, for the caps to judge.
    assert_eq!(fit(bytes.clone()), (bytes, None));
}

#[test]
fn a_gif_frame_within_the_limit_is_not_refused_for_its_size() {
    let first = gif_frames(&gif_with_a_frame_of(1)).unwrap().next().unwrap();
    assert!(!matches!(first, Err(image::ImageError::Limits(_))), "{:?}", first.err());
}

/// A GIF89a with a `side` × `side` screen and `frames` frames of 1 × 1 pixel, each with a delay.
fn vast_gif(side: u16, frames: usize) -> Vec<u8> {
    let [lo, hi] = side.to_le_bytes();
    let mut g = b"GIF89a".to_vec();
    g.extend_from_slice(&[lo, hi, lo, hi, 0x80, 0, 0]);
    g.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
    for _ in 0..frames {
        g.extend_from_slice(&[0x21, 0xF9, 4, 0, 10, 0, 0, 0]);
        g.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
        // LZW, minimum code size 2: clear, pixel 0, end.
        g.extend_from_slice(&[2, 2, 0x44, 0x01, 0]);
    }
    g.push(0x3B);
    g
}

#[test]
fn a_still_gif_that_says_it_has_a_vast_screen_is_left_as_it_is() {
    let gif = vast_gif(16_384, 1);
    assert_eq!(fit(gif.clone()), (gif, None));
}

/// A GIF of an 8192 × 8192 screen (all the budget) and one 8191 × 8191 frame one pixel in, which
/// the decoder reads into a buffer of its own before drawing it on the screen.
fn offset_frame_gif() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, 8192, 8192, &[0, 0, 0, 255, 255, 255]).unwrap();
        let frame = gif::Frame { left: 1, width: 8191, height: 8191, buffer: vec![0u8; 8191 * 8191].into(), ..gif::Frame::default() };
        enc.write_frame(&frame).unwrap();
    }
    out
}

#[test]
fn a_frame_beside_its_screen_gets_only_what_is_left_of_the_budget() {
    let gif = offset_frame_gif();
    assert!(gif.len() < 1 << 20, "{}", gif.len());
    // The screen takes all of it: the frame's own buffer would be a second 256 MiB.
    assert_eq!(fit(gif.clone()), (gif, None));
}

// What a picture takes at its peak is measured in a copy of this test program whose address space
// is limited (`prlimit`, Linux) to what it had plus the budget: going over it aborts that copy.

/// Runs `case` of [`peak_case`] in a copy of this program, its address space limited to what it has
/// plus `budget_mib`.
fn within(case: &str, budget_mib: u64) {
    if !cfg!(target_os = "linux") || std::process::Command::new("prlimit").arg("--version").output().is_err() {
        eprintln!("no prlimit here: {case} not measured");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "picture_fit::picture_fit_tests::peak_case", "--ignored", "--test-threads=1", "--nocapture"])
        .env("MAILCRAFT_PEAK_CASE", case)
        .env("MAILCRAFT_PEAK_MIB", budget_mib.to_string())
        .env("MALLOC_ARENA_MAX", "1")
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.contains("peak case done"), "{case}: {:?}\n{said}", out.status);
}

/// This copy's address space now, in bytes.
fn address_space() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmSize:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 1024
}

#[test]
#[ignore = "run by `within`, in a copy of this program with a limited address space"]
fn peak_case() {
    let Ok(case) = std::env::var("MAILCRAFT_PEAK_CASE") else { return };
    let budget: u64 = std::env::var("MAILCRAFT_PEAK_MIB").unwrap().parse().unwrap();
    let bytes = match case.as_str() {
        "jpeg" => {
            let mut jpeg = Vec::new();
            let grey = vec![128u8; 16_384 * 15_000];
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 50)
                .write_image(&grey, 16_384, 15_000, image::ExtendedColorType::L8)
                .unwrap();
            jpeg
        }
        "webp" => {
            let mut webp = Vec::new();
            let plain = vec![128u8; 9000 * 9000 * 3];
            image::codecs::webp::WebPEncoder::new_lossless(&mut webp).write_image(&plain, 9000, 9000, image::ExtendedColorType::Rgb8).unwrap();
            webp
        }
        "offset" => offset_frame_gif(),
        "moving" => vast_gif(8192, 2),
        "still" => vast_gif(16_384, 1),
        _ => panic!("{case}"),
    };
    let limit = address_space() + (budget << 20);
    let set = std::process::Command::new("prlimit").arg(format!("--pid={}", std::process::id())).arg(format!("--as={limit}")).status().unwrap();
    assert!(set.success());
    let fitted = fit(bytes.clone());
    match case.as_str() {
        "jpeg" => assert!(fitted.1.is_some(), "made smaller"),
        _ => assert_eq!(fitted, (bytes, None)),
    }
    println!("peak case done");
}

#[test]
fn a_grey_picture_of_nearly_all_the_budget_is_made_smaller_within_it() {
    // 16384 × 15000 grey: 234 MiB decoded; made smaller, it takes little more.
    within("jpeg", 256 + 64);
}

#[test]
fn a_frame_beside_its_screen_stays_within_the_budget() {
    within("offset", 256 + 64);
}

#[test]
fn whether_a_gif_moves_is_told_within_the_budget() {
    within("moving", 256 + 64);
}

#[test]
fn a_still_gif_with_a_vast_screen_stays_within_the_budget() {
    within("still", 256 + 64);
}

#[test]
fn a_webp_whose_decoder_takes_the_picture_twice_stays_within_the_budget() {
    // 9000 × 9000 is 232 MiB, and its decoder takes 309 more.
    within("webp", 256 + 64);
}

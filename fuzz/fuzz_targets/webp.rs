// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a WebP says of itself, read before its decoder starts: arbitrary bytes, and bytes as the data
//! of each kind of chunk. Never a panic, and never charged more than there is.
#![no_main]

// The reader's own file, so that the fuzz workspace builds it without the crate around it.
#[path = "../../crates/print/src/webp.rs"]
#[allow(dead_code)]
mod webp;

const ROOM: u64 = 64 << 20;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some(([w, h, kind], rest)) = data.split_first_chunk::<3>() else { return };
    let size = [u32::from(*w) * 8 + 1, u32::from(*h) * 8 + 1];
    let name = [b"VP8 ", b"VP8L", b"VP8X"][usize::from(*kind) % 3];
    let chunk = [b"RIFF\0\0\0\0WEBP", &name[..], &(rest.len() as u32).to_le_bytes(), rest].concat();
    for bytes in [rest, &chunk] {
        assert!(webp::beside(bytes, size, kind & 0x80 != 0, ROOM, &mut { webp::ALL_ROUNDS }).is_none_or(|taken| taken <= ROOM));
    }
});

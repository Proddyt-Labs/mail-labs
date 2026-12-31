// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What another program shared (`*.mailcraftshare`), from any bytes: as the whole file, and as what
//! follows its first line, which a fuzzer would be long in finding.
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = mailcraft_engine::shared::read(data);
    let _ = mailcraft_engine::shared::read(&[&b"MailCraft share 1\n"[..], data].concat()[..]);
});

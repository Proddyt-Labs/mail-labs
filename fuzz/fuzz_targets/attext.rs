// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A hostile attachment named like an Office document or a text file is bounded and never panics.
#![no_main]

const NAMES: [&str; 8] = ["a.docx", "a.docm", "a.xlsx", "a.xlsm", "a.pptx", "a.pptm", "a.txt", "a.csv"];

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&pick, bytes)) = data.split_first() else { return };
    let name = NAMES.get(usize::from(pick) % NAMES.len()).copied().unwrap_or("");
    let _ = mailcraft_engine::attext::text(name, "", bytes);
});

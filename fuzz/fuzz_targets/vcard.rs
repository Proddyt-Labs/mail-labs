// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A vCard file, in any character set; what is read (keys among it) is written and read again.
//! Its bytes are mended too, as a contacts server's card is.
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = mailcraft_vcard::mended(data);
    let contacts = mailcraft_vcard::parse_bytes(data);
    let _ = mailcraft_vcard::parse(&mailcraft_vcard::write(&contacts.iter().collect::<Vec<_>>()));
});

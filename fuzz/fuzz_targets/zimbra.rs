// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fuzzes every reader of a Zimbra SOAP-JSON or REST answer: the envelope and fault, the sign-in
//! (`AuthRequest`), the folder tree (`GetFolderRequest`), the delta (`SyncRequest`), a page of
//! messages (`SearchRequest`), and a message's MIME.
//!
//! Invariant: nothing panics, and an accepted answer can be inspected.

#![no_main]

use mailcraft_zimbra::HttpResponse;

/// An accepted answer is looked at whole, as a log line or a caller would.
fn inspect<T: std::fmt::Debug, E>(answer: Result<T, E>) {
    if let Ok(value) = answer {
        std::hint::black_box(format!("{value:?}"));
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    for status in [200, 500] {
        let response = HttpResponse::new(status, data.to_vec());
        inspect(mailcraft_zimbra::soap::answer("AuthRequest", &response));
        inspect(mailcraft_zimbra::auth::answer(&response));
        inspect(mailcraft_zimbra::folders::answer(&response));
        for first in [false, true] {
            inspect(mailcraft_zimbra::delta::answer(&response, first));
        }
        inspect(mailcraft_zimbra::items::answer(&response));
        inspect(mailcraft_zimbra::items::probe_answer(&response, "257"));
        inspect(mailcraft_zimbra::fetch::answer(&response));
    }
});

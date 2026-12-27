// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Signing in and renewing with settings that name Google as an own identity provider, as a
//! mailbox file may hold them (#3074). Nothing is reached: `.invalid` names and a loopback address
//! that is refused before a connection.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use mailcraft_model::{OAuth, OAuthProvider};
use mailcraft_net::oauth::{refresh_custom, sign_in_custom};

fn held(token: &str) -> OAuth {
    OAuth {
        provider: OAuthProvider::Custom,
        client_id: "mailcraft".into(),
        issuer: "https://accounts.google.com".into(),
        authorize: "https://id.invalid/auth".into(),
        token: token.into(),
        ..OAuth::default()
    }
}

#[test]
fn neither_a_sign_in_nor_a_renewal_starts() {
    let (opened, cancel) = (Cell::new(false), AtomicBool::new(false));
    // (Were a page opened, the wait for it would be ended at once.)
    let open = |_: &str| {
        opened.set(true);
        cancel.store(true, Ordering::Relaxed);
    };
    let why = sign_in_custom(&held("https://id.invalid/token"), "", "alice@example.org", &open, &cancel).unwrap_err().to_string();
    assert!(why.contains("Google's"), "{why}");
    assert!(!opened.get(), "no page was opened");
    let why = refresh_custom(&held("http://127.0.0.1:9/token"), "", "an-earlier-token").unwrap_err().to_string();
    assert!(why.contains("Google's"), "{why}");
}

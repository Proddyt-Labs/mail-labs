// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::write::file_name_params;
use crate::{Attachment, Body, Message, WriteOptions, parse, write};
use std::sync::Arc;

/// The name a reader gets from the `filename*` parameters alone (RFC 2231), pieces joined.
fn decoded(params: &str) -> String {
    let mut bytes = Vec::new();
    for part in params.split("; ").filter(|p| p.starts_with("filename*")) {
        let value = part.split_once('=').map_or("", |(_, v)| v);
        let value = value.strip_prefix("utf-8''").unwrap_or(value);
        let raw = value.as_bytes();
        let mut i = 0;
        while let Some(&b) = raw.get(i) {
            if b == b'%' {
                let hex = value.get(i + 1..i + 3).unwrap_or("");
                bytes.push(u8::from_str_radix(hex, 16).unwrap_or(b'?'));
                i += 3;
            } else {
                bytes.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn a_non_ascii_name_has_no_plain_stand_in() {
    // #3333: a plain `filename="____.txt"` beside the extended one is what readers show.
    for name in ["中文附件.txt", "日本語.pdf", "résumé €.txt", "ü.v1.2.pdf", &format!("{}.tar.gz", "ü".repeat(100))] {
        let p = file_name_params(name);
        assert!(p.is_ascii() && !p.contains("; filename="), "{p}");
        assert!(p.starts_with("; filename*"), "{p}");
        assert_eq!(decoded(&p), name, "{p}");
    }
}

#[test]
fn the_real_extension_and_odd_characters_survive() {
    for name in ["a\"b\\c\u{202e}fdp.exe", "rapport.dokümént", &format!("ü.{}", "x".repeat(500))] {
        let p = file_name_params(name);
        assert!(p.is_ascii() && !p.contains("; filename=\""), "{p}");
        assert_eq!(decoded(&p), name, "{p}");
    }
}

#[test]
fn encoded_name_is_whole_and_ascii() {
    let name = format!("{}.pdf", "日本語".repeat(40));
    let p = file_name_params(&name);
    assert!(p.is_ascii() && p.contains("filename*0*=utf-8''"), "{p}");
}

#[test]
fn written_attachment_survives_hostile_names() {
    for name in ["rés\r\numé\0.pdf", "\r\n\0", &format!("{}.docx", "ß".repeat(300))] {
        let mut m = Message { body: Body { text: "hi".into(), html: None }, ..Message::default() };
        m.attachments = vec![Attachment {
            name: name.into(),
            mime: "application/pdf".into(),
            content_id: String::new(),
            inline: false,
            data: Arc::new(vec![1, 2, 3]),
        }];
        let out = write(&m, &WriteOptions::default());
        let text = String::from_utf8_lossy(&out);
        assert!(!text.contains("\0") && !text.lines().any(|l| l.starts_with("\0")));
        assert!(!text.contains("\r\numé"), "header injection");
        let back = parse(&out);
        let clean: String = name.chars().filter(|c| !matches!(c, '\r' | '\n' | '\0')).collect();
        if !clean.is_empty() {
            assert_eq!(back.attachments.first().map(|a| a.name.as_str()), Some(clean.as_str()));
        }
    }
}

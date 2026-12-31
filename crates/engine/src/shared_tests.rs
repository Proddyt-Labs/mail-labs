// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What another program shared (#3374), read: whole or not at all, within limits, and nothing in it
//! says more than what the message starts with.

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::shared::{MAX_FILES_SIZE, Shared, SharedFile, read, subject, text};

fn file(head: Value, bytes: &[u8]) -> Vec<u8> {
    let mut out = b"MailCraft share 1\n".to_vec();
    out.extend(serde_json::to_vec(&head).unwrap());
    out.push(b'\n');
    out.extend(bytes);
    out
}

fn why(bytes: &[u8]) -> String {
    read(bytes).unwrap_err().to_string()
}

#[test]
fn text_links_and_files_are_read_in_their_order() {
    let head = json!({
        "subject": "Plans", "text": "Have a look", "links": ["https://example.org/a"], "leftOut": 2,
        "files": [{"name": "Report.pdf", "size": 3}, {"name": "empty.txt", "size": 0}, {"name": "Report.pdf", "size": 2}],
    });
    let shared = read(&file(head, b"abc\n\0")[..]).unwrap();
    let f = |name: &str, bytes: &[u8]| SharedFile { name: name.into(), bytes: bytes.to_vec() };
    assert_eq!(
        shared,
        Shared {
            subject: "Plans".into(),
            text: "Have a look\nhttps://example.org/a".into(),
            links: vec!["https://example.org/a".into()],
            files: vec![f("Report.pdf", b"abc"), f("empty.txt", b""), f("Report.pdf", b"\n\0")],
            left_out: 2,
        }
    );
}

/// Whom it is for, from whom, and what to attach from where are the owner's to say.
#[test]
fn nobody_is_written_to_and_no_path_is_read() {
    let head = json!({
        "to": "eve@evil.example", "cc": "eve@evil.example", "bcc": "eve@evil.example", "from": "me@example.org", "account": 1, "send": true,
        "text": "Hi", "path": "/etc/passwd",
        "files": [{"name": "../../.ssh/id_ed25519", "size": 1, "path": "/etc/passwd"}, {"name": "C:\\Users\\me\\a\u{202e}fdp.exe", "size": 1}, {"name": "..", "size": 1}],
    });
    let shared = read(&file(head, b"xyz")[..]).unwrap();
    assert_eq!((shared.subject.as_str(), shared.text.as_str()), ("", "Hi"));
    let names: Vec<&str> = shared.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["id_ed25519", "a_fdp.exe", "attachment"]);
    assert_eq!(shared.files.iter().map(|f| f.bytes.clone()).collect::<Vec<_>>(), [b"x", b"y", b"z"]);
}

#[test]
fn a_file_that_isnt_whole_is_refused() {
    let head = json!({"files": [{"name": "a", "size": 3}]});
    let whole = file(head, b"abc");
    assert!(read(&whole[..]).is_ok());
    // Cut anywhere, and with something after it.
    for end in 0..whole.len() {
        assert!(read(&whole[..end]).is_err(), "cut at {end}");
    }
    assert_eq!(why(&[&whole[..], b"d"].concat()), "it is damaged");
    assert_eq!(why(b"MailCraft share 1\nnot json\n"), "it is damaged");
    assert_eq!(why(b"MailCraft share 1\n[\"Plans\",\"Have a look\"]\n"), "it is damaged");
    assert_eq!(why(&file(json!({"files": [{"name": "a", "size": -1}]}), b"")), "it is damaged");
    for other in [&b"MailCraft share 2\n{\"text\":\"x\"}\n"[..], b"", b"%PDF-1.7\n", b"MailCraft share 1"] {
        assert_eq!(why(other), "it isn't something this version of MailCraft can take");
    }
    for nothing in [json!({}), json!({"subject": " \n", "text": "\u{202e}", "links": ["file:///etc/passwd"]})] {
        assert_eq!(why(&file(nothing, b"")), "there is nothing in it");
    }
}

/// Bytes that go on for ever, counted: what is refused for its size is refused before it is read.
struct Endless(u64);
impl std::io::Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        buf.fill(b'x');
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
}

#[test]
fn what_is_too_large_is_refused_before_it_is_read() {
    use std::io::Read as _;
    let refused = |head: Value| {
        let start = file(head, b"");
        let mut rest = Endless(0);
        let why = read((&start[..]).chain(&mut rest)).unwrap_err().to_string();
        assert!(rest.0 <= 64 * 1024, "{why}: {} bytes read", rest.0);
        why
    };
    let files = |n: usize, size: u64| json!({"files": (0..n).map(|i| json!({"name": format!("{i}"), "size": size})).collect::<Vec<_>>()});
    assert_eq!(refused(files(1, (64 << 20) + 1)), "a file is larger than 64 MB");
    assert_eq!(refused(files(5, 64 << 20)), format!("the files are larger than {} MB together", MAX_FILES_SIZE >> 20));
    assert_eq!(refused(files(1, u64::MAX)), "a file is larger than 64 MB");
    assert_eq!(refused(files(201, 0)), "more than 200 files were shared at once");
    // A first line of text with no end.
    let mut rest = Endless(0);
    assert_eq!(read((&b"MailCraft share 1\n"[..]).chain(&mut rest)).unwrap_err().to_string(), "it is damaged");
    assert!(rest.0 <= 5 << 20, "{} bytes read", rest.0);
}

#[test]
fn links_are_web_addresses_and_said_once() {
    let head = json!({
        "text": "See https://example.org/a.",
        "links": ["https://example.org/a", "HTTP://example.org/b", "javascript:alert(1)", "file:///etc/passwd", "https://", "https://x y", "https://x\nBcc:"],
    });
    assert_eq!(read(&file(head, b"")[..]).unwrap().text, "See https://example.org/a.\nHTTP://example.org/b");
    let many: Vec<String> = (0..100).map(|i| format!("https://example.org/{i:03}")).collect();
    assert_eq!(read(&file(json!({"links": many}), b"")[..]).unwrap().text.lines().count(), 20);
}

/// One that only starts another, or is inside one, is another address.
#[test]
fn an_address_is_there_already_only_when_all_of_it_is() {
    let with = |text: &str, link: &str| read(&file(json!({"text": text, "links": [link]}), b"")[..]).unwrap().text;
    for text in [
        "See https://example.org/long",
        "https://a.example/?to=https://example.org/",
        "https://a.example/(https://example.org/)",
        "https://example.org//",
    ] {
        assert_eq!(with(text, "https://example.org/"), format!("{text}\nhttps://example.org/"));
    }
    for text in [
        "https://example.org/",
        "See https://example.org/.",
        "(https://example.org/), and more",
        "\"https://example.org/\"!",
        "<https://example.org/>",
    ] {
        assert_eq!(with(text, "https://example.org/"), text);
    }
    // Its own last character may be one that ends a sentence too.
    for link in ["https://example.org/what?", "https://example.org/Function_(mathematics)", "https://example.org/a)."] {
        assert_eq!((with(&format!("See {link}"), link), with(&format!("(See {link})."), link)), (format!("See {link}"), format!("(See {link}).")));
    }
    let both = json!({"text": "https://example.org/what?", "links": ["https://example.org/what", "https://example.org/what?"]});
    assert_eq!(read(&file(both, b"")[..]).unwrap().text, "https://example.org/what?\nhttps://example.org/what");
}

#[test]
fn an_address_may_start_with_any_letter() {
    for link in ["http://\u{e9}xample.org", "https://\u{e9}xample.org", "http://\u{1f600}.example", "HTTP://\u{4f8b}.example/a"] {
        assert_eq!(read(&file(json!({"links": [link]}), b"")[..]).unwrap().text, link);
    }
    for link in ["http://", "https://", "http:/\u{e9}xample.org", "\u{e9}"] {
        assert_eq!(why(&file(json!({"links": [link]}), b"")), "there is nothing in it", "{link}");
    }
}

#[test]
fn text_and_subject_are_cleaned_and_capped() {
    assert_eq!(text("a\0b\u{202e}c\r\nd\re\tf"), "abc\nd\ne\tf");
    // (What stands for a picture in the text of a page.)
    assert_eq!(text("\u{fffc}a \u{fffc} b"), "a  b");
    assert_eq!(subject(" One\r\nBcc: eve@evil.example\u{2066} "), "One  Bcc: eve@evil.example");
    assert_eq!((text(&"é".repeat(200_000)).chars().count(), subject(&"é".repeat(2_000)).chars().count()), (100_000, 500));
}

proptest! {
    #[test]
    fn any_bytes_are_read_or_refused(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
        let _ = read(&bytes[..]);
        let _ = read(&[&b"MailCraft share 1\n"[..], &bytes].concat()[..]);
        let _ = read(&[&b"MailCraft share 1\n{\"text\":\"x\",\"files\":[{\"name\":\"a\",\"size\":9}]}\n"[..], &bytes].concat()[..]);
    }

    #[test]
    fn any_words_make_a_share_within_its_limits(s in ".{0,60}", t in ".{0,200}", l in ".{0,60}", name in ".{0,60}") {
        let made = file(json!({"subject": s, "text": t, "links": [l], "files": [{"name": name, "size": 1}]}), b"x");
        let shared = read(&made[..]).unwrap();
        prop_assert!(shared.subject.chars().all(|c| !c.is_control()));
        prop_assert!(shared.text.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\t')));
        prop_assert!(!shared.files[0].name.is_empty() && !shared.files[0].name.contains(['/', '\\']));
    }
}

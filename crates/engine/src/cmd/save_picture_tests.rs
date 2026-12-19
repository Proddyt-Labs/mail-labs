// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Save Picture As (#1420): a `cid:` part, a picture the window hands over, and what is refused.

use mailcraft_model::{Address, Attachment, Body, FolderKind, Id, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::agent::{self, Verdict};
use crate::cmd::base64_encode;
use crate::cmd::mail::save_picture::{picture_name, suggested_name};
use crate::{Session, sample};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nbytes of a picture";

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

fn message(s: &mut Session, files: Vec<Attachment>) -> Id {
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let m = Message {
        account,
        folder,
        message_id: "picture.1@example.org".into(),
        from: Address::new("Avery Quinn", "avery@example.org"),
        to: vec![Address::new("Kit", "kit@example.org")],
        subject: "Logo".into(),
        date: 1_791_000_000,
        body: Body { text: "The logo.".into(), html: Some("<img src=\"cid:logo@example.org\">".into()) },
        attachments: files,
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

fn inline(name: &str, bytes: &[u8]) -> Attachment {
    let mut a = Attachment::new(name.to_string(), "image/png", bytes.to_vec());
    a.content_id = "logo@example.org".into();
    a.inline = true;
    a
}

fn out(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("mailcraft-save-picture-{}-{name}", std::process::id()))
}

#[test]
fn a_cid_picture_is_saved_under_its_own_name() {
    let mut s = session();
    let id = message(&mut s, vec![inline("../logo.png", PNG)]);
    let path = out("cid.png");
    let _ = std::fs::remove_file(&path);
    let r = s.run("mail.savePicture", &json!({"id": id, "src": "cid:logo@example.org", "path": path})).unwrap();
    assert_eq!(r["bytes"], PNG.len());
    assert_eq!(std::fs::read(&path).unwrap(), PNG);
    std::fs::remove_file(&path).unwrap();
    // Without a path the bytes come back, named safely.
    let r = s.run("mail.savePicture", &json!({"id": id, "src": "cid:<LOGO@example.org>"})).unwrap();
    assert_eq!((r["name"].as_str(), r["data"].as_str()), (Some("logo.png"), Some(base64_encode(PNG).as_str())));
    assert_eq!(suggested_name(&s, &json!({"id": id, "src": "cid:logo@example.org"})).as_deref(), Some("logo.png"));
}

#[test]
fn a_picture_the_window_holds_is_saved_from_its_bytes() {
    let mut s = session();
    let path = out("held.jpg");
    let _ = std::fs::remove_file(&path);
    let jpeg = b"\xff\xd8\xff\xe0 a photo";
    // A `data:` picture, and one downloaded from the web (its address is only said).
    s.run("mail.savePicture", &json!({"data": base64_encode(jpeg), "path": path})).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), jpeg);
    std::fs::remove_file(&path).unwrap();
    let r = s.run("mail.savePicture", &json!({"src": "https://example.org/a.png", "data": base64_encode(PNG)})).unwrap();
    assert_eq!(r["name"], "picture.png");
    assert_eq!(suggested_name(&s, &json!({"data": base64_encode(b"GIF89a....")})).as_deref(), Some("picture.gif"));
    assert_eq!(suggested_name(&s, &json!({"data": base64_encode(b"RIFF\0\0\0\0WEBPVP8 ")})).as_deref(), Some("picture.webp"));
}

#[test]
fn what_is_not_a_picture_is_refused_and_nothing_is_written() {
    let mut s = session();
    let id = message(&mut s, vec![inline("logo.png", b"<svg onload=alert(1)>"), Attachment::new("a.png", "image/png", PNG.to_vec())]);
    let path = out("refused.png");
    let _ = std::fs::remove_file(&path);
    let refused = [
        json!({"id": id, "src": "cid:logo@example.org", "path": path}),
        json!({"id": id, "src": "cid:nobody@example.org", "path": path}),
        // A part with no Content-ID isn't one the text shows.
        json!({"id": id, "src": "cid:a.png", "path": path}),
        json!({"id": 9_999_999, "src": "cid:logo@example.org", "path": path}),
        json!({"data": base64_encode(b"<svg></svg>"), "path": path}),
        json!({"data": base64_encode(b""), "path": path}),
        json!({"data": "!!!!", "path": path}),
        json!({"data": 5, "path": path}),
        json!({"src": 5, "data": base64_encode(PNG), "path": path}),
        // A web picture is never fetched here: its bytes come from the window.
        json!({"src": "https://example.org/a.png", "path": path}),
        json!({"src": "cid:logo@example.org", "data": base64_encode(PNG), "path": path, "id": id}),
        json!({"path": path}),
        json!({"data": base64_encode(PNG), "path": path, "other": 1}),
        json!({"data": "A".repeat(36 << 20), "path": path}),
        json!({"data": base64_encode(&[PNG, &vec![0; mailcraft_model::shown::MAX_PICTURE_BYTES]].concat()), "path": path}),
    ];
    for params in refused {
        assert!(s.run("mail.savePicture", &params).is_err(), "{}", params.to_string().chars().take(100).collect::<String>());
        assert!(!path.exists());
    }
}

#[test]
fn names_are_made_safe_and_say_what_the_picture_is() {
    assert_eq!(picture_name("logo.PNG", "image/png"), "logo.PNG");
    assert_eq!(picture_name("photo.jpeg", "image/jpeg"), "photo.jpeg");
    assert_eq!(picture_name("a.exe", "image/png"), "a.png");
    assert_eq!(picture_name("noext", "image/gif"), "noext.gif");
    assert_eq!(picture_name("", "image/webp"), "picture.webp");
    assert_eq!(picture_name(".png", "image/png"), "png.png");
    // A part really called "attachment" keeps its name (#2429); one with no name is a picture.
    assert_eq!(picture_name("attachment.png", "image/png"), "attachment.png");
    assert_eq!(picture_name("attachment", "image/jpeg"), "attachment.jpg");
    assert_eq!(picture_name("///", "image/png"), "picture.png");
    for name in ["../../etc/passwd", "..\\x\\y.png", "\u{202e}gnp.exe", "CON.png", "a\0b\r\n.png", "..", "/"] {
        let safe = picture_name(name, "image/png");
        assert!(
            safe.ends_with(".png") && !safe.contains(['/', '\\', '\0', '\r', '\n', '\u{202e}']) && !safe.starts_with('.'),
            "{name:?} -> {safe:?}"
        );
    }
}

#[test]
fn an_agent_may_save_a_picture_into_a_file_it_names_only_as_it_may_save_an_attachment() {
    let mut s = session();
    let id = message(&mut s, vec![inline("logo.png", PNG)]);
    let params = |path: Value| json!({"id": id, "src": "cid:logo@example.org", "path": path});
    assert_eq!(agent::check(&s, "mail.savePicture", &json!({"id": id, "src": "cid:logo@example.org"}), &[]), Verdict::Run);
    let same = |c: &str, v: &Value| agent::check(&s, c, v, &[]);
    assert_eq!(
        std::mem::discriminant(&same("mail.savePicture", &params(json!("/tmp/x.png")))),
        std::mem::discriminant(&same("mail.saveAttachment", &json!({"id": id, "index": 0, "path": "/tmp/x.png"})))
    );
}

/// A picture the reading pane shows is one Save Picture As saves (#2429): a `cid:` part up to the
/// pane's cap, not the smaller cap of a picture written into a message; past the pane's cap,
/// neither a name is offered nor anything saved.
#[test]
fn a_shown_picture_over_the_written_cap_is_saved_and_one_past_the_panes_cap_is_not() {
    let mut s = session();
    let big = [PNG, &vec![0; 12 << 20]].concat();
    let id = message(&mut s, vec![inline("big.png", &big)]);
    let params = json!({"id": id, "src": "cid:logo@example.org"});
    assert_eq!(suggested_name(&s, &params).as_deref(), Some("big.png"));
    let r = s.run("mail.savePicture", &params).unwrap();
    assert_eq!(r["name"], "big.png");
    let mut s = session();
    let huge = [PNG, &vec![0; mailcraft_model::shown::MAX_PICTURE_BYTES]].concat();
    let id = message(&mut s, vec![inline("huge.png", &huge)]);
    let params = json!({"id": id, "src": "cid:logo@example.org"});
    assert_eq!(suggested_name(&s, &params), None);
    assert!(s.run("mail.savePicture", &params).is_err());
}

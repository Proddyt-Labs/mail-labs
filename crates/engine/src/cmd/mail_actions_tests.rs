// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reply and Delete, View Source and Save All Attachments.

use mailcraft_model::sync::ServerMessage;
use mailcraft_model::{AccountKind, Address, Attachment, Body, FolderKind, Id, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::json;

use crate::agent::{self, Verdict};
use crate::cmd::mail::{mail_source, save_all};
use crate::{ComposeMode, Session, sample};

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

/// A message in the sample account's Inbox, with these files and this HTML.
fn message(s: &mut Session, files: Vec<Attachment>, html: Option<&str>) -> Id {
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let m = Message {
        account,
        folder,
        message_id: "source.1@example.org".into(),
        from: Address::new("Avery Quinn", "avery@example.org"),
        to: vec![Address::new("Kit", "kit@example.org")],
        subject: "Plans".into(),
        date: 1_791_000_000,
        body: Body { text: "The plans.".into(), html: html.map(str::to_string) },
        attachments: files,
        headers: vec![("X-Mailer".into(), "Example Mail 1.0".into())],
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

fn file(name: &str, bytes: &[u8]) -> Attachment {
    Attachment::new(name.to_string(), "application/octet-stream", bytes.to_vec())
}

#[test]
fn reply_and_delete_answers_and_moves_the_original_to_deleted_items() {
    let mut s = session();
    let id = message(&mut s, Vec::new(), None);
    s.run("mail.select", &json!({"id": id})).unwrap();
    let r = s.run("mail.replyAndDelete", &json!({})).unwrap();
    assert_eq!(r["deleted"], true);
    let c = s.compose.as_ref().unwrap();
    assert_eq!((c.mode, c.source), (ComposeMode::Reply, Some(id)));
    assert!(c.to.contains("avery@example.org"));
    let m = s.mailbox.message(id).unwrap();
    let bin = s.mailbox.folder_of_kind(m.account, FolderKind::Deleted).unwrap();
    assert_eq!(m.folder, bin);
    // Undo puts it back.
    s.run("edit.undo", &json!({})).unwrap();
    assert_ne!(s.mailbox.message(id).unwrap().folder, bin);
}

#[test]
fn reply_and_delete_never_deletes_for_good() {
    let mut s = session();
    let id = message(&mut s, Vec::new(), None);
    let account = s.mailbox.message(id).unwrap().account;
    let bin = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
    s.mailbox.move_message(id, bin).unwrap();
    let r = s.run("mail.replyAndDelete", &json!({"id": id})).unwrap();
    assert_eq!(r["deleted"], false);
    assert_eq!(s.mailbox.message(id).unwrap().folder, bin);
    assert!(s.compose.is_some());
}

#[test]
fn agents_name_the_message_to_reply_and_delete() {
    let mut s = session();
    let id = message(&mut s, Vec::new(), None);
    s.run("mail.select", &json!({"id": id})).unwrap();
    assert!(matches!(agent::check(&s, "mail.replyAndDelete", &json!({}), &[]), Verdict::Refuse(_)));
    assert!(matches!(agent::check(&s, "mail.replyAndDelete", &json!({"id": null}), &[]), Verdict::Refuse(_)));
    assert!(matches!(agent::check(&s, "mail.replyAndDelete", &json!({"ids": [id, 1]}), &[]), Verdict::Refuse(_)));
    assert_eq!(agent::check(&s, "mail.replyAndDelete", &json!({"id": id}), &[]), Verdict::Run);
    assert!(s.run("mail.replyAndDelete", &json!({"id": "7"})).is_err());
}

#[test]
fn view_source_is_text_with_what_hides_made_visible() {
    let mut s = session();
    let html = "<p onclick=\"x()\">Hi <a href=\"https://example.org/t\">there</a>\u{202e}exe.txt\u{200b}\u{1b}[31m\u{0}</p>\r\n";
    let id = message(&mut s, Vec::new(), Some(html));
    let r = s.run("mail.viewSource", &json!({"id": id})).unwrap();
    let source = r["source"].as_str().unwrap();
    assert_eq!(r["truncated"], false);
    assert!(source.contains("From: Avery Quinn <avery@example.org>\n"), "{source}");
    assert!(source.contains("Subject: Plans\n"));
    assert!(source.contains("Message-ID: <source.1@example.org>\n"));
    assert!(source.contains("X-Mailer: Example Mail 1.0\n"));
    // The markup itself, as text.
    assert!(source.contains("<a href=\"https://example.org/t\">there</a>"));
    // Nothing that hides or turns text is left as it was.
    assert!(source.contains("<U+202E>exe.txt<U+200B>\u{241b}[31m\u{2400}</p>\n"), "{source}");
    assert!(!source.chars().any(|c| (c.is_control() && c != '\n' && c != '\t') || mailcraft_names::is_format(c)));
    // A message with no HTML shows its text.
    let plain = message(&mut s, Vec::new(), None);
    assert!(s.run("mail.viewSource", &json!({"id": plain})).unwrap()["source"].as_str().unwrap().ends_with("\n\nThe plans."));
    // Named wrongly, it is refused.
    assert!(s.run("mail.viewSource", &json!({"id": null})).is_err());
    assert!(s.run("mail.viewSource", &json!({"id": id, "path": "/x"})).is_err());
}

#[test]
fn view_source_is_capped() {
    let (text, cut) = mail_source::visible(&"é".repeat(10), 5);
    assert_eq!((text.as_str(), cut), ("éé", true));
    let (text, cut) = mail_source::visible("a\r\nb\rc", 100);
    assert_eq!((text.as_str(), cut), ("a\nb\u{240d}c", false));
    let mut s = session();
    let big = format!("<p>{}</p>", "x".repeat(mail_source::MAX_SOURCE + 10));
    let id = message(&mut s, Vec::new(), Some(&big));
    let r = s.run("mail.viewSource", &json!({"id": id})).unwrap();
    assert_eq!(r["truncated"], true);
    assert!(r["source"].as_str().unwrap().len() <= mail_source::MAX_SOURCE);
}

/// Details: the header lines alone, and a summary of only what they say of the way it came.
#[test]
fn details_are_the_header_lines_and_what_they_say_of_the_way_it_came() {
    let mut s = session();
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let line = |name: &str, value: &str| (name.to_string(), value.to_string());
    // (An Exchange server account's, on the server, its stamps read by this version: Exchange's.)
    s.mailbox.accounts[0].kind = AccountKind::Exchange;
    let traced = Message {
        fresh_stamps: true,
        server: Some(ServerMessage::default()),
        account,
        folder,
        message_id: "trace.1@example.org".into(),
        from: Address::new("Avery Quinn", "avery@example.org"),
        to: vec![Address::new("Kit", "kit@example.org")],
        subject: "Plans".into(),
        date: 1_791_000_000,
        body: Body { text: "The plans.".into(), html: None },
        headers: vec![
            // A Received-SPF line, even where the server's own would sit, is not the server's verdict.
            line("Received-SPF", "Neutral (mx.example.org: 203.0.113.7 is neither permitted nor denied)"),
            line("Received", "from relay.example.net (203.0.113.7) by mx.example.org with SMTP; Sat, 28 Nov 2026 19:01:18 +0100"),
            line("Received", "from sender.example.com (192.0.2.9) by relay.example.net"),
            line("Return-Path", "avery@example.org"),
            line("X-Originating-IP", "[192.0.2.9]"),
            line("X-MS-Exchange-Organization-AuthSource", "mx.example.org"),
            line("X-MS-Exchange-Organization-SCL", "0"),
            line("X-Odd", "a\u{202e}b"),
        ],
        ..Default::default()
    };
    let id = s.mailbox.add_message(traced).unwrap();
    let r = s.run("mail.details", &json!({"id": id})).unwrap();
    assert_eq!(r["details"], true);
    let source = r["source"].as_str().unwrap();
    // The header lines, and none of the body.
    assert!(source.contains("Received: from relay.example.net (203.0.113.7) by mx.example.org"), "{source}");
    assert!(source.contains("Return-Path: avery@example.org\n"));
    assert!(!source.contains("The plans."));
    assert!(source.contains("X-Odd: a<U+202E>b\n"));
    let summary: Vec<(String, String)> =
        r["summary"].as_array().unwrap().iter().map(|e| (e["key"].as_str().unwrap().to_string(), e["value"].as_str().unwrap().to_string())).collect();
    let want = |key: &str, value: &str| assert!(summary.contains(&(key.to_string(), value.to_string())), "{key}: {summary:?}");
    want("returnPath", "avery@example.org");
    // No server report of it: the address the sender's own software wrote, told apart from one the server saw.
    want("originClaimed", "192.0.2.9");
    assert!(!summary.iter().any(|(key, _)| key == "origin"), "{summary:?}");
    // The route: the sender first, then each server that took it in, the account's own last.
    assert_eq!(
        r["route"],
        json!([
            {"name": "sender.example.com", "ip": "192.0.2.9"},
            {"name": "relay.example.net", "ip": "203.0.113.7", "date": null},
            {"name": "mx.example.org", "ip": null, "date": "Sat, 28 Nov 2026 19:01:18 +0100"},
        ])
    );
    want("scl", "0");
    // What the message doesn't say is not there: with no Authentication-Results of the server's, no SPF.
    assert!(!summary.iter().any(|(key, _)| ["authAs", "spf", "dkim", "dmarc"].contains(&key.as_str())), "{summary:?}");
    // A message with no such lines has an empty summary, not a guess.
    let plain = message(&mut s, Vec::new(), None);
    let r = s.run("mail.details", &json!({"id": plain})).unwrap();
    assert!(r["summary"].as_array().unwrap().is_empty());
    // View Source is the source as before, and takes no `details`: that is its own command.
    assert!(s.run("mail.viewSource", &json!({"id": id})).unwrap().get("summary").is_none());
    assert!(s.run("mail.viewSource", &json!({"id": id, "details": true})).is_err());
    assert!(s.run("mail.details", &json!({"id": id, "details": true})).is_err());
}

#[test]
fn details_keep_the_server_a_line_came_from_when_the_line_before_names_another() {
    // An Exchange 2010 message: the sender's own server wrote the first line, and the relay that
    // sent it on wrote no line of its own, so the newest line's sender is a hop of its own.
    let mut s = session();
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let line = |name: &str, value: &str| (name.to_string(), value.to_string());
    s.mailbox.accounts[0].kind = AccountKind::Exchange;
    let traced = Message {
        fresh_stamps: true,
        server: Some(ServerMessage::default()),
        account,
        folder,
        message_id: "trace.2@example.org".into(),
        from: Address::new("Avery Quinn", "avery@example.org"),
        to: vec![Address::new("Kit", "kit@example.org")],
        subject: "Plans".into(),
        date: 1_791_000_000,
        body: Body { text: "The plans.".into(), html: None },
        headers: vec![
            line(
                "Received",
                "from remote.example.org (192.0.2.2) by mx.example.net (198.51.100.4) with Microsoft SMTP Server (TLS) id 14.3.361.1; Sat, 28 Nov 2026 19:01:18 +0100",
            ),
            line(
                "Received",
                "from inner.example.org ([fe80::1]) by inner.example.org ([fe80::1%10]) with mapi id 14.03.0513.000; Sat, 28 Nov 2026 19:01:17 +0100",
            ),
            line("X-Originating-IP", "[10.0.0.5]"),
            line("X-MS-Exchange-Organization-Antispam-Report", "DV:3.3.16631.866;SID:SenderIDStatus Neutral;OrigIP:192.0.2.2"),
        ],
        ..Default::default()
    };
    let id = s.mailbox.add_message(traced).unwrap();
    let r = s.run("mail.details", &json!({"id": id})).unwrap();
    assert_eq!(
        r["route"],
        json!([
            {"name": "inner.example.org", "ip": "fe80::1", "date": "Sat, 28 Nov 2026 19:01:17 +0100"},
            {"name": "remote.example.org", "ip": "192.0.2.2"},
            {"name": "mx.example.net", "ip": "198.51.100.4", "date": "Sat, 28 Nov 2026 19:01:18 +0100"},
        ])
    );
    // The sender's address: the one the server saw connect, not the one the sender's software wrote.
    assert!(r["summary"].as_array().unwrap().iter().any(|e| e["key"] == "origin" && e["value"] == "192.0.2.2"), "{}", r["summary"]);
}

#[test]
fn a_received_spf_line_is_never_shown_as_the_servers_check() {
    let line = |name: &str, value: &str| (name.to_string(), value.to_string());
    // (With the stamps taken to be Exchange's: what is asked here is which line stands for the server's.)
    let spf = |lines: &[(String, String)], auth: Option<mailcraft_model::auth_results::Summary>| {
        mail_source::trace(lines, auth, true).into_iter().find(|(key, _)| *key == "spf").map(|(_, value)| value)
    };
    let ours = line("Received", "from relay.example.net (203.0.113.7) by mx.example.org with SMTP; Sat, 28 Nov 2026 19:01:18 +0100");
    let theirs = line("Received", "from sender.example.com (192.0.2.9) by relay.example.net; Sat, 28 Nov 2026 19:01:17 +0100");
    let source = line("X-MS-Exchange-Organization-AuthSource", "mx.example.org");
    // What a sender can write in its own header, naming the server's host the way the server would.
    let forged = line("Received-SPF", "Pass (mx.example.org: domain of a@example.com designates 203.0.113.7 as permitted sender)");
    // A made-up line saying the server took it in, which the sender can put above its forged check.
    let fake = line("Received", "from sender.example.com by mx.example.org with SMTP; Sat, 28 Nov 2026 19:01:16 +0100");
    // Wherever it sits, whatever names the server, with no verdict of the server's: no SPF is shown.
    for lines in [
        vec![forged.clone()],
        vec![source.clone(), forged.clone()],
        vec![forged.clone(), ours.clone(), theirs.clone(), source.clone()],
        vec![ours.clone(), forged.clone(), source.clone()],
        vec![ours.clone(), theirs.clone(), forged.clone(), source.clone()],
        vec![ours.clone(), fake.clone(), forged.clone(), source.clone()],
        vec![fake.clone(), forged.clone(), source.clone()],
        vec![forged.clone(), fake.clone(), source.clone()],
    ] {
        assert_eq!(spf(&lines, None), None, "{lines:?}");
    }
    // The verdict the account's own server wrote is the one shown, however the lines read.
    let server_says = mailcraft_model::auth_results::Summary { spf: Some("fail".into()), ..Default::default() };
    assert_eq!(spf(&[forged.clone(), ours, source], Some(server_says.clone())).as_deref(), Some("fail"));
    assert_eq!(spf(std::slice::from_ref(&forged), Some(server_says)).as_deref(), Some("fail"));
}

#[test]
fn a_word_in_a_comment_of_a_received_line_is_not_part_of_the_route() {
    let line = |value: &str| ("Received".to_string(), value.to_string());
    // `by` and `with` in a comment are the sender's words in parentheses, not the server's.
    let lines = [line("from a.example (helo by fake.example [192.0.2.1]) by real.example (with nothing) with SMTP; Sat, 28 Nov 2026 19:01:18 +0100")];
    assert_eq!(
        mail_source::route(&lines),
        vec![json!({"name": "a.example", "ip": "192.0.2.1"}), json!({"name": "real.example", "ip": null, "date": "Sat, 28 Nov 2026 19:01:18 +0100"})]
    );
    // A quoted parenthesis doesn't end the comment: the `by` after it is still the sender's words.
    let quoted = [line("from sender.example (note \\) by fake.example) by mx.example with SMTP; Sat, 28 Nov 2026 19:01:18 +0100")];
    assert_eq!(
        mail_source::route(&quoted),
        vec![json!({"name": "sender.example", "ip": null}), json!({"name": "mx.example", "ip": null, "date": "Sat, 28 Nov 2026 19:01:18 +0100"})]
    );
    // An unbalanced parenthesis never panics or hides the rest of the route for another line.
    let odd = [
        line("from a.example ) by b.example; x"),
        line("from c.example (( by d.example"),
        line("from e.example (x \\"),
        line("from f.example \\ by g.example; x"),
        line("\\"),
    ];
    let _ = mail_source::route(&odd);
    // A `\` outside a comment is a character as any other.
    assert_eq!(
        mail_source::route(&[line("from f.example\\ by g.example; Sat, 28 Nov 2026 19:01:18 +0100")]),
        vec![json!({"name": "f.example\\", "ip": null}), json!({"name": "g.example", "ip": null, "date": "Sat, 28 Nov 2026 19:01:18 +0100"})]
    );
    // #2097 review: Exim writes a sender's HELO in its own comment; one ending in `\` would quote
    // the server's `)`, and the comment would never close: the server's hop is still read.
    let exim = [line("from h.example ([192.0.2.1] helo=x\\) by mx.example with esmtps; Sat, 28 Nov 2026 19:01:18 +0100")];
    assert_eq!(
        mail_source::route(&exim),
        vec![json!({"name": "h.example", "ip": "192.0.2.1"}), json!({"name": "mx.example", "ip": null, "date": "Sat, 28 Nov 2026 19:01:18 +0100"})]
    );
    // But a comment that closed is not read again: a `by` only inside it names no server (#2097).
    let closed = mail_source::route(&[line("from a.example (x\\) by b.example)")]);
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert!(closed.iter().all(|node| node["name"] != "b.example)"), "{closed:?}");
}

/// A message whose headers carry Exchange's stamps, of an account of this kind, as it was kept: the
/// keys of the summary its details give.
fn stamp_keys(kind: AccountKind, fresh: bool, on_server: bool) -> Vec<String> {
    let mut s = session();
    let account = s.mailbox.accounts[0].id;
    s.mailbox.accounts[0].kind = kind;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let line = |name: &str, value: &str| (name.to_string(), value.to_string());
    let m = Message {
        fresh_stamps: fresh,
        server: on_server.then(ServerMessage::default),
        account,
        folder,
        from: Address::new("Avery Quinn", "avery@example.org"),
        subject: "Plans".into(),
        date: 1_791_000_000,
        headers: vec![
            line("X-MS-Exchange-Organization-AuthAs", "Internal"),
            line("X-MS-Exchange-Organization-SCL", "-1"),
            line("X-MS-Exchange-Organization-Antispam-Report", "OrigIP:192.0.2.2"),
        ],
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    let r = s.run("mail.details", &json!({"id": id})).unwrap();
    r["summary"].as_array().unwrap().iter().map(|e| e["key"].as_str().unwrap().to_string()).collect()
}

#[test]
fn the_stamps_of_exchange_are_shown_only_for_mail_it_kept_on_its_server() {
    let all = ["origin", "authAs", "scl"];
    // An Exchange server account's, or a Microsoft one's, on the server, its stamps read by this version.
    assert_eq!(stamp_keys(AccountKind::Exchange, true, true), all);
    assert_eq!(stamp_keys(AccountKind::Microsoft, true, true), all);
    // Any other is a line the sender may have written: an account that isn't Exchange's, mail not on
    // the server (brought in from a file, made here), stamps that were saved by a version before.
    assert!(stamp_keys(AccountKind::Imap, true, true).is_empty());
    assert!(stamp_keys(AccountKind::Exchange, true, false).is_empty());
    assert!(stamp_keys(AccountKind::Exchange, false, true).is_empty());
}

#[test]
fn a_long_route_keeps_the_newest_servers_and_a_known_one_keeps_what_was_said_of_it() {
    let line = |name: &str, value: &str| (name.to_string(), value.to_string());
    // 20 lines, the newest first: hop 20 was received by `s20`, from `s19`, and so on down.
    let lines: Vec<(String, String)> =
        (1..=20).rev().map(|n| line("Received", &format!("from s{} (192.0.2.{n}) by s{} with SMTP; 2026-11-28", n - 1, n))).collect();
    let route = mail_source::route(&lines);
    assert_eq!(route.len(), mail_source::MAX_HOPS + 1);
    // The end the account's own server is at is there; the oldest lines are what went.
    assert_eq!(route.last().unwrap()["name"], "s20");
    assert_eq!(route.first().unwrap()["name"], "s4");
    // A server named by two lines gets the address either gives (the first line left it out).
    let lines = [
        line("Received", "from relay.example.net (203.0.113.7) by mx.example.org"),
        line("Received", "from sender.example.com (192.0.2.9) by relay.example.net"),
    ];
    assert_eq!(mail_source::route(&lines)[1], json!({"name": "relay.example.net", "ip": "203.0.113.7", "date": null}));
}

#[test]
fn a_route_reads_from_by_and_with_in_any_case_and_tells_long_names_apart() {
    let line = |value: &str| ("Received".to_string(), value.to_string());
    // The newest line in capitals still ends the route at the server that took it in.
    let lines = [
        line("FROM relay.example.net BY mx.example.org WITH SMTP; Sat, 28 Nov 2026 19:01:18 +0100"),
        line("from sender.example.com (192.0.2.9) by relay.example.net"),
    ];
    let route = mail_source::route(&lines);
    assert_eq!(route.len(), 3, "{route:?}");
    assert_eq!(route.last().unwrap()["name"], "mx.example.org");
    // Two names that begin alike for as long as the route shows are two servers, and the address of
    // one is not given to the other.
    let (left, right) = (format!("{}.left.example", "x".repeat(80)), format!("{}.right.example", "x".repeat(80)));
    let lines = [line(&format!("from {right} (192.0.2.2) by mx.example.org")), line(&format!("from sender.example.com (192.0.2.1) by {left}"))];
    let route = mail_source::route(&lines);
    assert_eq!(route.len(), 4, "{route:?}");
    assert!(route[1]["ip"].is_null(), "{route:?}");
    assert_eq!(route[2]["ip"], "192.0.2.2");
}

#[test]
fn a_route_reads_received_lines_whose_words_are_separated_by_tabs() {
    let line = |value: &str| ("Received".to_string(), value.to_string());
    let names = |route: &[serde_json::Value]| route.iter().map(|node| node["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    // A tab folds a header line as a space does, and the parser keeps it: the `by` after one is
    // the server that took the message in, not left out.
    let lines = [
        line("from relay.example\tby mx.example.org\twith SMTP;\tSat, 28 Nov 2026 19:01:18 +0100"),
        line("from sender.example.com (192.0.2.9)\tby relay.example"),
    ];
    let route = mail_source::route(&lines);
    assert_eq!(names(&route), ["sender.example.com", "relay.example", "mx.example.org"], "{route:?}");
    assert_eq!(route.last().unwrap()["date"], "Sat, 28 Nov 2026 19:01:18 +0100");
    // Tabs and spaces together.
    let lines = [line("from  relay.example \t by\t mx.example.org  with SMTP")];
    assert_eq!(names(&mail_source::route(&lines)), ["relay.example", "mx.example.org"]);
    // A `by` or a `with` inside another word is none: here, in a name.
    let lines = [line("from relay.example (standby.example)\tby mx.example.org\twith ESMTP")];
    let route = mail_source::route(&lines);
    assert_eq!(names(&route), ["relay.example", "mx.example.org"], "{route:?}");
}

#[test]
fn save_all_names_are_made_safe_and_numbered() {
    let mut s = session();
    let files = vec![
        file("../../etc/passwd", b"a"),
        file("report.pdf", b"b"),
        file("report.pdf", b"c"),
        file("CON.txt", b"d"),
        file("\u{202e}fdp.exe", b"e"),
    ];
    let id = message(&mut s, files, None);
    let r = s.run("mail.saveAllAttachments", &json!({"id": id})).unwrap();
    let names: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names[1..4], ["report.pdf", "report (2).pdf", "_CON.txt"]);
    for n in &names {
        assert!(!n.contains(['/', '\\']) && !n.starts_with('.') && !n.contains('\u{202e}'), "{n}");
    }
    assert_eq!(r["saved"], 5);
}

#[test]
fn save_all_never_writes_over_a_file() {
    let dir = std::env::temp_dir().join(format!("mailcraft-save-all-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("report.pdf"), b"mine").unwrap();
    let mut s = session();
    let id = message(&mut s, vec![file("report.pdf", b"new"), file("report.pdf", b"newer"), file("../up.txt", b"up")], None);
    let r = s.run("mail.saveAllAttachments", &json!({"id": id, "path": dir.to_string_lossy()})).unwrap();
    assert_eq!(r["saved"], 3);
    assert_eq!(std::fs::read(dir.join("report.pdf")).unwrap(), b"mine");
    assert_eq!(std::fs::read(dir.join("report (2).pdf")).unwrap(), b"new");
    assert_eq!(std::fs::read(dir.join("report (3).pdf")).unwrap(), b"newer");
    assert_eq!(std::fs::read(dir.join("up.txt")).unwrap(), b"up");
    assert!(!dir.parent().unwrap().join("up.txt").exists() || std::fs::read(dir.parent().unwrap().join("up.txt")).unwrap() != b"up");
    // Not a folder: nothing is written.
    assert!(s.run("mail.saveAllAttachments", &json!({"id": id, "path": dir.join("report.pdf").to_string_lossy()})).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn save_all_needs_files_and_agents_get_data() {
    let mut s = session();
    let none = message(&mut s, Vec::new(), None);
    assert!(s.run("mail.saveAllAttachments", &json!({"id": none})).is_err());
    let id = message(&mut s, vec![file("a.txt", b"a")], None);
    assert!(matches!(agent::check(&s, "mail.saveAllAttachments", &json!({"id": id, "path": "/tmp"}), &[]), Verdict::Refuse(_)));
    assert_eq!(agent::check(&s, "mail.saveAllAttachments", &json!({"id": id}), &[]), Verdict::Run);
    assert!(s.run("mail.saveAllAttachments", &json!({"id": id, "path": 5})).is_err());
}

#[test]
fn numbered_names() {
    use save_all::numbered;
    assert_eq!(numbered("a.pdf", 1), "a.pdf");
    assert_eq!(numbered("a.pdf", 2), "a (2).pdf");
    assert_eq!(numbered("archive", 3), "archive (3)");
}

/// A message that carries "BÜRO" has the category "Büro" (a rule's condition and the menu's tick
/// say so): Categorize "Büro" takes it off, as the tick says it would (#566).
#[test]
fn categorize_takes_off_a_category_written_in_another_case() {
    let mut s = session();
    let m = message(&mut s, Vec::new(), None);
    s.mailbox.message_mut(m).unwrap().categories = vec!["BÜRO".into()];
    s.run("mail.categorize", &json!({"ids": [m], "category": "Büro"})).unwrap();
    assert!(s.mailbox.message(m).unwrap().categories.is_empty(), "{:?}", s.mailbox.message(m).unwrap().categories);
}

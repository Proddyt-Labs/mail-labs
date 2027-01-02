// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail to keep offline at a synchronisation (#653): mail that arrived before the window comes
//! down as its header and the start of its text, without `\Seen`; everything newer, and Drafts,
//! whole.

use mailcraft_model::sync::{FolderState, SyncRequest};
use mailcraft_model::{Account, AccountKind, FolderKind, Message, Security, Server};

use super::{START_BYTES, internal_date};
use crate::fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};

const PASSWORD: &str = "hunter2";
const OLD: &str = " 1-Jul-2003 09:52:37 +0000";
const NEW: &str = "15-Oct-2026 09:52:37 +0000";

fn eml(subject: &str, text: &str) -> Vec<u8> {
    format!("From: Bob <bob@example.org>\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\nContent-Type: text/plain\r\n\r\n{text}\r\n")
        .into_bytes()
}

fn message(uid: u32, flags: &str, arrived: &str, body: Vec<u8>) -> FakeMessage {
    FakeMessage { uid, flags: flags.into(), internal_date: arrived.into(), body, claimed_size: None }
}

fn mailbox(raw: &str, flags: &str, messages: Vec<FakeMessage>) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity: 11, messages, refuse_open: false, next_uid: 0 }
}

fn long_text() -> String {
    "Words of a long letter. ".repeat(2_000)
}

fn server() -> FakeImap {
    let mixed = format!(
        "From: Bob <bob@example.org>\r\nSubject: With a file\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n{}\r\n--b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"a.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--b--\r\n",
        "See the file.",
        "QUJD".repeat(10_000)
    );
    // A header longer than the start that is fetched (Gmail's Received and ARC lines).
    let long_header =
        format!("{}From: Bob <bob@example.org>\r\nSubject: Long header\r\n\r\nShort text.\r\n", "Received: from relay.example.org\r\n".repeat(700));
    Fake::imap(ImapWorld {
        user: "ada".into(),
        password: PASSWORD.into(),
        mailboxes: vec![
            mailbox(
                "INBOX",
                "\\HasNoChildren",
                vec![
                    message(1, "", OLD, eml("Old", &long_text())),
                    message(2, "", NEW, eml("New", &long_text())),
                    message(3, "", OLD, eml("Old and short", "Short.")),
                    message(4, "\\Draft", OLD, eml("Old draft", &long_text())),
                    message(5, "", OLD, mixed.into_bytes()),
                    message(6, "", OLD, long_header.into_bytes()),
                    FakeMessage { claimed_size: Some(200 * 1024 * 1024), ..message(7, "", OLD, eml("Old and huge", "Big.")) },
                ],
            ),
            mailbox("Drafts", "\\HasNoChildren \\Drafts", vec![message(1, "\\Seen", OLD, eml("Draft", &long_text()))]),
        ],
        ..Default::default()
    })
}

fn request(imap: &FakeImap, keep_since: Option<i64>) -> SyncRequest {
    let account = Account {
        id: 7,
        email: "ada@example.org".into(),
        kind: AccountKind::Imap,
        username: "ada".into(),
        incoming: Some(Server { host: "127.0.0.1".into(), port: imap.port, security: Security::None }),
        ..Default::default()
    };
    let folders = FolderKind::STANDARD.iter().zip(100..).map(|(kind, id)| FolderState { id, kind: *kind, ..Default::default() }).collect();
    SyncRequest { account, password: PASSWORD.into(), folders, keep_since, ..Default::default() }
}

fn by_subject<'a>(messages: &'a [Message], subject: &str) -> &'a Message {
    messages.iter().find(|m| m.subject == subject).unwrap_or_else(|| panic!("no {subject}"))
}

#[test]
fn mail_older_than_the_window_comes_as_its_header_and_start() {
    let imap = server();
    let since = internal_date(NEW).unwrap() - 365 * 86_400;
    let result = crate::sync(&request(&imap, Some(since)));
    assert_eq!(result.errors, Vec::<String>::new());
    let inbox = result.folders.iter().find(|f| f.remote == "INBOX").unwrap();
    assert_eq!(inbox.new.len(), 7);
    // Too large to take, however old: the header and the note, as before; it is never fetched
    // whole when opened either.
    let huge = by_subject(&inbox.new, "Old and huge");
    assert!(!huge.unfetched && huge.not_downloaded == 200 * 1024 * 1024);
    let old = by_subject(&inbox.new, "Old");
    assert!(old.unfetched, "older than the window");
    assert!(old.body.text.starts_with("Words of a long letter.") && old.body.text.len() < START_BYTES as usize, "{}", old.body.text.len());
    assert_eq!((old.uid, old.received), (1, internal_date(OLD).unwrap()));
    // Newer: whole. Short enough to have come whole in its start: whole too.
    let new = by_subject(&inbox.new, "New");
    assert!(!new.unfetched && new.body.text.len() > 40_000);
    assert!(!by_subject(&inbox.new, "Old and short").unfetched);
    // A draft, in whatever folder: whole.
    assert!(!by_subject(&inbox.new, "Old draft").unfetched);
    let drafts = result.folders.iter().find(|f| f.remote == "Drafts").unwrap();
    assert!(!drafts.new[0].unfetched && drafts.new[0].body.text.len() > 40_000);
    // A message with files says so, and they stay on the server.
    let mixed = by_subject(&inbox.new, "With a file");
    assert!(mixed.unfetched && mixed.attachments_on_server);
    // A header longer than the start: the header alone, with all its fields.
    let long = by_subject(&inbox.new, "Long header");
    assert!(long.unfetched && long.from.email == "bob@example.org");
    let world = imap.world();
    assert!(world.log.iter().any(|line| line.contains("UID FETCH 1 (UID FLAGS INTERNALDATE BODY.PEEK[]<0.16384>)")), "{:?}", world.log);
    assert!(world.log.iter().any(|line| line.contains("UID FETCH 6 (UID FLAGS INTERNALDATE BODY.PEEK[HEADER])")));
    assert!(world.log.iter().any(|line| line.contains("UID FETCH 2 (UID FLAGS INTERNALDATE BODY.PEEK[])")));
    // Nothing on the server changes: no message is marked as read.
    assert!(!world.log.iter().any(|line| line.contains("STORE") || line.contains("SELECT")));
    assert!(world.mailboxes[0].messages.iter().all(|m| !m.has("\\Seen")));
}

/// The starts of old mail are asked for in groups too: a mailbox that is mostly old mail took a
/// command a message, more than some servers answer in a minute.
#[test]
fn the_starts_of_old_mail_are_asked_for_in_groups() {
    let long_header = format!("{}From: Bob <bob@example.org>\r\nSubject: m60\r\n\r\nShort.\r\n", "Received: from relay.example.org\r\n".repeat(700));
    let mut messages: Vec<FakeMessage> = (1..=120).map(|uid| message(uid, "", OLD, eml(&format!("m{uid}"), &long_text()))).collect();
    messages[59].body = long_header.into_bytes();
    messages[29].internal_date = NEW.into();
    messages[89].claimed_size = Some(200 * 1024 * 1024);
    messages.push(message(121, "\\Seen", NEW, eml("m121", "Newest.")));
    let imap = Fake::imap(ImapWorld {
        user: "ada".into(),
        password: PASSWORD.into(),
        mailboxes: vec![mailbox("INBOX", "\\HasNoChildren", messages)],
        ..Default::default()
    });
    let since = internal_date(NEW).unwrap() - 365 * 86_400;
    let result = crate::sync(&request(&imap, Some(since)));
    assert_eq!(result.errors, Vec::<String>::new());
    let inbox: Vec<&Message> = result.folders.iter().filter(|f| f.remote == "INBOX").flat_map(|f| &f.new).collect();
    let mut uids: Vec<u32> = inbox.iter().map(|m| m.uid).collect();
    uids.sort_unstable();
    assert_eq!(uids, (1..=121).collect::<Vec<_>>());
    for m in &inbox {
        assert_eq!(m.subject, format!("m{}", m.uid));
        match m.uid {
            30 => assert!(!m.unfetched && m.body.text.len() > 40_000, "newer than the window: whole"),
            60 => assert!(m.unfetched && m.from.email == "bob@example.org" && m.body.text.is_empty(), "the header alone: {}", m.body.text),
            90 => assert!(!m.unfetched && m.not_downloaded > 0),
            121 => assert!(!m.unfetched && m.read),
            uid => assert!(m.unfetched && m.body.text.starts_with("Words of a long letter.") && m.body.text.len() < START_BYTES as usize, "{uid}"),
        }
    }
    let world = imap.world();
    let bodies = world.log.iter().filter(|line| line.contains("BODY.PEEK")).count();
    assert!(bodies <= 12, "{bodies} commands for 121 messages");
    assert!(world.mailboxes[0].messages.iter().all(|m| m.uid == 121 || !m.has("\\Seen")));
}

#[test]
fn without_a_window_everything_comes_whole() {
    let imap = server();
    let result = crate::sync(&request(&imap, None));
    let inbox = result.folders.iter().find(|f| f.remote == "INBOX").unwrap();
    assert!(inbox.new.iter().all(|m| !m.unfetched));
    assert!(!imap.world().log.iter().any(|line| line.contains("<0.") || line.contains("INTERNALDATE)")));
}

#[test]
fn a_size_said_too_small_does_not_make_a_cut_message_whole() {
    // Exchange says a guess for a message's size, and other servers can say too little: a
    // message of 48,000 bytes said to be 10,000.
    let text = "Words of a long letter. ".repeat(2_000);
    let body = eml("Said small", &text);
    assert!(body.len() > 48_000);
    let short = eml("Short and said large", "Short.");
    let imap = Fake::imap(ImapWorld {
        user: "ada".into(),
        password: PASSWORD.into(),
        mailboxes: vec![mailbox(
            "INBOX",
            "\\HasNoChildren",
            vec![
                FakeMessage { claimed_size: Some(10_000), ..message(1, "", OLD, body) },
                FakeMessage { claimed_size: Some(60_000), ..message(2, "", OLD, short) },
            ],
        )],
        ..Default::default()
    });
    let since = internal_date(NEW).unwrap() - 365 * 86_400;
    let result = crate::sync(&request(&imap, Some(since)));
    assert_eq!(result.errors, Vec::<String>::new());
    let inbox = result.folders.iter().find(|f| f.remote == "INBOX").unwrap();
    let cut = by_subject(&inbox.new, "Said small");
    assert!(cut.unfetched, "only its start came: {}", cut.body.text.len());
    assert!(cut.body.text.len() < START_BYTES as usize);
    // A short one that came whole, and said to be small: whole. Said to be large, a short reply
    // isn't taken for the whole message: it errs towards a preview, fetched when opened.
    assert!(by_subject(&inbox.new, "Short and said large").unfetched);
}

#[test]
fn the_start_of_a_protected_message_is_no_original_of_it() {
    // An S/MIME message (#30) older than the window: its start alone is not the bytes it came
    // as, which come with the whole message when it is opened. One short enough to have come
    // whole in its start keeps them.
    let smime = |subject: &str, lines: usize| {
        let data = "MIIBAgYJKoZIhvcNAQcDoIIB8zCCAe8CAQAxggGqMIIBpgIBADCBjTCBhzELMAkGA1UE\r\n".repeat(lines);
        format!(
            "From: Bob <bob@example.org>\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\nMIME-Version: 1.0\r\n\
             Content-Type: application/pkcs7-mime; smime-type=enveloped-data; name=\"smime.p7m\"\r\n\
             Content-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"smime.p7m\"\r\n\r\n{data}"
        )
        .into_bytes()
    };
    let imap = Fake::imap(ImapWorld {
        user: "ada".into(),
        password: PASSWORD.into(),
        mailboxes: vec![mailbox(
            "INBOX",
            "\\HasNoChildren",
            vec![message(1, "", OLD, smime("Sealed long", 1_000)), message(2, "", OLD, smime("Sealed short", 4))],
        )],
        ..Default::default()
    });
    let since = internal_date(NEW).unwrap() - 365 * 86_400;
    let result = crate::sync(&request(&imap, Some(since)));
    assert_eq!(result.errors, Vec::<String>::new());
    let inbox = result.folders.iter().find(|f| f.remote == "INBOX").unwrap();
    let long = by_subject(&inbox.new, "Sealed long");
    assert!(long.unfetched && long.original.is_none());
    let short = by_subject(&inbox.new, "Sealed short");
    assert!(!short.unfetched && short.original.is_some());
}

#[test]
fn a_group_of_whole_messages_stops_at_each_old_one() {
    // Old mail with a higher UID than new mail: 1 and 6 old, 2–5 and 7–11 new.
    let messages = (1..=11)
        .map(|uid| match uid {
            1 | 6 => message(uid, "", OLD, eml(&format!("Old {uid}"), &long_text())),
            _ => message(uid, "", NEW, eml(&format!("New {uid}"), "Short.")),
        })
        .collect();
    let imap = Fake::imap(ImapWorld {
        user: "ada".into(),
        password: PASSWORD.into(),
        mailboxes: vec![mailbox("INBOX", "\\HasNoChildren", messages)],
        ..Default::default()
    });
    let since = internal_date(NEW).unwrap() - 365 * 86_400;
    let result = crate::sync(&request(&imap, Some(since)));
    assert_eq!(result.errors, Vec::<String>::new());
    let inbox = result.folders.iter().find(|f| f.remote == "INBOX").unwrap();
    assert_eq!(inbox.new.len(), 11);
    for m in &inbox.new {
        assert_eq!(m.unfetched, m.uid == 1 || m.uid == 6, "{}", m.uid);
    }
    let log = imap.world().log.clone();
    for uid in [1, 6] {
        assert!(log.iter().any(|line| line.contains(&format!("UID FETCH {uid} (UID FLAGS INTERNALDATE BODY.PEEK[]<0.16384>)"))), "{log:?}");
    }
    // The whole messages came in groups, and no group holds an old one.
    let groups: Vec<&str> = log
        .iter()
        .filter(|line| line.contains("BODY.PEEK[])"))
        .filter_map(|line| line.split("UID FETCH ").nth(1)?.split(' ').next())
        .filter(|set| set.contains([':', ',']))
        .collect();
    assert_eq!(groups, ["7:10", "2:5"], "{log:?}");
    let holds = |set: &str, uid: u32| {
        set.split(',').any(|range| {
            let (low, high) = range.split_once(':').unwrap_or((range, range));
            (low.parse().unwrap()..=high.parse().unwrap()).contains(&uid)
        })
    };
    assert!(groups.iter().all(|set| !holds(set, 1) && !holds(set, 6)));
}

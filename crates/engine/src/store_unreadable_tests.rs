// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a message says in place of a text that can't be read here ([`UNAVAILABLE`]) is never the
//! message: with its text, its HTML, a file or the bytes it is kept as missing from the content
//! folder, it isn't sent, goes over nothing on a server, isn't opened to be written again and isn't
//! exported. It names its content still, so that a folder that comes back makes it whole again.

use mailcraft_model::sync::{SendUp, ServerDraft, ServerMessage};
use mailcraft_model::{AccountKind, FolderKind, Original};

use super::*;
use crate::cmd::graph_send::{KEPT_ENCRYPTED_HELD, UNREADABLE_COPY_HELD, UNREADABLE_HELD};

const KINDS: [AccountKind; 4] = [AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap];

/// Which part of the message is missing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gone {
    Text,
    Html,
    File,
}
const PARTS: [Gone; 3] = [Gone::Text, Gone::Html, Gone::File];

/// A message with a part of every kind, each large enough for a content file of its own.
fn letter() -> Message {
    Message {
        subject: "Quarter".into(),
        from: Address::new("Avery Quinn", "avery@example.org"),
        to: vec![Address::new("Ada Aldrin", "ada@example.org")],
        date: 1_700_000_500,
        body: mailcraft_model::Body { text: long_text(901), html: Some(format!("<p>{}</p>", long_text(902))) },
        attachments: vec![Attachment::new("figures.bin", "application/octet-stream", noise(903, 6_000))],
        ..Default::default()
    }
}

/// A session on a mailbox whose account is of `kind`, with [`letter`] as `change` makes it in the
/// folder of kind `folder`, saved in `tmp` and opened again with the content files of `gone`
/// removed: `noticed` while opening, or not looked for yet. The account, the message, and the
/// files taken away.
fn with_gone(tmp: &Temp, kind: AccountKind, folder: FolderKind, gone: &[Vec<u8>], noticed: bool, change: impl Fn(&mut Message)) -> (Session, Id, Id) {
    let path = tmp.file();
    let mut mb = mailbox(2);
    let account = mb.accounts[0].id;
    mb.account_mut(account).unwrap().kind = kind;
    let mut m = letter();
    m.folder = mb.folder_of_kind(account, folder).unwrap();
    change(&mut m);
    let id = mb.add_message(m).unwrap();
    save(&path, &mb).unwrap();
    clear_cache();
    for bytes in gone {
        fs::remove_file(blob_file(&path, bytes)).unwrap();
    }
    *lock(&shared(&path).state) = State::default();
    let launch = if noticed { Launch::default() } else { Launch { checks_later: true, rows: Some(0) } };
    let mut s = Session::new(open_as(&path, &OpenProgress::default(), launch).unwrap().mailbox);
    s.path = Some(path);
    (s, account, id)
}

fn bytes_of(gone: Gone) -> Vec<u8> {
    let m = letter();
    match gone {
        Gone::Text => m.body.text.into_bytes(),
        Gone::Html => m.body.html.unwrap().into_bytes(),
        Gone::File => m.attachments[0].data.to_vec(),
    }
}

/// The content file of `bytes` is back in its folder.
fn put_back(s: &Session, bytes: &[u8]) {
    let file = blob_file(s.path.as_deref().unwrap(), bytes);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, bytes).unwrap();
    clear_cache();
}

/// What the next run of `account` would send, whichever way it goes.
fn goes(s: &Session, account: Id) -> Vec<Message> {
    if s.mailbox.account(account).unwrap().kind == AccountKind::Imap {
        return crate::cmd::account::sync_request(s, account).unwrap().outbox;
    }
    let mime = |up: SendUp| *up.mime.expect("no draft of a server's here");
    crate::cmd::graph_send::sends(s, account).into_iter().map(mime).collect()
}

fn assert_whole(m: &Message, why: &str) {
    let was = letter();
    assert_eq!((&m.body.text, &m.body.html), (&was.body.text, &was.body.html), "{why}");
    assert_eq!(m.attachments[0].data, was.attachments[0].data, "{why}");
}

#[test]
fn a_message_that_cannot_be_read_whole_is_never_sent() {
    let mut went = Vec::new();
    for kind in KINDS {
        for gone in PARTS {
            for noticed in [true, false] {
                let tmp = Temp::new("unreadable-sent");
                let (s, a, _) = with_gone(&tmp, kind, FolderKind::Outbox, &[bytes_of(gone)], noticed, |_| ());
                if !goes(&s, a).is_empty() {
                    went.push(format!("{kind:?}, {gone:?}, noticed: {noticed}"));
                }
            }
        }
    }
    assert!(went.is_empty(), "sent all the same: {went:#?}");
}

#[test]
fn a_message_that_cannot_be_read_whole_is_held_and_goes_once_it_can() {
    for kind in KINDS {
        for gone in PARTS {
            for noticed in [true, false] {
                let why = format!("{kind:?}, {gone:?}, noticed: {noticed}");
                let tmp = Temp::new("unreadable-outbox");
                let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Outbox, &[bytes_of(gone)], noticed, |_| ());
                assert!(goes(&s, a).is_empty(), "{why}");
                // Held with why, said once; Send Again can't send it either.
                assert_eq!(s.send_hold_unanswered(a).as_deref(), Some(UNREADABLE_HELD), "{why}");
                assert_eq!(s.send_hold_unanswered(a), None, "{why}");
                assert_eq!(s.mailbox.message(id).unwrap().held, UNREADABLE_HELD, "{why}");
                assert!(s.run("mail.sendAgain", &json!({"id": id})).is_err(), "{why}");
                assert!(goes(&s, a).is_empty(), "{why}");
                // Its file is back: it goes, whole.
                put_back(&s, &bytes_of(gone));
                assert_eq!(s.send_hold_unanswered(a), None, "{why}");
                assert!(s.mailbox.message(id).unwrap().held.is_empty(), "{why}");
                let sent = goes(&s, a);
                assert_eq!(sent.len(), 1, "{why}");
                assert_whole(&sent[0], &why);
                // And reads as itself here, without opening the mailbox anew.
                s.load_for_display(id).unwrap();
                assert_eq!(s.mailbox.message(id).unwrap().body, letter().body, "{why}");
            }
        }
    }
}

#[test]
fn a_message_handed_to_a_server_already_is_not_let_go_again_by_its_file_coming_back() {
    let tmp = Temp::new("unreadable-sending");
    let (mut s, a, id) = with_gone(&tmp, AccountKind::Microsoft, FolderKind::Outbox, &[bytes_of(Gone::Text)], true, |m| m.sending = true);
    s.send_hold_unanswered(a);
    let held = s.mailbox.message(id).unwrap().held.clone();
    assert!(held != UNREADABLE_HELD && !held.is_empty(), "{held}");
    put_back(&s, &bytes_of(Gone::Text));
    s.send_hold_unanswered(a);
    assert_eq!(s.mailbox.message(id).unwrap().held, held);
    assert!(goes(&s, a).is_empty());
}

#[test]
fn a_draft_that_cannot_be_read_whole_goes_over_nothing_on_its_server() {
    let mut went = Vec::new();
    for kind in [AccountKind::Microsoft, AccountKind::Exchange] {
        for gone in PARTS {
            for noticed in [true, false] {
                let why = format!("{kind:?}, {gone:?}, noticed: {noticed}");
                let tmp = Temp::new("unreadable-draft");
                let (s, a, _) = with_gone(&tmp, kind, FolderKind::Drafts, &[bytes_of(gone)], noticed, |m| {
                    m.draft = true;
                    m.server = Some(ServerMessage { id: "D1".into(), folder: "F".into(), ..Default::default() });
                    m.server_draft = Some(ServerDraft { pending: true, marker: "marker".into(), ..Default::default() });
                });
                let (ups, waiting) = crate::cmd::graph_drafts::draft_changes(&s, a, 10);
                assert_eq!(waiting, 1, "{why}");
                if !ups.is_empty() {
                    went.push(why);
                    continue;
                }
                put_back(&s, &bytes_of(gone));
                let (ups, _) = crate::cmd::graph_drafts::draft_changes(&s, a, 10);
                assert_eq!(ups.len(), 1, "{why}");
                assert_eq!(ups[0].body, Some(mailcraft_model::sync::DraftBody::of(&letter())), "{why}");
            }
        }
    }
    assert!(went.is_empty(), "went up all the same: {went:#?}");
}

/// Drafts that can't be read, as many as go up at once, don't keep the next one from its turn.
#[test]
fn a_draft_that_cannot_be_read_takes_no_other_drafts_place() {
    let draft = |m: &mut Message| {
        m.draft = true;
        m.server_draft = Some(ServerDraft { pending: true, marker: "marker".into(), ..Default::default() });
    };
    for kind in [AccountKind::Microsoft, AccountKind::Exchange] {
        for noticed in [true, false] {
            let tmp = Temp::new("unreadable-draft-place");
            let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Drafts, &[bytes_of(Gone::Text)], noticed, draft);
            let mut next = Message { subject: "Next".into(), account: a, folder: s.mailbox.message(id).unwrap().folder, ..Default::default() };
            draft(&mut next);
            let next = s.mailbox.add_message(next).unwrap();
            assert!(next > id);
            let (ups, waiting) = crate::cmd::graph_drafts::draft_changes(&s, a, 1);
            assert_eq!((ups.iter().map(|up| up.message).collect::<Vec<_>>(), waiting), (vec![next], 2), "{kind:?}, noticed: {noticed}");
        }
    }
}

/// A mark left on a message that isn't in the Outbox any more is taken off in the same run, and
/// says nothing: what was held is still told.
#[test]
fn a_stray_mark_does_not_keep_the_owner_from_being_told() {
    let tmp = Temp::new("unreadable-stray");
    let (mut s, a, _) = with_gone(&tmp, AccountKind::Microsoft, FolderKind::Outbox, &[bytes_of(Gone::Text)], true, |_| ());
    let folder = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
    let stray = s.mailbox.add_message(Message { account: a, folder, sending: true, ..Default::default() }).unwrap();
    assert_eq!(s.send_hold_unanswered(a).as_deref(), Some(UNREADABLE_HELD));
    assert!(!s.mailbox.message(stray).unwrap().sending);
}

#[test]
fn a_message_that_cannot_be_read_whole_is_not_opened_to_be_written_again() {
    let mut opened = Vec::new();
    for (command, folder) in [("mail.editDraft", FolderKind::Drafts), ("mail.resend", FolderKind::Sent), ("mail.forward", FolderKind::Sent)] {
        for gone in PARTS {
            let why = format!("{command}, {gone:?}");
            let tmp = Temp::new("unreadable-again");
            let draft = folder == FolderKind::Drafts;
            let (mut s, _, id) = with_gone(&tmp, AccountKind::Imap, folder, &[bytes_of(gone)], true, |m| m.draft = draft);
            if s.run(command, &json!({"id": id})).is_ok() || s.compose.is_some() {
                opened.push(why);
                continue;
            }
            // Saved as it is, it names its content still: whole once the file is back.
            s.run("file.save", &json!({})).unwrap();
            put_back(&s, &bytes_of(gone));
            let again = whole(s.path.as_deref().unwrap());
            assert_whole(again.message(id).unwrap(), &why);
            s.run(command, &json!({"id": id})).unwrap();
            assert!(s.compose.is_some(), "{why}");
        }
    }
    assert!(opened.is_empty(), "opened all the same: {opened:#?}");
}

#[test]
fn a_message_that_cannot_be_read_whole_is_not_exported_as_what_it_says_instead() {
    for gone in PARTS {
        for noticed in [true, false] {
            let why = format!("{gone:?}, noticed: {noticed}");
            let tmp = Temp::new("unreadable-export");
            let (mut s, a, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Sent, &[bytes_of(gone)], noticed, |_| ());
            let folder = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
            assert!(s.run("file.exportMessage", &json!({"id": id})).is_err(), "{why}");
            let e = s.run("file.exportFolder", &json!({"id": folder})).unwrap_err().to_string();
            assert!(e.contains("can't be read on this computer: 1. The first is “Quarter”") && !e.contains("online"), "{why}: {e}");
            put_back(&s, &bytes_of(gone));
            let mbox = s.run("file.exportFolder", &json!({"id": folder})).unwrap();
            let all = mailcraft_mime_model::parse_mbox(&crate::cmd::base64_decode(mbox["data"].as_str().unwrap()).unwrap());
            assert_eq!(all[0].body.text.trim(), letter().body.text.trim(), "{why}");
        }
    }
}

/// In a copy of the mailbox the words are all there is of the text: they aren't exported, nor
/// attached, as the message either.
#[test]
fn a_copy_never_writes_out_what_a_message_says_in_place_of_its_text() {
    let tmp = Temp::new("unreadable-copy-written");
    let (mut s, a, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Sent, &[bytes_of(Gone::Text)], true, plain);
    let mut s = copied(&tmp, &mut s);
    let folder = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
    assert!(s.run("file.exportMessage", &json!({"id": id})).is_err());
    let e = s.run("file.exportFolder", &json!({"id": folder})).unwrap_err().to_string();
    assert!(e.contains("can't be read on this computer: 1. The first is “Quarter”"), "{e}");
    let e = s.run("mail.forwardAsAttachment", &json!({"id": id})).unwrap_err().to_string();
    assert!(e.contains("“Quarter” can't be read on this computer") && s.compose.is_none(), "{e}");
}

/// A copy of the whole mailbox is still made when a text is lost for good: it says so there, and
/// the mailbox names the file as before. One whose file came back is whole in it.
#[test]
fn a_copy_of_the_mailbox_has_the_text_once_its_file_is_back() {
    let tmp = Temp::new("unreadable-copy");
    let (mut s, _, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Inbox, &[bytes_of(Gone::Text)], true, |_| ());
    let copy = tmp.0.join("copy.mailcraft");
    let written = |s: &mut Session| {
        s.run("file.saveAs", &json!({"path": copy.to_string_lossy()})).unwrap();
        whole(&copy).message(id).unwrap().body.text.clone()
    };
    assert_eq!(written(&mut s), UNAVAILABLE);
    assert!(s.mailbox.message(id).unwrap().kept.as_ref().unwrap().text.is_some());
    put_back(&s, &bytes_of(Gone::Text));
    assert_eq!(written(&mut s), letter().body.text);
    assert_eq!(s.loaded_mailbox().unwrap().message(id).unwrap().body.text, letter().body.text);
}

/// ...also when nothing had looked for the text yet, and the copy is the first to miss it: what of
/// the message can be read is in it.
#[test]
fn a_copy_of_the_mailbox_is_made_when_it_is_the_first_to_miss_a_text() {
    for gone in [Gone::Text, Gone::Html] {
        for folder in [FolderKind::Inbox, FolderKind::Outbox] {
            let tmp = Temp::new("unreadable-copy-first");
            let (mut s, _, id) = with_gone(&tmp, AccountKind::Imap, folder, &[bytes_of(gone)], false, |_| ());
            assert!(!s.mailbox.message(id).unwrap().kept.as_ref().unwrap().failed, "not noticed yet");
            let copy = copied(&tmp, &mut s);
            let m = copy.mailbox.message(id).unwrap();
            let (text, html) = match gone {
                Gone::Text => (UNAVAILABLE.to_string(), letter().body.html),
                _ => (letter().body.text, None),
            };
            assert!(m.body.text == text && m.body.html == html, "{folder:?}");
            assert_eq!(m.attachments[0].data, letter().attachments[0].data);
            assert_eq!(!m.held.is_empty(), folder == FolderKind::Outbox, "{folder:?}");
        }
    }
}

/// File › Save As of `s`, opened again: what the copy's file keeps of the messages.
fn copied(tmp: &Temp, s: &mut Session) -> Session {
    let copy = tmp.0.join("copy.mailcraft");
    s.run("file.saveAs", &json!({"path": copy.to_string_lossy()})).unwrap();
    let mut s = Session::new(whole(&copy));
    s.path = Some(copy);
    s
}

/// No HTML beside the text: the text is all it says.
fn plain(m: &mut Message) {
    m.body.html = None;
}

#[test]
fn a_copy_never_sends_what_a_message_says_in_place_of_its_text() {
    let mut went = Vec::new();
    for kind in KINDS {
        for change in [plain as fn(&mut Message), |_| ()] {
            for ran in [true, false] {
                let tmp = Temp::new("unreadable-copy-sent");
                let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Outbox, &[bytes_of(Gone::Text)], true, change);
                let why = format!("{kind:?}, HTML: {}, held before: {ran}", s.mailbox.message(id).unwrap().body.html.is_some());
                if ran {
                    assert_eq!(s.send_hold_unanswered(a).as_deref(), Some(UNREADABLE_HELD), "{why}");
                }
                let mut s = copied(&tmp, &mut s);
                // What a version from before this goes by, and Send Again of every version.
                let m = s.mailbox.message(id).unwrap();
                let marked = m.held == UNREADABLE_COPY_HELD && m.only_a_part_here();
                s.send_hold_unanswered(a);
                let again = s.run("mail.sendAgain", &json!({"id": id})).is_ok();
                if !marked || again || !goes(&s, a).is_empty() {
                    went.push(format!("{why}: marked: {marked}, Send Again: {again}"));
                }
            }
        }
    }
    assert!(went.is_empty(), "sent all the same: {went:#?}");
}

/// A copy made by a version that marked nothing: its text alone says it.
#[test]
fn an_unmarked_copy_never_sends_it_either() {
    for kind in KINDS {
        let tmp = Temp::new("unreadable-copy-unmarked");
        let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Outbox, &[], true, plain);
        s.mailbox.message_mut(id).unwrap().body.text = UNAVAILABLE.into();
        assert!(goes(&s, a).is_empty(), "{kind:?}");
        assert_eq!(s.send_hold_unanswered(a).as_deref(), Some(UNREADABLE_HELD), "{kind:?}");
        assert!(s.run("mail.sendAgain", &json!({"id": id})).is_err(), "{kind:?}");
        assert!(goes(&s, a).is_empty(), "{kind:?}");
    }
}

#[test]
fn a_copys_draft_never_goes_up_as_what_it_says_in_place_of_its_text() {
    for kind in [AccountKind::Microsoft, AccountKind::Exchange] {
        let tmp = Temp::new("unreadable-copy-draft");
        let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Drafts, &[bytes_of(Gone::Text)], true, |m| {
            plain(m);
            m.draft = true;
            m.server = Some(ServerMessage { id: "D1".into(), folder: "F".into(), ..Default::default() });
            m.server_draft = Some(ServerDraft { pending: true, marker: "marker".into(), ..Default::default() });
        });
        let mut s = copied(&tmp, &mut s);
        let draft = s.mailbox.message(id).unwrap().server_draft.clone().unwrap();
        assert_eq!((draft.pending, draft.marker.as_str()), (false, "marker"), "{kind:?}");
        assert_eq!(crate::cmd::graph_drafts::draft_changes(&s, a, 10), (Vec::new(), 0), "{kind:?}");
        assert!(s.run("mail.editDraft", &json!({"id": id})).is_err() && s.compose.is_none(), "{kind:?}");
    }
}

/// A copy is made without a file that can't be read (#3329), as without a text: what was to go is
/// marked in it all the same, and is whole in one made once the file is back.
#[test]
fn what_was_to_go_never_goes_from_a_copy_made_without_one_of_its_files() {
    for kind in KINDS {
        for (gone, noticed) in PARTS.into_iter().flat_map(|gone| [(gone, true), (gone, false)]) {
            let why = format!("{kind:?}, {gone:?}, noticed: {noticed}");
            let tmp = Temp::new("copy-without-file-sent");
            let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Outbox, &[bytes_of(gone)], noticed, |_| ());
            let mut copy = copied(&tmp, &mut s);
            let m = copy.mailbox.message(id).unwrap();
            assert!(m.held == UNREADABLE_COPY_HELD && m.only_a_part_here(), "{why}: {}", m.held);
            assert!(copy.run("mail.sendAgain", &json!({"id": id})).is_err() && goes(&copy, a).is_empty(), "{why}");
            put_back(&s, &bytes_of(gone));
            let copy = copied(&tmp, &mut s);
            assert_whole(copy.mailbox.message(id).unwrap(), &why);
            assert_eq!(goes(&copy, a).len(), 1, "{why}");
        }
    }
    for gone in PARTS {
        let tmp = Temp::new("copy-without-file-draft");
        let (mut s, a, id) = with_gone(&tmp, AccountKind::Exchange, FolderKind::Drafts, &[bytes_of(gone)], true, |m| {
            m.draft = true;
            m.server = Some(ServerMessage { id: "D1".into(), folder: "F".into(), ..Default::default() });
            m.server_draft = Some(ServerDraft { pending: true, marker: "marker".into(), ..Default::default() });
        });
        let copy = copied(&tmp, &mut s);
        assert!(!copy.mailbox.message(id).unwrap().server_draft.as_ref().unwrap().pending, "{gone:?}");
        assert_eq!(crate::cmd::graph_drafts::draft_changes(&copy, a, 10), (Vec::new(), 0), "{gone:?}");
    }
}

/// Nor by one more step in the copy: there the file is an empty one, and nothing says so where the
/// message is written. What lost something isn't taken up again.
#[test]
fn what_lost_a_file_is_not_written_on_or_sent_from_a_copy() {
    let refused = |s: &mut Session, id: Id, command: &str, why: &str| {
        let e = s.run(command, &json!({"id": id})).unwrap_err().to_string();
        assert!(e.contains("only a part of “Quarter” is on this computer"), "{why}, {command}: {e}");
        assert!(s.compose.is_none(), "{why}, {command}");
    };
    for kind in KINDS {
        // (Pending: changed here since its server had it.)
        for pending in [false, true] {
            let why = format!("{kind:?}, pending: {pending}");
            let tmp = Temp::new("copy-without-file-edit");
            let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Drafts, &[bytes_of(Gone::File)], false, |m| {
                m.draft = true;
                m.server_draft = Some(ServerDraft { pending, marker: "marker".into(), saves: 1, ..Default::default() });
            });
            let mut copy = copied(&tmp, &mut s);
            refused(&mut copy, id, "mail.editDraft", &why);
            assert_eq!(crate::cmd::graph_drafts::draft_changes(&copy, a, 10), (Vec::new(), 0), "{why}");
            // In one made once the file is back, it is a draft like any other.
            put_back(&s, &bytes_of(Gone::File));
            copied(&tmp, &mut s).run("mail.editDraft", &json!({"id": id})).unwrap();
        }
        // In the Outbox: waiting to go, or held before anything of it went.
        for held in [false, true] {
            let why = format!("{kind:?}, held: {held}");
            let tmp = Temp::new("copy-without-file-back");
            let (mut s, _, id) = with_gone(&tmp, kind, FolderKind::Outbox, &[bytes_of(Gone::File)], false, |m| {
                if held {
                    m.set_held("An address is wrong".into(), true);
                }
            });
            let mut copy = copied(&tmp, &mut s);
            let was = copy.mailbox.message(id).unwrap().clone();
            // (One that waited is held in the copy: nothing takes it back.)
            if held {
                refused(&mut copy, id, "mail.editDraft", &why);
                refused(&mut copy, id, "mail.cancelSend", &why);
            }
            assert!(copy.run("mail.editDraft", &json!({"id": id})).is_err() && copy.run("mail.cancelSend", &json!({"id": id})).is_err(), "{why}");
            assert!(*copy.mailbox.message(id).unwrap() == was, "{why}: it stays in the Outbox as it was");
        }
    }
}

/// A draft that lost a file is whole again once its server's next version of it has come.
#[test]
fn a_draft_that_lost_a_file_is_written_on_again_once_its_servers_next_version_came() {
    use crate::cmd::graph_down::{take_fetched_as, take_page};
    use mailcraft_model::sync::{GraphMessage, MessagePage};
    let tmp = Temp::new("copy-without-file-next");
    let there = |key: &str| ServerMessage { id: "D1".into(), folder: "FD".into(), change_key: key.into(), ..Default::default() };
    let (mut s, a, id) = with_gone(&tmp, AccountKind::Microsoft, FolderKind::Drafts, &[bytes_of(Gone::File)], false, |m| {
        m.draft = true;
        m.server = Some(there("1"));
        m.server_draft = Some(ServerDraft { pending: true, marker: "marker".into(), saves: 1, ..Default::default() });
    });
    let mut s = copied(&tmp, &mut s);
    let drafts = s.mailbox.message(id).unwrap().folder;
    s.mailbox.folder_mut(drafts).unwrap().server = Some(mailcraft_model::ServerFolder { id: "FD".into(), ..Default::default() });
    assert!(s.mailbox.message(id).unwrap().incomplete);
    let next = GraphMessage { server: there("2"), subject: "Quarter".into(), draft: Some(true), ..Default::default() };
    let page = MessagePage { folder: "FD".into(), messages: vec![next], ..Default::default() };
    let mut index = Default::default();
    take_page(&mut s.mailbox, &mut index, a, &page, &mut Default::default());
    assert!(take_fetched_as(&mut s.mailbox, &mut index, a, "D1", b"Subject: Quarter\r\n\r\nFrom the phone.\r\n").is_some());
    s.run("mail.editDraft", &json!({"id": id})).unwrap();
}

/// Moved between accounts with a file missing, a message isn't put on the new one's server from a
/// copy, nor is its original deleted from the old one's: that is all there is of the file.
#[test]
fn what_was_being_moved_takes_no_other_copys_place_from_a_copy_made_without_one_of_its_files() {
    let server = json!({"email": "sam@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    for onto_server in [true, false] {
        for gone in PARTS {
            let why = format!("{gone:?}, onto a server: {onto_server}");
            let tmp = Temp::new("copy-without-file-moved");
            let from = if onto_server { AccountKind::Local } else { AccountKind::Imap };
            let (mut s, a, id) = with_gone(&tmp, from, FolderKind::Inbox, &[bytes_of(gone)], false, |m| m.uid = if onto_server { 0 } else { 5 });
            let other = if onto_server { server.clone() } else { json!({"email": "sam@example.org"}) };
            let b = s.run("account.add", &other).unwrap()["id"].as_u64().unwrap();
            let imap = if onto_server { b } else { a };
            let inbox = s.mailbox.folder_of_kind(imap, FolderKind::Inbox).unwrap();
            let f = s.mailbox.folder_mut(inbox).unwrap();
            (f.remote, f.uid_validity) = ("INBOX".into(), 7);
            let to = s.mailbox.folder_of_kind(b, FolderKind::Inbox).unwrap();
            s.run("mail.move", &json!({"ids": [id], "folder": to})).unwrap();
            // What a run would do to a server: put the message there, or delete its original.
            let does = |s: &Session| {
                let r = crate::cmd::account::sync_request(s, imap).unwrap();
                (r.places.len(), r.ops.len())
            };
            assert_eq!(does(&copied(&tmp, &mut s)), (0, 0), "{why}");
            put_back(&s, &bytes_of(gone));
            assert_eq!(does(&copied(&tmp, &mut s)), if onto_server { (1, 0) } else { (0, 1) }, "{why}");
        }
    }
}

/// With quoting off a reply needs nothing of the original: neither a part found missing only now nor
/// a picture its HTML shows keeps it from being begun.
#[test]
fn a_reply_that_quotes_nothing_needs_no_part_of_the_original() {
    let picture = |m: &mut Message| {
        m.body.html = Some(format!("<p>{}</p><img src=\"cid:figures\">", long_text(902)));
        m.attachments[0].content_id = "figures".into();
    };
    let html = |change: fn(&mut Message)| {
        let mut m = letter();
        change(&mut m);
        m.body.html.unwrap().into_bytes()
    };
    let gone = [(html(|_| ()), (|_| ()) as fn(&mut Message)), (bytes_of(Gone::Text), |_| ()), (bytes_of(Gone::File), picture)];
    for (n, (bytes, change)) in gone.into_iter().enumerate() {
        for noticed in [true, false] {
            let tmp = Temp::new("unreadable-reply-unquoted");
            let (mut s, _, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Inbox, std::slice::from_ref(&bytes), noticed, change);
            s.prefs.quote_on_reply = false;
            s.run("mail.reply", &json!({"id": id})).unwrap_or_else(|e| panic!("{n}, noticed: {noticed}: {e}"));
            let c = s.compose.take().unwrap();
            assert!(c.quote.is_none() && !c.body.text().to_plain().contains("unavailable"), "{n}, noticed: {noticed}");
        }
    }
}

#[test]
fn a_reply_never_quotes_what_a_message_says_in_place_of_its_text() {
    let first_line = letter().body.text.lines().next().unwrap().to_string();
    for command in ["mail.reply", "mail.replyAll", "mail.replyAndDelete"] {
        let tmp = Temp::new("unreadable-reply");
        let (mut s, _, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Inbox, &[bytes_of(Gone::Text)], true, plain);
        let inbox = s.mailbox.message(id).unwrap().folder;
        let e = s.run(command, &json!({"id": id})).map(|_| s.compose.as_ref().unwrap().body.text().to_plain()).unwrap_err().to_string();
        assert!(e.contains("“Quarter” can't be read on this computer"), "{command}: {e}");
        assert!(s.compose.is_none() && s.mailbox.message(id).unwrap().folder == inbox, "{command}: nothing begun, nothing deleted");
        // Nor in a copy of the mailbox, a forward neither.
        let mut copy = copied(&tmp, &mut s);
        for command in [command, "mail.forward"] {
            assert!(copy.run(command, &json!({"id": id})).is_err() && copy.compose.is_none(), "{command} in a copy");
        }
        // With quoting off for replies, there is nothing to quote.
        s.prefs.quote_on_reply = false;
        s.run("mail.reply", &json!({"id": id})).unwrap();
        assert!(!s.compose.take().unwrap().body.text().to_plain().contains("unavailable"), "{command}");
        s.prefs.quote_on_reply = true;
        // Its file is back: it is quoted.
        put_back(&s, &bytes_of(Gone::Text));
        s.run(command, &json!({"id": id})).unwrap();
        assert!(s.compose.as_ref().unwrap().body.text().to_plain().contains(&first_line), "{command}");
    }
}

#[test]
fn an_item_made_of_a_message_has_nothing_for_a_text_that_cannot_be_read() {
    let tmp = Temp::new("unreadable-item");
    let (mut s, _, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Inbox, &[bytes_of(Gone::Text)], true, plain);
    let fields = s.run("mail.itemFromMessage", &json!({"id": id, "as": "task"})).unwrap();
    assert_eq!((&fields["title"], &fields["notes"]), (&json!("Quarter"), &json!("")));
}

/// The file is back before anything held the message, or by the time of Send Again: what Sent
/// Items will keep is the message, not what it said meanwhile.
#[test]
fn a_message_whose_file_is_back_reads_as_itself_when_it_goes() {
    for again in [false, true] {
        let tmp = Temp::new("unreadable-back");
        let (mut s, a, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Outbox, &[bytes_of(Gone::Text)], true, |_| ());
        if again {
            s.send_hold_unanswered(a);
        }
        put_back(&s, &bytes_of(Gone::Text));
        if again {
            s.run("mail.sendAgain", &json!({"id": id})).unwrap();
        } else {
            assert_eq!(s.send_hold_unanswered(a), None);
        }
        assert_eq!(goes(&s, a).len(), 1, "Send Again: {again}");
        s.load_for_display(id).unwrap();
        assert_eq!(s.mailbox.message(id).unwrap().body, letter().body, "Send Again: {again}");
    }
}

/// A message kept Encrypted, or sent so, is in the bytes it is kept as alone: its text is a note.
#[test]
fn a_note_is_never_taken_for_the_message_whose_bytes_cannot_be_read() {
    let bytes = mailcraft_mime_model::smime_enveloped(&noise(904, 3_000)).unwrap();
    let kept = |m: &mut Message| {
        m.original = Original::new(bytes.clone());
        m.body = mailcraft_model::Body { text: "This message was Encrypted when it was sent.".into(), html: None };
        m.attachments.clear();
        m.encrypt = Some(true);
    };
    let stored = {
        let mut m = letter();
        kept(&mut m);
        m.original_bytes().unwrap().to_vec()
    };
    let tmp = Temp::new("unreadable-note");
    let (mut s, a, id) = with_gone(&tmp, AccountKind::Imap, FolderKind::Sent, std::slice::from_ref(&stored), true, kept);
    let folder = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
    assert!(s.run("mail.resend", &json!({"id": id})).is_err());
    assert!(s.run("mail.forward", &json!({"id": id})).is_err());
    assert!(s.run("file.exportFolder", &json!({"id": folder})).is_err());
    assert!(s.mailbox.message(id).unwrap().has_original(), "it is named still");
    for kind in KINDS {
        let tmp = Temp::new("unreadable-note-outbox");
        let (mut s, a, id) = with_gone(&tmp, kind, FolderKind::Outbox, std::slice::from_ref(&stored), true, |m| {
            kept(m);
            m.encrypt = None;
        });
        assert!(goes(&s, a).is_empty(), "{kind:?}");
        assert_eq!(s.send_hold_unanswered(a).as_deref(), Some(UNREADABLE_HELD), "{kind:?}");
        assert_eq!(s.mailbox.message(id).unwrap().held, UNREADABLE_HELD, "{kind:?}");
        // Nor from a copy of the mailbox, where the note is all there is of it.
        let mut copy = copied(&tmp, &mut s);
        copy.send_hold_unanswered(a);
        assert_eq!(copy.mailbox.message(id).unwrap().held, UNREADABLE_COPY_HELD, "{kind:?}");
        assert!(copy.run("mail.sendAgain", &json!({"id": id})).is_err() && goes(&copy, a).is_empty(), "{kind:?}");
        // Its bytes are back: it isn't sent still, and says why from the same run on.
        put_back(&s, &stored);
        assert_eq!(s.send_hold_unanswered(a).as_deref(), Some(KEPT_ENCRYPTED_HELD), "{kind:?}");
        assert_eq!(s.mailbox.message(id).unwrap().held, KEPT_ENCRYPTED_HELD, "{kind:?}");
        assert!(goes(&s, a).is_empty(), "{kind:?}");
        assert_eq!(s.send_hold_unanswered(a), None, "{kind:?}");
    }
}

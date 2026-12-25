// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message whose text, HTML or a file is surely gone from the content folder is fetched whole
//! again from a server that still has it (#3100), found at opening or once the window shows; one
//! no server has whole stays unavailable. A file of another length is gone (it can't be the
//! content); one there at its length but damaged isn't taken for gone.

use mailcraft_model::AccountKind;
use mailcraft_model::sync::ServerMessage;

use super::*;

/// The mailbox at `path` opened as `launch` says, with a budget for every body.
fn opened_as(path: &Path, launch: Launch) -> Opened {
    *lock(&shared(path).state) = State::default();
    with_budget(1 << 30, || open_as(path, &OpenProgress::default(), launch).unwrap())
}

/// [`mailbox`] in an account of `kind`, every message on its server (an id there, or a UID in a
/// folder the server names).
fn on_server(messages: usize, kind: AccountKind) -> Mailbox {
    let mut mb = mailbox(messages);
    let account = mb.accounts[0].id;
    mb.account_mut(account).unwrap().kind = kind;
    let inbox = mb.inbox().unwrap();
    mb.folder_mut(inbox).unwrap().remote = "INBOX".into();
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for (n, id) in ids.into_iter().enumerate() {
        let m = mb.message_mut(id).unwrap();
        if kind == AccountKind::Imap {
            m.uid = n as u32 + 1;
        } else {
            m.server = Some(ServerMessage { id: format!("S{n}"), folder: "F".into(), ..Default::default() });
        }
    }
    mb
}

/// The oldest message whose text is kept outside the mailbox file, and one other with a file of
/// its own (not one two messages share).
fn text_and_file(mb: &Mailbox) -> (Id, Id) {
    let newest = newest_first(mb);
    let text = *newest.iter().rev().find(|id| mb.message(**id).unwrap().body.text.len() > INLINE_MAX).unwrap();
    let file =
        *newest.iter().rev().find(|id| **id != text && mb.message(**id).unwrap().attachments.iter().any(|a| a.name.starts_with("file-"))).unwrap();
    (text, file)
}

/// Remove the content files of `text`'s text and `file`'s first attachment.
fn lose(path: &Path, mb: &Mailbox, text: Id, file: Id) {
    fs::remove_file(blob_file(path, mb.message(text).unwrap().body.text.as_bytes())).unwrap();
    fs::remove_file(blob_file(path, &mb.message(file).unwrap().attachments[0].data)).unwrap();
}

/// Whether message `id` of `mb` waits to be fetched whole again from its server.
fn asked(mb: &Mailbox, id: Id) -> bool {
    mb.message(id).is_some_and(|m| m.unfetched && mb.fetchable(m) && crate::cmd::graph_down::still_to_fetch(mb, m))
}

#[test]
fn content_found_gone_at_opening_is_fetched_again_from_an_exchange_server() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("lost-at-opening");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    lose(&path, &mb, text, file);
    let opened = opened_as(&path, Launch::default());
    assert_eq!((opened.unavailable, opened.again), (2, 2));
    assert!(opened.notice().is_some_and(|n| n.ends_with("2 messages are downloaded again from their server.")), "{:?}", opened.notice());
    assert!(asked(&opened.mailbox, text) && asked(&opened.mailbox, file));
    // It reads as unavailable until it comes, and its files are on the server meanwhile.
    assert_eq!(opened.mailbox.message(text).unwrap().body.text, UNAVAILABLE);
    assert!(opened.mailbox.message(file).unwrap().attachments_on_server);
    // Nothing else is.
    let others = opened.mailbox.messages.values().filter(|m| m.unfetched).count();
    assert_eq!(others, 2);
}

#[test]
fn content_found_gone_once_the_window_shows_is_fetched_again_once() {
    let mb = on_server(24, AccountKind::Microsoft);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("lost-later");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    lose(&path, &mb, text, file);
    let opened = opened_as(&path, Launch { checks_later: true, rows: Some(3) });
    let mut s = Session::new(opened.mailbox);
    s.path = Some(path.clone());
    let missing = check_parts(&path);
    assert_eq!((missing.count, missing.gone.len()), (2, 2));
    s.mark_unavailable(&missing.refs);
    let rev = s.rev();
    assert_eq!(s.ask_for_lost_content(&missing.gone), 2);
    assert!(asked(&s.mailbox, text) && asked(&s.mailbox, file));
    assert!(s.rev() > rev && s.dirty, "saved, and what was worked out of it is due again");
    // Asked once: it is already waiting for its server.
    assert_eq!(s.ask_for_lost_content(&missing.gone), 0);
}

#[test]
fn an_imap_message_is_fetched_whole_again_by_its_uid_files_and_all() {
    let mb = on_server(24, AccountKind::Imap);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("lost-imap");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    lose(&path, &mb, text, file);
    let opened = opened_as(&path, Launch::default());
    // Fetched whole, not downloaded again for its text alone (#650), which leaves its files.
    for id in [text, file] {
        let m = opened.mailbox.message(id).unwrap();
        assert!(asked(&opened.mailbox, id) && !m.refetch, "message {id}");
        assert!(opened.mailbox.imap_key(m).is_some());
    }
}

#[test]
fn a_message_no_server_has_whole_stays_unavailable() {
    let mut mb = on_server(24, AccountKind::Exchange);
    let (text, file) = text_and_file(&mb);
    // A draft is the owner's own; one a part was removed from here would get the part back.
    mb.message_mut(text).unwrap().draft = true;
    mb.message_mut(file).unwrap().parts_removed = true;
    let tmp = Temp::new("lost-kept");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    lose(&path, &mb, text, file);
    let opened = opened_as(&path, Launch::default());
    assert_eq!((opened.unavailable, opened.again), (2, 0));
    assert!(opened.mailbox.messages.values().all(|m| !m.unfetched));
    assert_eq!(opened.mailbox.message(text).unwrap().body.text, UNAVAILABLE);
    // A local account's mail has no server to ask.
    let mut local = mailbox(24);
    let (text, file) = text_and_file(&local);
    let account = local.accounts[0].id;
    local.account_mut(account).unwrap().kind = AccountKind::Local;
    let tmp = Temp::new("lost-local");
    let path = tmp.file();
    save(&path, &local).unwrap();
    clear_cache();
    lose(&path, &local, text, file);
    let opened = opened_as(&path, Launch::default());
    assert_eq!(opened.unavailable, 2);
    assert!(opened.mailbox.messages.values().all(|m| !m.unfetched));
}

#[test]
fn a_damaged_file_is_not_taken_for_one_that_is_gone() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, _) = text_and_file(&mb);
    let tmp = Temp::new("lost-damaged");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    // There, of the length it must be, one byte not what it was: missing, not gone.
    let file = blob_file(&path, mb.message(text).unwrap().body.text.as_bytes());
    let mut bytes = fs::read(&file).unwrap();
    bytes[0] ^= 1;
    fs::write(&file, bytes).unwrap();
    let opened = opened_as(&path, Launch::default());
    assert_eq!(opened.unavailable, 1);
    assert!(opened.mailbox.messages.values().all(|m| !m.unfetched));
    let opened = opened_as(&path, Launch { checks_later: true, rows: Some(1) });
    let (missing, _) = content_later(&path);
    assert!(missing.gone.is_empty());
    let mut s = Session::new(opened.mailbox);
    assert_eq!(s.ask_for_lost_content(&missing.gone), 0);
}

#[test]
fn a_file_cut_short_is_taken_for_one_that_is_gone() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, _) = text_and_file(&mb);
    let tmp = Temp::new("lost-cut-short");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    // There, but shorter than the content it is named for: it can't be that content.
    let file = blob_file(&path, mb.message(text).unwrap().body.text.as_bytes());
    let bytes = fs::read(&file).unwrap();
    fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
    let opened = opened_as(&path, Launch::default());
    assert_eq!((opened.unavailable, opened.again), (1, 1));
    assert!(asked(&opened.mailbox, text));
    // And once the window has looked.
    let opened = opened_as(&path, Launch { checks_later: true, rows: Some(1) });
    let (missing, _) = content_later(&path);
    assert_eq!(missing.gone.len(), 1);
    let mut s = Session::new(opened.mailbox);
    s.mark_unavailable(&missing.refs);
    assert_eq!(s.ask_for_lost_content(&missing.gone), 1);
    assert!(asked(&s.mailbox, text));
}

/// A synthetic S/MIME-shaped message with a dummy signature, its text long enough to be kept in
/// a file of its own: no real cryptography.
fn signed_bytes() -> Vec<u8> {
    let filler = "Signed text that runs on. ".repeat(200);
    format!(
        "From: Ada <ada@example.org>\r\nTo: Bea <bea@example.org>\r\nSubject: Signed\r\nMessage-ID: <lost-1@example.org>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; micalg=sha-256; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain\r\n\r\n{filler}\r\n--b\r\nContent-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\nZHVtbXkgc2lnbmF0dXJl\r\n--b--\r\n"
    )
    .into_bytes()
}

/// [`signed_bytes`] read as its server gives it, in the Inbox of a mailbox whose account is of
/// `kind` and whose server has it, saved at `path` with the files of its original and of its
/// text then gone; its id.
fn signed_both_gone(path: &Path, kind: AccountKind) -> Id {
    let mut mb = on_server(4, kind);
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(&signed_bytes());
    assert!(m.has_original() && m.body.text.len() > INLINE_MAX);
    m.folder = inbox;
    if kind == AccountKind::Imap {
        m.uid = 99;
    } else {
        m.server = Some(ServerMessage { id: "SIGNED".into(), folder: "F".into(), ..Default::default() });
    }
    let text = m.body.text.clone();
    let id = mb.add_message(m).unwrap();
    save(path, &mb).unwrap();
    clear_cache();
    fs::remove_file(blob_file(path, &signed_bytes())).unwrap();
    fs::remove_file(blob_file(path, text.as_bytes())).unwrap();
    id
}

/// What its server gives taken in for message `id` of `mb`, as a fetch of a message of `kind`
/// takes it: its text is back, and so is the bytes it came as.
fn comes_whole(mb: &mut Mailbox, id: Id, kind: AccountKind) {
    let account = mb.message(id).unwrap().account;
    // (A Microsoft, Exchange or JMAP fetch takes the original alone when that alone was asked for.)
    let whole = crate::cmd::graph_down::take_mime(mb, id, account, &signed_bytes(), kind != AccountKind::Imap);
    assert_eq!(whole, Some(true));
    let m = mb.message(id).unwrap();
    assert!(m.body.text.starts_with("Signed text") && !m.unfetched, "{:?}", m.body.text.get(..40));
    assert_eq!(m.original_bytes(), Some(signed_bytes().as_slice()));
}

#[test]
fn a_protected_message_whose_original_and_text_are_both_gone_is_fetched_whole_once() {
    for kind in [AccountKind::Exchange, AccountKind::Imap] {
        let tmp = Temp::new("lost-both");
        let path = tmp.file();
        let id = signed_both_gone(&path, kind);
        let mut opened = opened_as(&path, Launch::default());
        assert_eq!(opened.again, 1, "{kind:?}");
        let m = opened.mailbox.message(id).unwrap();
        // Asked for whole, which brings the original too: not for the original alone, which
        // would leave its text missing.
        assert!(asked(&opened.mailbox, id) && !m.original_wanted && !m.refetch, "{kind:?}");
        assert!(m.has_original() && m.body.text == UNAVAILABLE, "{kind:?}");
        comes_whole(&mut opened.mailbox, id, kind);
    }
}

#[test]
fn a_protected_message_whose_text_is_found_gone_once_the_window_shows_is_fetched_whole() {
    let tmp = Temp::new("lost-both-later");
    let path = tmp.file();
    let id = signed_both_gone(&path, AccountKind::Microsoft);
    let opened = opened_as(&path, Launch { checks_later: true, rows: Some(1) });
    let mut s = Session::new(opened.mailbox);
    s.path = Some(path.clone());
    let missing = check_parts(&path);
    assert_eq!(missing.gone.len(), 1);
    // The original is asked for first, alone; then the text, which asks for the whole of it.
    s.mark_unavailable(&missing.refs);
    assert!(s.mailbox.message(id).unwrap().original_wanted);
    assert_eq!(s.ask_for_lost_content(&missing.gone), 1);
    let m = s.mailbox.message(id).unwrap();
    assert!(asked(&s.mailbox, id) && !m.original_wanted);
    comes_whole(&mut s.mailbox, id, AccountKind::Microsoft);
}

/// A message with one file, as its server gives it.
const WITH_A_FILE: &[u8] = b"From: Ada <ada@example.org>\r\nTo: Bea <bea@example.org>\r\nSubject: Figures\r\nMessage-ID: <lost-2@example.org>\r\n\
MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nThe figures.\r\n\
--b\r\nContent-Type: application/pdf; name=\"figures.pdf\"\r\nContent-Disposition: attachment; filename=\"figures.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQK\r\n--b--\r\n";

#[test]
fn a_file_is_not_removed_while_its_message_waits_to_be_downloaded_again() {
    for kind in [AccountKind::Exchange, AccountKind::Imap] {
        let mb = on_server(24, kind);
        let (text, file) = text_and_file(&mb);
        let tmp = Temp::new("lost-remove");
        let path = tmp.file();
        save(&path, &mb).unwrap();
        clear_cache();
        lose(&path, &mb, text, file);
        let opened = opened_as(&path, Launch::default());
        let mut s = Session::new(opened.mailbox);
        assert!(asked(&s.mailbox, file), "{kind:?}");
        let had = s.mailbox.message(file).unwrap().attachments.len();
        // The download would bring the file back: refused until it has come, and nothing changes.
        let refused = s.run("mail.removeAttachment", &serde_json::json!({"id": file, "index": 0})).unwrap_err();
        assert!(refused.to_string().contains("waits to be downloaded again"), "{kind:?}: {refused}");
        let m = s.mailbox.message(file).unwrap();
        assert_eq!((m.attachments.len(), m.parts_removed, m.attachments_changed_here), (had, false, None), "{kind:?}");
        assert!(asked(&s.mailbox, file), "{kind:?}");
        // Come, it can be.
        let account = s.mailbox.message(file).unwrap().account;
        assert_eq!(crate::cmd::graph_down::take_mime(&mut s.mailbox, file, account, WITH_A_FILE, false), Some(true), "{kind:?}");
        assert!(!s.mailbox.message(file).unwrap().unfetched, "{kind:?}");
        s.run("mail.removeAttachment", &serde_json::json!({"id": file, "index": 0})).unwrap();
        assert!(s.mailbox.message(file).unwrap().parts_removed, "{kind:?}");
    }
}

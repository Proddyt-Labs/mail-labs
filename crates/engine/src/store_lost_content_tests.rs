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
    // A draft that is only here; one a part was removed from here would get the part back.
    let draft = mb.message_mut(text).unwrap();
    (draft.draft, draft.server) = (true, None);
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

/// A Microsoft or an Exchange server account's draft, whose changes wait to go up or have gone.
#[test]
fn a_draft_whose_text_is_gone_is_fetched_again_and_only_lost_changes_are_told() {
    for kind in [AccountKind::Microsoft, AccountKind::Exchange] {
        for pending in [true, false] {
            let mut mb = on_server(24, kind);
            let (text, file) = text_and_file(&mb);
            for id in [text, file] {
                let m = mb.message_mut(id).unwrap();
                m.draft = true;
                m.server_draft = Some(mailcraft_model::sync::ServerDraft { marker: format!("mark-{id}"), pending, saves: 1, ..Default::default() });
            }
            let tmp = Temp::new("lost-draft");
            let path = tmp.file();
            save(&path, &mb).unwrap();
            clear_cache();
            lose(&path, &mb, text, file);
            for later in [false, true] {
                let launch = if later { Launch { checks_later: true, rows: Some(1) } } else { Launch::default() };
                let mut s = Session::new(opened_as(&path, launch).mailbox);
                if later {
                    let (missing, _) = content_later(&path);
                    s.mark_unavailable(&missing.refs);
                    s.ask_for_lost_content(&missing.gone);
                }
                // Changed here, its words still readable: left alone, though a file of it is gone.
                assert_eq!((asked(&s.mailbox, text), asked(&s.mailbox, file)), (true, !pending), "{kind:?} {pending} {later}");
                let kept = s.mailbox.message(file).unwrap().server_draft.as_ref().unwrap();
                assert_eq!((kept.pending, kept.earlier), (pending, false));
                let account = s.mailbox.message(text).unwrap().account;
                let there = s.mailbox.message(text).unwrap().server.as_ref().unwrap().id.clone();
                let mime = b"Subject: Plans\r\nMIME-Version: 1.0\r\nContent-Type: text/plain\r\n\r\nAs the server has it.\r\n";
                let sd = s.mailbox.message(text).unwrap().server_draft.as_ref().unwrap();
                assert_eq!(sd.pending, pending, "it waits until the server's version is here");
                assert!(crate::cmd::graph_down::take_fetched_as(&mut s.mailbox, &mut Default::default(), account, &there, mime).is_some());
                let m = s.mailbox.message(text).unwrap();
                assert!(m.draft && !m.unfetched && m.body.text.contains("As the server has it."));
                let sd = m.server_draft.as_ref().unwrap();
                assert_eq!((sd.pending, sd.earlier, sd.synced.is_some()), (pending, pending, !pending), "{kind:?} {pending} {later}");
            }
        }
    }
}

/// Changed here and its text alone gone, a draft keeps the rest of what its owner made of it: the
/// server is asked for the text, and what was changed goes up as it would have.
#[test]
fn a_changed_draft_whose_text_is_gone_keeps_its_subject_its_recipients_and_its_files() {
    use mailcraft_model::Address;
    use mailcraft_model::sync::{DraftState, ServerDraft};
    for kind in [AccountKind::Microsoft, AccountKind::Exchange] {
        for later in [false, true] {
            let mut mb = on_server(4, kind);
            let id = *mb.messages.keys().next().unwrap();
            let m = mb.message_mut(id).unwrap();
            (m.draft, m.subject, m.to) = (true, "Plans".into(), vec![Address::new("Bo", "bo@example.org")]);
            (m.body.text, m.body.html) = (long_text(77), None);
            let there = Attachment::new("there.bin", "application/octet-stream", noise(71, 6_000));
            m.attachments = vec![there.clone()];
            let synced = Some(DraftState::of(m));
            m.server_draft = Some(ServerDraft { marker: "mark".into(), pending: true, saves: 2, synced, ..Default::default() });
            // Changed since: all of it.
            (m.subject, m.to, m.cc) =
                ("Plans for May".into(), vec![Address::new("Cy", "cy@example.org")], vec![Address::new("Di", "di@example.org")]);
            let mine = Attachment::new("mine.bin", "application/octet-stream", noise(72, 6_000));
            m.attachments.push(mine.clone());
            m.body.text = long_text(78);
            let (account, server) = (m.account, m.server.as_ref().unwrap().id.clone());
            let tmp = Temp::new("lost-draft-text");
            let path = tmp.file();
            save(&path, &mb).unwrap();
            clear_cache();
            fs::remove_file(blob_file(&path, long_text(78).as_bytes())).unwrap();
            // A file its server has went as well: that copy is the same file.
            fs::remove_file(blob_file(&path, &there.data)).unwrap();
            let launch = if later { Launch { checks_later: true, rows: Some(1) } } else { Launch::default() };
            let mut s = Session::new(opened_as(&path, launch).mailbox);
            s.path = Some(path.clone());
            if later {
                let (missing, _) = content_later(&path);
                s.mark_unavailable(&missing.refs);
                s.ask_for_lost_content(&missing.gone);
            }
            let why = format!("{kind:?}, later: {later}");
            assert!(asked(&s.mailbox, id), "{why}");
            // Until it comes, nothing goes up and nothing is given up.
            assert_eq!(crate::cmd::graph_drafts::draft_changes(&s, account, 10), (Vec::new(), 1), "{why}");
            let b64 = |bytes: &[u8]| crate::cmd::base64_encode(bytes);
            let mime = format!(
                "Subject: Plans\r\nTo: Bo <bo@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
                 --b\r\nContent-Type: text/plain\r\n\r\nAs the server has it.\r\n--b\r\nContent-Type: application/octet-stream\r\n\
                 Content-Disposition: attachment; filename=there.bin\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--b--\r\n",
                b64(&there.data)
            );
            assert!(crate::cmd::graph_down::take_fetched_as(&mut s.mailbox, &mut Default::default(), account, &server, mime.as_bytes()).is_some());
            let m = s.loaded_message(id).unwrap();
            assert!(m.body.text.contains("As the server has it.") && !m.unfetched, "{why}");
            assert_eq!((m.subject.as_str(), m.to[0].email.as_str(), m.cc[0].email.as_str()), ("Plans for May", "cy@example.org", "di@example.org"));
            let files: Vec<_> = m.attachments.iter().map(|a| (a.name.as_str(), a.data.clone())).collect();
            assert_eq!(files, [("there.bin", there.data.clone()), ("mine.bin", mine.data.clone())], "{why}");
            let sd = m.server_draft.as_ref().unwrap();
            assert!(sd.pending && sd.earlier, "{why}");
            // What was changed goes up; the server's own text isn't sent back to it.
            let (ups, _) = crate::cmd::graph_drafts::draft_changes(&s, account, 10);
            assert_eq!(ups[0].subject.as_deref(), Some("Plans for May"), "{why}");
            assert!(ups[0].to.is_some() && ups[0].cc.is_some() && ups[0].body.is_none(), "{why}");
            assert_eq!(ups[0].attachments.as_ref().unwrap().here.len(), 2, "{why}");
        }
    }
}

/// A draft changed here, its text in a file of its own beside the mailbox at `path`, saved; its id.
fn changed_draft(path: &Path, kind: AccountKind) -> Id {
    let mut mb = on_server(4, kind);
    let id = *mb.messages.keys().next().unwrap();
    let m = mb.message_mut(id).unwrap();
    (m.draft, m.body.text, m.body.html, m.attachments) = (true, long_text(78), None, Vec::new());
    m.server_draft = Some(mailcraft_model::sync::ServerDraft { marker: "mark".into(), pending: true, saves: 2, ..Default::default() });
    save(path, &mb).unwrap();
    clear_cache();
    id
}

/// Draft `id` says what its owner wrote ([`changed_draft`]), waits for nothing and still goes up.
fn is_its_owners(s: &Session, id: Id, why: &str) {
    let m = s.loaded_message(id).unwrap();
    assert!(m.body.text == long_text(78), "{why}: {:?}", m.body.text.get(..60));
    let sd = m.server_draft.as_ref().unwrap();
    assert_eq!((m.unfetched, m.attachments_on_server, sd.earlier, sd.pending), (false, false, false, true), "{why}");
}

/// The file of a draft's text is there again (a virus scanner gave it back) before its server's
/// answer comes: what its owner wrote stays, and so does the file.
#[test]
fn a_draft_whose_text_is_back_before_the_servers_comes_keeps_it() {
    use mailcraft_model::sync::{GraphFetchResult, GraphFetched};
    for kind in [AccountKind::Microsoft, AccountKind::Exchange] {
        for later in [false, true] {
            let why = format!("{kind:?}, later: {later}");
            let tmp = Temp::new("lost-draft-back");
            let path = tmp.file();
            let id = changed_draft(&path, kind);
            let (file, aside) = (blob_file(&path, long_text(78).as_bytes()), path.with_file_name("aside"));
            fs::rename(&file, &aside).unwrap();
            let launch = if later { Launch { checks_later: true, rows: Some(1) } } else { Launch::default() };
            let mut s = Session::new(opened_as(&path, launch).mailbox);
            s.path = Some(path.clone());
            if later {
                let (missing, _) = content_later(&path);
                s.mark_unavailable(&missing.refs);
                s.ask_for_lost_content(&missing.gone);
            }
            assert!(asked(&s.mailbox, id), "{why}");
            fs::rename(&aside, &file).unwrap();
            let m = s.mailbox.message(id).unwrap();
            let mime = b"Subject: Plans\r\nMIME-Version: 1.0\r\nContent-Type: text/plain\r\n\r\nAs the server has it.\r\n".to_vec();
            let fetched = vec![GraphFetched { id: m.server.as_ref().unwrap().id.clone(), mime }];
            let answer = GraphFetchResult { account: m.account, fetched, ..Default::default() };
            let said = crate::cmd::graph_mail::apply_graph_fetch(&mut s, answer).unwrap();
            assert_eq!(said["fetched"], 0, "{why}");
            is_its_owners(&s, id, &why);
            assert!(s.dirty, "{why}");
            save(&path, &s.mailbox).unwrap();
            assert!(lock(&shared(&path).state).live.contains_key(&Digest::of(long_text(78).as_bytes())), "{why}: named still");
            clear_cache();
            let mut s = Session::new(opened_as(&path, Launch::default()).mailbox);
            s.path = Some(path.clone());
            is_its_owners(&s, id, &why);
        }
    }
}

/// Saved while it waited for its server's text, and its own is there again when the mailbox is
/// opened: it waits for nothing.
#[test]
fn a_draft_whose_text_is_back_when_the_mailbox_is_opened_keeps_it() {
    for kind in [AccountKind::Microsoft, AccountKind::Imap] {
        for launch in [Launch::default(), Launch { checks_later: true, rows: Some(0) }] {
            let why = format!("{kind:?}, later: {}", launch.checks_later);
            let tmp = Temp::new("lost-draft-back-opened");
            let path = tmp.file();
            let id = changed_draft(&path, kind);
            let (file, aside) = (blob_file(&path, long_text(78).as_bytes()), path.with_file_name("aside"));
            fs::rename(&file, &aside).unwrap();
            let mut waiting = opened_as(&path, Launch::default()).mailbox;
            assert!(asked(&waiting, id), "{why}");
            let other = *waiting.messages.keys().find(|k| **k != id).unwrap();
            // (Written with it: a save goes by the message, not by where it was opened from.)
            waiting.message_mut(id).unwrap().read = true;
            save_changed(&path, &mut waiting, other);
            fs::rename(&aside, &file).unwrap();
            clear_cache();
            let mut s = Session::new(opened_as(&path, launch).mailbox);
            s.path = Some(path.clone());
            if launch.checks_later {
                assert!(asked(&s.mailbox, id), "{why}: as it was saved");
                let (missing, _) = content_later(&path);
                assert!(missing.gone.is_empty(), "{why}");
                s.mark_unavailable(&missing.refs);
                assert_eq!(s.ask_for_lost_content(&missing.gone), 0, "{why}");
            }
            is_its_owners(&s, id, &why);
        }
    }
}

/// Its server lists it again meanwhile, in the version it had: that says nothing of what was changed
/// here, where its replies go (#2835) included.
#[test]
fn a_listing_changes_nothing_of_a_changed_draft_that_waits_for_its_text() {
    use mailcraft_model::Address;
    use mailcraft_model::sync::{GraphMessage, MessagePage, ServerDraft};
    let mut mb = on_server(4, AccountKind::Exchange);
    let id = *mb.messages.keys().next().unwrap();
    let m = mb.message_mut(id).unwrap();
    (m.draft, m.unfetched, m.subject) = (true, true, "Mine".into());
    (m.to, m.reply_to) = (vec![Address::new("Cy", "cy@example.org")], vec![Address::new("Di", "di@example.org")]);
    m.server_draft = Some(ServerDraft { pending: true, earlier: true, marker: "mark".into(), ..Default::default() });
    let server = m.server.as_mut().unwrap();
    server.change_key = "1".into();
    let (server, folder, account) = (server.clone(), m.folder, m.account);
    mb.folder_mut(folder).unwrap().server = Some(mailcraft_model::ServerFolder { id: "F".into(), ..Default::default() });
    let theirs = Some(vec![Address::new("Ed", "ed@example.org")]);
    let there = GraphMessage { server, subject: "Theirs".into(), draft: Some(true), reply_to: theirs, ..Default::default() };
    let page = MessagePage { folder: "F".into(), messages: vec![there], ..Default::default() };
    crate::cmd::graph_down::take_page(&mut mb, &mut Default::default(), account, &page, &mut Default::default());
    let m = mb.message(id).unwrap();
    let who = |list: &[Address]| list.iter().map(|a| a.email.clone()).collect::<Vec<_>>();
    assert_eq!((m.subject.as_str(), who(&m.to), who(&m.reply_to)), ("Mine", vec!["cy@example.org".into()], vec!["di@example.org".into()]));
    assert!(asked(&mb, id), "it waits for its text still");
}

/// A draft changed on its server too while its text was awaited is kept beside the server's (S26),
/// and waits for nothing that can't come any more.
#[test]
fn a_draft_kept_beside_its_servers_version_waits_for_no_text() {
    let mut mb = on_server(4, AccountKind::Exchange);
    let id = *mb.messages.keys().next().unwrap();
    let m = mb.message_mut(id).unwrap();
    (m.draft, m.unfetched) = (true, true);
    m.server_draft = Some(mailcraft_model::sync::ServerDraft { pending: true, earlier: true, ..Default::default() });
    crate::cmd::graph_drafts::keep_twice(&mut mb, id, None);
    let m = mb.message(id).unwrap();
    let sd = m.server_draft.as_ref().unwrap();
    assert_eq!((m.unfetched, sd.earlier, sd.pending), (false, false, true));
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

/// The mailbox at `path` in a session, nothing of any body in memory.
fn session_at(path: &Path) -> Session {
    *lock(&shared(path).state) = State::default();
    let mut s = Session::new(with_budget(1, || open(path).unwrap()).mailbox);
    s.path = Some(path.to_path_buf());
    s
}

#[test]
fn a_copy_of_the_mailbox_is_written_without_what_is_missing_and_says_how_much() {
    let mb = mailbox(24);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("copy-with-missing");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    lose(&path, &mb, text, file);
    let mut s = session_at(&path);
    let (before, kept) = (s.mailbox.clone(), files(&tmp.0));
    let copy = tmp.0.join("copy.mailcraft");
    let r = s.run("file.saveAs", &json!({"path": copy})).unwrap();
    assert_eq!((r["copy"].as_bool(), r["unavailable"].as_u64()), (Some(true), Some(2)));

    // Everything else is there. The file keeps its name and type, and the text says it is unavailable.
    let read = crate::io::read_mailbox(&fs::read(&copy).unwrap()).unwrap();
    let mut want = mb.clone();
    want.message_mut(text).unwrap().body.text = UNAVAILABLE.to_string();
    want.message_mut(file).unwrap().attachments[0].data = Arc::default();
    assert!(read == want);
    let (there, was) = (&read.message(file).unwrap().attachments[0], &mb.message(file).unwrap().attachments[0]);
    assert_eq!((&there.name, &there.mime, there.data.len()), (&was.name, &was.mime, 0));

    // The mailbox copied is as it was, its files on disk too.
    assert!(s.mailbox == before && !s.dirty && s.path.as_deref() == Some(path.as_path()));
    fs::remove_file(&copy).unwrap();
    assert_eq!(files(&tmp.0), kept);
}

/// A draft its server still has, unchanged here: whoever opens the copy downloads it again.
#[test]
fn a_draft_its_server_has_is_downloaded_again_in_a_copy() {
    for kind in [AccountKind::Microsoft, AccountKind::Exchange] {
        let mut mb = on_server(24, kind);
        let (text, file) = text_and_file(&mb);
        for id in [text, file] {
            let m = mb.message_mut(id).unwrap();
            m.draft = true;
            m.server_draft = Some(mailcraft_model::sync::ServerDraft { marker: format!("mark-{id}"), saves: 1, ..Default::default() });
        }
        let tmp = Temp::new("copy-draft");
        let path = tmp.file();
        save(&path, &mb).unwrap();
        clear_cache();
        let mut s = session_at(&path);
        lose(&path, &mb, text, file);
        let copy = tmp.0.join("copy.mailcraft");
        s.run("file.saveAs", &json!({"path": copy})).unwrap();
        let read = crate::io::read_mailbox(&fs::read(&copy).unwrap()).unwrap();
        for id in [text, file] {
            let m = read.message(id).unwrap();
            assert!(m.draft && m.unfetched && !m.incomplete, "{kind:?} {id}");
        }
    }
}

/// The last whole copy may be the only place that has what is missing here.
#[test]
fn a_copy_that_is_not_whole_never_replaces_a_file() {
    let mb = mailbox(24);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("copy-over");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    let copy = tmp.0.join("copy.mailcraft");
    // Whole, it does.
    for _ in 0..2 {
        s.run("file.saveAs", &json!({"path": copy})).unwrap();
    }
    let good = fs::read(&copy).unwrap();
    lose(&path, &mb, text, file);
    clear_cache();
    let there = files(&tmp.0);
    let e = s.run("file.saveAs", &json!({"path": copy})).unwrap_err().to_string();
    assert!(e.contains("“copy.mailcraft” is already there"), "{e}");
    assert!(fs::read(&copy).unwrap() == good && files(&tmp.0) == there, "nothing is changed, and nothing left behind");
    let r = s.run("file.saveAs", &json!({"path": tmp.0.join("another.mailcraft")})).unwrap();
    assert_eq!(r["unavailable"].as_u64(), Some(2));
}

#[test]
fn a_whole_copy_of_the_mailbox_says_nothing_is_missing() {
    let mb = mailbox(12);
    let tmp = Temp::new("copy-whole");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    let copy = tmp.0.join("copy.mailcraft");
    let r = s.run("file.saveAs", &json!({"path": copy})).unwrap();
    assert_eq!(r["unavailable"].as_u64(), Some(0));
    assert!(crate::io::read_mailbox(&fs::read(&copy).unwrap()).unwrap() == mb);
}

#[test]
fn a_text_that_failed_before_is_read_again_for_a_copy_and_counted_when_it_fails_again() {
    let mb = mailbox(24);
    let (text, _) = text_and_file(&mb);
    let tmp = Temp::new("copy-failed-before");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    // Out of reach while it was shown: the message says so in its place from then on.
    let blob = blob_file(&path, mb.message(text).unwrap().body.text.as_bytes());
    let aside = tmp.0.join("aside");
    fs::rename(&blob, &aside).unwrap();
    assert!(s.load_where(text, |_| false).is_err());
    assert!(s.mailbox.message(text).unwrap().kept.as_ref().unwrap().failed);
    let copy = tmp.0.join("copy.mailcraft");
    let r = s.run("file.saveAs", &json!({"path": copy})).unwrap();
    assert_eq!(r["unavailable"].as_u64(), Some(1));
    // Back again, the copy has it.
    fs::rename(&aside, &blob).unwrap();
    let r = s.run("file.saveAs", &json!({"path": copy})).unwrap();
    assert_eq!(r["unavailable"].as_u64(), Some(0));
    assert!(crate::io::read_mailbox(&fs::read(&copy).unwrap()).unwrap() == mb);
}

#[test]
fn what_a_server_still_has_is_downloaded_again_in_a_copy() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("copy-on-server");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    lose(&path, &mb, text, file);
    let copy = tmp.0.join("copy.mailcraft");
    let r = s.run("file.saveAs", &json!({"path": copy})).unwrap();
    assert_eq!(r["unavailable"].as_u64(), Some(2));
    let read = crate::io::read_mailbox(&fs::read(&copy).unwrap()).unwrap();
    assert!(asked(&read, text) && asked(&read, file));
    assert_eq!(read.messages.values().filter(|m| m.unfetched).count(), 2);
    assert!(!asked(&s.mailbox, text) && !asked(&s.mailbox, file), "the mailbox copied is as it was");
}

/// One too large to download is here as it always will be: a copy lacks nothing of it, and says it
/// is too large as the mailbox does.
#[test]
fn a_message_too_large_to_download_is_nothing_a_copy_is_without() {
    let mut mb = on_server(12, AccountKind::Exchange);
    let id = *mb.messages.keys().next().unwrap();
    let m = mb.message_mut(id).unwrap();
    (m.unfetched, m.not_downloaded, m.attachments, m.body.html) = (true, 200 << 20, Vec::new(), None);
    m.body.text = "The start of it".into();
    let tmp = Temp::new("copy-too-large");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    let copy = tmp.0.join("copy.mailcraft");
    let r = s.run("file.saveAs", &json!({"path": copy})).unwrap();
    assert_eq!((r["unavailable"].as_u64(), r["held"].as_u64()), (Some(0), Some(0)));
    let read = crate::io::read_mailbox(&fs::read(&copy).unwrap()).unwrap();
    assert!(read.message(id).unwrap().never_coming() && !asked(&read, id));
    assert!(read == mb);
}

#[test]
fn saving_the_mailbox_where_it_is_keeps_naming_a_file_that_cannot_be_read() {
    let mb = mailbox(24);
    let (_, file) = text_and_file(&mb);
    let tmp = Temp::new("save-names-missing");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let blob = blob_file(&path, &mb.message(file).unwrap().attachments[0].data);
    let aside = tmp.0.join("aside");
    fs::rename(&blob, &aside).unwrap();
    let mut s = session_at(&path);
    s.run("mail.flag", &json!({"id": file})).unwrap();
    // Save As onto the mailbox's own file is that save too.
    s.run("file.saveAs", &json!({"path": path})).unwrap();
    s.run("file.save", &json!({})).unwrap();
    // The fault passes: the file is there again, for the mailbox still names it.
    fs::rename(&aside, &blob).unwrap();
    clear_cache();
    assert!(whole(&path).message(file).unwrap().attachments == mb.message(file).unwrap().attachments);
}

/// What a server sent again is the content the mailbox file names already: it is written all the
/// same, whether or not the file was saved while it was away, or the next opening finds it gone again.
#[test]
fn content_that_came_again_is_written_beside_the_mailbox() {
    for later in [false, true] {
        for saved_meanwhile in [false, true] {
            let why = format!("looked for later: {later}, saved meanwhile: {saved_meanwhile}");
            let mb = on_server(24, AccountKind::Exchange);
            let (text, file) = text_and_file(&mb);
            let tmp = Temp::new("lost-written");
            let path = tmp.file();
            save(&path, &mb).unwrap();
            clear_cache();
            lose(&path, &mb, text, file);
            let launch = if later { Launch { checks_later: true, rows: Some(1) } } else { Launch::default() };
            let mut s = Session::new(opened_as(&path, launch).mailbox);
            s.path = Some(path.clone());
            let missing = check_parts(&path);
            s.mark_unavailable(&missing.refs);
            s.ask_for_lost_content(&missing.gone);
            assert!(asked(&s.mailbox, text) && asked(&s.mailbox, file), "{why}");
            if saved_meanwhile {
                save(&path, &s.mailbox).unwrap();
            }
            // As they were before, in every way.
            for id in [text, file] {
                *s.mailbox.message_mut(id).unwrap() = mb.message(id).unwrap().clone();
            }
            save(&path, &s.mailbox).unwrap();
            clear_cache();
            let mut opened = opened_as(&path, Launch::default());
            assert_eq!((opened.unavailable, opened.again), (0, 0), "{why}");
            load(&path, &mut opened);
            for id in [text, file] {
                let (is, was) = (opened.mailbox.message(id).unwrap(), mb.message(id).unwrap());
                assert_eq!((&is.body, is.attachments.len()), (&was.body, was.attachments.len()), "{why}");
                assert!(is.attachments.iter().zip(&was.attachments).all(|(a, b)| a.data == b.data), "{why}");
            }
        }
    }
}

/// A part whose file is there at its length but damaged, of a message downloaded again for another
/// part that is gone: what came takes its place, whether the damage was found at opening or only
/// when the part was read.
#[test]
fn a_damaged_file_gives_way_to_what_came_again() {
    for read_later in [false, true] {
        let mut mb = on_server(24, AccountKind::Exchange);
        let (_, id) = text_and_file(&mb);
        mb.message_mut(id).unwrap().body.text = long_text(77_001);
        let m = mb.message(id).unwrap().clone();
        let tmp = Temp::new("lost-damaged-too");
        let path = tmp.file();
        save(&path, &mb).unwrap();
        clear_cache();
        // The text's file damaged, the attachment's gone.
        let damaged = blob_file(&path, m.body.text.as_bytes());
        let mut bytes = fs::read(&damaged).unwrap();
        bytes[0] ^= 1;
        fs::write(&damaged, &bytes).unwrap();
        fs::remove_file(blob_file(&path, &m.attachments[0].data)).unwrap();
        let launch = if read_later { Launch { checks_later: true, rows: Some(0) } } else { Launch::default() };
        let mut s = Session::new(opened_as(&path, launch).mailbox);
        s.path = Some(path.clone());
        if read_later {
            let missing = check_parts(&path);
            s.mark_unavailable(&missing.refs);
            s.ask_for_lost_content(&missing.gone);
            assert!(s.load_for_display(id).is_err());
        }
        assert!(asked(&s.mailbox, id), "read later: {read_later}");
        *s.mailbox.message_mut(id).unwrap() = m.clone();
        save(&path, &s.mailbox).unwrap();
        assert!(fs::read(&damaged).unwrap() == m.body.text.as_bytes(), "read later: {read_later}");
        clear_cache();
        let opened = opened_as(&path, Launch::default());
        assert_eq!((opened.unavailable, opened.again), (0, 0), "read later: {read_later}");
    }
}

/// The mailbox at `path` changed in message `id` alone, and saved.
fn save_changed(path: &Path, mb: &mut Mailbox, id: Id) -> Saved {
    let m = mb.message_mut(id).unwrap();
    m.subject = format!("{}, again", m.subject);
    save(path, mb).unwrap()
}

/// `text`'s text found missing, as by a message opened that has it on disk alone.
fn found_missing(path: &Path, bytes: &[u8]) {
    assert!(Content.gone_with_folder(path, &Ref::of(bytes).to_model()));
}

/// What is still thought missing of the mailbox at `path`.
fn still_lost(path: &Path) -> HashSet<Digest> {
    lock(&shared(path).state).lost.clone()
}

/// A folder found gone took the content of every message along: the bodies in memory of messages
/// nobody changed are written again too, by a save of another change and in a mailbox with none.
#[test]
fn what_unchanged_messages_have_in_memory_is_written_again() {
    for changed in [true, false] {
        let mb = on_server(24, AccountKind::Exchange);
        let (text, file) = text_and_file(&mb);
        let tmp = Temp::new("lost-unchanged");
        let path = tmp.file();
        save(&path, &mb).unwrap();
        clear_cache();
        let mut now = opened_as(&path, Launch::default()).mailbox;
        let body = now.message(text).unwrap().body.text.clone();
        assert!(body.len() > INLINE_MAX, "in memory");
        lose(&path, &mb, text, file);
        // (The attachment is on disk alone: nobody has it any more.)
        let attachment = mb.message(file).unwrap().attachments[0].data.clone();
        found_missing(&path, &attachment);
        let other = *newest_first(&mb).iter().find(|id| **id != text && **id != file).unwrap();
        let before = fs::read(&path).unwrap();
        let saved = if changed { save_changed(&path, &mut now, other) } else { save(&path, &now).unwrap() };
        assert_eq!(saved.blobs, 1, "changed: {changed}");
        assert_eq!(fs::read(blob_file(&path, body.as_bytes())).unwrap(), body.as_bytes(), "changed: {changed}");
        assert_eq!(fs::read(&path).unwrap() == before, !changed, "a mailbox nobody changed isn't rewritten");
        // What nobody has is still missing, and asks for nothing at every save from here.
        assert_eq!(still_lost(&path), HashSet::from([Digest::of(&attachment)]), "changed: {changed}");
        assert!(Content.fetch(&path, &Ref::of(&attachment).to_model()).is_err());
        let again = save(&path, &now).unwrap();
        assert!(again.unchanged && again.blobs == 0, "changed: {changed}");
    }
}

/// Whether a message's content is in memory may change with nothing to say in the mailbox file:
/// what is written again goes by how the message is now.
#[test]
fn what_is_written_again_goes_by_what_is_in_memory_now() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("lost-relinked");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut now = opened_as(&path, Launch::default()).mailbox;
    // The text let go of, the attachment read; both saved as the file has them.
    let lean = evictable(&KeptNow::of(&path).unwrap(), text, now.message(text).unwrap()).unwrap();
    now.messages.insert(text, Arc::new(lean));
    let was = mb.message(file).unwrap().attachments[0].data.clone();
    let mut read = now.message(file).unwrap().clone();
    (read.attachments[0].data, read.attachments[0].kept) = (was.clone(), None);
    now.messages.insert(file, Arc::new(read));
    assert!(save(&path, &now).unwrap().unchanged);
    lose(&path, &mb, text, file);
    let body = mb.message(text).unwrap().body.text.clone();
    found_missing(&path, body.as_bytes());
    let other = *newest_first(&mb).iter().find(|id| **id != text && **id != file).unwrap();
    save_changed(&path, &mut now, other);
    assert!(!blob_file(&path, body.as_bytes()).exists(), "nothing is written for what isn't in memory");
    assert!(fs::read(blob_file(&path, &was)).unwrap() == *was);
}

/// Content written again, or found whole after all, is no longer thought missing, whether the
/// mailbox file was appended to or written whole; what isn't there still is.
#[test]
fn content_written_again_is_no_longer_thought_missing() {
    for whole in [false, true] {
        for back in [false, true] {
            let why = format!("whole: {whole}, back by itself: {back}");
            let mb = on_server(24, AccountKind::Exchange);
            let (text, file) = text_and_file(&mb);
            let tmp = Temp::new("lost-settled");
            let path = tmp.file();
            save(&path, &mb).unwrap();
            clear_cache();
            let mut now = opened_as(&path, Launch::default()).mailbox;
            lose(&path, &mb, text, file);
            let (body, attachment) = (mb.message(text).unwrap().body.text.clone(), mb.message(file).unwrap().attachments[0].data.clone());
            found_missing(&path, body.as_bytes());
            found_missing(&path, &attachment);
            if back {
                fs::write(blob_file(&path, body.as_bytes()), &body).unwrap();
            }
            if whole {
                lock(&shared(&path).state).disk = None;
            }
            let saved = save_changed(&path, &mut now, text);
            assert_eq!((saved.compacted, saved.blobs), (whole, usize::from(!back)), "{why}");
            assert_eq!(still_lost(&path), HashSet::from([Digest::of(&attachment)]), "{why}");
        }
    }
}

/// Parts of a message that come one save after another are each written, though all that was
/// found missing is there again by then.
#[test]
fn a_part_that_comes_in_a_later_save_is_written_too() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("lost-one-by-one");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut now = opened_as(&path, Launch::default()).mailbox;
    lose(&path, &mb, text, file);
    let was = mb.message(file).unwrap().attachments[0].data.clone();
    found_missing(&path, mb.message(text).unwrap().body.text.as_bytes());
    save_changed(&path, &mut now, text);
    assert!(still_lost(&path).is_empty());
    let m = now.message_mut(file).unwrap();
    (m.attachments[0].data, m.attachments[0].kept) = (was.clone(), None);
    save(&path, &now).unwrap();
    assert!(fs::read(blob_file(&path, &was)).unwrap() == *was);
}

/// Content that can't be written again, its folder out of reach, never stops the mailbox from
/// being saved; it is written once it can be. New content that can't be written still does.
#[test]
fn a_folder_that_cannot_be_written_to_stops_no_save_that_adds_nothing() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("lost-out-of-reach");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut now = opened_as(&path, Launch::default()).mailbox;
    let body = now.message(text).unwrap().body.text.clone();
    let dir = blob_dir(&path);
    let away = path.with_file_name("away");
    fs::rename(&dir, &away).unwrap();
    // Something that is no folder in its place.
    fs::write(&dir, b"x").unwrap();
    let attachment = mb.message(file).unwrap().attachments[0].data.clone();
    assert!(Content.fetch(&path, &Ref::of(&attachment).to_model()).is_err());
    assert!(!save_changed(&path, &mut now, text).unchanged);
    let mut more = now.clone();
    more.message_mut(text).unwrap().body.text = long_text(88_001);
    assert!(save(&path, &more).is_err());
    fs::remove_file(&dir).unwrap();
    save_changed(&path, &mut now, file);
    assert_eq!(fs::read(blob_file(&path, body.as_bytes())).unwrap(), body.as_bytes());
}

/// A part whose file is known to be damaged isn't let go of: the copy in memory is the only one.
#[test]
fn a_part_whose_file_is_damaged_is_not_let_go_of() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, _) = text_and_file(&mb);
    let tmp = Temp::new("lost-only-copy");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let now = opened_as(&path, Launch::default()).mailbox;
    let m = now.message(text).unwrap();
    let damaged = blob_file(&path, m.body.text.as_bytes());
    let mut bytes = fs::read(&damaged).unwrap();
    bytes[0] ^= 1;
    fs::write(&damaged, &bytes).unwrap();
    assert!(Content.fetch_fresh(&path, &Ref::of(m.body.text.as_bytes()).to_model()).is_err());
    assert!(evictable(&KeptNow::of(&path).unwrap(), text, m).is_none_or(|lean| lean.body.text == m.body.text));
    // And it is written over at the next save, though nobody changed the message.
    save(&path, &now).unwrap();
    assert_eq!(fs::read(&damaged).unwrap(), m.body.text.as_bytes());
}

/// The same of content found gone as the mailbox was opened: once its message has it again, a save
/// that couldn't write it is made up for by a later one, though nobody changes the message.
#[test]
fn content_found_gone_at_opening_is_written_once_its_folder_can_be() {
    let mb = on_server(24, AccountKind::Exchange);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("lost-opened-out-of-reach");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    lose(&path, &mb, text, file);
    let mut now = opened_as(&path, Launch::default()).mailbox;
    let body = mb.message(text).unwrap().body.text.clone();
    assert!(still_lost(&path).contains(&Digest::of(body.as_bytes())), "found gone at the opening");
    // Its server sent it once more.
    now.messages.insert(text, mb.messages.get(&text).unwrap().clone());
    let dir = blob_dir(&path);
    let away = path.with_file_name("away");
    fs::rename(&dir, &away).unwrap();
    fs::write(&dir, b"x").unwrap();
    save_changed(&path, &mut now, text);
    fs::remove_file(&dir).unwrap();
    fs::rename(&away, &dir).unwrap();
    let other = *newest_first(&mb).iter().find(|id| **id != text && **id != file).unwrap();
    save_changed(&path, &mut now, other);
    assert_eq!(fs::read(blob_file(&path, body.as_bytes())).unwrap(), body.as_bytes());
}

/// [`on_server`], in a Microsoft account kept in step by IMAP: one that can switch to Graph.
fn on_microsoft_imap(messages: usize) -> Mailbox {
    let mut mb = on_server(messages, AccountKind::Imap);
    let account = mb.accounts[0].id;
    mb.account_mut(account).unwrap().oauth = Some(mailcraft_model::OAuth::default());
    mb
}

/// The files beside the mailbox that a switch to Graph made: its backup, and what goes with it.
fn backups(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains("(backup ")).collect()
}

#[test]
fn the_backup_before_a_switch_to_graph_holds_what_is_only_on_disk() {
    let mb = on_microsoft_imap(24);
    let tmp = Temp::new("graph-backup-whole");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    assert!(s.mailbox.messages.values().any(|m| !m.is_loaded()), "nothing of it is in memory");
    // As the window has it written, off its own thread.
    let (target, copy) = crate::cmd::graph_switch::prepare_backup(&s, s.mailbox.accounts[0].id).unwrap();
    save_copy(&path, &target, &copy).unwrap();
    assert!(crate::io::read_mailbox(&fs::read(&target).unwrap()).unwrap() == mb);
    // And as the switch writes it itself.
    let r = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap();
    assert_eq!(r["switched"].as_bool(), Some(true));
    let backup = PathBuf::from(r["backup"].as_str().unwrap());
    assert_ne!(backup, target);
    assert!(crate::io::read_mailbox(&fs::read(&backup).unwrap()).unwrap() == mb);
}

/// What is still to be sent or uploaded waits in the backup as it does in the mailbox: nothing of it
/// is lost, so nothing of it is held back.
#[test]
fn the_backup_before_a_switch_to_graph_holds_nothing_back() {
    let mut mb = on_microsoft_imap(24);
    let (text, file) = text_and_file(&mb);
    let account = mb.accounts[0].id;
    let of_kind = |kind| mb.folder_of_kind(account, kind).unwrap();
    let (outbox, drafts) = (of_kind(mailcraft_model::FolderKind::Outbox), of_kind(mailcraft_model::FolderKind::Drafts));
    // (As Send leaves it: a new message, with no number of a server's.)
    let m = mb.message_mut(file).unwrap();
    (m.folder, m.uid, m.synced) = (outbox, 0, None);
    let m = mb.message_mut(text).unwrap();
    (m.folder, m.draft) = (drafts, true);
    m.server_draft = Some(mailcraft_model::sync::ServerDraft { marker: "mark".into(), pending: true, saves: 1, ..Default::default() });
    let tmp = Temp::new("graph-backup-goes");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let s = session_at(&path);
    let (target, copy) = crate::cmd::graph_switch::prepare_backup(&s, account).unwrap();
    save_copy(&path, &target, &copy).unwrap();
    assert!(crate::io::read_mailbox(&fs::read(&target).unwrap()).unwrap() == mb);
}

#[test]
fn a_switch_to_graph_changes_nothing_when_its_backup_would_miss_something() {
    let mb = on_microsoft_imap(24);
    let (text, file) = text_and_file(&mb);
    for (n, id) in [text, file].into_iter().enumerate() {
        let tmp = Temp::new(&format!("graph-backup-missing-{n}"));
        let path = tmp.file();
        save(&path, &mb).unwrap();
        clear_cache();
        let mut s = session_at(&path);
        let m = mb.message(id).unwrap();
        let blob = blob_file(&path, if id == text { m.body.text.as_bytes() } else { &m.attachments[0].data });
        let aside = tmp.0.join("aside");
        fs::rename(&blob, &aside).unwrap();
        if id == text {
            // Shown while it couldn't be read: the message says so in its place from then on.
            assert!(s.load_where(text, |_| false).is_err());
        }
        let e = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap_err().to_string();
        assert!(e.contains("so nothing was changed") && e.contains(&format!("\"{}\"", m.subject)), "{e}");
        assert!(e.contains("in Inbox of ") && e.contains("deletes it on its mail server too"), "{e}");
        assert!(s.mailbox.accounts[0].on_imap_with_microsoft() && s.mailbox.messages.len() == mb.messages.len());
        assert_eq!(s.mailbox.accounts[0].graph_switch, mb.accounts[0].graph_switch);
        assert_eq!(backups(&tmp.0), Vec::<PathBuf>::new());
        // There again, the switch goes on, with all of it in the backup.
        fs::rename(&aside, &blob).unwrap();
        let r = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap();
        assert!(crate::io::read_mailbox(&fs::read(r["backup"].as_str().unwrap()).unwrap()).unwrap() == mb);
    }
}

/// (One file holds 16 MB under test: `MAX_MAILBOX_JSON`.)
#[test]
fn a_mailbox_too_large_for_the_backup_does_not_switch_to_graph_and_says_so() {
    let mut mb = on_microsoft_imap(8);
    for (n, id) in mb.messages.keys().copied().collect::<Vec<_>>().into_iter().enumerate() {
        let file = mailcraft_model::Attachment::new("plan.bin", "application/octet-stream", vec![n as u8; 2 << 20]);
        mb.message_mut(id).unwrap().attachments.push(file);
    }
    let tmp = Temp::new("graph-backup-large");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    let before = s.mailbox.clone();
    let e = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap_err().to_string();
    assert_eq!(e, "your mailbox is too large for the copy that is saved first, so nothing was changed");
    assert!(s.mailbox == before);
    assert_eq!(backups(&tmp.0), Vec::<PathBuf>::new());
}

/// What the refusal says to do does help, for a message of the account and for one that only is on this
/// computer; an ordinary delete doesn't, as the copy holds Deleted Items too.
#[test]
fn a_message_that_stops_the_switch_does_not_once_it_is_deleted_permanently() {
    for local in [false, true] {
        let mut mb = on_microsoft_imap(24);
        let account = mb.accounts[0].id;
        let (text, _) = text_and_file(&mb);
        if local {
            let here = mb.add_account(mailcraft_model::Account { name: "On this computer".into(), ..Default::default() });
            let folder = mb.add_folder(here, None, "Recipes").unwrap();
            let m = mb.message_mut(text).unwrap();
            (m.account, m.folder, m.uid, m.synced) = (here, folder, 0, None);
        }
        let tmp = Temp::new(&format!("graph-backup-way-out-{local}"));
        let path = tmp.file();
        save(&path, &mb).unwrap();
        clear_cache();
        let mut s = session_at(&path);
        fs::remove_file(blob_file(&path, mb.message(text).unwrap().body.text.as_bytes())).unwrap();
        let switch = |s: &mut Session| s.run("account.graphSwitch", &json!({"account": account, "answer": "switchWithout"}));
        let e = switch(&mut s).unwrap_err().to_string();
        assert!(e.contains("deleted it permanently"), "{e}");
        assert_eq!((e.contains("in Recipes of On this computer"), e.contains("mail server")), (local, !local), "{e}");
        s.run("mail.delete", &json!({"ids": [text]})).unwrap();
        let e = switch(&mut s).unwrap_err().to_string();
        assert!(e.contains("in Deleted Items of "), "{e}");
        s.run("mail.deletePermanently", &json!({"ids": [text]})).unwrap();
        assert_eq!(switch(&mut s).unwrap()["switched"].as_bool(), Some(true), "{local}");
    }
}

/// (One message holds 4 MB under test: `stream::MAX_ITEM`.)
#[test]
fn a_message_too_large_for_the_backup_is_named_with_what_to_do() {
    let mut mb = on_microsoft_imap(8);
    let id = *mb.messages.keys().nth(3).unwrap();
    let m = mb.message_mut(id).unwrap();
    m.subject = "Site plans".into();
    m.attachments.push(mailcraft_model::Attachment::new("plan.bin", "application/octet-stream", vec![7; 5 << 20]));
    let tmp = Temp::new("graph-backup-large-message");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    let e = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap_err().to_string();
    assert!(e.starts_with("the message \"Site plans\" is too large for the copy"), "{e}");
    assert!(e.contains("remove them from the message, or delete the message permanently"), "{e}");
    assert!(!e.contains("another folder"), "advice for another command: {e}");
    assert!(s.mailbox.accounts[0].on_imap_with_microsoft());
    assert_eq!(backups(&tmp.0), Vec::<PathBuf>::new());
    // And what it says to do helps.
    let plan = s.mailbox.message(id).unwrap().attachments.iter().position(|a| a.name == "plan.bin").unwrap();
    s.run("mail.removeAttachment", &json!({"id": id, "index": plan})).unwrap();
    assert_eq!(s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap()["switched"].as_bool(), Some(true));
}

/// A copy MailCraft was closed in the middle of is as large as the mailbox, and in the clear: a later
/// start takes it away. Nothing else beside the mailbox is touched.
#[test]
fn a_backup_never_finished_is_swept_once_it_is_old() {
    let tmp = Temp::new("graph-backup-unfinished");
    let path = tmp.file();
    save(&path, &mailbox(4)).unwrap();
    let name = path.file_name().unwrap().to_str().unwrap().to_string();
    let (stem, ext) = name.rsplit_once('.').unwrap();
    let backup = format!("{stem} (backup 2026-12-30).{ext}");
    let second = format!("{stem} (backup 2026-12-30, 2).{ext}");
    let ours = [format!("{backup}.4711-1a2b-0.tmp"), format!("{second}.4711-1a2b-3.tmp")];
    let not_ours = [
        backup.clone(),
        format!("{backup}.tmp"),
        format!("{backup}.notes.tmp"),
        format!("{backup}.4711-1a2b-0.tmp.txt"),
        format!("{stem} (backup of mine).{ext}.4711-1a2b-0.tmp"),
        format!("other (backup 2026-12-30).{ext}.4711-1a2b-0.tmp"),
    ];
    for name in ours.iter().chain(&not_ours) {
        fs::write(tmp.0.join(name), b"{}").unwrap();
        age(&tmp.0.join(name), Duration::from_secs(3600));
    }
    // One that is being written now is left.
    age(&tmp.0.join(&ours[1]), Duration::from_secs(30));
    assert_eq!(sweep(&path, GRACE).unwrap().removed, 1);
    assert!(!tmp.0.join(&ours[0]).exists() && tmp.0.join(&ours[1]).exists());
    age(&tmp.0.join(&ours[1]), Duration::from_secs(3600));
    assert_eq!(sweep(&path, GRACE).unwrap().removed, 1);
    for name in &not_ours {
        assert!(tmp.0.join(name).exists(), "{name}");
    }
    // Nor what goes by such a name and isn't a file of ours, however old: a folder, a link (or what it
    // leads to), or a file whose time is still to come.
    let folder = tmp.0.join(format!("{backup}.4711-1a2b-5.tmp"));
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("kept"), b"kept").unwrap();
    let ahead = tmp.0.join(format!("{backup}.4711-1a2b-6.tmp"));
    fs::write(&ahead, b"{}").unwrap();
    fs::OpenOptions::new().write(true).open(&ahead).unwrap().set_modified(SystemTime::now() + Duration::from_secs(86_400)).unwrap();
    #[cfg(unix)]
    let link = tmp.0.join(format!("{backup}.4711-1a2b-7.tmp"));
    #[cfg(unix)]
    std::os::unix::fs::symlink(tmp.0.join(&backup), &link).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(sweep(&path, Duration::ZERO).unwrap().removed, 0);
    assert!(folder.join("kept").exists() && ahead.exists() && tmp.0.join(&backup).exists());
    #[cfg(unix)]
    assert!(fs::symlink_metadata(&link).is_ok());
}

/// Found gone at opening, which says so: it comes down again with the rest of the account's mail.
#[test]
fn mail_that_waits_to_be_downloaded_again_does_not_stop_a_switch_to_graph() {
    let mb = on_microsoft_imap(24);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("graph-backup-asked");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    lose(&path, &mb, text, file);
    let opened = opened_as(&path, Launch::default());
    assert_eq!((opened.unavailable, opened.again), (2, 2));
    let mut s = Session::new(opened.mailbox);
    s.path = Some(path.clone());
    let r = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap();
    let read = crate::io::read_mailbox(&fs::read(r["backup"].as_str().unwrap()).unwrap()).unwrap();
    assert!(asked(&read, text) && asked(&read, file));
    assert_eq!(read.messages.values().filter(|m| m.unfetched).count(), 2);
}

/// The mailbox goes on while its copy is written, on a thread of its own: what is taken out of it and
/// saved meanwhile is in the copy as it was when the switch was asked for (#3336 review).
#[test]
fn what_goes_while_the_backup_is_written_is_still_in_it() {
    let mb = on_microsoft_imap(24);
    let (text, file) = text_and_file(&mb);
    let tmp = Temp::new("graph-backup-meanwhile");
    let path = tmp.file();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_at(&path);
    let (target, copy) = crate::cmd::graph_switch::prepare_backup(&s, s.mailbox.accounts[0].id).unwrap();
    let writing = being_copied(&path);
    let kept: Vec<_> = [text, file].iter().flat_map(|id| kept_refs(s.mailbox.message(*id).unwrap())).collect();
    for id in [text, file] {
        s.mailbox.messages.remove(&id);
    }
    // (As mail outside the mail to keep offline goes, and an account's that is removed: at once.)
    assert_eq!(forget_when_saved(&path, 1, kept.iter().copied()), 0);
    save(&path, &s.mailbox).unwrap();
    assert_eq!(forget_due(&path, 1).removed, 0);
    assert_eq!(sweep(&path, Duration::ZERO).unwrap().removed, 0);
    clear_cache();
    save_copy(&path, &target, &copy).unwrap();
    assert!(crate::io::read_mailbox(&fs::read(&target).unwrap()).unwrap() == mb);
    // The copy written, they go with the next save.
    drop((writing, copy));
    assert!(forget_due(&path, 2).removed > 0);
}

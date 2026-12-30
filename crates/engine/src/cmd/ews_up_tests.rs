// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What goes up from an Exchange server account (#252, E6), as the engine works it out from the
//! difference with what the server last said and takes in what became of it, with results made by
//! hand: the changes of messages and folders and their undo, drafts, sending and a send held,
//! and the Safe and Blocked Senders lists on new mail. (Against `mailcraft-ews`'s stand-in:
//! `apps/mailcraft/src/ews_up_flow.rs`.)

use mailcraft_model::sync::{
    ChangeOutcome, DraftDone, EwsFolderDeltas, EwsMessagePage, FolderChange, FolderChangeDone, GraphFolder, GraphMessage, MessageChange,
    MessageChangeDone, MessageOutcome, SendDone, SendOutcome, ServerMessage,
};
use mailcraft_model::{Address, FolderKind, Id, Message, Queued};
use serde_json::{Value, json};

use super::{apply_ews_mail, ews_inbox_request, ews_mail_request};
use crate::Session;

const ME: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

fn folder(id: &str, name: &str, kind: FolderKind) -> GraphFolder {
    GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() }
}

pub(crate) fn piece(account: Id) -> mailcraft_model::sync::EwsMailResult {
    mailcraft_model::sync::EwsMailResult { account, email: ME.into(), url: URL.into(), ..Default::default() }
}

/// An Exchange server account with its folders listed and two messages in its Inbox.
pub(crate) fn setup() -> (Session, Id, Id, Id) {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap()["id"].as_u64().unwrap();
    let list = vec![
        folder("F1", "Inbox", FolderKind::Inbox),
        folder("F2", "Sent Items", FolderKind::Sent),
        folder("F3", "Drafts", FolderKind::Drafts),
        folder("F4", "Deleted Items", FolderKind::Deleted),
        folder("F6", "Junk Email", FolderKind::Junk),
        folder("F5", "Projects", FolderKind::Custom),
    ];
    let deltas = EwsFolderDeltas { changed: list, afresh: true, ..Default::default() };
    apply_ews_mail(&mut s, mailcraft_model::sync::EwsMailResult { folders: Some(deltas), hierarchy: "H".into(), partial: true, ..piece(account) })
        .unwrap();
    let message = |id: &str, from: &str, subject: &str| GraphMessage {
        server: ServerMessage { id: id.into(), folder: "F1".into(), change_key: "CK".into(), ..Default::default() },
        message_id: format!("{id}@example.org"),
        subject: subject.into(),
        from: Address::new("Zoe", from),
        to: vec![Address::new("Ada", ME)],
        sent: 900,
        received: 1_000,
        preview: subject.into(),
        ..Default::default()
    };
    let page = EwsMessagePage {
        folder: "F1".into(),
        messages: vec![message("A1", "zoe@example.org", "Kickoff"), message("A2", "zoe@example.org", "Budget")],
        afresh: true,
        last: true,
        state: "S1".into(),
        ..Default::default()
    };
    apply_ews_mail(&mut s, mailcraft_model::sync::EwsMailResult { pages: vec![page], partial: true, ..piece(account) }).unwrap();
    let id = |server: &str| s.mailbox.messages.values().find(|m| m.server.as_ref().is_some_and(|x| x.id == server)).map(|m| m.id).unwrap();
    let (a, b) = (id("A1"), id("A2"));
    (s, account, a, b)
}

fn changes(s: &Session, account: Id) -> Vec<MessageChange> {
    ews_mail_request(s, account, false).unwrap().messages
}

pub(crate) fn took(s: &mut Session, account: Id, result: mailcraft_model::sync::EwsMailResult) -> Value {
    apply_ews_mail(s, mailcraft_model::sync::EwsMailResult { account, ..result }).unwrap()
}

#[test]
fn nothing_changed_here_sends_nothing_and_the_inbox_pass_never_does() {
    let (s, account, ..) = setup();
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.changes.is_empty() && request.messages.is_empty() && request.drafts.is_empty() && request.sends.is_empty());
    assert_eq!(crate::cmd::account::unpushed(&s, account), 0);
}

#[test]
fn read_flag_category_importance_and_a_move_go_up_and_are_counted() {
    let (mut s, account, a, b) = setup();
    s.run("mail.markRead", &json!({"ids": [a]})).unwrap();
    s.run("mail.flag", &json!({"id": a})).unwrap();
    s.run("mail.categorize", &json!({"ids": [b], "category": "Blue category"})).unwrap();
    let projects = s.mailbox.folder_by_server(account, "F5").unwrap();
    s.run("mail.move", &json!({"ids": [b], "folder": projects})).unwrap();
    let all = changes(&s, account);
    assert!(all.iter().any(|c| matches!(c, MessageChange::Update { id, read: Some(true), flag: Some(_), .. } if id == "A1")), "{all:?}");
    assert!(all.iter().any(|c| matches!(c, MessageChange::Move { id, to, .. } if id == "A2" && to == "F5")), "{all:?}");
    assert!(all.iter().any(|c| matches!(c, MessageChange::Update { id, categories: Some(_), .. } if id == "A2")), "{all:?}");
    assert_eq!(crate::cmd::account::unpushed(&s, account), 3);
}

#[test]
fn a_move_takes_the_new_id_and_undo_is_another_change() {
    let (mut s, account, a, b) = setup();
    s.run("mail.markRead", &json!({"ids": [a]})).unwrap();
    let projects = s.mailbox.folder_by_server(account, "F5").unwrap();
    s.run("mail.move", &json!({"ids": [b], "folder": projects})).unwrap();
    let done: Vec<MessageChangeDone> = changes(&s, account)
        .into_iter()
        .map(|change| {
            let outcome = match &change {
                MessageChange::Move { .. } => MessageOutcome::Done { categories: None, flag: None, folder: "F5".into(), id: "B2-new".into() },
                _ => MessageOutcome::Done { categories: None, flag: None, folder: String::new(), id: String::new() },
            };
            MessageChangeDone { change, outcome, there: None }
        })
        .collect();
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { messages: done, partial: true, ..piece(account) });
    assert_eq!(said["pushed"], 2);
    let moved = s.mailbox.message(b).unwrap().server.as_ref().unwrap();
    assert_eq!((moved.id.as_str(), moved.folder.as_str()), ("B2-new", "F5"));
    assert!(changes(&s, account).is_empty());
    // Undo is a reverse change: it goes up as the next run's.
    s.run("edit.undo", &json!({})).unwrap();
    let back = changes(&s, account);
    assert!(back.iter().any(|c| matches!(c, MessageChange::Move { id, to, .. } if id == "B2-new" && to == "F1")), "{back:?}");
    s.run("edit.undo", &json!({})).unwrap();
    assert!(changes(&s, account).iter().any(|c| matches!(c, MessageChange::Update { id, read: Some(false), .. } if id == "A1")));
}

#[test]
fn a_refusal_is_put_back_and_said() {
    let (mut s, account, a, _) = setup();
    s.run("mail.markRead", &json!({"ids": [a]})).unwrap();
    let change = changes(&s, account).remove(0);
    let said = took(
        &mut s,
        account,
        mailcraft_model::sync::EwsMailResult {
            messages: vec![MessageChangeDone { change, outcome: MessageOutcome::Refused { status: 403 }, there: None }],
            ..piece(account)
        },
    );
    assert!(!s.mailbox.message(a).unwrap().read, "put back to how the server has it");
    assert!(said["errors"].to_string().contains("may not change"), "{said}");
}

#[test]
fn folders_made_renamed_and_deleted_go_up_and_come_back_as_the_servers() {
    let (mut s, account, ..) = setup();
    s.run("folder.new", &json!({"name": "Apollo", "parent": s.mailbox.folder_by_server(account, "F5")})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    let [FolderChange::Create { folder, name, parent, .. }] = request.changes.as_slice() else { panic!("{:?}", request.changes) };
    assert_eq!((name.as_str(), parent.as_str()), ("Apollo", "F5"));
    let change = request.changes[0].clone();
    let there = GraphFolder { id: "F9".into(), name: "Apollo".into(), parent: "F5".into(), kind: FolderKind::Custom, ..Default::default() };
    let done = FolderChangeDone { change, outcome: mailcraft_model::sync::ChangeOutcome::Done { folder: there } };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { changes: vec![done], partial: true, ..piece(account) });
    assert_eq!(s.mailbox.folder(*folder).unwrap().server.as_ref().unwrap().id, "F9");
    s.run("folder.rename", &json!({"id": *folder, "name": "Apollo 11"})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(matches!(request.changes.as_slice(), [FolderChange::Rename { id, name, .. }] if id == "F9" && name == "Apollo 11"));
}

#[test]
fn mail_moved_into_the_archive_makes_it_on_the_server_once_and_the_move_follows() {
    let (mut s, account, a, _) = setup();
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    // An empty Archive is not made on the server: nothing asked for it.
    assert!(ews_mail_request(&s, account, false).unwrap().changes.is_empty());
    s.run("mail.move", &json!({"ids": [a], "folder": archive})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    let [FolderChange::Create { folder, name, parent, parent_folder }] = request.changes.as_slice() else { panic!("{:?}", request.changes) };
    // At the top of the mail, named Archive; the Outbox is never made.
    assert_eq!((*folder, name.as_str(), parent.as_str(), *parent_folder), (archive, "Archive", "", None));
    // The move waits on the folder made in the same run.
    assert!(
        request
            .messages
            .iter()
            .any(|c| matches!(c, MessageChange::Move { id, to, to_folder, .. } if id == "A1" && to.is_empty() && *to_folder == Some(archive))),
        "{:?}",
        request.messages
    );
    let there = GraphFolder { id: "FA".into(), name: "Archive".into(), parent: String::new(), kind: FolderKind::Custom, ..Default::default() };
    let made = FolderChangeDone { change: request.changes[0].clone(), outcome: mailcraft_model::sync::ChangeOutcome::Done { folder: there } };
    let moved = MessageChangeDone {
        change: request.messages[0].clone(),
        outcome: MessageOutcome::Done { categories: None, flag: None, folder: "FA".into(), id: "A1-moved".into() },
        there: None,
    };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { changes: vec![made], messages: vec![moved], partial: true, ..piece(account) });
    let f = s.mailbox.folder(archive).unwrap();
    assert_eq!((f.kind, f.server.as_ref().map(|server| server.id.as_str())), (FolderKind::Archive, Some("FA")));
    assert_eq!(s.mailbox.message(a).unwrap().server.as_ref().unwrap().folder, "FA");
    // The next run asks for nothing: the folder is not made twice.
    let next = ews_mail_request(&s, account, false).unwrap();
    assert!(next.changes.is_empty() && next.messages.is_empty(), "{:?} {:?}", next.changes, next.messages);
    // And the server's listing of it, as a folder like another, is the same folder.
    let deltas = EwsFolderDeltas { changed: vec![folder_at("FA", "Archive")], ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { folders: Some(deltas), hierarchy: "H2".into(), partial: true, ..piece(account) });
    assert_eq!(s.mailbox.folders.iter().filter(|f| f.account == account && f.name == "Archive").count(), 1);
    assert!(ews_mail_request(&s, account, false).unwrap().changes.is_empty());
}

pub(crate) fn folder_at(id: &str, name: &str) -> GraphFolder {
    folder(id, name, FolderKind::Custom)
}

#[test]
fn an_archive_the_server_has_already_is_the_archive_and_is_not_made() {
    let (mut s, account, a, _) = setup();
    let deltas = EwsFolderDeltas { changed: vec![folder_at("FA", "Archive")], ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { folders: Some(deltas), hierarchy: "H2".into(), partial: true, ..piece(account) });
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    assert_eq!(s.mailbox.folder(archive).unwrap().server.as_ref().map(|server| server.id.as_str()), Some("FA"));
    assert_eq!(s.mailbox.folders.iter().filter(|f| f.account == account && f.name == "Archive").count(), 1);
    s.run("mail.move", &json!({"ids": [a], "folder": archive})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.changes.is_empty(), "{:?}", request.changes);
    assert!(request.messages.iter().any(|c| matches!(c, MessageChange::Move { id, to, .. } if id == "A1" && to == "FA")), "{:?}", request.messages);
}

#[test]
fn a_draft_saved_goes_up_is_taken_in_and_a_send_is_held_when_its_answer_was_lost() {
    let (mut s, account, ..) = setup();
    s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": "Hello"})).unwrap();
    let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    assert!(s.mailbox.message(draft).unwrap().server_draft.as_ref().is_some_and(|d| d.pending && !d.marker.is_empty()));
    let request = ews_mail_request(&s, account, false).unwrap();
    assert_eq!(request.drafts.len(), 1);
    assert_eq!(crate::cmd::account::unpushed(&s, account), 1);
    let up = request.drafts[0].clone();
    let done = DraftDone {
        change: up,
        id: "D1".into(),
        folder: "F3".into(),
        change_key: "CK2".into(),
        fields: true,
        attachments: Some(vec![]),
        ..Default::default()
    };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { drafts: vec![done], partial: true, ..piece(account) });
    let m = s.mailbox.message(draft).unwrap();
    assert_eq!((m.server.as_ref().unwrap().id.as_str(), m.server_draft.as_ref().unwrap().pending), ("D1", false));
    assert_eq!(crate::cmd::account::unpushed(&s, account), 0);
    // Written and sent: it waits in the Outbox, and goes as the draft the server has.
    s.run("compose.send", &json!({})).unwrap();
    s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": "Second"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    // (Recorded as the run asked for records how each goes.)
    crate::cmd::graph_send::note_sends(&mut s, &request.sends);
    assert_eq!(request.sends.len(), 2);
    // The answer to one was lost: held, said so, not sent again by itself.
    let lost = request.sends[1].message;
    let sent = SendDone {
        message: lost,
        outcome: SendOutcome::Held { lost: true, why: String::new() },
        draft: None,
        draft_left: String::new(),
        blind_sent: Vec::new(),
        filed_as: String::new(),
    };
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { sent: vec![sent], partial: true, ..piece(account) });
    let held = &s.mailbox.message(lost).unwrap().held;
    assert!(held.contains("may have been sent") && held.contains("from the server") && !held.contains("Microsoft"), "{held}");
    assert!(said["errors"].to_string().contains("may have been sent"), "{said}");
    let next = ews_mail_request(&s, account, false).unwrap();
    assert!(next.sends.iter().all(|send| send.message != lost), "a held message is not offered again");
    // The other went: it leaves the Outbox for Sent Items here, where the server's copy is taken
    // for it when it comes down.
    let went = request.sends[0].message;
    let sent = SendDone {
        message: went,
        outcome: SendOutcome::Sent,
        draft: None,
        draft_left: String::new(),
        blind_sent: Vec::new(),
        filed_as: String::new(),
    };
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { sent: vec![sent], ..piece(account) });
    let sent_items = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    assert!(s.mailbox.message(went).is_some_and(|m| m.folder == sent_items) && said["errors"].as_array().is_some());
    // Send Again puts the held one back.
    s.run("mail.sendAgain", &json!({"id": lost})).unwrap();
    assert!(ews_mail_request(&s, account, false).unwrap().sends.iter().any(|send| send.message == lost));
}

/// A message the server had no room for just now is offered to the next run, also once the program
/// was closed and started again; one it may have taken is not.
#[test]
fn a_message_that_waits_for_a_limit_to_pass_is_offered_again_after_a_restart() {
    let (mut s, account, ..) = setup();
    for subject in ["Waits", "In doubt"] {
        s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": subject})).unwrap();
        s.run("compose.send", &json!({})).unwrap();
    }
    let request = ews_mail_request(&s, account, false).unwrap();
    let handed: Vec<Id> = request.sends.iter().map(|send| send.message).collect();
    assert!(crate::cmd::graph_send::mark_sending(&mut s.mailbox, account, &handed));
    let waits = s.mailbox.messages.values().find(|m| m.subject == "Waits").unwrap().id;
    let told = SendDone { message: waits, outcome: SendOutcome::Waits, ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { sent: vec![told], partial: true, ..piece(account) });
    let kept = crate::io::write_mailbox(&s.mailbox).unwrap();
    let mut mailbox = crate::io::read_mailbox(&kept).unwrap();
    crate::cmd::graph_send::hold_unanswered(&mut mailbox, account, mailcraft_i18n::Lang::default(), &mut Vec::new());
    let s = Session::new(mailbox);
    let offered: Vec<_> = ews_mail_request(&s, account, false).unwrap().sends.iter().map(|send| send.message).collect();
    assert_eq!(offered, [waits]);
}

#[test]
fn a_saved_draft_goes_as_its_mime_and_a_draft_left_after_the_send_is_deleted_by_the_next_run() {
    let (mut s, account, ..) = setup();
    s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": "Hello"})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let up = ews_mail_request(&s, account, false).unwrap().drafts[0].clone();
    let done = DraftDone {
        change: up,
        id: "D1".into(),
        folder: "F3".into(),
        change_key: "CK2".into(),
        fields: true,
        attachments: Some(vec![]),
        ..Default::default()
    };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { drafts: vec![done], partial: true, ..piece(account) });
    s.run("compose.send", &json!({})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    crate::cmd::graph_send::note_sends(&mut s, &request.sends);
    // The message goes as its MIME, and names the draft the run takes away after a clear send.
    let [send] = request.sends.as_slice() else { panic!("{:?}", request.sends) };
    let queued = send.message;
    assert!(send.mime.as_ref().is_some_and(|m| m.subject == "Hello"));
    assert_eq!(send.draft.as_ref().map(|d| d.id.as_str()), Some("D1"));
    // It went, and the draft could not be taken away: the send is not offered again, and the
    // takeaway is an ordinary delete of the next run.
    let sent = SendDone {
        message: queued,
        outcome: SendOutcome::Sent,
        draft: None,
        draft_left: "D1".into(),
        blind_sent: Vec::new(),
        filed_as: String::new(),
    };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { sent: vec![sent], partial: true, ..piece(account) });
    let sent_items = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    assert!(s.mailbox.message(queued).is_some_and(|m| m.folder == sent_items && m.server.is_none()), "kept in Sent Items, not the draft's server id");
    let next = ews_mail_request(&s, account, false).unwrap();
    assert!(next.sends.is_empty());
    assert!(next.messages.contains(&MessageChange::Delete { id: "D1".into() }), "{:?}", next.messages);
}

/// The run tells of the send before it takes the draft away, and then of that: nothing is left to
/// ask the next run for, and nothing kept of a draft that is gone.
#[test]
fn a_draft_taken_away_after_its_send_was_told_of_leaves_nothing_to_do() {
    // As the run tells of it, the send first; and both at once, as a caller that takes a whole
    // run in may have it.
    for at_once in [false, true] {
        draft_taken_away_after_its_send(at_once);
    }
}

fn draft_taken_away_after_its_send(at_once: bool) {
    let (mut s, account, ..) = setup();
    s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": "Hello"})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let up = ews_mail_request(&s, account, false).unwrap().drafts[0].clone();
    let done = DraftDone { change: up, id: "D1".into(), folder: "F3".into(), fields: true, attachments: Some(vec![]), ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { drafts: vec![done], partial: true, ..piece(account) });
    s.run("compose.send", &json!({})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    crate::cmd::graph_send::note_sends(&mut s, &request.sends);
    let message = request.sends[0].message;
    let sent = SendDone { message, outcome: SendOutcome::Sent, draft: None, draft_left: "D1".into(), ..Default::default() };
    let mut told = mailcraft_model::sync::EwsMailResult { sent: vec![sent], partial: true, ..piece(account) };
    if !at_once {
        took(&mut s, account, std::mem::take(&mut told));
        assert!(s.mailbox.message(message).is_some_and(|m| !m.sending));
    }
    let outcome = MessageOutcome::Gone;
    let messages = vec![MessageChangeDone { change: MessageChange::Delete { id: "D1".into() }, outcome, there: None }];
    told.absorb(mailcraft_model::sync::EwsMailResult { messages, partial: true, ..piece(account) });
    took(&mut s, account, told);
    assert_eq!(ews_mail_request(&s, account, false).unwrap().messages, Vec::new());
    assert!(!s.mailbox.sent_draft_left(account, "", "D1"));
}

/// The draft the server still has after its send (the takeaway failed) is listed by the same run's
/// read of Drafts: the message that went must not come back to the owner as a draft again, where
/// it can be sent a second time.
#[test]
fn a_draft_left_on_the_server_after_its_send_does_not_come_back_as_a_draft() {
    draft_left_after_send_stays_gone("D1", false);
}

/// The save was never answered and the draft could not be looked for: only its marker is known,
/// and the listing has the server's own id.
#[test]
fn a_draft_known_only_by_its_marker_does_not_come_back_after_its_send() {
    draft_left_after_send_stays_gone(&mailcraft_model::sync::marker_id("mark-9"), false);
}

/// The server refused the delete: the queued delete is gone, and the draft still must not return.
#[test]
fn a_draft_whose_delete_is_refused_does_not_come_back_after_its_send() {
    draft_left_after_send_stays_gone("D1", true);
}

/// What the server holds is not the owner's to undo.
#[test]
fn an_undo_keeps_what_is_known_of_drafts_left_by_a_send() {
    let (mut s, account, a, _) = setup();
    s.run("mail.markRead", &json!({"id": a})).unwrap();
    s.mailbox.note_sent_draft_left(account, "m@example.org", "D1");
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.sent_draft_left(account, "", "D1"));
}

/// A copy of a refused send changed in another program is a draft of the owner's again, even with
/// the Message-ID of a message that went.
#[test]
fn a_released_copy_comes_down_though_its_message_went() {
    let (mut s, account, ..) = setup();
    s.mailbox.set_aside_refused_copy(account, "D1", "CK1");
    s.mailbox.note_sent_draft_left(account, "m@example.org", "D0");
    let listed = GraphMessage {
        server: ServerMessage { id: "D1".into(), folder: "F3".into(), change_key: "CK2".into(), ..Default::default() },
        message_id: "m@example.org".into(),
        subject: "Changed there".into(),
        draft: Some(true),
        received: 1_000,
        ..Default::default()
    };
    let page = EwsMessagePage { folder: "F3".into(), messages: vec![listed], afresh: true, last: true, state: "S3".into(), ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { pages: vec![page], partial: true, ..piece(account) });
    assert!(s.mailbox.messages.values().any(|m| m.subject == "Changed there"));
}

/// Sends a saved draft that the run left on the server as `left`, then reads Drafts with it still
/// listed (after a refused delete of it, with `refused`).
fn draft_left_after_send_stays_gone(left: &str, refused: bool) {
    let (mut s, account, ..) = setup();
    s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": "Hello"})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let up = ews_mail_request(&s, account, false).unwrap().drafts[0].clone();
    let done = DraftDone {
        change: up,
        id: "D1".into(),
        folder: "F3".into(),
        change_key: "CK2".into(),
        fields: true,
        attachments: Some(vec![]),
        ..Default::default()
    };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { drafts: vec![done], partial: true, ..piece(account) });
    s.run("compose.send", &json!({})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    crate::cmd::graph_send::note_sends(&mut s, &request.sends);
    let [send] = request.sends.as_slice() else { panic!("{:?}", request.sends) };
    let queued = send.message;
    let message_id = s.mailbox.message(queued).unwrap().message_id.clone();
    // It went, the draft could not be taken away, and the read of Drafts that follows in the same
    // run still lists it.
    let sent = SendDone {
        message: queued,
        outcome: SendOutcome::Sent,
        draft: None,
        draft_left: left.into(),
        blind_sent: Vec::new(),
        filed_as: String::new(),
    };
    let mut said = None;
    let mut sent = Some(sent);
    if refused {
        took(&mut s, account, mailcraft_model::sync::EwsMailResult { sent: sent.take().into_iter().collect(), partial: true, ..piece(account) });
        let change = MessageChange::Delete { id: left.into() };
        let messages = vec![MessageChangeDone { change, outcome: MessageOutcome::Refused { status: 400 }, there: None }];
        said = Some(took(&mut s, account, mailcraft_model::sync::EwsMailResult { messages, partial: true, ..piece(account) }));
    }
    let listed = GraphMessage {
        server: ServerMessage { id: "D1".into(), folder: "F3".into(), change_key: "CK2".into(), ..Default::default() },
        message_id,
        subject: "Hello".into(),
        from: Address::new("Ada", ME),
        to: vec![Address::new("Kit", "kit@example.org")],
        draft: Some(true),
        sent: 900,
        received: 1_000,
        ..Default::default()
    };
    let page = EwsMessagePage { folder: "F3".into(), messages: vec![listed], afresh: true, last: true, state: "S3".into(), ..Default::default() };
    took(
        &mut s,
        account,
        mailcraft_model::sync::EwsMailResult { sent: sent.into_iter().collect(), pages: vec![page], partial: true, ..piece(account) },
    );
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let back: Vec<(Id, String)> = s.mailbox.messages.values().filter(|m| m.folder == drafts).map(|m| (m.id, m.subject.clone())).collect();
    assert!(back.is_empty(), "the message that went is a draft again: {back:?}");
    let sent_items = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    assert!(s.mailbox.message(queued).is_some_and(|m| m.folder == sent_items), "it stays in Sent Items");
    if let Some(said) = said {
        // No notice of a delete the owner never asked for.
        assert!(!said["errors"].to_string().contains("delete"), "{said}");
    } else {
        // The takeaway of the server's copy is still asked for.
        let next = ews_mail_request(&s, account, false).unwrap();
        assert!(next.messages.contains(&MessageChange::Delete { id: left.into() }), "{:?}", next.messages);
    }
}

#[test]
fn the_inbox_pass_goes_up_with_nothing() {
    let (s, account, ..) = setup();
    let request = ews_inbox_request(&s, account).unwrap();
    assert!(request.messages.is_empty() && request.sends.is_empty() && request.drafts.is_empty() && request.changes.is_empty());
}

#[test]
fn a_blocked_sender_on_new_mail_goes_to_junk_and_that_move_goes_up() {
    let (mut s, account, a, _) = setup();
    // The owner blocks Zoe: the lists sort what arrives from now on.
    s.run("junk.blockSender", &json!({"id": a})).unwrap();
    let junk = s.mailbox.folder_of_kind(account, FolderKind::Junk).unwrap();
    let late = GraphMessage {
        server: ServerMessage { id: "A9".into(), folder: "F1".into(), ..Default::default() },
        message_id: "a9@example.org".into(),
        subject: "Buy now".into(),
        from: Address::new("Zoe", "zoe@example.org"),
        to: vec![Address::new("Ada", ME)],
        received: 2_000,
        ..Default::default()
    };
    let page = EwsMessagePage { folder: "F1".into(), messages: vec![late], from: "S1".into(), state: "S2".into(), last: true, ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { pages: vec![page], partial: true, ..piece(account) });
    let id = s.mailbox.messages.values().find(|m| m.subject == "Buy now").map(|m| m.id).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().folder, junk, "sorted by the Blocked Senders list as it arrives");
    assert!(changes(&s, account).iter().any(|c| matches!(c, MessageChange::Move { id, to, .. } if id == "A9" && to == "F6")));
}

#[test]
fn delete_for_good_goes_up_and_is_not_undone_there() {
    let (mut s, account, a, b) = setup();
    // Delete: into Deleted Items, a move.
    s.run("mail.delete", &json!({"ids": [a]})).unwrap();
    assert!(changes(&s, account).iter().any(|c| matches!(c, MessageChange::Move { id, to, .. } if id == "A1" && to == "F4")));
    // Delete for good (also what Delete in Deleted Items is): the server deletes it.
    s.run("mail.deletePermanently", &json!({"ids": [b]})).unwrap();
    assert!(s.mailbox.message(b).is_none());
    let all = changes(&s, account);
    let delete = all.iter().find(|c| matches!(c, MessageChange::Delete { id } if id == "A2")).unwrap_or_else(|| panic!("{all:?}")).clone();
    assert_eq!(crate::cmd::account::unpushed(&s, account), 2);
    let outcome = MessageOutcome::Done { categories: None, flag: None, folder: String::new(), id: String::new() };
    let done = MessageChangeDone { change: delete, outcome, there: None };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { messages: vec![done], partial: true, ..piece(account) });
    assert!(!changes(&s, account).iter().any(|c| matches!(c, MessageChange::Delete { .. })));
    // As for a Microsoft account, undo doesn't make it again on the server (it is said, and stays gone).
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.messages.values().all(|m| m.server.as_ref().is_none_or(|x| x.id != "A2")));
}

#[test]
fn a_copy_goes_up_and_takes_the_new_id() {
    let (mut s, account, a, _) = setup();
    let projects = s.mailbox.folder_by_server(account, "F5").unwrap();
    let copy = s.run("mail.copy", &json!({"ids": [a], "folder": projects})).unwrap()["copies"][0].as_u64().unwrap();
    let all = changes(&s, account);
    let change =
        all.iter().find(|c| matches!(c, MessageChange::Copy { id, to, .. } if id == "A1" && to == "F5")).unwrap_or_else(|| panic!("{all:?}")).clone();
    let done = MessageChangeDone {
        change,
        outcome: MessageOutcome::Done { categories: None, flag: None, folder: "F5".into(), id: "A1-copy".into() },
        there: None,
    };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { messages: vec![done], partial: true, ..piece(account) });
    let server = s.mailbox.message(copy).unwrap().server.as_ref().unwrap();
    assert_eq!((server.id.as_str(), server.folder.as_str()), ("A1-copy", "F5"));
    assert!(changes(&s, account).is_empty());
}

#[test]
fn undo_of_a_copy_the_server_made_goes_to_deleted_items_and_is_no_removal() {
    use crate::agent::{Verdict, check};
    let (mut s, account, a, _) = setup();
    let projects = s.mailbox.folder_by_server(account, "F5").unwrap();
    s.run("mail.copy", &json!({"ids": [a], "folder": projects})).unwrap();
    let change = changes(&s, account).into_iter().find(|c| matches!(c, MessageChange::Copy { .. })).unwrap();
    let done = MessageChangeDone {
        change,
        outcome: MessageOutcome::Done { categories: None, flag: None, folder: "F5".into(), id: "A1-copy".into() },
        there: None,
    };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { messages: vec![done], partial: true, ..piece(account) });
    assert_eq!(check(&s, "edit.undo", &json!({}), &[]), Verdict::Run);
    assert!(s.undo_taken(false).is_empty());
}

#[test]
fn undo_of_a_copy_the_server_has_not_made_asks_for_delete_failing_closed() {
    // Pinned: the copy is dropped here and never made there, which counts as a removal although
    // nothing of the server's goes away.
    use crate::agent::{Class, Verdict, check};
    let (mut s, account, a, _) = setup();
    let projects = s.mailbox.folder_by_server(account, "F5").unwrap();
    s.run("mail.copy", &json!({"ids": [a], "folder": projects})).unwrap();
    assert!(matches!(check(&s, "edit.undo", &json!({}), &[]), Verdict::Ask(Class::Delete, _)));
}

#[test]
fn a_folder_deleted_for_good_goes_up() {
    let (mut s, account, ..) = setup();
    let projects = s.mailbox.folder_by_server(account, "F5").unwrap();
    // The first delete moves it into Deleted Items; the second removes it for good.
    s.run("folder.delete", &json!({"id": projects})).unwrap();
    assert!(matches!(ews_mail_request(&s, account, false).unwrap().changes.as_slice(), [FolderChange::Move { id, .. }] if id == "F5"));
    s.run("folder.delete", &json!({"id": projects})).unwrap();
    assert!(s.mailbox.folder(projects).is_none());
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.changes.iter().any(|c| matches!(c, FolderChange::Delete { id, .. } if id == "F5")), "{:?}", request.changes);
}

/// The deletion of a folder that is gone from a server whose folder list never says that it ended is
/// refused, as the folder may be in what the list left out (#3189). It is said once, and that is the end
/// of it: the list read afresh doesn't bring the folder back, and the next run doesn't ask about it.
#[test]
fn a_refused_deletion_of_a_folder_that_is_gone_is_said_once_and_ends() {
    let (mut s, account, ..) = setup();
    let projects = s.mailbox.folder_by_server(account, "F5").unwrap();
    s.run("folder.delete", &json!({"id": projects})).unwrap();
    s.run("folder.delete", &json!({"id": projects})).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    assert_eq!(request.hierarchy, "H");
    let mut asked = request.changes;
    asked.retain(|c| matches!(c, FolderChange::Delete { id, .. } if id == "F5"));
    let refused = FolderChangeDone { change: asked.remove(0), outcome: ChangeOutcome::Refused { why: "it couldn't be checked".into() } };
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { changes: vec![refused], partial: true, ..piece(account) });
    assert_eq!(said["errors"], json!(["Couldn't delete a folder on the server: it couldn't be checked"]));
    // (The next run reads the folder list, and from its start: a folder kept comes back only there.)
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.list_folders && request.hierarchy.is_empty(), "{:?}", request.hierarchy);
    let kinds =
        [("F1", FolderKind::Inbox), ("F2", FolderKind::Sent), ("F3", FolderKind::Drafts), ("F4", FolderKind::Deleted), ("F6", FolderKind::Junk)];
    let afresh = EwsFolderDeltas { changed: kinds.map(|(id, kind)| folder(id, id, kind)).to_vec(), afresh: true, ..Default::default() };
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { folders: Some(afresh), hierarchy: "H2".into(), ..piece(account) });
    // (The run's end says what the run said again, for the status line, #3303; the window tells each line once.)
    assert_eq!(said["errors"], json!(["Couldn't delete a folder on the server: it couldn't be checked"]));
    assert!(s.mailbox.folder_by_server(account, "F5").is_none() && s.mailbox.queued.is_empty());
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.changes.is_empty() && request.hierarchy == "H2", "{:?}", request.changes);
}

/// 0.10.0 listed the server's Outbox as a folder of its own, and mail moved into it from this
/// computer stays only here (an Exchange server account doesn't put it on its server). When the
/// list leaves that Outbox out while it is empty (#747), such mail goes to a folder on this
/// computer and the folder goes, rather than staying for it and being made on the server with
/// every run, which the server refuses: its Outbox is there.
#[test]
fn mail_only_here_in_the_servers_outbox_left_out_is_kept_on_this_computer_and_the_folder_is_not_made_again() {
    let (mut s, account, ..) = setup();
    let listed = EwsFolderDeltas { changed: vec![folder("FO", "Outbox", FolderKind::Custom)], ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { folders: Some(listed), partial: true, ..piece(account) });
    let copy = s.mailbox.folder_by_server(account, "FO").unwrap();
    let local = s.mailbox.local_account();
    let notes = s.mailbox.add_folder(local, None, "Notes").unwrap();
    let mine = s.mailbox.add_message(Message { account: local, folder: notes, subject: "Mine".into(), ..Default::default() }).unwrap();
    s.run("mail.move", &json!({"ids": [mine], "folder": copy})).unwrap();
    let moved = s.mailbox.messages.values().find(|m| m.subject == "Mine").unwrap();
    assert!(moved.folder == copy && moved.account == account && moved.server.is_none(), "only here: {moved:?}");
    let left_out = EwsFolderDeltas { deleted: vec!["FO".into()], left_out: vec!["FO".into()], ..Default::default() };
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { folders: Some(left_out), partial: true, ..piece(account) });
    let told = said["errors"].to_string();
    assert!(told.contains("1 message that was only on this computer") && told.contains("Kept from ada@example.org"), "the owner is told: {told}");
    assert!(s.mailbox.folder(copy).is_none(), "the server's Outbox is left out");
    let kept = s.mailbox.messages.values().find(|m| m.subject == "Mine").unwrap();
    let there = s.mailbox.folder(kept.folder).unwrap();
    assert_eq!((there.account, there.name.as_str()), (local, "Kept from ada@example.org"));
    assert!(kept.account == local && kept.server.is_none());
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.changes.is_empty(), "nothing is made on the server: {:?}", request.changes);
    assert!(s.mailbox.folders.iter().filter(|f| f.account == account && f.name == "Outbox").all(|f| f.kind == FolderKind::Outbox));
}

/// The server's Outbox is listed (as a folder of its own) while mail is in it, and 0.10.0 listed it
/// always: put into `s` as the folder `FO`, with its local copy returned.
pub(super) fn with_listed_outbox(s: &mut Session, account: Id) -> Id {
    let listed = EwsFolderDeltas { changed: vec![folder("FO", "Outbox", FolderKind::Custom)], ..Default::default() };
    took(s, account, mailcraft_model::sync::EwsMailResult { folders: Some(listed), partial: true, ..piece(account) });
    s.mailbox.folder_by_server(account, "FO").unwrap()
}

pub(super) fn outbox_left_out() -> mailcraft_model::sync::EwsMailResult {
    let left_out = EwsFolderDeltas { deleted: vec!["FO".into()], left_out: vec!["FO".into()], ..Default::default() };
    mailcraft_model::sync::EwsMailResult { folders: Some(left_out), partial: true, ..Default::default() }
}

/// A draft that is here whole has not gone up yet: with the folder it is in left out it is kept on
/// this computer too, and the server's own copy of a message (it has a server id) is not touched.
#[test]
fn a_draft_here_whole_is_kept_and_what_the_server_has_is_left_to_it() {
    let (mut s, account, ..) = setup();
    let copy = with_listed_outbox(&mut s, account);
    let draft = s.mailbox.add_message(Message { account, folder: copy, subject: "Draft".into(), draft: true, ..Default::default() }).unwrap();
    let theirs = s
        .mailbox
        .add_message(Message {
            account,
            folder: copy,
            subject: "Theirs".into(),
            server: Some(ServerMessage { id: "M9".into(), folder: "FO".into(), change_key: "CK".into(), ..Default::default() }),
            ..Default::default()
        })
        .unwrap();
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { account, ..outbox_left_out() });
    let local = s.mailbox.local_account();
    let kept = s.mailbox.message(draft).unwrap();
    let there = s.mailbox.folder(kept.folder).unwrap();
    assert_eq!((kept.account, there.name.as_str()), (local, "Kept from ada@example.org"));
    assert!(kept.server.is_none() && kept.draft, "the draft is whole and still a draft: {kept:?}");
    assert!(s.mailbox.message(theirs).is_none_or(|m| m.account == account), "the server's own message stays the server's");
    assert!(said["errors"].to_string().contains("1 message that was only on this computer"), "{said}");
}

/// A draft here whole whose server copy is in Drafts (moved into the left-out folder here while a
/// run was under way, the move not yet gone up) goes back to Drafts, still the server's draft: kept
/// on this computer it would be cut off from its copy there, and come back as a second draft.
#[test]
fn a_draft_here_whole_whose_server_copy_is_in_another_folder_goes_back_there() {
    let (mut s, account, ..) = setup();
    let copy = with_listed_outbox(&mut s, account);
    let server = ServerMessage { id: "D1".into(), folder: "F3".into(), change_key: "CK".into(), ..Default::default() };
    let draft = s
        .mailbox
        .add_message(Message { account, folder: copy, subject: "Draft".into(), draft: true, server: Some(server), ..Default::default() })
        .unwrap();
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { account, ..outbox_left_out() });
    let back = s.mailbox.message(draft).unwrap();
    assert_eq!(back.account, account);
    assert_eq!(Some(back.folder), s.mailbox.folder_by_server(account, "F3"), "in Drafts again");
    assert_eq!(back.server.as_ref().map(|server| server.id.as_str()), Some("D1"), "still linked to the server's copy");
    assert!(s.mailbox.folder(copy).is_none(), "the left-out folder goes");
    assert!(!said["errors"].to_string().contains("only on this computer"), "nothing was kept here: {said}");
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.changes.is_empty() && request.messages.is_empty(), "nothing goes up for it: {:?} {:?}", request.changes, request.messages);
    // (A whole draft whose server copy was in the folder left out is this computer's, as before.)
    let copy = with_listed_outbox(&mut s, account);
    let server = ServerMessage { id: "D2".into(), folder: "FO".into(), change_key: "CK".into(), ..Default::default() };
    let there = s
        .mailbox
        .add_message(Message { account, folder: copy, subject: "Draft there".into(), draft: true, server: Some(server), ..Default::default() })
        .unwrap();
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { account, ..outbox_left_out() });
    let local = s.mailbox.local_account();
    let kept = s.mailbox.message(there).unwrap();
    assert!(kept.account == local && kept.server.is_none(), "{kept:?}");
}

/// A whole draft whose server copy is in a folder deleted by the same list has no folder there to
/// go back to: it is this computer's, and kept in `Kept from`, not in a folder kept for it.
#[test]
fn a_draft_whose_server_folder_is_deleted_by_the_same_list_is_kept_here() {
    let (mut s, account, ..) = setup();
    let copy = with_listed_outbox(&mut s, account);
    let server = ServerMessage { id: "D3".into(), folder: "F5".into(), change_key: "CK".into(), ..Default::default() };
    let draft = s
        .mailbox
        .add_message(Message { account, folder: copy, subject: "Draft".into(), draft: true, server: Some(server), ..Default::default() })
        .unwrap();
    let deltas = EwsFolderDeltas { deleted: vec!["FO".into(), "F5".into()], left_out: vec!["FO".into()], ..Default::default() };
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { folders: Some(deltas), partial: true, ..piece(account) });
    let local = s.mailbox.local_account();
    let kept = s.mailbox.message(draft).unwrap();
    assert!(kept.account == local && kept.server.is_none(), "{kept:?}");
    assert_eq!(s.mailbox.folder(kept.folder).map(|f| f.name.as_str()), Some("Kept from ada@example.org"));
}

/// A copy made here into the left-out folder that hasn't gone up is kept on this computer, and
/// nothing is left queued to make it on the server.
#[test]
fn a_copy_not_yet_made_there_is_kept_here_and_no_longer_asked_of_the_server() {
    let (mut s, account, a, _) = setup();
    let copy = with_listed_outbox(&mut s, account);
    s.run("mail.copy", &json!({"ids": [a], "folder": copy})).unwrap();
    assert!(s.mailbox.queued.iter().any(|q| matches!(q, Queued::CopyMessage { .. })), "the copy waits to go up");
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { account, ..outbox_left_out() });
    assert!(!s.mailbox.queued.iter().any(|q| matches!(q, Queued::CopyMessage { .. })), "{:?}", s.mailbox.queued);
    let local = s.mailbox.local_account();
    assert_eq!(s.mailbox.messages.values().filter(|m| m.account == local).count(), 1, "the copy is kept here");
}

/// Left out a second time, the mail goes to the same `Kept from` folder, not to a `(2)`.
#[test]
fn a_second_rescue_uses_the_same_kept_folder() {
    let (mut s, account, ..) = setup();
    for subject in ["First", "Second"] {
        let copy = with_listed_outbox(&mut s, account);
        s.mailbox.add_message(Message { account, folder: copy, subject: subject.into(), draft: true, ..Default::default() }).unwrap();
        took(&mut s, account, mailcraft_model::sync::EwsMailResult { account, ..outbox_left_out() });
    }
    let local = s.mailbox.local_account();
    let kept: Vec<_> = s.mailbox.folders.iter().filter(|f| f.account == local && f.name.starts_with("Kept from")).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(s.mailbox.messages.values().filter(|m| m.folder == kept[0].id).count(), 2);
}

/// Mail moved here out of a Microsoft account is on its way out of that account (its original goes
/// once the copy is safe here): keeping it on this computer leaves that as it is, so the original
/// is still removed and the copy is not lost.
#[test]
fn mail_moved_in_from_a_microsoft_account_keeps_its_move_out() {
    let (mut s, account, ..) = setup();
    let copy = with_listed_outbox(&mut s, account);
    let moving =
        mailcraft_model::sync::MovingOut { account: account + 100, id: "G1".into(), folder: "GF".into(), read: None, left: false, listing: false };
    let id = s
        .mailbox
        .add_message(Message { account, folder: copy, subject: "From Microsoft".into(), moving_out: Some(moving.clone()), ..Default::default() })
        .unwrap();
    took(&mut s, account, mailcraft_model::sync::EwsMailResult { account, ..outbox_left_out() });
    let local = s.mailbox.local_account();
    let kept = s.mailbox.message(id).unwrap();
    assert_eq!(kept.account, local);
    assert_eq!(kept.moving_out.as_ref(), Some(&moving), "still being moved out of its Microsoft account: {kept:?}");
}

/// A list that leaves out a folder of the server's by mistake (or an id that is the account's own
/// Outbox) never sweeps MailCraft's own Outbox, which is sent from: only a folder that is the
/// server's own custom folder can be kept from.
#[test]
fn the_accounts_own_outbox_is_never_swept() {
    let (mut s, account, ..) = setup();
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let held = s.mailbox.add_message(Message { account, folder: outbox, subject: "Waiting".into(), ..Default::default() }).unwrap();
    // (An id the Outbox could be given if a server's folder were ever mistaken for it.)
    if let Ok(server) = s.mailbox.folder_mut(outbox) {
        server.server = Some(mailcraft_model::ServerFolder { id: "FO".into(), ..Default::default() });
    }
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { account, ..outbox_left_out() });
    let still = s.mailbox.message(held).unwrap();
    assert_eq!((still.account, still.folder), (account, outbox), "left in the Outbox it is sent from: {still:?}");
    assert!(!said["errors"].to_string().contains("only on this computer"), "{said}");
}

/// CodeRabbit on #1116: a send whose answer can't be taken in is held as lost, keeping the Bcc
/// recipients it went to, so that a send again gives them nothing more.
#[test]
fn a_send_answer_that_cant_be_taken_in_keeps_its_bcc_receipts() {
    let mut result = piece(1);
    result.sent.push(SendDone {
        message: 7,
        outcome: SendOutcome::Sent,
        draft_left: "bad\nid".into(),
        blind_sent: vec!["erin@example.org".into()],
        ..Default::default()
    });
    crate::cmd::ews_up::bounded_up(&mut result);
    assert_eq!(result.sent[0].outcome, SendOutcome::Held { lost: true, why: String::new() });
    assert_eq!(result.sent[0].blind_sent, ["erin@example.org"]);
}

/// #30 part 7, CodeRabbit on #1116: a draft of an Exchange server account kept on this computer
/// since Encrypt was turned on, with the marker of a save whose answer was lost, has its clear copy
/// looked for by the run (never uploaded), and what the run did is told.
#[test]
fn a_kept_encrypted_drafts_clear_copy_is_looked_for_on_an_exchange_server() {
    let (mut s, account, _, _) = setup();
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    s.mailbox.draft_tag = "ab".into();
    let sd = mailcraft_model::sync::ServerDraft { marker: "mailcraft-draft-ab-7-9".into(), ..Default::default() };
    let m = mailcraft_model::Message {
        folder: drafts,
        account,
        subject: "Rota".into(),
        draft: true,
        local_only: true,
        server_draft: Some(sd),
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    let request = ews_mail_request(&s, account, false).unwrap();
    assert_eq!(request.clear_copies, ["mailcraft-draft-ab-7-9"]);
    assert!(request.drafts.is_empty(), "never uploaded");
    let looked = mailcraft_model::sync::ClearCopies { marker: "mailcraft-draft-ab-7-9".into(), taken: vec!["X1".into()], ..Default::default() };
    let answer = apply_ews_mail(&mut s, mailcraft_model::sync::EwsMailResult { cleared: vec![looked], ..piece(account) }).unwrap();
    assert!(answer.to_string().contains("moved to its Deleted Items"), "{answer}");
    assert!(s.mailbox.message(id).unwrap().server_draft.as_ref().is_some_and(|sd| sd.clear_looked));
}

/// #2424: a send the run couldn't sign is held as an IMAP or a Graph run's is: its reason said once,
/// among the run's problems, and its requirement kept, so Send Again never lets it go unsigned.
#[test]
fn a_send_that_couldnt_be_signed_is_held_with_its_reason_said_once() {
    let (mut s, account, ..) = setup();
    s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": "Signed"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    let id = ews_mail_request(&s, account, false).unwrap().sends[0].message;
    let unsigned = vec![mailcraft_model::signing::Unsigned { message: id, why: "the smartcard needs its PIN".into(), encrypting: false }];
    let said = took(&mut s, account, mailcraft_model::sync::EwsMailResult { unsigned, partial: true, ..piece(account) });
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(m.held, "It couldn't be Digitally signed: the smartcard needs its PIN. It wasn't sent; Send Again tries again.");
    assert!(m.sign_with.is_some(), "kept to be signed");
    assert!(said["errors"].to_string().contains("couldn't be Digitally signed"), "{said}");
    // A later piece ending the run says it too: the run is not Up to date.
    let end = took(&mut s, account, mailcraft_model::sync::EwsMailResult { partial: false, ..piece(account) });
    assert_eq!(end["errors"].to_string().matches("couldn't be Digitally signed").count(), 1, "{end}");
}

/// #3296: over a limit that passes, a send waits and the run reads the mail all the same: what the
/// run said of it while going up is what the owner is told at its end, not that all is up to date.
#[test]
fn a_send_that_waits_over_a_limit_is_told_at_the_end_of_a_run_that_read_everything() {
    use mailcraft_model::sync::{EwsMailResult, SendDone};
    let (mut s, account, ..) = setup();
    s.run("mail.new", &json!({"account": account, "to": "kit@example.org", "subject": "One too many"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    let message = ews_mail_request(&s, account, false).unwrap().sends[0].message;
    let why = "The server takes no more messages from this account for now";
    let waits = SendDone { message, ..SendDone::default() };
    took(&mut s, account, EwsMailResult { sent: vec![waits], errors: vec![why.into()], partial: true, ..piece(account) });
    let end = took(&mut s, account, EwsMailResult { whole: true, ..piece(account) });
    assert!(s.sync_status.starts_with(why), "{}", s.sync_status);
    assert_eq!((&end["errors"], &end["readFailed"], &end["busyFor"]), (&json!([why]), &json!(false), &Value::Null), "{end}");
    // Said once: the next run, with nothing in its way, is up to date.
    took(&mut s, account, EwsMailResult { whole: true, ..piece(account) });
    assert!(s.sync_status.starts_with("Up to date"), "{}", s.sync_status);
}

/// Two accounts under way at once: the one that ends first says nothing of the other's send, which
/// is still told when its own run ends.
#[test]
fn a_send_that_waits_is_told_by_its_own_accounts_run_and_no_other() {
    use mailcraft_model::sync::{EwsMailResult, SendDone};
    let (mut s, account, ..) = setup();
    let (email, url) = ("second@example.org", "https://second.example.org/EWS/Exchange.asmx");
    let other = s.run("account.add", &json!({"email": email, "kind": "exchange", "ews": {"url": url}})).unwrap()["id"].as_u64().unwrap();
    let theirs = EwsMailResult { whole: true, account: other, email: email.into(), url: url.into(), ..Default::default() };
    let why = "The server takes no more messages from this account for now";
    let waits = SendDone { message: 0, ..SendDone::default() };
    took(&mut s, account, EwsMailResult { sent: vec![waits], errors: vec![why.into()], partial: true, ..piece(account) });
    let end = took(&mut s, other, theirs);
    assert_eq!(end["errors"], json!([]), "{end}");
    let end = took(&mut s, account, EwsMailResult { whole: true, ..piece(account) });
    assert_eq!(end["errors"], json!([why]), "{end}");
}

/// The answer a run ends with says what its status says. What a run was to say goes with it when
/// it ends without its last piece, and with its mailbox when another is opened.
#[test]
fn what_a_run_was_to_say_is_in_its_summary_and_is_not_the_next_runs() {
    use mailcraft_model::sync::{EwsMailResult, SendDone};
    let (mut s, account, ..) = setup();
    let why = "The server takes no more messages from this account for now";
    let waits = || {
        let sent = vec![SendDone { message: 0, ..SendDone::default() }];
        EwsMailResult { sent, errors: vec![why.into()], partial: true, ..piece(account) }
    };
    let whole = || EwsMailResult { whole: true, ..piece(account) };
    took(&mut s, account, waits());
    let end = took(&mut s, account, whole());
    assert_eq!((&end["summary"], &end["errors"]), (&json!(why), &json!([why])), "{end}");

    took(&mut s, account, waits());
    s.end_run_unfinished(account);
    let end = took(&mut s, account, whole());
    assert_eq!((&end["summary"], &end["errors"]), (&json!("Up to date"), &json!([])), "{end}");

    took(&mut s, account, waits());
    let same = s.mailbox.clone();
    s.replace_mailbox(same, None);
    let end = took(&mut s, account, whole());
    assert_eq!(end["errors"], json!([]), "{end}");
}

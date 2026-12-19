// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A personal Microsoft account kept in step through Graph sends over SMTP (#2603): the run is
//! told so, and every message goes as its own MIME (a reply threading by what it answers), the
//! draft the server has of it to be taken away once it has gone. A work account's go as before.

use mailcraft_model::sync::{DraftOf, GraphMailResult, SMTP_SENDING_OFF, SendDone, SendOutcome, ServerDraft, ServerMessage};
use mailcraft_model::{Address, Directory, FolderKind, Id, Message, OAuth, OAuthProvider};
use serde_json::json;

use crate::Session;

fn session(directory: Directory) -> (Session, Id) {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.account_mut(account).unwrap().oauth = Some(OAuth { provider: OAuthProvider::Microsoft, directory, ..Default::default() });
    (s, account)
}

/// A reply to Kit waiting in the Outbox; with `server_draft`, one the server has a draft of
/// (made with `createReply`).
fn queue_reply(s: &mut Session, account: Id, server_draft: bool) -> Id {
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let mut m = Message {
        folder: outbox,
        from: Address::new("Ada", "ada@example.org"),
        to: vec![Address::new("Kit", "kit@example.net")],
        bcc: vec![Address::new("Bea", "bea@example.net")],
        subject: "RE: Rota".into(),
        date: 1_790_000_000,
        message_id: "reply.1@example.org".into(),
        in_reply_to: "rota.1@example.net".into(),
        references: vec!["start@example.net".into(), "rota.1@example.net".into()],
        ..Default::default()
    };
    if server_draft {
        m.server = Some(ServerMessage { id: "AAMk-draft-1".into(), ..Default::default() });
        m.server_draft =
            Some(ServerDraft { marker: "mailcraft-draft-t-1-1".into(), of: Some(DraftOf::default()), pending: true, ..Default::default() });
    }
    s.mailbox.add_message(m).unwrap()
}

#[test]
fn a_personal_accounts_outbox_goes_as_mime_and_its_server_draft_is_named_to_go_after() {
    let (mut s, account) = session(Directory::Personal);
    let reply = queue_reply(&mut s, account, true);
    let fresh = queue_reply(&mut s, account, false);
    let request = super::graph_mail::graph_mail_request(&s, account).unwrap();
    assert!(request.send_by_smtp);
    let up = |id: Id| request.sends.iter().find(|up| up.message == id).cloned().unwrap();
    // Saved as a draft on the server: its own bytes, never the server's draft sent; the draft goes after.
    let saved = up(reply);
    assert!(saved.draft.is_none() && saved.mime.is_some(), "{saved:?}");
    assert_eq!(saved.discard, "AAMk-draft-1");
    // Never saved: its own bytes, nothing to take away.
    let never = up(fresh);
    assert!(never.draft.is_none() && never.mime.is_some() && never.discard.is_empty(), "{never:?}");
    // A reply threads: what goes says what it answers, and never who was Bcc'd.
    let m = saved.mime.unwrap();
    let options = mailcraft_mime_model::WriteOptions { include_bcc: false, ..Default::default() };
    let wire = String::from_utf8_lossy(&mailcraft_mime_model::write_to_send(&m, &options)).to_string();
    let header = wire.split("\r\n\r\n").next().unwrap_or_default();
    assert!(header.contains("In-Reply-To: <rota.1@example.net>"), "{header}");
    assert!(header.contains("References: <start@example.net> <rota.1@example.net>"), "{header}");
    assert!(!header.to_ascii_lowercase().contains("bcc") && !wire.contains("bea@example.net"), "{header}");
}

#[test]
fn a_work_accounts_outbox_goes_as_before() {
    let (mut s, account) = session(Directory::Organisation);
    let reply = queue_reply(&mut s, account, true);
    let request = super::graph_mail::graph_mail_request(&s, account).unwrap();
    assert!(!request.send_by_smtp);
    let up = request.sends.iter().find(|up| up.message == reply).cloned().unwrap();
    // Sent as the server's draft, brought up to date first.
    assert!(up.draft.is_some() && up.mime.is_none() && up.discard.is_empty(), "{up:?}");
    // And the request says nothing of SMTP.
    let answered = serde_json::to_value(&request).unwrap();
    assert!(answered.get("sendBySmtp").is_none(), "{answered}");
}

#[test]
fn only_a_personal_microsoft_account_kept_in_step_through_graph_sends_over_smtp() {
    let (s, account) = session(Directory::Personal);
    let a = s.mailbox.account(account).unwrap().clone();
    assert!(super::graph_send::sends_by_smtp(&a));
    // Its shared mailbox, were it to have one; an IMAP account; a Google sign-in: never.
    assert!(!super::graph_send::sends_by_smtp(&mailcraft_model::Account { shared_of: Some(1), ..a.clone() }));
    assert!(!super::graph_send::sends_by_smtp(&mailcraft_model::Account { kind: mailcraft_model::AccountKind::Imap, ..a.clone() }));
    let google = OAuth { provider: OAuthProvider::Google, directory: Directory::Personal, ..Default::default() };
    assert!(!super::graph_send::sends_by_smtp(&mailcraft_model::Account { oauth: Some(google), ..a.clone() }));
    // An Outlook.com address whose directory isn't known yet is a personal account.
    let unknown = mailcraft_model::Account { email: "ada@outlook.com".into(), oauth: Some(OAuth::default()), ..a };
    assert!(super::graph_send::sends_by_smtp(&unknown));
}

/// A draft the server made whose id never came back (the answer to its make was lost) is named by
/// its marker, for the run to find and take away once the message has gone.
#[test]
fn a_server_draft_whose_id_never_came_back_is_named_by_its_marker() {
    let (mut s, account) = session(Directory::Personal);
    let id = queue_reply(&mut s, account, true);
    s.mailbox.message_mut(id).unwrap().server = None;
    let request = super::graph_mail::graph_mail_request(&s, account).unwrap();
    let up = request.sends.iter().find(|up| up.message == id).cloned().unwrap();
    assert!(up.draft.is_none() && up.mime.is_some() && up.discard.is_empty(), "{up:?}");
    assert_eq!(up.discard_marker, "mailcraft-draft-t-1-1");
}

#[test]
fn mail_microsoft_wont_take_over_smtp_is_held_saying_what_to_do_instead() {
    let (mut s, account) = session(Directory::Personal);
    let id = queue_reply(&mut s, account, false);
    let mut result = GraphMailResult { account, email: "ada@example.org".into(), ..Default::default() };
    result.sent = vec![SendDone {
        message: id,
        outcome: SendOutcome::Held { lost: false, why: SMTP_SENDING_OFF.into() },
        draft: None,
        draft_left: String::new(),
        blind_sent: Vec::new(),
    }];
    super::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    let held = s.mailbox.message(id).unwrap().held.clone();
    assert!(held.contains("Microsoft has turned off") && held.contains("Outlook.com in a web browser"), "{held}");
    assert!(!held.contains("Change it"), "{held}");
    // Held, not tried again by itself; Send Again puts it back.
    assert!(super::graph_mail::graph_mail_request(&s, account).unwrap().sends.is_empty());
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    assert_eq!(super::graph_mail::graph_mail_request(&s, account).unwrap().sends.len(), 1);
}

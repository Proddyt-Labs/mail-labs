// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending through Microsoft Graph (R3.4.2), from end to end against the strict Graph stand-in:
//! a message never saved goes with `sendMail`, a saved draft with send-draft after it is brought
//! up to date; the server's copy in Sent Items comes down and nothing is uploaded; a send whose
//! answer was lost, or that the server refused, is held and not sent again by itself. Nothing
//! here leaves this machine; every message is invented.
#![cfg(not(target_arch = "wasm32"))]

mod graph_rig;

use graph_rig::Rig;
use mailcraft_model::FolderKind;
use serde_json::json;

impl Rig {
    fn in_folder(&self, kind: FolderKind) -> Vec<mailcraft_model::Message> {
        let folder = self.s.mailbox.folder_of_kind(self.account, kind).unwrap();
        self.s.mailbox.messages_in(folder).map(|m| m.as_ref().clone()).collect()
    }

    fn compose(&mut self, subject: &str) {
        self.s.run("mail.new", &json!({"account": self.account, "to": "kit@example.org", "subject": subject, "body": "Hello."})).unwrap();
    }

    fn sent_there(&self) -> Vec<(String, String)> {
        self.server.state().sent.iter().map(|s| (s.subject.clone(), s.how.clone())).collect()
    }
}

#[test]
fn a_message_never_saved_goes_with_send_mail_and_its_copy_comes_down() {
    let mut rig = Rig::in_step("send-mail@example.org");
    rig.compose("Lunch?");
    rig.s.run("compose.send", &json!({})).unwrap();
    assert_eq!(rig.in_folder(FolderKind::Outbox).len(), 1);
    rig.run();
    assert_eq!(rig.sent_there(), [("Lunch?".to_string(), "sendMail".to_string())]);
    assert!(
        rig.server.state().requests.iter().any(|r| r.target == "/v1.0/me/sendMail" && r.header("content-type").starts_with("text/plain")),
        "as MIME"
    );
    assert!(rig.in_folder(FolderKind::Outbox).is_empty());
    // The server's copy in Sent Items, by delta; nothing was uploaded of it.
    let sent = rig.in_folder(FolderKind::Sent);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].server.is_some() && sent[0].subject == "Lunch?");
    assert!(!rig.server.state().requests.iter().any(|r| r.method == "POST" && r.target.starts_with("/v1.0/me/messages")));
    rig.run();
    assert_eq!(rig.sent_there().len(), 1, "once");
    assert_eq!(rig.in_folder(FolderKind::Sent).len(), 1);
}

#[test]
fn a_saved_draft_is_brought_up_to_date_and_sent_as_that_draft() {
    // The server files a sent draft under the id it had, or under a new one (#1175).
    for new_id in [false, true] {
        saved_draft_sent(new_id);
    }
}

fn saved_draft_sent(new_id: bool) {
    let mut rig = Rig::in_step(if new_id { "send-draft-new-id@example.org" } else { "send-draft@example.org" });
    rig.server.state().new_id_on_send = new_id;
    rig.compose("Report");
    let draft = rig.s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    rig.run();
    let drafts = rig.server.state().well_known("drafts");
    assert_eq!(rig.server.state().mailbox.counts(&drafts).0, 1);
    rig.s.run("mail.editDraft", &json!({"id": draft})).unwrap();
    rig.s.run("compose.set", &json!({"subject": "Report, final"})).unwrap();
    rig.s.run("compose.send", &json!({})).unwrap();
    assert!(rig.s.mailbox.message(draft).is_none(), "the draft became the message being sent");
    rig.run();
    assert_eq!(rig.sent_there(), [("Report, final".to_string(), "send".to_string())], "the change went first, then the draft");
    assert_eq!(rig.server.state().mailbox.counts(&drafts).0, 0, "not left in Drafts, not deleted from it either");
    assert!(!rig.server.state().requests.iter().any(|r| r.method == "DELETE"));
    assert!(!rig.server.state().requests.iter().any(|r| r.target == "/v1.0/me/sendMail"));
    rig.run();
    assert!(rig.in_folder(FolderKind::Outbox).is_empty() && rig.in_folder(FolderKind::Drafts).is_empty());
    assert_eq!(rig.in_folder(FolderKind::Sent).len(), 1);
    assert_eq!(rig.sent_there().len(), 1);
}

#[test]
fn a_send_whose_answer_is_lost_is_held_and_not_sent_again() {
    let mut rig = Rig::in_step("send-lost@example.org");
    rig.compose("Contract");
    rig.s.run("compose.send", &json!({})).unwrap();
    rig.server.state().lose_next.push("POST /v1.0/me/sendMail".into());
    rig.run();
    assert_eq!(rig.sent_there().len(), 1, "it went, and nobody here knows");
    let outbox = rig.in_folder(FolderKind::Outbox);
    assert_eq!(outbox.len(), 1);
    assert!(outbox[0].held.contains("may have been sent"), "{}", outbox[0].held);
    assert!(rig.s.sync_status.contains("may have been sent"), "{}", rig.s.sync_status);
    for _ in 0..3 {
        rig.run();
    }
    assert_eq!(rig.sent_there().len(), 1, "not sent again by itself");
    // The owner looked, and says send it again.
    let id = outbox[0].id;
    rig.s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    rig.run();
    assert_eq!(rig.sent_there().len(), 2);
    assert!(rig.in_folder(FolderKind::Outbox).is_empty());
    assert!(rig.s.run("mail.sendAgain", &json!({"id": id})).is_err());
}

#[test]
fn a_send_the_server_refuses_is_held_with_why_and_a_lost_draft_send_too() {
    // The server files a sent draft under the id it had, or under a new one (#1175).
    for new_id in [false, true] {
        refused_and_lost_sends(new_id);
    }
}

fn refused_and_lost_sends(new_id: bool) {
    let mut rig = Rig::in_step(if new_id { "send-refused-new-id@example.org" } else { "send-refused@example.org" });
    rig.server.state().new_id_on_send = new_id;
    rig.compose("Refused");
    rig.s.run("compose.send", &json!({})).unwrap();
    rig.server.state().fail_next.push(("POST /v1.0/me/sendMail".into(), 400, "ErrorInvalidRequest".into()));
    rig.run();
    let outbox = rig.in_folder(FolderKind::Outbox);
    assert!(outbox[0].held.starts_with("It wasn't sent"), "{}", outbox[0].held);
    rig.run();
    assert!(rig.sent_there().is_empty());

    rig.compose("Draft lost");
    rig.s.run("compose.saveDraft", &json!({})).unwrap();
    rig.run();
    let draft = rig.in_folder(FolderKind::Drafts)[0].id;
    rig.s.run("mail.editDraft", &json!({"id": draft})).unwrap();
    rig.s.run("compose.send", &json!({})).unwrap();
    rig.server.state().lose_next.push("POST /v1.0/me/messages/*/send".into());
    rig.run();
    rig.run();
    assert_eq!(rig.sent_there(), [("Draft lost".to_string(), "send".to_string())]);
    // Listed in Sent Items under the id its draft had, it went: the one message, there and no
    // longer in the Outbox, where it would invite sending it again. Under a new id it is still held
    // there, though its draft is gone from the server: it is the owner's to look into.
    let held = rig.in_folder(FolderKind::Outbox).iter().any(|m| m.subject == "Draft lost" && m.held.contains("may have been sent"));
    assert_eq!(held, new_id);
    assert_eq!(rig.in_folder(FolderKind::Sent).iter().filter(|m| m.subject == "Draft lost").count(), 1);
}

/// #1175: the server says the draft sent left Drafts a run before it lists it in Sent Items, under
/// the id it had or a new one. The message stays in Sent Items here all the while, the same one,
/// and is then the server's, with a flag set meanwhile gone up to it. One that is never listed goes
/// after a while.
#[test]
fn a_draft_sent_stays_in_sent_items_while_the_server_has_yet_to_list_it_there() {
    for new_id in [false, true] {
        let mut rig = Rig::in_step(if new_id { "send-late-new-id@example.org" } else { "send-late@example.org" });
        rig.server.state().new_id_on_send = new_id;
        rig.compose("Minutes");
        let draft = rig.s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
        rig.run();
        rig.s.run("mail.editDraft", &json!({"id": draft})).unwrap();
        rig.s.run("compose.send", &json!({})).unwrap();
        rig.server.state().sent_late = Some(Vec::new());
        let id = rig.in_folder(FolderKind::Outbox)[0].id;
        let in_sent = |rig: &Rig| rig.in_folder(FolderKind::Sent).iter().map(|m| m.id).collect::<Vec<_>>();
        rig.run();
        assert_eq!(in_sent(&rig), [id], "{new_id}: sent");
        rig.run();
        assert_eq!(in_sent(&rig), [id], "{new_id}: in the gap");
        rig.act("mail.flag", "Minutes", json!({"flag": "flagged"}));
        rig.run();
        rig.server.state().file_late();
        rig.run();
        rig.fetch();
        rig.run();
        let now = rig.in_folder(FolderKind::Sent);
        assert_eq!(in_sent(&rig), [id], "{new_id}: the same message");
        assert!(now[0].body.text.contains("Hello.") && !now[0].unfetched && now[0].server.as_ref().is_some_and(|s| !s.gone && s.filing.is_none()));
        assert_eq!((now[0].flag, rig.by_id(&rig.there("Minutes").unwrap().id).id), (mailcraft_model::FlagStatus::Flagged, id));
        assert_eq!(rig.s.mailbox.messages.values().filter(|m| m.subject == "Minutes").count(), 1);
        assert_eq!(rig.sent_there().len(), 1, "{new_id}: sent once");
        assert!(!rig.server.state().requests.iter().any(|r| r.method == "DELETE"));
    }
}

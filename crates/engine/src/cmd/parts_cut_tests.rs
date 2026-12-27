// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message the MIME reader stopped reading (#3139): `mail.get` and Save All Attachments say so,
//! and a mailbox file from before has no such mark.

use mailcraft_model::{Address, Attachment, Message};
use serde_json::json;

use crate::Session;

fn session(cut: bool) -> (Session, u64) {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let folder = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    let m = Message {
        account,
        folder,
        from: Address::new("", "bob@example.net"),
        subject: "Many files".into(),
        attachments: vec![Attachment::new("part-0.txt", "text/plain", b"x".to_vec())],
        parts_cut: cut,
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    (s, id)
}

#[test]
fn get_and_save_all_say_when_parts_were_cut() {
    for cut in [false, true] {
        let (mut s, id) = session(cut);
        let got = s.run("mail.get", &json!({"id": id})).unwrap();
        assert_eq!(got.get("partsCut").is_some(), cut, "mail.get {got}");
        let saved = s.run("mail.saveAllAttachments", &json!({"id": id})).unwrap();
        assert_eq!((saved["saved"].as_u64(), saved.get("partsCut").is_some()), (Some(1), cut), "save all {saved}");
        // So does a save that stops after some files, or has nothing listed to save; one that
        // saved nothing keeps its own words, which are translated.
        let stopped = |saved| super::mail::save_all::saved_so_far(saved, cut, super::fail("disk full")).to_string();
        assert_eq!((stopped(0).as_str(), stopped(2).contains("2 saved"), stopped(2).contains("may be missing")), ("disk full", true, cut));
        s.mailbox.message_mut(id).unwrap().attachments.clear();
        let none = s.run("mail.saveAllAttachments", &json!({"id": id})).unwrap_err().to_string();
        assert_eq!((none.contains("no attachments"), none.contains("may be missing")), (!cut, cut), "{none}");
    }
}

#[test]
fn a_mailbox_from_before_opens_with_no_cut_and_a_whole_message_writes_none() {
    let old: Message = serde_json::from_str(r#"{"id": 4, "subject": "old"}"#).unwrap();
    assert!(!old.parts_cut);
    assert!(!serde_json::to_string(&old).unwrap().contains("partsCut"));
    let cut = Message { parts_cut: true, ..old };
    let json = serde_json::to_string(&cut).unwrap();
    assert!(json.contains(r#""partsCut":true"#), "{json}");
    assert!(serde_json::from_str::<Message>(&json).unwrap().parts_cut);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `mail.get` of a message of which only its server's preview is here (older than its account's
//! mail to keep offline): the answer says so, so that an agent never takes the preview for the
//! whole message, nor an empty list of attachments for none.

use serde_json::json;

use super::{BODY_PREVIEW_GONE, BODY_PREVIEW_ONLY};
use crate::Session;
use crate::sync_driver::fetch::agent_read_needs_whole;

const NOW: i64 = 1_791_993_600;

fn session() -> (Session, u64) {
    let s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let id = s.mailbox.messages.values().map(|m| m.id).min().unwrap();
    (s, id)
}

#[test]
fn a_whole_message_is_not_said_to_be_a_preview() {
    let (mut s, id) = session();
    let v = s.run("mail.get", &json!({"id": id})).unwrap();
    assert_ne!(v["bodyWithheld"], json!(BODY_PREVIEW_ONLY));
    assert_ne!(v["bodyWithheld"], json!(BODY_PREVIEW_GONE));
    assert!(v.get("attachmentsOnServer").is_none());
}

#[test]
fn a_message_that_is_only_its_servers_preview_is_said_to_be() {
    let (mut s, id) = session();
    let m = s.mailbox.message_mut(id).unwrap();
    m.unfetched = true;
    m.attachments_on_server = true;
    let v = s.run("mail.get", &json!({"id": id})).unwrap();
    assert_eq!(v["bodyWithheld"], json!(BODY_PREVIEW_ONLY));
    assert_eq!(v["attachmentsOnServer"], json!(true));
    // Its server's copy went before it could be downloaded: it never will be.
    s.mailbox.message_mut(id).unwrap().incomplete = true;
    let v = s.run("mail.get", &json!({"id": id})).unwrap();
    assert_eq!(v["bodyWithheld"], json!(BODY_PREVIEW_GONE));
}

/// Check again keeps the text and the files that are here while it waits for the bytes the message
/// came as: nothing of it is withheld, and an agent reads it as it is, offline too.
#[test]
fn a_message_that_waits_for_the_bytes_it_came_as_alone_is_here_in_full() {
    let (mut s, id) = session();
    let m = s.mailbox.message_mut(id).unwrap();
    m.server = Some(mailcraft_model::sync::ServerMessage { id: "AAM0".into(), folder: "inbox".into(), ..Default::default() });
    (m.unfetched, m.original_wanted, m.attachments_on_server) = (true, true, true);
    let v = s.run("mail.get", &json!({"id": id})).unwrap();
    assert!(v.get("bodyWithheld").is_none() && v.get("attachmentsOnServer").is_none(), "{v}");
    let waits = |s: &Session| {
        ["mail.get", "mail.saveAttachment", "mail.viewSource"]
            .map(|command| agent_read_needs_whole(s, command, &json!({"id": id, "index": 0})).is_some())
    };
    assert_eq!(waits(&s), [false; 3]);
    // Its server has had another version since: what is here is the one before.
    s.mailbox.message_mut(id).unwrap().stale = true;
    assert_eq!(s.run("mail.get", &json!({"id": id})).unwrap()["bodyWithheld"], json!(BODY_PREVIEW_ONLY));
    assert_eq!(waits(&s), [true; 3]);
}

#[test]
fn an_agents_read_waits_only_for_a_message_its_server_can_give() {
    let (mut s, id) = session();
    let get = json!({"id": id});
    // Whole: nothing to wait for.
    assert_eq!(agent_read_needs_whole(&s, "mail.get", &get), None);
    // Only the preview, and no server to ask for the rest (a sample message): nothing to wait for.
    s.mailbox.message_mut(id).unwrap().unfetched = true;
    assert_eq!(agent_read_needs_whole(&s, "mail.get", &get), None);
    // With its server's id, it waits: to read it, and to save or show what is in it.
    s.mailbox.message_mut(id).unwrap().server =
        Some(mailcraft_model::sync::ServerMessage { id: "AAM0".into(), folder: "inbox".into(), ..Default::default() });
    assert_eq!(agent_read_needs_whole(&s, "mail.get", &get), Some(id));
    assert_eq!(agent_read_needs_whole(&s, "mail.saveAttachment", &json!({"id": id, "index": 0})), Some(id));
    assert_eq!(agent_read_needs_whole(&s, "mail.viewSource", &get), Some(id));
    // Not a command that only reads it.
    assert_eq!(agent_read_needs_whole(&s, "mail.flag", &get), None);
    assert_eq!(agent_read_needs_whole(&s, "mail.reply", &get), None);
    // A message named wrongly is the command's to refuse: nothing is fetched for it.
    assert_eq!(agent_read_needs_whole(&s, "mail.get", &json!({"id": "seven"})), None);
}

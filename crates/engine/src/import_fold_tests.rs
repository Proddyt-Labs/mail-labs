// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A character that a line fold splits in two is read whole wherever the bytes of a calendar or
//! contact file are read here: a `.ics` or `.vcf` file brought in, and a meeting invitation in the
//! mail. Very simple writers fold at 75 bytes in the middle of a UTF-8 sequence; RFC 5545 §3.1
//! and RFC 6350 §3.2 say a reader puts the sequence back together.

use mailcraft_model::{Address, Attachment, FolderKind, Id, Message};
use mailcraft_time::{Date, DateTime, Timestamp};
use serde_json::json;

use crate::Session;

fn now() -> Timestamp {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn session() -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "name": "Ada", "incoming": {"host": "imap.example.org"}})).unwrap();
    (s, added["id"].as_u64().unwrap())
}

/// A meeting whose title and place were folded inside a character, the title's other letters
/// whole on the same line.
const ICS: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:uid-split@example.org\r\n\
SUMMARY:Caf\xc3\xa9 with Zo\xc3\r\n \xab\r\nLOCATION:K\xc3\r\n \xb6ln\r\n\
DTSTART:20261015T140000Z\r\nDTEND:20261015T150000Z\r\nORGANIZER;CN=Bo:mailto:bo@example.org\r\n\
ATTENDEE;CN=Ada:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

#[test]
fn an_ics_file_brought_in_reads_a_split_character_whole() {
    let (mut s, _) = session();
    crate::io::import(&mut s, "meeting.ics", ICS, None).unwrap();
    let event = s.mailbox.events.values().find(|e| e.uid == "uid-split@example.org").unwrap();
    assert_eq!((event.title.as_str(), event.location.as_str()), ("Café with Zoë", "Köln"));
}

#[test]
fn a_meeting_invitation_reads_a_split_character_whole() {
    let (mut s, account) = session();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let message = s
        .mailbox
        .add_message(Message {
            folder: inbox,
            message_id: "split-character@example.org".into(),
            from: Address::new("Bo", "bo@example.org"),
            to: vec![Address::new("Ada", "ada@example.org")],
            subject: "Coffee".into(),
            attachments: vec![Attachment::new("invite.ics", "text/calendar", ICS.to_vec())],
            ..Default::default()
        })
        .unwrap();
    let said = s.run("calendar.invitation", &json!({"message": message})).unwrap();
    assert_eq!((said["title"].as_str(), said["location"].as_str()), (Some("Café with Zoë"), Some("Köln")));
}

#[test]
fn a_vcf_file_brought_in_reads_a_split_character_whole() {
    let (mut s, _) = session();
    let card = b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\r\n \xab M\xc3\xbcller\r\nEMAIL:zoe@example.org\r\nEND:VCARD\r\n";
    let said = crate::io::import(&mut s, "zoe.vcf", card, None).unwrap();
    let id = said["ids"][0].as_u64().unwrap();
    assert_eq!(s.mailbox.contact(id).unwrap().display_name, "Zoë Müller");
}

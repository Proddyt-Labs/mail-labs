// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy of a sent message says of its files what the message that went does: the name and the
//! type each is written with.

use mailcraft_time::{Date, DateTime};
use serde_json::json;

use crate::{Session, sample};

#[test]
fn a_sent_message_has_its_files_as_they_are_written() {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    let mut s = Session::at(sample::mailbox(now, 0), now, 0);
    s.run("mail.new", &json!({})).unwrap();
    s.run("compose.set", &json!({"to": "kit@example.net", "subject": "Rota"})).unwrap();
    let files = [
        ("rota.csv", "text/csv; charset=utf-8", "rota.csv", "text/csv"),
        ("rota.bin", "a made-up type", "rota.bin", "application/octet-stream"),
        ("Rota", "message/rfc822", "Rota.eml", "message/rfc822"),
        ("Rota.EML", "Message/RFC822", "Rota.EML", "message/rfc822"),
        ("ro\nta.pdf", "application/pdf", "rota.pdf", "application/pdf"),
    ];
    for (name, mime, ..) in files {
        s.run("compose.attach", &json!({"name": name, "mime": mime, "data": "aGVsbG8="})).unwrap();
    }
    let before: Vec<_> = s.mailbox.messages.keys().copied().collect();
    s.run("compose.send", &json!({})).unwrap();
    let sent = s.mailbox.messages.values().find(|m| !before.contains(&m.id)).unwrap();
    let said: Vec<_> = sent.attachments.iter().map(|a| (a.name.as_str(), a.mime.as_str())).collect();
    assert_eq!(said, files.map(|(_, _, name, mime)| (name, mime)));
    let read = mailcraft_mime_model::parse(&mailcraft_mime_model::write(sent, &Default::default()));
    let read: Vec<_> = read.attachments.iter().map(|a| (a.name.as_str(), a.mime.as_str())).collect();
    assert_eq!(read, said, "as the one who gets it reads them");
}

#[test]
fn a_sent_message_has_its_invitation_before_its_files() {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    let mut s = Session::at(sample::mailbox(now, 0), now, 0);
    s.run("mail.new", &json!({})).unwrap();
    s.run("compose.set", &json!({"to": "kit@example.net", "subject": "Rota"})).unwrap();
    let calendar = |name: &str| mailcraft_model::Attachment {
        inline: true,
        ..mailcraft_model::Attachment::new(name, "text/calendar", b"BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n".to_vec())
    };
    s.compose.as_mut().unwrap().attachments = vec![calendar("Kickoff.ics"), calendar("invite.ics"), calendar("meeting.ics")];
    let before: Vec<_> = s.mailbox.messages.keys().copied().collect();
    s.run("compose.send", &json!({})).unwrap();
    let sent = s.mailbox.messages.values().find(|m| !before.contains(&m.id)).unwrap();
    let said: Vec<_> = sent.attachments.iter().map(|a| (a.name.as_str(), a.inline)).collect();
    assert_eq!(said, [("invite.ics", true), ("Kickoff.ics", false), ("meeting.ics", false)]);
}

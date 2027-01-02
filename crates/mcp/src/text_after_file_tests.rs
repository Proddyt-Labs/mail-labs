// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `read_message` gives all the text of a message whose text goes on after a file. Synthetic data.
use mailcraft_engine::Session;
use serde_json::{Value, json};

use crate::Headless;
use crate::tools::{Policy, call_tool};

const MAIL: &str = "From: maya@lumen.example\r\nSubject: Site visit\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<html><body>Here is the plan.</body></html>\r\n\
--b\r\nContent-Type: application/pdf; name=plan.pdf\r\nContent-Disposition: attachment\r\n\r\n%PDF-1\r\n\
--b\r\nContent-Type: text/html; name=\"ATT00001.htm\"\r\nContent-Disposition: attachment; filename=\"ATT00001.htm\"; size=50\r\n\r\n\
<html><body>Mind the scaffolding.</body></html>\r\n--b--\r\n";

#[test]
fn read_message_gives_the_text_after_a_file() {
    let mut session = Session::new(mailcraft_engine::sample::mailbox(1_791_993_600, 0));
    let mut m = mailcraft_engine::mime::parse_fetched(MAIL.as_bytes());
    (m.folder, m.account) = (session.mailbox.inbox().unwrap(), session.mailbox.accounts[0].id);
    let id = session.mailbox.add_message(m).unwrap();
    let mut h = Headless::new(session, Vec::new());
    let r = call_tool(&mut h, &Policy::default(), "read_message", &json!({"id": id}));
    let v: Value = serde_json::from_str(r.content[0]["text"].as_str().unwrap()).unwrap();
    assert!(v["body"].as_str().unwrap().contains("Here is the plan.\n\nMind the scaffolding."), "{v}");
    assert_eq!(v["attachments"].as_array().unwrap().len(), 1, "{v}");
}

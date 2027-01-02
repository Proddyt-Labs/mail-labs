// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message whose text goes on after a file: what follows is in the list's preview, search,
//! print, a reply and a forward, as it is in the reading pane. Synthetic mail only.

use serde_json::json;

use super::quote_tests::{compose, run, session};

/// Text, a file and text, three times over, the later texts under the names Exchange gives them.
const MAIL: &str = "From: maya@lumen.example\r\nTo: avery@lumen.example\r\nSubject: Site visit\r\nMessage-ID: <visit.1@lumen.example>\r\n\
Date: Mon, 12 Oct 2026 09:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<html><body><p>Here is the plan.</p></body></html>\r\n\
--b\r\nContent-Type: application/pdf; name=plan.pdf\r\nContent-Disposition: attachment\r\n\r\n%PDF-1\r\n\
--b\r\nContent-Type: text/html; name=\"ATT00001.htm\"\r\nContent-Disposition: attachment; filename=\"ATT00001.htm\"; size=60\r\n\r\n\
<html><body><p>Mind the <b>scaffolding</b>.</p></body></html>\r\n\
--b\r\nContent-Type: application/pdf; name=map.pdf\r\nContent-Disposition: attachment\r\n\r\n%PDF-2\r\n\
--b\r\nContent-Type: text/plain; name=\"ATT00002.txt\"\r\n\r\nBring a helmet.\r\n--b--\r\n";

#[test]
fn text_after_a_file_is_searched_printed_and_quoted() {
    let mut s = session();
    let mut m = mailcraft_mime_model::parse_fetched(MAIL.as_bytes());
    (m.folder, m.account) = (s.mailbox.inbox().unwrap(), s.mailbox.accounts[0].id);
    let id = s.mailbox.add_message(m).unwrap();
    let want = "Here is the plan.\n\nMind the scaffolding.\n\nBring a helmet.";
    assert_eq!(s.mailbox.message(id).unwrap().shown_text(), want);
    let files = |m: &mailcraft_model::Message| m.listed_attachments().map(|(_, a)| a.name.clone()).collect::<Vec<_>>();
    assert_eq!(files(s.mailbox.message(id).unwrap()), ["plan.pdf", "map.pdf"]);
    for word in ["scaffolding", "helmet"] {
        assert_eq!(run(&mut s, "view.search", json!({"query": word, "scope": "everywhere"}))["found"], 1, "{word}");
    }
    run(&mut s, "view.search", json!({"query": ""}));
    let printed = format!("{:?}", s.print_docs(&crate::print::Request { ids: vec![id], ..Default::default() }).unwrap());
    assert!(printed.contains("scaffolding") && printed.contains("Bring a helmet."));
    run(&mut s, "mail.reply", json!({"id": id}));
    let quote = compose(&s).quote.clone().unwrap().html;
    assert!(quote.contains("<b>scaffolding</b>") && quote.contains("Bring a helmet."), "{quote}");
    assert!(compose(&s).attachments.is_empty());
    run(&mut s, "mail.forward", json!({"id": id}));
    let c = compose(&s);
    assert!(c.quote.as_ref().unwrap().html.contains("Bring a helmet."));
    assert_eq!(c.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["plan.pdf", "map.pdf"]);
}

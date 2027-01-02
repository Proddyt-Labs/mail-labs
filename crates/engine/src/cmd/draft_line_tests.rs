// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A horizontal line in a draft another program wrote is still there after Continue editing and
//! Save (#3108).

use mailcraft_model::{Address, Body, FolderKind, Id, Message};
use serde_json::json;

use super::quote_tests::{compose, run, session};
use crate::Session;

/// A draft from another program, with `html` as its text.
fn draft(s: &mut Session, html: &str) -> Id {
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let m = Message {
        account,
        folder,
        draft: true,
        from: Address::new("Avery Quinn", "avery@lumen.example"),
        to: vec![Address::new("Maya Chen", "maya@lumen.example")],
        subject: "Plans".into(),
        body: Body { text: "Above\n\nBelow".into(), html: Some(html.into()) },
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

/// Continue editing, Save and close; the draft's body then.
fn edited_and_saved(s: &mut Session, id: Id) -> (Id, Body) {
    run(s, "mail.editDraft", json!({"id": id}));
    let id = run(s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    run(s, "compose.close", json!({}));
    (id, s.mailbox.message(id).unwrap().body.clone())
}

#[test]
fn a_draft_from_another_program_keeps_its_lines() {
    for html in [
        "<html><body><p>Above</p><hr><p>Below</p></body></html>",
        "<html><body><p>Above</p><div style=\"border-top:1px solid #E1E1E1\"><p>Below</p></div></body></html>",
    ] {
        let mut s = session();
        let id = draft(&mut s, html);
        let (id, saved) = edited_and_saved(&mut s, id);
        let written = saved.html.unwrap();
        assert_eq!(written.matches("<hr>").count(), 1, "{written}");
        let at = |what: &str| written.find(what).unwrap();
        assert!(at("Above") < at("<hr>") && at("<hr>") < at("Below"), "{written}");
        assert!(saved.text.contains("----------"), "{}", saved.text);
        // Opened and saved again, it is the same.
        assert_eq!(edited_and_saved(&mut s, id).1.html.unwrap(), written);
    }
}

#[test]
fn a_line_is_one_character_to_delete_and_undo_brings_it_back() {
    let mut s = session();
    let id = draft(&mut s, "<html><body><div>Above</div><hr><div>Below</div></body></html>");
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let lines = |s: &Session| compose(s).body.text().paragraphs().iter().flat_map(|p| &p.runs).filter(|r| r.rule).count();
    let before = compose(&s).body.text().clone();
    let at = before.text().chars().position(|c| c == mailcraft_model::rich::OBJECT).unwrap();
    assert_eq!(lines(&s), 1);
    // Typed beside, it stays the line it is.
    run(&mut s, "compose.select", json!({"from": at + 1}));
    run(&mut s, "compose.type", json!({"text": "x"}));
    assert_eq!(lines(&s), 1);
    run(&mut s, "compose.undo", json!({}));
    run(&mut s, "compose.delete", json!({"from": at, "to": at + 1}));
    assert_eq!(lines(&s), 0);
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(*compose(&s).body.text(), before);
}

#[test]
fn a_body_sent_back_with_a_word_more_keeps_its_lines_and_the_look_between_them() {
    let mut s = session();
    let id = draft(&mut s, "<html><body><div>Above</div><hr><div><b>Between</b></div><hr><div>Below</div></body></html>");
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let text = compose(&s).body.text().text();
    run(&mut s, "compose.set", json!({"body": format!("{text} it")}));
    let runs: Vec<_> = compose(&s).body.text().paragraphs().iter().flat_map(|p| p.runs.clone()).collect();
    assert_eq!(runs.iter().filter(|r| r.rule).count(), 2);
    assert!(runs.iter().any(|r| r.style.bold && r.text == "Between"));
    assert!(runs.last().unwrap().text.ends_with("Below it"));
}

#[test]
fn a_line_pasted_into_a_plain_text_message_is_dashes() {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    run(&mut s, "compose.formatPlain", json!({}));
    run(&mut s, "edit.paste", json!({"html": "<div>A</div><hr><div>B</div>"}));
    assert!(compose(&s).body.text().text().contains("A\n----------\nB"), "{:?}", compose(&s).body.text().text());
    run(&mut s, "edit.paste", json!({"html": "<ul><li>C<hr><hr>D</li></ul>"}));
    assert!(compose(&s).body.text().text().contains("C\n----------\n----------\nD"), "{:?}", compose(&s).body.text().text());
}

#[test]
fn an_html_signature_of_a_logo_and_a_line_still_says_what_the_logo_shows() {
    let text = super::signature::html_stand_in("<hr><img src=\"https://lumen.example/logo.png\" alt=\"Lumen logo\">");
    assert!(text.to_plain().contains("Lumen logo"), "{}", text.to_plain());
    // Of a line alone, it is the line.
    assert!(super::signature::html_stand_in("<div><hr></div>").has_rules());
}

#[test]
fn a_draft_turned_to_plain_text_still_has_its_line_when_it_is_opened_again() {
    let mut s = session();
    let id = draft(&mut s, "<html><body><div>Above</div><hr><div>Below</div></body></html>");
    run(&mut s, "mail.editDraft", json!({"id": id}));
    run(&mut s, "compose.formatPlain", json!({}));
    let id = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    run(&mut s, "compose.close", json!({}));
    run(&mut s, "mail.editDraft", json!({"id": id}));
    assert_eq!(compose(&s).format, crate::BodyFormat::Plain, "in the format the owner chose");
    run(&mut s, "compose.formatHtml", json!({}));
    assert!(compose(&s).body.text().has_rules());
    // What is sent as plain text is plain text alone.
    run(&mut s, "compose.formatPlain", json!({}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let body = &s.mailbox.message(sent).unwrap().body;
    assert!(body.html.is_none() && body.text.contains("----------"), "{body:?}");
}

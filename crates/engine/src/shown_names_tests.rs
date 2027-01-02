// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #454: what the engine writes for the owner to read names each person as names are shown: one
//! line, without what shows nothing, and by the address when the name shows nothing. The people
//! are made up.

use mailcraft_model::{Address, Contact, FolderKind, Id, Message};
use serde_json::json;

use crate::Session;
use crate::print::Request;

fn sample() -> Session {
    Session::new(crate::sample::mailbox(1_791_993_600, 0))
}

fn who(name: &str, email: &str) -> Address {
    Address { name: name.into(), email: email.into() }
}

/// A message from "Dana\nLevi" with a zero-width space, to one whose name is only marks that show
/// nothing and to "Ann\r\nLee", with "Cy", an isolate mark and "Ro" on Cc.
fn message(s: &mut Session) -> Id {
    let inbox = s.mailbox.inbox().unwrap();
    let account = s.mailbox.folder(inbox).unwrap().account;
    s.mailbox
        .add_message(Message {
            account,
            folder: inbox,
            from: who("Dana\nLevi\u{200b}", "dana@example.org"),
            to: vec![who("\u{200b}\u{202e}", "bo@example.org"), who("Ann\r\nLee", "ann@example.org")],
            cc: vec![who("Cy\u{2066}Ro", "cy@example.org")],
            subject: "Plans".into(),
            date: 1_791_000_000,
            body: mailcraft_model::Body { text: "Hello".into(), html: None },
            ..Default::default()
        })
        .unwrap()
}

#[test]
fn a_printed_message_names_its_people_as_names_are_shown() {
    let mut s = sample();
    let id = message(&mut s);
    let docs = s.print_docs(&Request { ids: vec![id], ..Request::default() }).unwrap();
    let field = |label: &str| docs[0].fields.iter().find(|(l, _)| l == label).map(|(_, v)| v.clone()).unwrap_or_default();
    assert_eq!(field("From:"), "Dana Levi <dana@example.org>", "{:?}", docs[0].fields);
    assert_eq!(field("To:"), "bo@example.org; Ann Lee <ann@example.org>", "{:?}", docs[0].fields);
    assert_eq!(field("Cc:"), "CyRo <cy@example.org>", "{:?}", docs[0].fields);

    // Nobody on Cc shows anything: no Cc line, in print nor in a reply's quote.
    let mut m = s.mailbox.message(id).unwrap().clone();
    m.id = 0;
    m.cc = vec![who("\u{200b}", "")];
    let other = s.mailbox.add_message(m).unwrap();
    let docs = s.print_docs(&Request { ids: vec![other], ..Request::default() }).unwrap();
    assert!(docs[0].fields.iter().all(|(label, _)| label != "Cc:"), "{:?}", docs[0].fields);
    s.run("mail.reply", &json!({"id": other})).unwrap();
    let c = s.compose.as_ref().unwrap();
    let quoted = c.quote.as_ref().map_or_else(|| c.body.plain(), |q| q.text.clone());
    assert!(quoted.contains("To: bo@example.org; Ann Lee <ann@example.org>") && !quoted.contains("Cc:"), "{quoted}");

    // Nor when there are more of them than a line names: no line, and no count of nobody.
    let mut m = s.mailbox.message(id).unwrap().clone();
    m.id = 0;
    m.to = vec![who("\u{200b}", ""); 201];
    m.cc = vec![who("\u{200b}", ""); 101];
    let crowd = s.mailbox.add_message(m).unwrap();
    let docs = s.print_docs(&Request { ids: vec![crowd], ..Request::default() }).unwrap();
    assert!(docs[0].fields.iter().all(|(label, _)| label != "To:" && label != "Cc:"), "{:?}", docs[0].fields);
    s.run("mail.reply", &json!({"id": crowd})).unwrap();
    let c = s.compose.as_ref().unwrap();
    let quoted = c.quote.as_ref().map_or_else(|| c.body.plain(), |q| q.text.clone());
    assert!(!quoted.contains("To:") && !quoted.contains("Cc:"), "{quoted}");
}

#[test]
fn a_rule_a_contact_and_a_to_do_made_from_a_message_name_the_sender_as_names_are_shown() {
    let mut s = sample();
    let id = message(&mut s);
    let archive = s.mailbox.folders.iter().find(|f| f.kind == FolderKind::Archive).unwrap().id;
    s.run("rules.fromMessage", &json!({"id": id, "folder": archive})).unwrap();
    assert!(s.mailbox.rules.iter().any(|r| r.name.starts_with("Dana Levi to ")), "{:?}", s.mailbox.rules.iter().map(|r| &r.name).collect::<Vec<_>>());

    s.run("people.fromMessage", &json!({"id": id})).unwrap();
    let c = s.mailbox.contact_by_email("dana@example.org").unwrap();
    assert_eq!((c.first.as_str(), c.last.as_str()), ("Dana", "Levi"));

    s.run("tasks.fromMessage", &json!({"id": id})).unwrap();
    let notes: Vec<&str> = s.mailbox.tasks.values().map(|t| t.notes.as_str()).filter(|n| n.contains("dana") || n.contains("Dana")).collect();
    assert!(notes.iter().any(|n| n.starts_with("From Dana Levi: ")), "{notes:?}");

    // An address in the name's place is kept whole, however long.
    let address = format!("{}@{}.{}.{}.example", "l".repeat(64), "d".repeat(63), "e".repeat(63), "f".repeat(20));
    let mut m = s.mailbox.message(id).unwrap().clone();
    m.id = 0;
    m.from = who("\u{200b}", &address);
    let long = s.mailbox.add_message(m).unwrap();
    s.run("tasks.fromMessage", &json!({"id": long})).unwrap();
    assert!(s.mailbox.tasks.values().any(|t| t.notes.starts_with(&format!("From {address}: "))));

    // And with its spaces as they are: inside quotes they are part of it.
    let mut m = s.mailbox.message(id).unwrap().clone();
    m.id = 0;
    m.from = who("", "\"a  b\"@example.org");
    let spaced = s.mailbox.add_message(m).unwrap();
    s.run("tasks.fromMessage", &json!({"id": spaced})).unwrap();
    assert!(s.mailbox.tasks.values().any(|t| t.notes.starts_with("From \"a  b\"@example.org: ")));
}

#[test]
fn a_contact_is_named_as_names_are_shown_in_a_line_of_a_run_and_in_an_agent_s_question() {
    let named = Contact { display_name: "Ada\n\u{200b}Example".into(), ..Default::default() };
    assert_eq!(crate::cmd::contacts_remote::called(Some(&named)), "\"Ada Example\"");
    let blank = Contact { display_name: "\u{200b}\u{202e}".into(), ..Default::default() };
    assert_eq!(crate::cmd::contacts_remote::called(Some(&blank)), "A contact");
    // A display name that shows nothing gives way to the first name.
    let first = Contact { display_name: "\u{200b}".into(), first: "Ada".into(), ..Default::default() };
    assert_eq!(crate::cmd::contacts_remote::called(Some(&first)), "\"Ada\"");

    let mut s = sample();
    let c = s.mailbox.add_contact(Contact { display_name: "Ada\u{202e}\nExample".into(), ..Default::default() });
    let d = crate::agent::describe(&s, "people.delete", &json!({"id": c}));
    assert!(d.contains("\u{201c}Ada Example\u{201d}"), "{d}");
}

#[test]
fn an_account_is_named_as_names_are_shown_in_what_is_said_of_its_server() {
    let a = mailcraft_model::Account { name: "Work\n\u{200b}Mail".into(), email: "me@example.org".into(), ..Default::default() };
    assert_eq!(crate::cmd::remote::who(&a), "Work Mail");
    let hidden = mailcraft_model::Account { name: "\u{202e}".into(), ..Default::default() };
    assert_eq!(crate::cmd::remote::who(&hidden), "its account");
    let mut s = sample();
    let id = s.mailbox.accounts[0].id;
    s.mailbox.accounts[0].name = "Home\u{202e}\nMail".into();
    // An account kept on this computer keeps no window of its mail: the refusal names it.
    let e = crate::cmd::offline::offline_size(&mut s, &json!({"account": id})).unwrap_err().to_string();
    assert!(e.contains("Home Mail keeps all its mail") && !e.contains('\u{202e}'), "{e}");
}

#[test]
fn an_account_whose_name_shows_nothing_is_not_named_in_an_agent_s_question() {
    let mut s = sample();
    let id = s.mailbox.accounts[0].id;
    s.mailbox.accounts[0].name = "\u{200b}\u{202e}".into();
    s.mailbox.accounts[0].email.clear();
    let inbox = s.mailbox.folder_of_kind(id, FolderKind::Inbox).unwrap();
    let d = crate::agent::describe(&s, "rules.run", &json!({"folder": inbox}));
    assert!(d.contains("\u{201c}Inbox\u{201d}") && !d.contains("(no subject)") && !d.contains('\u{202e}'), "{d}");
    let d = crate::agent::describe(&s, "junk.add", &json!({"account": id, "list": "blocked", "entry": "spam@example.org"}));
    assert!(d.contains("Blocked Senders") && !d.contains("of the account") && !d.contains("(no subject)"), "{d}");
}

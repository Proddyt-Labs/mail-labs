// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A contact's notes kept here only in part (cut at what the mailbox keeps, or too long to be
//! read at all) are never written back over what the server has whole (#2303).

use mailcraft_model::contact_sync::{ContactChangeKind, ContactField, ContactOp, ContactOutcome, ContactResult, ContactsUpload};
use mailcraft_model::remote::RemoteContact;

use super::rules_tests::{Script, ok};
use crate::directory_run::sync_directory;

/// Send a change to contact `c-1` naming `fields` up through `server`: its outcome.
fn push(server: &Script, fields: &[ContactField], notes: &str) -> ContactOutcome {
    let op = ContactOp {
        kind: ContactChangeKind::Change,
        contact: 8,
        remote: "c-1".into(),
        fields: fields.iter().copied().collect(),
        values: RemoteContact { change_key: "k-1".into(), display_name: "Grace Hopper".into(), notes: notes.into(), ..Default::default() },
        ..Default::default()
    };
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new("test")).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        contact_changes: Some(ContactsUpload { account: 1, email: "ada@example.org".into(), ops: vec![op] }),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, server, &request, &cancel, &mut |_| true)).unwrap();
    result.contacts_uploaded.unwrap().outcomes.into_iter().next().unwrap()
}

/// What the server answers a `GetItem` of the contact with, its notes `body`.
fn contact_with(body: &str) -> String {
    ok("GetItem", &format!(r#"<t:Contact><t:ItemId Id="c-1" ChangeKey="k-1"/><t:Body BodyType="Text">{body}</t:Body></t:Contact>"#))
}

fn updated() -> String {
    ok("UpdateItem", r#"<t:Contact><t:ItemId Id="c-1" ChangeKey="k-2"/></t:Contact>"#)
}

/// Notes one character longer than are kept, or longer than are read at all: an edit to them, or
/// clearing them, never reaches the server.
#[test]
fn notes_not_kept_whole_are_never_written_back() {
    for server_has in ["x".repeat(100_001), "y".repeat(600 * 1024)] {
        for typed in ["Shorter", ""] {
            let server = Script::new(&[contact_with(&server_has), updated()]);
            let outcome = push(&server, &[ContactField::Notes], typed);
            assert_eq!(
                (outcome.result, outcome.error.as_str()),
                (ContactResult::Refused, "its notes on the server are longer than are kept here"),
                "{} characters, {typed:?}",
                server_has.len()
            );
            assert!(server.asked().iter().all(|sent| !sent.contains("<m:UpdateItem")));
        }
    }
}

/// Notes the server says it cut short are not written back over either.
#[test]
fn notes_the_server_says_it_cut_are_not_written_back() {
    // `IsTruncated` is an `xs:boolean`: "true" and "1" both say it was cut.
    for said in ["true", "1", " TRUE "] {
        let body =
            format!(r#"<t:Contact><t:ItemId Id="c-1" ChangeKey="k-1"/><t:Body BodyType="Text" IsTruncated="{said}">Short</t:Body></t:Contact>"#);
        let server = Script::new(&[ok("GetItem", &body), updated()]);
        let outcome = push(&server, &[ContactField::Notes], "Shorter");
        assert_eq!(outcome.result, ContactResult::Refused, "{said:?}: {outcome:?}");
        assert!(server.asked().iter().all(|sent| !sent.contains("<m:UpdateItem")));
    }
}

/// Notes the server couldn't be asked about are not written either: fail closed.
#[test]
fn notes_that_cant_be_checked_are_not_written() {
    let server = Script::new(&["<not xml".to_owned(), updated()]);
    let outcome = push(&server, &[ContactField::Notes], "Shorter");
    assert_ne!(outcome.result, ContactResult::Done);
    assert!(server.asked().iter().all(|sent| !sent.contains("<m:UpdateItem")));
}

/// Notes kept whole go; a change that leaves the notes alone goes without asking about them.
#[test]
fn notes_kept_whole_and_other_fields_still_go() {
    let server = Script::new(&[contact_with(&"z".repeat(100_000)), updated()]);
    let outcome = push(&server, &[ContactField::Notes], "Shorter");
    assert_eq!(outcome.result, ContactResult::Done, "{outcome:?}");
    assert!(server.asked().iter().any(|sent| sent.contains("<m:UpdateItem") && sent.contains("Shorter")));

    let server = Script::new(&[updated()]);
    let outcome = push(&server, &[ContactField::Company], "");
    assert_eq!(outcome.result, ContactResult::Done, "{outcome:?}");
    let asked = server.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains("<m:UpdateItem") && !asked[0].contains("item:Body"));
}

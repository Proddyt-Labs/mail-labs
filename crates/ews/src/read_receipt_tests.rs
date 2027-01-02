// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A sender's read-receipt request is never answered by an Exchange server for MailCraft:
//! every `UpdateItem` that sets the read mark and every `DeleteItem` tells
//! the server not to (`SuppressReadReceipts="true"`, [MS-OXWSCORE]), whoever wrote it:
//! `soap::envelope` puts it there. It is asked in a version whose schema has that attribute. A
//! server older than Exchange 2013 has no such attribute: the request goes without it, as it must to
//! be taken at all. An Exchange 2013 from before SP1 is told in its own version, and only when it
//! refuses that does the request go without.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use mailcraft_model::FlagStatus;
use mailcraft_model::sync::{EwsMailRequest, EwsMailResult, FlagUp, MessageChange, MessageOutcome};

use crate::changes::{DeleteItem, UpdateItem};
use crate::directory;
use crate::soap::{Element, Version, envelope};
use crate::standin::{AUTHORIZATION, BeforeSp1, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";
const SUPPRESS: &str = "SuppressReadReceipts=\"true\"";

fn client() -> Client {
    Client::new(URL, Secret::new(AUTHORIZATION)).unwrap()
}

fn run(standin: &StandIn, messages: Vec<MessageChange>) -> EwsMailResult {
    let request = EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), inbox_pass: false, messages, ..Default::default() };
    let mut all = EwsMailResult::default();
    let cancel = AtomicBool::new(false);
    block_on(sync_mail(&client(), standin, &request, &cancel, &mut |_| true, &mut |piece| all.absorb(piece))).unwrap();
    all
}

fn read(id: &str, read: bool) -> MessageChange {
    MessageChange::Update { message: 1, id: id.to_owned(), read: Some(read), flag: None, categories: None, importance: None }
}

/// The bodies of the requests of `operation` the stand-in was sent.
fn bodies(standin: &StandIn, operation: &str) -> Vec<String> {
    standin.state().requests.iter().filter(|r| r.operation == operation).map(|r| r.body.clone()).collect()
}

// ---- the operations as they are written ----

#[test]
fn a_read_mark_tells_the_server_not_to_answer_a_receipt() {
    let mark = ItemUpdate { read: Some(true), ..ItemUpdate::default() };
    for op in [UpdateItem::marks("AAMkAD-example", mark.clone()), UpdateItem::marks("AAMkAD-example", mark).keyed("CQAAAB-example")] {
        // The whole request, at the version a client asks for unless told otherwise: raised to the
        // first whose schema has the attribute.
        let whole = envelope(Version::default(), &op.element());
        assert!(whole.contains("<t:IsRead>true</t:IsRead>"), "{whole}");
        assert!(
            whole.contains(&format!("<m:UpdateItem MessageDisposition=\"SaveOnly\" ConflictResolution=\"AlwaysOverwrite\" {SUPPRESS}>")),
            "{whole}"
        );
        assert!(whole.contains("<t:RequestServerVersion Version=\"Exchange2013_SP1\"/>"), "{whole}");
    }
}

#[test]
fn every_delete_tells_the_server_not_to_answer_a_receipt() {
    for (mode, name) in [(DeleteMode::MoveToDeletedItems, "MoveToDeletedItems"), (DeleteMode::SoftDelete, "SoftDelete")] {
        for op in [DeleteItem::new("AAMkAD-example", mode), DeleteItem::many(&["AAMkAD-one", "AAMkAD-two"], mode)] {
            let whole = envelope(Version::default(), &op.element());
            assert!(whole.contains(&format!("<m:DeleteItem DeleteType=\"{name}\" {SUPPRESS}>")), "{whole}");
            assert!(whole.contains("Version=\"Exchange2013_SP1\""), "{whole}");
        }
    }
}

#[test]
fn a_change_that_leaves_the_read_mark_alone_is_asked_as_before() {
    // Flagged, given an importance: no receipt is at stake, and the request is the one it always was.
    let flag = FlagUp { status: FlagStatus::Flagged, ..Default::default() };
    for update in [
        ItemUpdate { flag: Some(flag), ..ItemUpdate::default() },
        ItemUpdate { importance: Some(mailcraft_model::Importance::High), ..ItemUpdate::default() },
    ] {
        let op = UpdateItem::marks("AAMkAD-example", update);
        let whole = envelope(Version::default(), &op.element());
        assert!(!whole.contains("SuppressReadReceipts") && whole.contains("Version=\"Exchange2013\""), "{whole}");
    }
}

#[test]
fn a_newer_version_is_kept_and_an_older_one_goes_without_the_attribute() {
    let op = UpdateItem::marks("AAMkAD-example", ItemUpdate { read: Some(true), ..ItemUpdate::default() }).element();
    for version in [Version::Exchange2013Sp1, Version::Exchange2015, Version::Exchange2016] {
        let whole = envelope(version, &op);
        assert!(whole.contains(&format!("Version=\"{}\"", version.as_str())) && whole.contains(SUPPRESS), "{whole}");
    }
    // Exchange 2007 and 2010's schema has no such attribute: a request naming it would be refused whole.
    for version in [Version::Exchange2007, Version::Exchange2010, Version::Exchange2010Sp2] {
        let whole = envelope(version, &op);
        assert!(whole.contains(&format!("Version=\"{}\"", version.as_str())) && !whole.contains("SuppressReadReceipts"), "{whole}");
        assert!(whole.contains("<t:IsRead>true</t:IsRead>"), "the mark itself still goes: {whole}");
    }
}

/// The attribute is not the caller's to give or to spell: what a builder wrote is put right.
#[test]
fn a_builder_that_says_otherwise_is_put_right() {
    for name in ["m:DeleteItem", "DeleteItem"] {
        for value in ["false", "true", ""] {
            let whole = envelope(Version::default(), &Element::new(name).attr("SuppressReadReceipts", value));
            assert!(whole.contains(SUPPRESS) && whole.matches("SuppressReadReceipts").count() == 1, "{whole}");
        }
    }
    // An update that names the read mark in any way it can be named.
    let field = Element::new("t:SetItemField").child(Element::new("t:FieldURI").attr("FieldURI", "message:IsRead"));
    for named in [field, Element::new("t:Message").child(Element::new("t:IsRead").text("true"))] {
        let whole = envelope(Version::default(), &Element::new("m:UpdateItem").child(Element::new("m:ItemChanges").child(named)));
        assert!(whole.contains(SUPPRESS), "{whole}");
    }
}

// ---- every place that writes one ----

/// Tests of the desktop app with a name of their own (`#[cfg(test)]` in its `main.rs`).
const FLOWS: [&str; 2] = ["ews_mail_flow.rs", "ews_up_flow.rs"];

/// The sources of the workspace that are the program's own (no tests, and none of the stand-in).
fn sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut dirs: Vec<PathBuf> = vec![root.join("crates"), root.join("apps")];
    let mut out = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if !matches!(name.as_str(), "tests" | "target" | "node_modules" | "build") {
                    dirs.push(path);
                }
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") && !name.starts_with("standin") && !FLOWS.contains(&name.as_str()) {
                let place = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                out.push((place, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    out
}

/// The function a line of `text` is in: the last one begun before it.
fn function_at(text: &str, at: usize) -> String {
    let before = text.get(..at).unwrap();
    let begun = before.rfind("fn ").map(|f| &before[f + 3..]).unwrap_or_default();
    begun.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect()
}

/// Every place of the program where `wanted` stands, comments aside: the file and the function.
fn places(sources: &[(String, String)], wanted: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (file, text) in sources {
        for (at, _) in text.match_indices(wanted) {
            let line = text[..at].rsplit('\n').next().unwrap();
            if !line.trim_start().starts_with("//") {
                out.push(format!("{file} {}", function_at(text, at)));
            }
        }
    }
    out.sort();
    out
}

/// Every builder of a `DeleteItem` or an `UpdateItem` in the program, by where it is, with what it
/// builds. **A new one goes here**, or the test below fails.
fn builders() -> BTreeMap<&'static str, Vec<Element>> {
    let read = ItemUpdate { read: Some(true), ..ItemUpdate::default() };
    let unread = ItemUpdate { read: Some(false), ..ItemUpdate::default() };
    let sender = mailcraft_model::Address { name: "Ada".into(), email: "ada@example.org".into() };
    let event = mailcraft_model::remote::EventFields { title: Some("Kickoff".into()), ..Default::default() };
    let contact = mailcraft_model::remote::RemoteContact { display_name: "Zoe".into(), ..Default::default() };
    let fields = [mailcraft_model::contact_sync::ContactField::Company].into_iter().collect();
    BTreeMap::from([
        (
            "crates/ews/src/changes.rs element: m:DeleteItem",
            vec![
                DeleteItem::new("item-1", DeleteMode::MoveToDeletedItems).element(),
                DeleteItem::many(&["item-1", "item-2"], DeleteMode::SoftDelete).element(),
            ],
        ),
        (
            "crates/ews/src/changes.rs element: m:UpdateItem",
            vec![
                UpdateItem::marks("item-1", read.clone()).element(),
                UpdateItem::marks("item-1", unread).element(),
                UpdateItem::draft("item-1", "key-1", read).element(),
            ],
        ),
        (
            "crates/ews/src/directory.rs delete_item: m:DeleteItem",
            [(false, false), (false, true), (true, false)]
                .into_iter()
                .map(|(send, soft)| directory::delete_item("item-1", "key-1", send, soft).unwrap())
                .collect(),
        ),
        ("crates/ews/src/directory.rs sender_change: m:UpdateItem", vec![directory::sender_change("item-1", "key-1", &sender).unwrap()]),
        ("crates/ews/src/directory.rs update_contact: m:UpdateItem", vec![directory::update_contact(&fields, &contact, "item-1", "key-1").unwrap()]),
        ("crates/ews/src/directory.rs update_event: m:UpdateItem", vec![directory::update_event(&event, "item-1", "key-1", false, "").unwrap()]),
    ])
}

/// The places in the program that name an operation without building one: they read it.
const READERS: [&str; 1] = ["crates/ews/src/client.rs negotiated: m:DeleteItem"];

#[test]
fn every_builder_of_a_delete_or_an_update_goes_through_the_one_rule() {
    let sources = sources();
    assert!(sources.iter().any(|(file, _)| file == "crates/ews/src/directory.rs") && sources.len() > 100, "{}", sources.len());

    // What the program has, by where it is.
    let mut found = Vec::new();
    for name in ["m:DeleteItem", "m:UpdateItem"] {
        found.extend(places(&sources, &format!("\"{name}\"")).into_iter().map(|place| format!("{place}: {name}")));
    }
    found.retain(|place| !READERS.contains(&place.as_str()));
    found.sort();
    let builders = builders();
    assert_eq!(found, builders.keys().map(|place| (*place).to_owned()).collect::<Vec<_>>(), "a builder that isn't in `builders`, or one that went");

    // None is written in a way the names above wouldn't find: by hand, without the prefix, or put together.
    for other in ["<m:DeleteItem", "<m:UpdateItem", "Element::new(\"DeleteItem\"", "Element::new(\"UpdateItem\"", "\"m:{", "\"m:\""] {
        assert_eq!(places(&sources, other), Vec::<String>::new(), "{other}");
    }
    // The other operations that mark mail read take the word as an element of their own: there is none yet.
    for other in ["\"m:MarkAllItemsAsRead\"", "\"m:ApplyConversationAction\""] {
        assert_eq!(places(&sources, other), Vec::<String>::new(), "{other} answers read receipts too: teach `soap::envelope` to suppress them");
    }
    // And no request goes round the envelope.
    assert_eq!(places(&sources, "HttpRequest::soap("), ["crates/ews/src/client.rs request_in"]);
    assert_eq!(places(&sources, "envelope_as(version, "), ["crates/ews/src/client.rs request_in", "crates/ews/src/soap.rs envelope"]);

    for (place, elements) in &builders {
        assert!(!elements.is_empty());
        for element in elements {
            let whole = envelope(Version::default(), element);
            let told = whole.contains(SUPPRESS) && whole.contains("Version=\"Exchange2013_SP1\"");
            // (An update that leaves the read mark alone has no receipt to answer.)
            let answers = place.ends_with("m:DeleteItem") || whole.contains("IsRead");
            assert_eq!(told, answers, "{place}: {whole}");
        }
    }
}

// ---- against the stand-in ----

#[test]
fn a_message_marked_read_is_read_on_the_server_and_its_receipt_is_not_answered() {
    let standin = StandIn::new();
    let id = standin.state().deliver("inbox", "Kickoff", false);
    let result = run(&standin, vec![read(&id, true)]);
    assert!(matches!(result.messages[0].outcome, MessageOutcome::Done { .. }), "{:?}", result.messages[0].outcome);
    let state = standin.state();
    assert!(state.item(&id).unwrap().read, "the owner's read mark still reaches the server");
    assert!(state.receipts_answered.is_empty(), "{:?}", state.receipts_answered);
    drop(state);
    let updates = bodies(&standin, "UpdateItem");
    assert_eq!(updates.len(), 1);
    assert!(updates[0].contains(SUPPRESS) && updates[0].contains("Version=\"Exchange2013_SP1\""), "{}", updates[0]);
    // Marked unread again: that works as it always did.
    run(&standin, vec![read(&id, false)]);
    assert!(!standin.state().item(&id).unwrap().read);
    assert!(standin.state().receipts_answered.is_empty());
}

#[test]
fn a_message_deleted_unread_has_no_receipt_answered() {
    let standin = StandIn::new();
    let one = standin.state().deliver("inbox", "One", false);
    let two = standin.state().deliver("inbox", "Two", false);
    let three = standin.state().deliver("inbox", "Three", false);
    // One delete by itself, and two asked in one request.
    run(&standin, vec![MessageChange::Delete { id: one.clone() }]);
    run(&standin, vec![MessageChange::Delete { id: two.clone() }, MessageChange::Delete { id: three.clone() }]);
    let state = standin.state();
    assert!(state.item(&one).is_none() && state.item(&two).is_none() && state.item(&three).is_none());
    assert!(state.receipts_answered.is_empty(), "{:?}", state.receipts_answered);
    drop(state);
    let deletes = bodies(&standin, "DeleteItem");
    assert_eq!(deletes.len(), 2);
    assert!(deletes.iter().all(|body| body.contains(SUPPRESS)), "{deletes:?}");
}

#[test]
fn the_stand_in_answers_a_receipt_for_a_read_mark_that_does_not_suppress_it() {
    // (The stand-in itself: a mark asked without the attribute, as in Exchange 2010's version, is
    // one whose receipt Exchange would send, so a request that lost it would be seen.)
    let standin = StandIn::new();
    let id = standin.state().deliver("inbox", "Kickoff", false);
    let op = UpdateItem::marks(&id, ItemUpdate { read: Some(true), ..ItemUpdate::default() });
    let client = client().with_version(Version::Exchange2010Sp2);
    let reply = block_on(client.call(&standin, &op.element())).unwrap().unwrap();
    op.answer(&reply).unwrap();
    assert!(standin.state().item(&id).unwrap().read);
    assert_eq!(standin.state().receipts_answered, [id]);
}

#[test]
fn the_stand_in_refuses_the_attribute_in_a_version_whose_schema_lacks_it() {
    let standin = StandIn::new();
    let id = standin.state().deliver("inbox", "Kickoff", false);
    let op = DeleteItem::new(&id, DeleteMode::SoftDelete).element().attr("SuppressReadReceipts", "true");
    let request = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"{}\" xmlns:m=\"{}\" xmlns:t=\"{}\"><s:Header><t:RequestServerVersion Version=\"Exchange2013\"/></s:Header><s:Body>{}</s:Body></s:Envelope>",
        crate::soap::SOAP,
        crate::soap::MESSAGES,
        crate::soap::TYPES,
        op.write()
    );
    let http = HttpRequest::soap(URL, &Secret::new(AUTHORIZATION), request).unwrap();
    block_on(standin.exchange(&http)).unwrap().unwrap();
    assert_eq!(standin.state().requests.last().unwrap().code, "ErrorSchemaValidation");
    assert!(standin.state().item(&id).is_some(), "nothing was deleted");
}

#[test]
fn on_exchange_2010_the_read_mark_and_the_delete_go_without_the_attribute() {
    let standin = StandIn::new();
    standin.state().exchange2010 = true;
    let marked = standin.state().deliver("inbox", "Kickoff", false);
    let deleted = standin.state().deliver("inbox", "Budget", false);
    let result = run(&standin, vec![read(&marked, true), MessageChange::Delete { id: deleted.clone() }]);
    for message in &result.messages {
        assert!(matches!(message.outcome, MessageOutcome::Done { .. }), "{:?}", message.outcome);
    }
    let state = standin.state();
    assert!(state.item(&marked).unwrap().read && state.item(&deleted).is_none());
    drop(state);
    for operation in ["UpdateItem", "DeleteItem"] {
        let sent = bodies(&standin, operation);
        assert!(!sent.is_empty() && sent.iter().all(|body| !body.contains("SuppressReadReceipts") && body.contains("Exchange2010_SP2")), "{sent:?}");
    }
}

#[test]
fn an_exchange_2010_server_steps_down_and_the_delete_still_goes() {
    // The first request a client makes may be the delete: asked in Exchange 2013 SP1 (for the
    // attribute) and in Exchange 2013, refused for the version both times, and made once more in the
    // fallback, without it.
    let standin = StandIn::new();
    standin.state().exchange2010 = true;
    let id = standin.state().deliver("inbox", "Budget", false);
    let client = client();
    let op = DeleteItem::new(&id, DeleteMode::SoftDelete);
    let reply = block_on(client.call(&standin, &op.element())).unwrap().unwrap();
    op.answer(&reply).unwrap();
    assert!(standin.state().item(&id).is_none());
    assert_eq!(standin.state().versions, ["Exchange2013_SP1", "Exchange2013", "Exchange2010_SP2"]);
    assert_eq!(client.version(), Version::FALLBACK);
    // It is asked in that version from then on, and once.
    let id = standin.state().deliver("inbox", "Budget", false);
    let op = DeleteItem::new(&id, DeleteMode::SoftDelete);
    op.answer(&block_on(client.call(&standin, &op.element())).unwrap().unwrap()).unwrap();
    assert_eq!(standin.state().versions.len(), 4);
}

/// An Exchange 2013 from before SP1 doesn't know SP1's version. That is no reason to treat it as an
/// Exchange 2010 for good: previews and flags still come from it.
#[test]
fn an_exchange_2013_from_before_sp1_is_told_in_its_own_version_and_never_lowered() {
    let standin = StandIn::new();
    standin.state().before_sp1 = Some(BeforeSp1::KnowsSuppression);
    let client = client();
    let ids: Vec<String> = ["One", "Two", "Three"].into_iter().map(|subject| standin.state().deliver("inbox", subject, false)).collect();
    let mark = UpdateItem::marks(&ids[0], ItemUpdate { read: Some(true), ..ItemUpdate::default() });
    mark.answer(&block_on(client.call(&standin, &mark.element())).unwrap().unwrap()).unwrap();
    assert!(standin.state().item(&ids[0]).unwrap().read);
    assert_eq!(standin.state().versions, ["Exchange2013_SP1", "Exchange2013"], "one more try, in the version it knows");
    assert_eq!(client.version(), Version::Exchange2013, "not lowered");
    // Learnt: the next goes once. A client made from this one knows it too.
    for (id, client) in [(&ids[1], &client), (&ids[2], &client.clone())] {
        let op = DeleteItem::new(id, DeleteMode::SoftDelete);
        op.answer(&block_on(client.call(&standin, &op.element())).unwrap().unwrap()).unwrap();
    }
    assert_eq!(standin.state().versions.len(), 4);
    assert!(standin.state().receipts_answered.is_empty(), "{:?}", standin.state().receipts_answered);
}

#[test]
fn an_exchange_2013_without_the_attribute_takes_the_request_without_it_and_is_never_lowered() {
    let standin = StandIn::new();
    standin.state().before_sp1 = Some(BeforeSp1::LacksSuppression);
    let client = client();
    let one = standin.state().deliver("inbox", "One", false);
    let two = standin.state().deliver("inbox", "Two", false);
    for id in [&one, &two] {
        // (Never sent twice by the program itself, and still asked again here: nothing was done.)
        let op = DeleteItem::new(id, DeleteMode::SoftDelete);
        op.answer(&block_on(client.call_once(&standin, &op.element())).unwrap().unwrap()).unwrap();
        assert!(standin.state().item(id).is_none());
    }
    assert_eq!(client.version(), Version::Exchange2013, "not lowered");
    // The server is told each time before it is asked without: `PRIVACY.md` says it may answer then.
    let told: Vec<bool> = bodies(&standin, "DeleteItem").iter().map(|body| body.contains(SUPPRESS)).collect();
    assert_eq!(told, [true, false, true, false], "SP1's version was refused before the operation was read");
    assert_eq!(standin.state().versions, ["Exchange2013_SP1", "Exchange2013", "Exchange2013", "Exchange2013", "Exchange2013"]);
    assert_eq!(standin.state().receipts_answered, [one, two]);
}

#[test]
fn a_server_refusing_the_request_for_another_reason_is_not_asked_without_the_attribute() {
    // A server that knows SP1's version has the attribute: its schema fault is about something else.
    let standin = StandIn::new();
    let client = client();
    let bad = Element::new("m:DeleteItem").attr("DeleteType", "SoftDelete").child(Element::new("m:NoSuchThing"));
    let refused = block_on(client.call(&standin, &bad)).unwrap();
    assert_eq!(refused.unwrap_err(), Error::Server(ResponseCode::SchemaValidation));
    assert_eq!(standin.state().versions, ["Exchange2013_SP1"]);
}

/// The calendar's own delete, given a message that came in: the one rule covers it as well.
#[test]
fn the_calendars_delete_answers_no_receipt_for_a_message_either() {
    let standin = StandIn::new();
    let id = standin.state().deliver("inbox", "Kickoff", false);
    let op = directory::delete_item(&id, "key-1", false, false).unwrap();
    directory::deleted(&block_on(client().call(&standin, &op)).unwrap().unwrap()).unwrap();
    assert!(standin.state().receipts_answered.is_empty(), "{:?}", standin.state().receipts_answered);
}

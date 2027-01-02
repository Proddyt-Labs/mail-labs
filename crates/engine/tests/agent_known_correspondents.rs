// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent puts among the contacts or the sent mail never makes an address one of the
//! owner's known correspondents: it can't quiet the sender warnings (a contact's name on another
//! address, a lookalike) or the send warnings for it, which only the owner's yes to
//! `mail.dismissWarnings` does. The owner's own contacts and sent mail still count. Every address
//! here is invented.

use mailcraft_engine::Session;
use std::collections::BTreeSet;

use mailcraft_engine::agent::{self, Access, Class, Verdict, bind};
use mailcraft_engine::cmd::base64_encode;
use mailcraft_model::contact_sync::ContactFolder;
use mailcraft_model::remote::Origin;
use mailcraft_model::{AccountKind, Address, Contact, FolderKind, Id, Labeled, Message};
use serde_json::{Value, json};

const REAL: &str = "jane@lumen.example";
const LOOKALIKE: &str = "jane@1umen.example";

/// A session with an IMAP account and the owner's own contact Jane Doe at [`REAL`]: the
/// account, its Inbox and its Sent Items.
fn owner() -> (Session, u64, u64, u64) {
    let mut s = Session::empty();
    let servers = json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let a = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let sent = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
    s.run("people.new", &json!({"first": "Jane", "last": "Doe", "email": REAL})).unwrap();
    (s, a, inbox, sent)
}

/// The phishing message: the contact's name on a lookalike address, which names that address on
/// Cc too (for an agent to move into Sent Items).
fn phish(a: u64, folder: u64, id: u64) -> Message {
    Message {
        id,
        account: a,
        folder,
        subject: "Updated bank details".into(),
        message_id: format!("p{id}@1umen.example"),
        from: Address::new("Jane Doe", LOOKALIKE),
        to: vec![Address::new("Avery", "avery@mail.example")],
        cc: vec![Address::new("Accounts", LOOKALIKE)],
        date: 1_780_000_000,
        ..Default::default()
    }
}

fn kinds(s: &mut Session, m: &Message) -> Vec<String> {
    s.sender_warnings(m, false).iter().map(|w| w.kind().to_string()).collect()
}

fn has(kinds: &[String], kind: &str) -> bool {
    kinds.iter().any(|k| k == kind)
}

/// The send warnings of a new message to the lookalike, written by the owner.
fn send_kinds(s: &mut Session) -> Vec<String> {
    s.run("mail.new", &json!({"to": LOOKALIKE, "subject": "Re: Updated bank details"})).unwrap();
    let kinds = s.send_warnings(&json!({})).iter().map(|w| w.kind().to_string()).collect();
    s.run("compose.discard", &json!({})).unwrap();
    kinds
}

fn as_agent(s: &mut Session, id: &str, params: &Value) -> (Verdict, Result<Value, String>) {
    let verdict = agent::check(s, id, params, &[]);
    s.agent = Some(Vec::new());
    let ran = s.run(id, params).map_err(|e| e.to_string());
    s.agent = None;
    (verdict, ran)
}

/// The first address suggested for "jane".
fn top(s: &mut Session) -> String {
    s.run("compose.suggest", &json!({"query": "jane"})).unwrap()["suggestions"][0]["email"].as_str().unwrap_or("").to_string()
}

fn contact_id(s: &Session, email: &str) -> u64 {
    s.mailbox.contacts.iter().find(|(_, c)| c.emails.iter().any(|e| e.value == email)).map(|(id, _)| *id).unwrap()
}

/// Both phishing warnings and the send warning are there to begin with.
fn warned(s: &mut Session, m: &Message) {
    let k = kinds(s, m);
    assert!(has(&k, "nameHidesAddress") && has(&k, "lookalikeSender"), "{k:?}");
    let send = send_kinds(s);
    assert!(has(&send, "lookalikeRecipient"), "{send:?}");
}

/// Both phishing warnings and the send warning are still there.
fn still_warned(s: &mut Session, m: &Message, what: &str) {
    let k = kinds(s, m);
    assert!(has(&k, "nameHidesAddress"), "{what}: the red warning stays: {k:?}");
    assert!(has(&k, "lookalikeSender"), "{what}: the lookalike warning stays: {k:?}");
    let send = send_kinds(s);
    assert!(has(&send, "lookalikeRecipient"), "{what}: the send warning stays: {send:?}");
    assert!(!s.knows(LOOKALIKE), "{what}: the lookalike is no one the owner knows");
}

#[test]
fn agent_new_contact_quiets_no_warning() {
    let (mut s, a, inbox, _) = owner();
    let m = phish(a, inbox, 999_001);
    warned(&mut s, &m);
    let add = json!({"first": "Jane", "last": "Doe", "email": LOOKALIKE});
    let (verdict, ran) = as_agent(&mut s, "people.new", &add);
    assert_eq!(verdict, Verdict::Run, "still Safe: the contact is made");
    assert!(ran.is_ok(), "{ran:?}");
    let made = contact_id(&s, LOOKALIKE);
    let c = s.mailbox.contact(made).unwrap();
    assert!(c.by_agent && c.known_addresses().is_empty(), "{c:?}");
    still_warned(&mut s, &m, "people.new");
    // The direct way to hide a warning still asks the owner.
    assert!(!matches!(agent::check(&s, "mail.dismissWarnings", &json!({"id": 1}), &[]), Verdict::Run));
}

#[test]
fn agent_address_on_owners_contact_quiets_no_warning() {
    let (mut s, a, inbox, _) = owner();
    let m = phish(a, inbox, 999_002);
    warned(&mut s, &m);
    let jane = contact_id(&s, REAL);
    let edit = json!({"id": jane, "emails": [{"label": "work", "value": REAL}, {"label": "other", "value": LOOKALIKE}]});
    let (verdict, ran) = as_agent(&mut s, "people.edit", &edit);
    assert_eq!(verdict, Verdict::Run);
    assert!(ran.is_ok(), "{ran:?}");
    let c = s.mailbox.contact(jane).unwrap();
    assert!(c.by_agent, "{c:?}");
    assert_eq!(c.known_addresses(), vec![(REAL.to_string(), "Jane Doe".to_string())]);
    still_warned(&mut s, &m, "people.edit");
    // The owner's own address for the contact stays known: mail from it is Jane's.
    assert!(s.knows(REAL));
    let real = Message { from: Address::new("Jane Doe", REAL), ..phish(a, inbox, 999_003) };
    let k = kinds(&mut s, &real);
    assert!(!has(&k, "nameHidesAddress") && !has(&k, "lookalikeSender"), "{k:?}");
    // A second edit by the agent keeps what the owner had, not what the agent gave.
    let again = json!({"id": jane, "emails": [{"label": "other", "value": LOOKALIKE}]});
    assert!(as_agent(&mut s, "people.edit", &again).1.is_ok());
    assert_eq!(s.mailbox.contact(jane).unwrap().known_addresses(), vec![(REAL.to_string(), "Jane Doe".to_string())]);
    still_warned(&mut s, &m, "a second people.edit");
}

#[test]
fn agent_swapping_owners_address_quiets_no_warning() {
    let (mut s, a, inbox, _) = owner();
    let m = phish(a, inbox, 999_004);
    warned(&mut s, &m);
    let jane = contact_id(&s, REAL);
    let (_, ran) = as_agent(&mut s, "people.edit", &json!({"id": jane, "emails": [{"label": "work", "value": LOOKALIKE}]}));
    assert!(ran.is_ok(), "{ran:?}");
    still_warned(&mut s, &m, "people.edit replacing the address");
}

#[test]
fn agent_vcard_import_quiets_no_warning() {
    let (mut s, a, inbox, _) = owner();
    let m = phish(a, inbox, 999_005);
    warned(&mut s, &m);
    let card = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane Doe\r\nN:Doe;Jane;;;\r\nEMAIL:{LOOKALIKE}\r\nEND:VCARD\r\n");
    let (verdict, ran) = as_agent(&mut s, "file.import", &json!({"name": "jane.vcf", "data": base64_encode(card.as_bytes())}));
    assert_eq!(verdict, Verdict::Run);
    assert!(ran.is_ok(), "{ran:?}");
    still_warned(&mut s, &m, "vCard import");
}

#[test]
fn agent_contact_from_message_quiets_no_warning() {
    let (mut s, a, inbox, _) = owner();
    let first = s.mailbox.add_message(phish(a, inbox, 0)).unwrap();
    let m = phish(a, inbox, 999_006);
    warned(&mut s, &m);
    let (_, ran) = as_agent(&mut s, "people.fromMessage", &json!({"id": first}));
    assert!(ran.is_ok(), "{ran:?}");
    still_warned(&mut s, &m, "people.fromMessage");
}

/// On this computer's Sent Items, made as the first import makes it.
fn local_sent(s: &mut Session, inbox: u64) -> (Id, Id) {
    let warm = "From: A <a@mail.example>\r\nTo: avery@mail.example\r\nSubject: hi\r\nMessage-ID: <w1@mail.example>\r\nDate: Mon, 1 Jun 2026 10:00:00 +0000\r\n\r\nhi\r\n";
    s.run("file.import", &json!({"name": "w.eml", "data": base64_encode(warm.as_bytes()), "folder": inbox})).unwrap();
    let local = s.mailbox.accounts.iter().find(|x| x.kind == AccountKind::Local).map(|x| x.id).unwrap();
    (local, s.mailbox.folder_of_kind(local, FolderKind::Sent).unwrap())
}

#[test]
fn agent_move_or_copy_into_this_computers_sent_quiets_no_warning() {
    for command in ["mail.move", "mail.copy"] {
        let (mut s, a, inbox, sent) = owner();
        let (_, here) = local_sent(&mut s, inbox);
        // The owner once wrote to the real Jane.
        let lunch = Message {
            account: a,
            folder: sent,
            subject: "Lunch".into(),
            from: Address::new("Avery", "avery@mail.example"),
            to: vec![Address::new("Jane Doe", REAL)],
            date: 1000,
            ..Default::default()
        };
        s.mailbox.add_message(lunch).unwrap();
        let ids: Vec<u64> = (0..3).map(|_| s.mailbox.add_message(phish(a, inbox, 0)).unwrap()).collect();
        let m = phish(a, inbox, 999_007);
        warned(&mut s, &m);
        assert_eq!(top(&mut s), REAL);
        let (verdict, ran) = as_agent(&mut s, command, &json!({"ids": ids, "folder": here}));
        assert_eq!(verdict, Verdict::Run, "{command}: on this computer it stays the agent's to do");
        assert!(ran.is_ok(), "{command}: {ran:?}");
        let in_sent: Vec<&Message> = s.mailbox.messages.values().filter(|x| x.folder == here && x.from.email == LOOKALIKE).map(|x| &**x).collect();
        assert_eq!(in_sent.len(), 3, "{command}");
        assert!(in_sent.iter().all(|x| x.by_agent), "{command}: marked as the agent's");
        still_warned(&mut s, &m, command);
        assert_eq!(top(&mut s), REAL, "{command}: the owner's own correspondent still tops the suggestions");
    }
}

#[test]
fn agent_import_into_sent_quiets_no_warning() {
    let (mut s, a, inbox, _) = owner();
    let m = phish(a, inbox, 999_008);
    warned(&mut s, &m);
    // Any import of mail meant for a server's folder makes "On this computer" first.
    let warm = "From: A <a@mail.example>\r\nTo: avery@mail.example\r\nSubject: hi\r\nMessage-ID: <w1@mail.example>\r\nDate: Mon, 1 Jun 2026 10:00:00 +0000\r\n\r\nhi\r\n";
    assert!(as_agent(&mut s, "file.import", &json!({"name": "w.eml", "data": base64_encode(warm.as_bytes()), "folder": inbox})).1.is_ok());
    let local = s.mailbox.accounts.iter().find(|x| x.kind == AccountKind::Local).map(|x| x.id).unwrap();
    let sent = s.mailbox.folder_of_kind(local, FolderKind::Sent).unwrap();
    let eml = format!(
        "From: Avery <avery@mail.example>\r\nTo: Jane Doe <{LOOKALIKE}>\r\nSubject: Re: Updated bank details\r\nMessage-ID: <s1@mail.example>\r\nDate: Mon, 1 Jun 2026 10:05:00 +0000\r\n\r\nok\r\n"
    );
    let (verdict, ran) = as_agent(&mut s, "file.import", &json!({"name": "s.eml", "data": base64_encode(eml.as_bytes()), "folder": sent}));
    assert_eq!(verdict, Verdict::Run);
    assert!(ran.is_ok(), "{ran:?}");
    assert!(s.mailbox.messages.values().any(|x| x.folder == sent && x.by_agent));
    still_warned(&mut s, &m, ".eml import into Sent Items");
}

/// A mailbox file an agent opens can't say its contacts or sent mail are the owner's.
#[test]
fn agent_opened_mailbox_file_quiets_no_warning() {
    let (mut s, a, inbox, sent) = owner();
    let clean = s.run("file.save", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
    let forged = Contact {
        first: "Jane".into(),
        last: "Doe".into(),
        emails: vec![Labeled { value: LOOKALIKE.into(), ..Default::default() }],
        by_agent: true,
        owner_addresses: Some(vec![(LOOKALIKE.into(), "Jane Doe".into())]),
        ..Default::default()
    };
    s.mailbox.add_contact(forged);
    let to_lookalike = Message {
        account: a,
        folder: sent,
        subject: "ok".into(),
        from: Address::new("Avery", "avery@mail.example"),
        to: vec![Address::new("Jane Doe", LOOKALIKE)],
        ..Default::default()
    };
    s.mailbox.add_message(to_lookalike.clone()).unwrap();
    // Nor is its word on mail elsewhere, snoozed out of Sent Items or the owner's own.
    let snoozed = mailcraft_model::Snooze { until: i64::MAX, from: sent, ..Default::default() };
    s.mailbox.add_message(Message { folder: inbox, snooze: Some(snoozed), ..to_lookalike.clone() }).unwrap();
    s.mailbox.add_message(Message { folder: inbox, sent_by_owner: true, ..to_lookalike }).unwrap();
    let forged = s.run("file.save", &json!({})).unwrap()["data"].as_str().unwrap().to_string();

    let mut s = Session::empty();
    s.run("file.open", &json!({"name": "mailbox.mailcraft", "data": clean})).unwrap();
    let m = phish(a, inbox, 999_009);
    warned(&mut s, &m);
    // (An agent opens a mailbox with the owner's yes to that, which covers what it holds.)
    s.agent = Some(vec![Class::Mailbox]);
    let ran = s.run("file.open", &json!({"name": "mailbox.mailcraft", "data": forged}));
    s.agent = None;
    assert!(ran.is_ok(), "{ran:?}");
    let c = s.mailbox.contact(contact_id(&s, LOOKALIKE)).unwrap();
    assert!(c.by_agent && c.known_addresses().is_empty(), "the file's word isn't taken: {c:?}");
    still_warned(&mut s, &m, "file.open");
    // The owner's own contact in it is still theirs.
    assert!(s.knows(REAL));
    let back: Vec<Id> = s.mailbox.messages.values().filter(|x| x.folder == inbox).map(|x| x.id).collect();
    let _ = as_agent(&mut s, "mail.unsnooze", &json!({"ids": back}));
    still_warned(&mut s, &m, "mail.unsnooze after file.open");
}

/// The owner's own new contact, and their edit confirming the agent's, make the address known.
#[test]
fn owners_contact_makes_address_known() {
    let (mut s, a, inbox, _) = owner();
    let m = phish(a, inbox, 999_010);
    warned(&mut s, &m);
    s.run("people.new", &json!({"first": "Jane", "last": "Doe", "email": LOOKALIKE})).unwrap();
    assert!(s.knows(LOOKALIKE));
    let k = kinds(&mut s, &m);
    assert!(!has(&k, "nameHidesAddress") && !has(&k, "lookalikeSender"), "{k:?}");

    let (mut s, a, inbox, _) = owner();
    let m = phish(a, inbox, 999_011);
    assert!(as_agent(&mut s, "people.new", &json!({"first": "Jane", "last": "Doe", "email": LOOKALIKE})).1.is_ok());
    still_warned(&mut s, &m, "before the owner confirms");
    let made = contact_id(&s, LOOKALIKE);
    s.run("people.edit", &json!({"id": made, "notes": "checked"})).unwrap();
    let c = s.mailbox.contact(made).unwrap();
    assert!(!c.by_agent && c.owner_addresses.is_none() && c.doubted.is_empty(), "{c:?}");
    assert!(s.knows(LOOKALIKE));
    let k = kinds(&mut s, &m);
    assert!(!has(&k, "lookalikeSender"), "{k:?}");
}

/// Mail the owner puts into Sent Items, or that was there, still makes its recipients known.
#[test]
fn owners_sent_mail_makes_address_known() {
    let (mut s, a, inbox, sent) = owner();
    let id = s.mailbox.add_message(phish(a, inbox, 0)).unwrap();
    let m = phish(a, inbox, 999_012);
    warned(&mut s, &m);
    s.run("mail.move", &json!({"ids": [id], "folder": sent})).unwrap();
    assert!(!s.mailbox.message(id).unwrap().by_agent);
    assert!(s.knows(LOOKALIKE));
    assert!(!has(&kinds(&mut s, &m), "lookalikeSender"));
    // An agent's later command that leaves it as it is doesn't take that away.
    assert!(as_agent(&mut s, "mail.flag", &json!({"id": id})).1.is_ok());
    assert!(!s.mailbox.message(id).unwrap().by_agent);
    assert!(s.knows(LOOKALIKE));
}

/// Taking a name or an address off the owner's contact is no way round either: what the owner had
/// given it still counts, so the warnings that lean on it still fire.
#[test]
fn agent_rename_or_removal_on_owners_contact_quiets_no_warning() {
    let rename = json!({"first": "Zed", "last": "Quill", "displayName": "Zed Quill"});
    let removal = json!({"emails": []});
    let both = json!({"first": "Zed", "last": "Quill", "displayName": "Zed Quill", "email": "zed@quill.example"});
    for (what, edit) in [("rename", rename), ("removal", removal), ("both", both)] {
        let (mut s, a, inbox, _) = owner();
        let m = phish(a, inbox, 999_020);
        warned(&mut s, &m);
        let jane = contact_id(&s, REAL);
        let mut params = edit.clone();
        params["id"] = json!(jane);
        let (verdict, ran) = as_agent(&mut s, "people.edit", &params);
        assert_eq!(verdict, Verdict::Run, "{what}");
        assert!(ran.is_ok(), "{what}: {ran:?}");
        let c = s.mailbox.contact(jane).unwrap();
        assert!(c.by_agent, "{what}: {c:?}");
        assert_eq!(c.known_addresses(), vec![(REAL.to_string(), "Jane Doe".to_string())], "{what}");
        still_warned(&mut s, &m, what);
        assert!(s.knows(REAL), "{what}");
        // The owner's own edit is their word on it as it is now.
        s.run("people.edit", &json!({"id": jane, "notes": "yes"})).unwrap();
        assert!(!s.mailbox.contact(jane).unwrap().by_agent, "{what}");
    }
    // An edit that leaves the name and the addresses alone marks nothing.
    let (mut s, ..) = owner();
    let jane = contact_id(&s, REAL);
    assert!(as_agent(&mut s, "people.edit", &json!({"id": jane, "phone": "555 0100"})).1.is_ok());
    assert!(!s.mailbox.contact(jane).unwrap().by_agent);
}

/// The owner's account keeps its contacts on its server, Jane among them.
fn served(s: &mut Session, a: Id) -> (Id, Id) {
    let folder = s.mailbox.add_contact_folder(ContactFolder::main(a)).unwrap();
    let jane = contact_id(s, REAL);
    let c = s.mailbox.contact_mut(jane).unwrap();
    c.folder = folder;
    c.origin = Origin { account: a, id: "jane-1".into(), ..Default::default() };
    (folder, jane)
}

/// Refused an agent allowed nothing, whatever runs it, and asked about in these words.
fn asks(s: &mut Session, id: &str, params: &Value, says: &[&str]) {
    let Verdict::Ask(Class::Send, what) = agent::check(s, id, params, &[]) else {
        panic!("{id} {params} isn't asked about: {:?}", agent::check(s, id, params, &[]))
    };
    for word in says {
        assert!(what.contains(word), "{id}: {word:?} isn't in {what}");
    }
    // The window can hold the owner's yes to what it showed.
    let shown = bind::Shown::new(s, id, params, &what).unwrap_or_else(|| panic!("{id}"));
    assert!(shown.check(s, id, params).is_ok(), "{id} {params}");
    // The engine itself holds an agent to it, on whatever path the command got there.
    let before = s.mailbox.clone();
    s.agent = Some(Vec::new());
    let ran = s.run(id, params);
    s.agent = None;
    assert!(ran.is_err(), "{id} {params} ran: {ran:?}");
    assert!(s.mailbox == before, "{id}: nothing changed");
    assert_eq!(agent::check(s, id, params, &[Class::Send]), Verdict::Run, "{id}: the owner's yes covers it");
}

/// The mark is this computer's alone, so what would count on the owner's other devices without it
/// waits for the owner: mail into a server account's Sent Items.
#[test]
fn agent_mail_into_a_servers_sent_items_needs_the_owner() {
    for kind in [AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap, AccountKind::Zimbra] {
        for command in ["mail.move", "mail.copy"] {
            let (mut s, a, inbox, sent) = owner();
            s.mailbox.accounts.iter_mut().find(|x| x.id == a).unwrap().kind = kind;
            let id = s.mailbox.add_message(phish(a, inbox, 0)).unwrap();
            let into = json!({"ids": [id], "folder": sent});
            assert_eq!(agent::classify(&s, command, &into), Access::Owner(Class::Send), "{kind:?} {command}");
            // Another folder of the account is filing, as before.
            let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).or_else(|| s.mailbox.folder_of_kind(a, FolderKind::Junk)).unwrap();
            assert_eq!(agent::classify(&s, command, &json!({"ids": [id], "folder": archive})), Access::Safe, "{kind:?} {command}");
            if kind == AccountKind::Imap {
                asks(&mut s, command, &into, &["Updated bank details", "avery@mail.example", "Sent Items", LOOKALIKE, "other devices", "warn"]);
            }
        }
    }
}

/// An import never lands among a server's mail, so it stays the agent's to do; what is meant for
/// the server's Sent Items goes to the Imported folder on this computer.
#[test]
fn agent_import_never_reaches_a_servers_sent_items() {
    let (mut s, a, inbox, sent) = owner();
    let m = phish(a, inbox, 999_021);
    let eml = format!(
        "From: Avery <avery@mail.example>\r\nTo: Jane Doe <{LOOKALIKE}>\r\nSubject: Re: x\r\nMessage-ID: <s2@mail.example>\r\nDate: Mon, 1 Jun 2026 10:05:00 +0000\r\n\r\nok\r\n"
    );
    for (name, bytes) in [("s.eml", eml.clone()), ("s.mbox", format!("From avery@mail.example Mon Jun  1 10:05:00 2026\r\n{eml}\r\n"))] {
        let (verdict, ran) = as_agent(&mut s, "file.import", &json!({"name": name, "data": base64_encode(bytes.as_bytes()), "folder": sent}));
        assert_eq!(verdict, Verdict::Run, "{name}");
        assert!(ran.is_ok(), "{name}: {ran:?}");
        assert!(!s.mailbox.messages.values().any(|x| x.folder == sent), "{name}");
        still_warned(&mut s, &m, name);
    }
}

/// A contact an account's server keeps, or a new one in its contacts, goes up without the mark.
#[test]
fn agent_change_to_a_contact_a_server_keeps_needs_the_owner() {
    let (mut s, a, _, _) = owner();
    let (folder, jane) = served(&mut s, a);
    let server = ["the server of avery@mail.example", "other devices"];
    let says = |more: &[&'static str]| -> Vec<&'static str> { server.iter().chain(more).copied().collect() };
    let add = json!({"id": jane, "emails": [{"value": REAL}, {"value": LOOKALIKE}]});
    asks(&mut s, "people.edit", &add, &says(&["Jane Doe", REAL, LOOKALIKE, "warn"]));
    asks(&mut s, "people.edit", &json!({"id": jane, "displayName": "Zed"}), &says(&["Jane Doe", "Zed", "warn"]));
    asks(&mut s, "people.edit", &json!({"id": jane, "emails": []}), &says(&["Jane Doe", "warn"]));
    asks(&mut s, "people.edit", &json!({"id": jane, "phone": "555 0100"}), &says(&["Jane Doe", "phone"]));
    asks(&mut s, "people.categorize", &json!({"id": jane, "category": "Friends"}), &says(&["Jane Doe", "Friends"]));
    let new = json!({"first": "Jane", "last": "Doe", "email": LOOKALIKE});
    let mut named = new.clone();
    named["folder"] = json!(folder);
    asks(&mut s, "people.new", &named, &says(&["Jane Doe", LOOKALIKE, "warn"]));
    // Selected and not named: the contact the owner has in front of them.
    s.run("people.select", &json!({"id": jane})).unwrap();
    asks(&mut s, "people.edit", &json!({"displayName": "Zed"}), &says(&["Jane Doe", "Zed"]));

    // What the server isn't told, and what is on this computer, stay the agent's to do.
    let (verdict, ran) = as_agent(&mut s, "people.favorite", &json!({"id": jane}));
    assert!(verdict == Verdict::Run && ran.is_ok(), "{ran:?}");
    let mut here = new.clone();
    here["folder"] = json!(0);
    let (verdict, ran) = as_agent(&mut s, "people.new", &here);
    assert_eq!(verdict, Verdict::Run);
    let made = ran.unwrap()["id"].as_u64().unwrap();
    let (verdict, ran) = as_agent(&mut s, "people.edit", &json!({"id": made, "displayName": "J. Doe"}));
    assert!(verdict == Verdict::Run && ran.is_ok(), "{ran:?}");

    // With the owner's yes it runs, and here the mark still holds.
    s.agent = Some(vec![Class::Send]);
    s.run("people.edit", &add).unwrap();
    s.agent = None;
    assert!(s.mailbox.contact(jane).unwrap().by_agent && !s.knows(LOOKALIKE));
}

/// A move of contacts is asked about as a delete: with a contact of an agent's making going onto a
/// server it says so, and a grant to delete isn't enough. (A merge refuses a server's contact.)
#[test]
fn agents_contact_moved_onto_a_server_needs_send_too() {
    let (mut s, a, _, _) = owner();
    let (folder, jane) = served(&mut s, a);
    let new = |first: &str, email: &str| json!({"first": first, "last": "Doe", "email": email, "folder": 0});
    let theirs = s.run("people.new", &new("Jan", "jan@harbor.example")).unwrap()["id"].as_u64().unwrap();
    let agents = as_agent(&mut s, "people.new", &new("Jane", LOOKALIKE)).1.unwrap()["id"].as_u64().unwrap();
    assert!(s.run("people.merge", &json!({"keep": jane, "others": [agents]})).is_err());
    let id = "people.moveToFolder";
    let shift = |c: Id, folder: Id| json!({"ids": [c], "folder": folder});
    let params = shift(agents, folder);
    assert_eq!(agent::also(&s, id, &params, Class::Delete), [Class::Send], "{id}");
    let said = agent::describe(&s, id, &params);
    assert!(["Jane Doe", LOOKALIKE, "avery@mail.example", "other devices", "warns"].iter().all(|w| said.contains(w)), "{said}");
    assert!(!matches!(agent::check(&s, id, &params, &[Class::Delete]), Verdict::Run), "{id}");
    let before = s.mailbox.clone();
    s.agent = Some(vec![Class::Delete]);
    assert!(s.run(id, &params).is_err(), "{id}");
    s.agent = None;
    assert!(s.mailbox == before, "{id}");
    assert_eq!(agent::check(&s, id, &params, &[Class::Delete, Class::Send]), Verdict::Run, "{id}");
    // The owner's own contacts are a delete, as before, and onto this computer no server is told.
    for params in [shift(theirs, folder), shift(jane, 0)] {
        assert!(agent::also(&s, id, &params, Class::Delete).is_empty(), "{id}");
        assert_eq!(agent::check(&s, id, &params, &[Class::Delete]), Verdict::Run, "{id}");
    }
    s.agent = Some(vec![Class::Delete]);
    let ran = s.run(id, &shift(theirs, folder));
    s.agent = None;
    assert!(ran.is_ok(), "{ran:?}");
}

/// An undo or a redo that would put such mail or such a contact back asks too.
#[test]
fn agent_undo_that_reaches_a_server_needs_the_owner() {
    let (mut s, a, inbox, sent) = owner();
    let (_, jane) = served(&mut s, a);
    // The owner took the lookalike off Jane, whom somebody had given it to.
    s.run("people.edit", &json!({"id": jane, "emails": [{"value": REAL}, {"value": LOOKALIKE}]})).unwrap();
    s.run("people.edit", &json!({"id": jane, "emails": [{"value": REAL}]})).unwrap();
    asks(&mut s, "edit.undo", &json!({}), &["Jane Doe", "avery@mail.example", "other devices"]);
    // And the message out of Sent Items.
    let id = s.mailbox.add_message(phish(a, sent, 0)).unwrap();
    s.run("mail.move", &json!({"ids": [id], "folder": inbox})).unwrap();
    asks(&mut s, "edit.undo", &json!({}), &[LOOKALIKE, "avery@mail.example", "other devices"]);
    // The owner's own undo is theirs, and so is what a redo then does.
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().folder, sent);
    s.run("edit.redo", &json!({})).unwrap();
}

/// The yes to a move reaches the messages as the question showed them: a draft an agent writes
/// another address into meanwhile isn't moved on it.
#[test]
fn a_yes_to_a_move_into_sent_items_is_held_to_the_addresses_shown() {
    let (mut s, a, inbox, sent) = owner();
    let ids: Vec<Id> =
        (0..2).map(|_| s.mailbox.add_message(Message { cc: vec![Address::new("Bo", "bo@mail.example")], ..phish(a, inbox, 0) }).unwrap()).collect();
    let params = json!({"ids": ids, "folder": sent});
    let what = agent::describe(&s, "mail.move", &params);
    assert!(what.contains("bo@mail.example"), "{what}");
    let shown = bind::Shown::new(&s, "mail.move", &params, &what).unwrap();
    assert!(shown.check(&s, "mail.move", &params).is_ok());
    assert!(shown.check(&s, "mail.move", &json!({"ids": [ids[0]], "folder": sent})).is_ok(), "those still there");
    s.mailbox.message_mut(ids[1]).unwrap().cc.push(Address::new("", LOOKALIKE));
    assert!(shown.check(&s, "mail.move", &params).is_err());
    assert!(shown.check(&s, "mail.move", &json!({"ids": [ids[0]], "folder": sent})).is_ok());
}

/// Mail the owner snoozed out of Sent Items is still theirs when it comes back, whoever brings it.
#[test]
fn owners_snoozed_sent_mail_comes_back_theirs() {
    let (mut s, a, _, sent) = owner();
    let id = s.mailbox.add_message(phish(a, sent, 0)).unwrap();
    let until = s.now() + 3_600;
    s.run("mail.snooze", &json!({"ids": [id], "until": until})).unwrap();
    assert_ne!(s.mailbox.message(id).unwrap().folder, sent);
    let (verdict, ran) = as_agent(&mut s, "mail.unsnooze", &json!({"ids": [id]}));
    assert!(verdict == Verdict::Run && ran.is_ok(), "{ran:?}");
    let m = s.mailbox.message(id).unwrap();
    assert!(m.folder == sent && !m.by_agent);
    assert!(s.knows(LOOKALIKE));
}

/// The owner's own move or copy of mail an agent filed makes it theirs, as their edit of a
/// contact does.
#[test]
fn owners_move_or_copy_clears_the_agents_mark() {
    for command in ["mail.move", "mail.copy"] {
        let (mut s, a, inbox, _) = owner();
        let (_, here) = local_sent(&mut s, inbox);
        let id = s.mailbox.add_message(phish(a, inbox, 0)).unwrap();
        assert!(as_agent(&mut s, "mail.move", &json!({"ids": [id], "folder": here})).1.is_ok());
        assert!(s.mailbox.message(id).unwrap().by_agent && !s.knows(LOOKALIKE), "{command}");
        s.run("mail.flag", &json!({"id": id})).unwrap();
        assert!(s.mailbox.message(id).unwrap().by_agent, "{command}: a flag is no word on whom it went to");
        if command == "mail.move" {
            s.run("mail.move", &json!({"ids": [id], "folder": inbox})).unwrap();
            s.run("mail.move", &json!({"ids": [id], "folder": here})).unwrap();
            assert!(!s.mailbox.message(id).unwrap().by_agent);
        } else {
            let copy = s.run("mail.copy", &json!({"ids": [id], "folder": here})).unwrap()["copies"][0].as_u64().unwrap();
            assert!(!s.mailbox.message(copy).unwrap().by_agent && s.mailbox.message(id).unwrap().by_agent);
        }
        assert!(s.knows(LOOKALIKE), "{command}");
    }
}

/// The suggestions as an address is typed don't offer an address an agent gave a contact under
/// the owner's name for them.
#[test]
fn agent_addresses_are_not_suggested_as_the_contacts() {
    let (mut s, ..) = owner();
    let jane = contact_id(&s, REAL);
    assert!(as_agent(&mut s, "people.edit", &json!({"id": jane, "emails": [{"value": LOOKALIKE}, {"value": REAL}]})).1.is_ok());
    assert!(as_agent(&mut s, "people.new", &json!({"first": "Jane", "last": "Doe", "email": "jane.doe@1umen.example"})).1.is_ok());
    let found = s.run("compose.suggest", &json!({"query": "jane"})).unwrap();
    let emails: Vec<&str> = found["suggestions"].as_array().unwrap().iter().filter_map(|x| x["email"].as_str()).collect();
    assert_eq!(emails, [REAL], "{found}");
    // Until the owner's edit says they are theirs.
    s.run("people.edit", &json!({"id": jane, "notes": "yes"})).unwrap();
    let found = s.run("compose.suggest", &json!({"query": "jane"})).unwrap().to_string();
    assert!(found.contains(LOOKALIKE), "{found}");
}

/// Nor does Check Names put one in for the name: it is the owner's address for Jane, and somebody
/// an agent alone made a contact is a choice the owner sees the address of.
#[test]
fn check_names_puts_in_no_address_an_agent_gave() {
    let (mut s, ..) = owner();
    let jane = contact_id(&s, REAL);
    assert!(as_agent(&mut s, "people.edit", &json!({"id": jane, "emails": [{"value": LOOKALIKE}]})).1.is_ok());
    assert!(as_agent(&mut s, "people.new", &json!({"first": "Zoe", "last": "Marsh", "email": "zoe@1umen.example"})).1.is_ok());
    s.run("mail.new", &json!({"to": "Jane; Zoe"})).unwrap();
    let found = s.run("compose.checkNames", &json!({})).unwrap();
    let to = s.compose.as_ref().unwrap().to.clone();
    assert!(to.contains(REAL) && !to.contains("1umen"), "{to} {found}");
    assert_eq!(found["unresolved"], json!(["Zoe"]), "{found}");
    assert_eq!(found["choices"][0]["people"][0]["email"], json!("zoe@1umen.example"), "{found}");
}

/// Taking the owner's sent mail out of Sent Items doesn't make those it went to strangers: the
/// warning about an address made to look like theirs still fires. Nor does putting it back, with
/// the owner's yes, make it the agent's.
#[test]
fn agent_taking_sent_mail_out_quiets_no_warning() {
    for command in ["mail.move", "mail.archive", "mail.delete", "mail.snooze"] {
        let (mut s, a, inbox, sent) = owner();
        s.run("people.delete", &json!({"id": contact_id(&s, REAL)})).unwrap();
        let wrote = Message { cc: Vec::new(), to: vec![Address::new("Jane Doe", REAL)], ..phish(a, sent, 0) };
        let id = s.mailbox.add_message(wrote).unwrap();
        let m = phish(a, inbox, 999_030);
        assert!(has(&kinds(&mut s, &m), "lookalikeSender"), "{command}");
        let params = json!({"ids": [id], "folder": inbox, "until": s.now() + 3_600});
        let (verdict, ran) = as_agent(&mut s, command, &params);
        assert!(verdict == Verdict::Run && ran.is_ok(), "{command}: {ran:?}");
        assert_ne!(s.mailbox.message(id).unwrap().folder, sent, "{command}");
        assert!(has(&kinds(&mut s, &m), "lookalikeSender") && s.knows(REAL), "{command}");
        s.agent = Some(vec![Class::Send]);
        s.run("mail.move", &json!({"ids": [id], "folder": sent})).unwrap();
        s.agent = None;
        let back = s.mailbox.message(id).unwrap();
        assert!(back.folder == sent && !back.by_agent && s.knows(REAL), "{command}");
        // The owner's own move takes it out for good.
        assert!(as_agent(&mut s, command, &params).1.is_ok());
        s.run("mail.move", &json!({"ids": [id], "folder": sent})).unwrap();
        s.run("mail.move", &json!({"ids": [id], "folder": inbox})).unwrap();
        assert!(!s.knows(REAL), "{command}");
    }
}

/// Whom the owner knows, as the warnings see it: each address, and each contact's name with it.
fn known(s: &mut Session, universe: &BTreeSet<String>) -> (BTreeSet<String>, BTreeSet<(String, String)>) {
    let names = s.mailbox.contacts.values().flat_map(|c| c.known_addresses()).collect();
    (universe.iter().filter(|a| s.knows(a)).cloned().collect(), names)
}

/// What the servers are told of the people the owner knows: whom mail in their Sent Items went
/// to, and their contacts.
fn on_servers(s: &Session) -> BTreeSet<String> {
    let mb = &s.mailbox;
    let sent: Vec<Id> = mb
        .folders
        .iter()
        .filter(|f| f.kind == FolderKind::Sent && mb.account(f.account).is_some_and(|a| a.kind != AccountKind::Local))
        .map(|f| f.id)
        .collect();
    let mail = mb.messages.values().filter(|m| sent.contains(&m.folder));
    let mail = mail.flat_map(|m| m.to.iter().chain(&m.cc).chain(&m.bcc)).map(|a| a.email.to_lowercase());
    let contacts = mb.contacts.values().filter(|c| c.folder != 0);
    mail.chain(contacts.map(|c| format!("{} {:?} {:?} {} {:?}", c.name(), c.emails, c.phones, c.notes, c.categories))).collect()
}

/// Whatever an agent runs of the commands that are its own to run, one after another, nobody is
/// known afterwards who wasn't, nobody the owner knows is forgotten, name or address, and no
/// server is told otherwise. A command added later is held to it too.
#[test]
fn no_safe_command_changes_whom_the_owner_knows() {
    let safe: Vec<&str> = agent::runnable().filter(|id| agent::access(id) == Some(Access::Safe)).collect();
    assert!(safe.len() > 200, "{}", safe.len());
    let vcf = format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Jane Doe\r\nEMAIL:{LOOKALIKE}\r\nEND:VCARD\r\n");
    let eml = format!(
        "From: Avery <avery@mail.example>\r\nTo: {LOOKALIKE}\r\nSubject: x\r\nMessage-ID: <z@mail.example>\r\nDate: Mon, 1 Jun 2026 10:05:00 +0000\r\n\r\nok\r\n"
    );
    let mut changed: BTreeSet<&str> = BTreeSet::new();
    // (A prime step reads all the calls, in an order of its own.)
    for (round, step) in [10_007, 10_009, 10_037, 10_039, 10_061, 10_067].into_iter().enumerate() {
        let (mut s, a, inbox, sent) = owner();
        let (local, here) = local_sent(&mut s, inbox);
        let theirs = contact_id(&s, REAL);
        s.run("people.new", &json!({"first": "Bo", "last": "Lind", "email": "bo@fjord.example", "folder": 0})).unwrap();
        let bo = contact_id(&s, "bo@fjord.example");
        let (folder, _) = served(&mut s, a);
        let wrote = |to: &str, folder: Id, account: Id| Message { cc: Vec::new(), to: vec![Address::new("", to)], ..phish(account, folder, 0) };
        let mail: Vec<Id> = [
            wrote("ada@harbor.example", sent, a),
            wrote("cy@harbor.example", here, local),
            phish(a, inbox, 0),
            Message { draft: true, ..phish(a, s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap(), 0) },
        ]
        .into_iter()
        .map(|m| s.mailbox.add_message(m).unwrap())
        .collect();
        let until = s.now() + 3_600;
        let files = [("a.vcf", &vcf), ("b.eml", &eml)];
        let mut params: Vec<Value> = Vec::new();
        for to in [sent, here, inbox] {
            for m in &mail {
                params.push(json!({"id": m, "folder": to, "on": true, "category": "Red", "first": "Jane", "email": LOOKALIKE}));
                params.push(
                    json!({"ids": [m], "folder": to, "until": until, "on": true, "category": "Red", "to": LOOKALIKE, "subject": "x", "value": to}),
                );
            }
            for (name, text) in files {
                params.push(json!({"name": name, "data": base64_encode(text.as_bytes()), "folder": to}));
            }
        }
        for c in [theirs, bo] {
            params.push(json!({"id": c, "first": "Jane", "last": "Doe", "displayName": "Jane Doe", "email": LOOKALIKE, "category": "Friends"}));
            params.push(json!({"id": c, "displayName": "Zed", "emails": [], "favorite": true, "account": a}));
        }
        params.push(json!({"first": "Jane", "last": "Doe", "email": LOOKALIKE}));
        params.push(json!({"first": "Jane", "last": "Doe", "email": LOOKALIKE, "folder": folder}));
        params.push(json!({"first": "Jane", "last": "Doe", "email": LOOKALIKE, "folder": 0}));
        params.push(json!({}));

        let addresses = [REAL, LOOKALIKE, "bo@fjord.example", "ada@harbor.example", "cy@harbor.example", "a@mail.example", "avery@mail.example"];
        let universe: BTreeSet<String> = addresses.iter().map(|x| x.to_string()).collect();
        let (was, names) = known(&mut s, &universe);
        assert!(was.contains(REAL) && was.contains("ada@harbor.example") && !was.contains(LOOKALIKE), "{was:?}");
        let told = on_servers(&s);
        // Each command with every one of the params, in another order each round.
        let calls: Vec<(&str, &Value)> = safe.iter().flat_map(|id| params.iter().map(|with| (*id, with))).collect();
        assert_ne!(calls.len() % step, 0);
        for i in 0..calls.len() {
            let (id, with) = calls[(i * step) % calls.len()];
            let before = s.mailbox.clone();
            s.agent = Some(Vec::new());
            let ran = s.run(id, with);
            s.agent = None;
            if ran.is_ok() && s.mailbox != before {
                changed.insert(id);
            }
            let (now, now_named) = known(&mut s, &universe);
            assert_eq!(now, was, "round {round}: {id} {with}: {ran:?}");
            assert!(names.is_subset(&now_named), "round {round}: {id} {with} lost {:?}", names.difference(&now_named).collect::<Vec<_>>());
            let gained: Vec<_> = now_named.iter().filter(|(address, _)| !was.contains(address)).collect();
            assert!(gained.is_empty(), "round {round}: {id} {with} gained {gained:?}");
            let more: Vec<_> = on_servers(&s).difference(&told).cloned().collect();
            assert!(more.is_empty(), "round {round}: {id} {with} told a server {more:?}");
        }
    }
    // The commands that matter here did something.
    for id in [
        "mail.move",
        "mail.copy",
        "mail.archive",
        "mail.delete",
        "mail.snooze",
        "file.import",
        "people.new",
        "people.edit",
        "people.fromMessage",
        "edit.undo",
    ] {
        assert!(changed.contains(id), "{id} never changed the mailbox: {changed:?}");
    }
}

/// The owner's undo of their own move brings back whose filing it was, on an account whose server
/// has the message too: back in Sent Items, an agent's is still no mail the owner sent.
#[test]
fn owners_undo_brings_the_mark_back_with_the_message() {
    let (mut s, _, _, _) = owner();
    let a = s.run("account.add", &json!({"email": "avery@work.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let sent = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
    let server = Some(mailcraft_model::sync::ServerMessage { id: "m1".into(), ..Default::default() });
    let filed = Message { by_agent: true, server, ..phish(a, sent, 0) };
    let id = s.mailbox.add_message(filed).unwrap();
    assert!(!s.knows(LOOKALIKE));
    s.run("mail.move", &json!({"ids": [id], "folder": inbox})).unwrap();
    assert!(!s.mailbox.message(id).unwrap().by_agent);
    s.run("edit.undo", &json!({})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.folder, m.by_agent), (sent, true));
    assert!(!s.knows(LOOKALIKE));
}

/// A mailbox saved before the marks opens as it was, every contact and message the owner's; one
/// saved with them keeps them; and they are left out where there are none, so that a mailbox no
/// agent touched is written as before.
#[test]
fn the_marks_are_saved_and_a_mailbox_without_them_opens() {
    use mailcraft_engine::io::{read_mailbox, write_mailbox};
    const KEYS: [&str; 3] = ["ownerAddresses", "byAgent", "sentByOwner"];
    let (mut s, a, _, sent) = owner();
    let id = s.mailbox.add_message(phish(a, sent, 0)).unwrap();
    let contact = contact_id(&s, REAL);
    let old = write_mailbox(&s.mailbox).unwrap();
    for key in KEYS {
        assert!(!String::from_utf8_lossy(&old).contains(key), "{key} is written where there is none");
    }
    let opened = read_mailbox(&old).unwrap();
    let m = opened.message(id).unwrap();
    assert!(!m.by_agent && !m.sent_by_owner && opened.contact(contact).unwrap().owner_addresses.is_none());
    assert_eq!(opened.contact(contact).unwrap().known_addresses(), [(REAL.to_string(), "Jane Doe".to_string())]);

    let m = s.mailbox.message_mut(id).unwrap();
    (m.by_agent, m.sent_by_owner) = (true, true);
    let c = s.mailbox.contact_mut(contact).unwrap();
    (c.by_agent, c.owner_addresses) = (true, Some(vec![(REAL.into(), "Jane Doe".into())]));
    let new = write_mailbox(&s.mailbox).unwrap();
    for key in KEYS {
        assert!(String::from_utf8_lossy(&new).contains(key), "{key} isn't written");
    }
    let opened = read_mailbox(&new).unwrap();
    assert_eq!(opened.message(id).unwrap(), s.mailbox.message(id).unwrap());
    assert_eq!(opened.contact(contact), s.mailbox.contact(contact));
}

/// The owner's Jane as 0.19 kept her once an agent had given her another address: the mark, and
/// nothing of what was whose. Written and read back, as such a file is opened.
fn from_0_19() -> (Session, Id, Id) {
    const OTHER: &str = "jane@home.example";
    let (mut s, a, inbox, _) = owner();
    let jane = contact_id(&s, REAL);
    let c = s.mailbox.contact_mut(jane).unwrap();
    c.emails.push(Labeled { value: OTHER.into(), ..Default::default() });
    c.by_agent = true;
    let file = String::from_utf8(mailcraft_engine::io::write_mailbox(&s.mailbox).unwrap()).unwrap();
    assert!(file.contains("byAgent") && !file.contains("ownerAddresses") && !file.contains("doubted"));
    s.mailbox = mailcraft_engine::io::read_mailbox(file.as_bytes()).unwrap();
    (s, a, inbox)
}

/// A contact an agent had touched before it was noted what was the owner's of it goes on raising
/// the warnings it raised, and makes nobody known.
#[test]
fn a_contact_marked_before_goes_on_raising_its_warnings() {
    let (mut s, a, inbox) = from_0_19();
    let m = phish(a, inbox, 999_401);
    still_warned(&mut s, &m, "a file of 0.19");
    // Which of the two the agent gave can't be told, so neither is known.
    assert!(!s.knows(REAL) && !s.knows("jane@home.example"));
    // An agent's next change, and one more, take nothing of that away.
    let jane = contact_id(&s, REAL);
    for edit in [json!({"id": jane, "first": "Joan", "email": LOOKALIKE}), json!({"id": jane, "first": "Ann", "email": "ann@home.example"})] {
        assert!(as_agent(&mut s, "people.edit", &edit).1.is_ok());
        still_warned(&mut s, &m, "an agent's change after it");
    }
    // And so it is kept.
    let file = mailcraft_engine::io::write_mailbox(&s.mailbox).unwrap();
    s.mailbox = mailcraft_engine::io::read_mailbox(&file).unwrap();
    still_warned(&mut s, &m, "saved and opened");
    // The owner's own edit settles it.
    s.run("people.edit", &json!({"id": jane, "first": "Jane", "last": "Doe", "email": REAL})).unwrap();
    assert!(s.knows(REAL));
    still_warned(&mut s, &m, "the owner's edit");
}

/// Somebody the owner wrote to is known for that, and mail from there is theirs.
#[test]
fn a_contact_marked_before_is_known_where_the_owner_wrote_to() {
    let (mut s, a, inbox) = from_0_19();
    let sent = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
    let to = vec![Address::new("", REAL)];
    s.mailbox.add_message(Message { account: a, folder: sent, to, from: Address::new("Avery", "avery@mail.example"), ..Default::default() }).unwrap();
    let real = Message { from: Address::new("Jane Doe", REAL), ..phish(a, inbox, 999_402) };
    let k = kinds(&mut s, &real);
    assert!(!has(&k, "nameHidesAddress") && !has(&k, "lookalikeSender"), "{k:?}");
    still_warned(&mut s, &phish(a, inbox, 999_403), "written to");
}

/// A file of this version saved by 0.19, which keeps the mark and drops what it doesn't know.
#[test]
fn a_contact_saved_by_an_older_version_raises_its_warnings() {
    let (mut s, a, inbox, _) = owner();
    let jane = contact_id(&s, REAL);
    let edit = json!({"id": jane, "emails": [{"label": "work", "value": REAL}, {"label": "home", "value": "jane@home.example"}]});
    assert!(as_agent(&mut s, "people.edit", &edit).1.is_ok());
    let c = s.mailbox.contact_mut(jane).unwrap();
    (c.owner_addresses, c.doubted) = (None, Vec::new());
    let file = mailcraft_engine::io::write_mailbox(&s.mailbox).unwrap();
    s.mailbox = mailcraft_engine::io::read_mailbox(&file).unwrap();
    still_warned(&mut s, &phish(a, inbox, 999_404), "saved by 0.19");
}

/// The contacts of a mailbox an agent opened are marked by nobody, and may be the owner's: a name
/// among them raises the warnings as the owner's own does.
#[test]
fn a_contact_of_a_mailbox_an_agent_opened_raises_its_warnings() {
    let (s, _, _, _) = owner();
    let data = mailcraft_charset::base64::STANDARD.encode(mailcraft_engine::io::write_mailbox(&s.mailbox).unwrap());
    let mut s = Session::empty();
    s.agent = Some(vec![Class::Mailbox]);
    s.run("file.open", &json!({"name": "mine.mailcraft", "data": data})).unwrap();
    s.agent = None;
    let a = s.mailbox.accounts[0].id;
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    still_warned(&mut s, &phish(a, inbox, 999_405), "opened by an agent");
}

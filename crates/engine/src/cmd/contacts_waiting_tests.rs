// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Entries of a contact that wait here for a place on its server (#3113): never lost silently,
//! and never the reason one the server deleted goes back to it.

use std::collections::BTreeSet;

use mailcraft_model::contact_sync::{
    ContactChange, ContactChangeKind, ContactField, ContactOp, ContactOutcome, ContactResult, ContactsUpload, ContactsUploaded, MAX_CONTACT_CHANGES,
    RemoteContactFolder, ews_places, graph_places,
};
use mailcraft_model::remote::{ContactsDownload, RemoteContact};
use mailcraft_model::{Id, Labeled, Mailbox};
use proptest::prelude::*;
use serde_json::{Value, json};

use crate::Session;

const NOW: i64 = 1_790_000_000;
const EMAIL: &str = "ada@example.org";
/// The contact of the notes that fill the queue.
const FILLER: Id = 9_999_999;

/// A session with one account, and Bo as that account's server has him.
struct Rig {
    s: Session,
    account: Id,
    bo: Id,
    ews: bool,
    /// The server's Bo.
    emails: Vec<Labeled>,
    phones: Vec<Labeled>,
    notes: String,
    key: u32,
    /// Bo changed there since the last read of what changed.
    changed: bool,
    writable: bool,
}

impl Rig {
    fn new(ews: bool, emails: &[&str], phones: &[(&str, &str)]) -> Rig {
        let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
        let mut account = json!({"email": EMAIL, "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"});
        if ews {
            account =
                json!({"email": EMAIL, "kind": "exchange", "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx", "username": "ada"}});
        }
        let account = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
        let mut rig = Rig {
            s,
            account,
            bo: 0,
            ews,
            emails: emails.iter().map(|e| Labeled::new("", *e)).collect(),
            phones: phones.iter().map(|(label, value)| Labeled::new(*label, *value)).collect(),
            notes: String::new(),
            key: 1,
            changed: true,
            writable: true,
        };
        rig.read(true);
        rig.bo = rig.s.mailbox.contacts.values().find(|c| c.first == "Bo").unwrap().id;
        rig
    }

    /// A read of the folder: the whole of it, or only what changed there since the last one.
    fn read(&mut self, whole: bool) {
        let bo = RemoteContact {
            id: "c-bo".into(),
            change_key: format!("k{}", self.key),
            first: "Bo".into(),
            emails: self.emails.clone(),
            phones: self.phones.clone(),
            notes: self.notes.clone(),
            ..Default::default()
        };
        let contacts = if whole || std::mem::take(&mut self.changed) { vec![bo] } else { Vec::new() };
        self.changed = false;
        let folder = Some(RemoteContactFolder { name: "Contacts".into(), writable: self.writable, ..Default::default() });
        let delta = format!("S{}", self.key);
        let download =
            ContactsDownload { account: self.account, email: EMAIL.into(), complete: whole, contacts, folder, delta, ..Default::default() };
        self.s.run("sync.applyContacts", &json!({"download": download})).unwrap();
    }

    fn change_there(&mut self, change: impl FnOnce(&mut Rig)) {
        change(self);
        self.key += 1;
        self.changed = true;
    }

    fn edit(&mut self, mut params: Value) -> bool {
        params["id"] = json!(self.bo);
        self.s.run("people.edit", &params).is_ok()
    }

    fn values(list: &[Labeled]) -> Vec<String> {
        list.iter().map(|e| e.value.clone()).collect()
    }

    fn emails_here(&self) -> Vec<String> {
        Rig::values(&self.s.mailbox.contact(self.bo).unwrap().emails)
    }

    fn phones_here(&self) -> Vec<String> {
        Rig::values(&self.s.mailbox.contact(self.bo).unwrap().phones)
    }

    /// The queue has no room for another note, or has again.
    fn fill(&mut self, full: bool) {
        self.s.mailbox.contact_changes.retain(|c| c.contact != FILLER);
        if full {
            let filler = ContactChange { account: self.account, contact: FILLER, ..Default::default() };
            self.s.mailbox.contact_changes.resize(MAX_CONTACT_CHANGES, filler);
        }
    }

    /// The change to Bo that is to go up now.
    fn op(&mut self) -> Option<ContactOp> {
        for change in &mut self.s.mailbox.contact_changes {
            change.next_try = 0;
        }
        let upload: ContactsUpload = serde_json::from_value(self.s.run("sync.contactChanges", &json!({"account": self.account})).unwrap()).unwrap();
        upload.ops.into_iter().find(|op| op.contact == self.bo)
    }

    /// The entries of `list` (numbers, or addresses) the server has a place for.
    fn placed(&self, numbers: bool, list: &[Labeled]) -> Vec<Labeled> {
        let (emails, phones) = if numbers { (&[][..], list) } else { (list, &[][..]) };
        let (ews, graph) = (ews_places(emails, phones, &[], &[]), graph_places(emails, phones, &[], &[]));
        let has = |at: &usize| match (self.ews, numbers) {
            (true, true) => ews.has_phone(*at),
            (true, false) => ews.emails.iter().any(|(e, _)| e == at),
            (false, true) => graph.has_phone(*at),
            (false, false) => graph.emails.contains(at),
        };
        (0..list.len()).filter(has).map(|at| list[at].clone()).collect()
    }

    /// The numbers the server has, or the addresses; and those here.
    fn there(&mut self, numbers: bool) -> &mut Vec<Labeled> {
        if numbers { &mut self.phones } else { &mut self.emails }
    }

    fn here(&self, numbers: bool) -> Vec<String> {
        if numbers { self.phones_here() } else { self.emails_here() }
    }

    /// The server takes `op`, and its answer is lost.
    fn lose_the_answer(&mut self, op: &ContactOp) {
        let mailbox = serde_json::to_string(&self.s.mailbox).unwrap();
        self.answer(op, ContactResult::Done);
        self.s.mailbox = serde_json::from_str(&mailbox).unwrap();
        self.answer(op, ContactResult::Failed);
    }

    /// The server answers `op`: it takes it, or `result`. What the owner is told.
    fn answer(&mut self, op: &ContactOp, result: ContactResult) -> Vec<String> {
        // (A change of a version it no longer has is refused.)
        let stale = op.values.change_key != format!("k{}", self.key);
        let result = if stale && result == ContactResult::Done { ContactResult::Refused } else { result };
        if result == ContactResult::Done {
            let (emails, phones) = (self.placed(false, &op.values.emails), self.placed(true, &op.values.phones));
            self.change_there(|rig| {
                if op.fields.contains(&ContactField::Emails) {
                    rig.emails = emails;
                }
                if op.fields.contains(&ContactField::Phones) {
                    rig.phones = phones;
                }
                if op.fields.contains(&ContactField::Notes) {
                    rig.notes = op.values.notes.clone();
                }
            });
        }
        let change_key = if result == ContactResult::Done { format!("k{}", self.key) } else { String::new() };
        let outcome = ContactOutcome { op: op.clone(), result, change_key, ..Default::default() };
        let uploaded = ContactsUploaded { account: self.account, email: EMAIL.into(), outcomes: vec![outcome], ..Default::default() };
        let applied = self.s.run("sync.applyContactChanges", &json!({"result": uploaded})).unwrap();
        applied["messages"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_string()).collect()
    }

    /// Bo has `a`, `b` and `c` there and `d` kept here.
    fn with_a_fourth(ews: bool) -> Rig {
        let mut rig = Rig::new(ews, &["a@example.org", "b@example.org", "c@example.org"], &[]);
        let list = ["a", "b", "c", "d"].map(|n| json!({"label": "", "value": format!("{n}@example.org")}));
        assert!(rig.edit(json!({"emails": list})));
        let op = rig.op().unwrap();
        rig.answer(&op, ContactResult::Done);
        rig.read(false);
        assert_eq!(rig.emails_here(), ["a@example.org", "b@example.org", "c@example.org", "d@example.org"]);
        assert!(rig.op().is_none());
        rig
    }

    fn drop_there(&mut self, name: &str) {
        self.change_there(|rig| rig.emails.retain(|e| !e.value.starts_with(name)));
    }
}

/// Case 1: a number the server deleted while one kept here waited for its place is not sent back
/// by an edit of another number.
#[test]
fn a_deleted_number_is_not_sent_back_by_an_edit_of_another() {
    let (gone, kept, home) = ("+1 555 0100", "+1 555 0109", "+1 555 0120");
    let mut rig = Rig::new(false, &[], &[("mobile", gone), ("home", home)]);
    let list = |numbers: &[(&str, &str)]| json!({"phones": numbers.iter().map(|(l, v)| json!({"label": l, "value": v})).collect::<Vec<_>>()});
    assert!(rig.edit(list(&[("mobile", gone), ("home", home), ("mobile", kept)])));
    let op = rig.op().unwrap();
    rig.answer(&op, ContactResult::Done);
    rig.read(true);
    rig.fill(true);
    rig.change_there(|rig| rig.phones.retain(|p| p.value != gone));
    rig.read(false);
    assert!(rig.phones_here().contains(&kept.to_string()));
    // Room again. The owner changes the home number, and leaves the mobile ones as they show.
    rig.fill(false);
    let edited: Vec<Value> = rig
        .s
        .mailbox
        .contact(rig.bo)
        .unwrap()
        .phones
        .iter()
        .map(|p| json!({"label": p.label, "value": if p.value == home { "+1 555 0121" } else { p.value.as_str() }}))
        .collect();
    assert!(rig.edit(json!({"phones": edited})));
    let sent = Rig::values(&rig.op().unwrap().values.phones);
    assert!(!sent.contains(&gone.to_string()), "the server deleted it: {sent:?}");
    assert!(sent.contains(&kept.to_string()) && sent.contains(&"+1 555 0121".to_string()), "{sent:?}");
}

/// Case 2: an address that waits goes up once it can, though its contact isn't read again (a delta
/// read brings only what changed): at the next read of the folder, or as answers make room.
#[test]
fn a_waiting_address_goes_up_though_the_contact_isnt_read_again() {
    for (ews, shut) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut rig = Rig::with_a_fourth(ews);
        (rig.writable, rig.changed) = (!shut, true);
        rig.fill(!shut);
        rig.drop_there("b");
        rig.read(false);
        assert!(rig.emails_here().contains(&"d@example.org".to_string()));
        assert!(rig.op().is_none(), "it can't go up yet");
        rig.writable = true;
        rig.fill(false);
        rig.read(false);
        let op = rig.op().expect("noted, though Bo wasn't read again");
        assert_eq!(Rig::values(&op.values.emails), ["a@example.org", "c@example.org", "d@example.org"], "ews {ews} shut {shut}");
    }
}

/// Case 3: the server refuses the change that gives an address kept here its place: the address
/// stays here, waiting, and isn't sent again until something changed.
#[test]
fn a_refused_place_leaves_the_waiting_address_here() {
    for ews in [false, true] {
        let mut rig = Rig::with_a_fourth(ews);
        rig.drop_there("b");
        rig.read(false);
        let op = rig.op().unwrap();
        assert_eq!(rig.answer(&op, ContactResult::Refused).len(), 1, "said once");
        let left = ["a@example.org", "c@example.org", "d@example.org"];
        assert_eq!(rig.emails_here(), left);
        // Read again as it was: still here, and not sent over and over.
        for whole in [false, true, true] {
            rig.read(whole);
            assert_eq!(rig.emails_here(), left);
            assert!(rig.op().is_none(), "refused: not sent again by itself");
        }
        // The contact changed there: tried again, and taken.
        rig.change_there(|rig| rig.notes = "Met in May".into());
        rig.read(false);
        let op = rig.op().expect("tried again");
        rig.answer(&op, ContactResult::Done);
        rig.read(true);
        assert_eq!((rig.emails_here().as_slice(), Rig::values(&rig.emails).as_slice()), (&left.map(String::from)[..], &left.map(String::from)[..]));
        assert!(rig.op().is_none());
    }
}

/// A refusal of a change made to a copy the server no longer has says nothing of the copy it has
/// now: the address goes up again, to that one.
#[test]
fn a_refusal_of_an_older_copy_is_tried_again() {
    let mut rig = Rig::with_a_fourth(false);
    rig.drop_there("b");
    rig.read(false);
    let op = rig.op().unwrap();
    // Another place goes, and is read, while that change is on its way.
    rig.drop_there("c");
    rig.read(false);
    rig.answer(&op, ContactResult::Refused);
    assert_eq!(rig.emails_here(), ["a@example.org", "d@example.org"]);
    let op = rig.op().expect("tried again");
    assert_eq!(Rig::values(&op.values.emails), ["a@example.org", "d@example.org"], "without the one deleted there");
}

/// A mailbox saved before the record was kept (#3077) opens as it was: the address the server
/// deleted, held beside the one that waits, goes at the next read, and the one kept here goes up.
#[test]
fn a_mailbox_from_before_the_record_opens_and_goes_on() {
    for ews in [false, true] {
        let mut rig = Rig::with_a_fourth(ews);
        rig.drop_there("b");
        rig.s.mailbox.contact_mut(rig.bo).unwrap().emails = ["a", "c", "b", "d"].map(|n| Labeled::new("", format!("{n}@example.org"))).to_vec();
        let file = serde_json::to_string(&rig.s.mailbox).unwrap();
        assert!(!file.contains("\"waiting\""), "no record in it");
        rig.s = Session::at(serde_json::from_str::<Mailbox>(&file).unwrap(), NOW, 0);
        rig.read(false);
        assert_eq!(rig.emails_here(), ["a@example.org", "c@example.org", "d@example.org"]);
        assert_eq!(Rig::values(&rig.op().unwrap().values.emails), rig.emails_here());
    }
}

/// The same number twice, once with a place on the server and once without one, isn't taken for
/// one that waits, and sent again and again.
#[test]
fn a_number_kept_twice_is_not_sent_over_and_over() {
    let (one, two) = ("+1 555 0100", "+1 555 0109");
    for ews in [false, true] {
        let mut rig = Rig::new(ews, &[], &[("mobile", one)]);
        let phones = [("mobile", one), ("mobile", two), ("home", two)].map(|(l, v)| json!({"label": l, "value": v}));
        assert!(rig.edit(json!({"phones": phones})));
        let op = rig.op().unwrap();
        rig.answer(&op, ContactResult::Done);
        assert!(rig.op().is_none(), "the server has it, ews {ews}");
        assert!(rig.edit(json!({"notes": "Met in May"})));
        assert_eq!(rig.op().unwrap().fields, BTreeSet::from([ContactField::Notes]), "ews {ews}");
    }
}

/// A permission given while another change of the contact waits: an address refused before goes up
/// again as well.
#[test]
fn a_permission_lets_a_refused_address_go_up_beside_another_change() {
    let mut rig = Rig::with_a_fourth(false);
    rig.drop_there("b");
    rig.read(false);
    let op = rig.op().unwrap();
    rig.answer(&op, ContactResult::Refused);
    assert!(rig.edit(json!({"notes": "Met in May"})));
    super::retry_contact_changes(&mut rig.s, rig.account);
    let op = rig.op().unwrap();
    rig.answer(&op, ContactResult::Done);
    if let Some(op) = rig.op() {
        rig.answer(&op, ContactResult::Done);
    }
    assert!(Rig::values(&rig.emails).contains(&"d@example.org".to_string()), "{:?}", rig.emails);
}

/// Moved to this computer nothing of a contact waits any more; undone, it is back where it was with
/// what waited, which goes up. So too after its deletion.
#[test]
fn a_move_or_a_deletion_undone_brings_back_what_waits() {
    for (ews, command) in [(false, "people.moveToFolder"), (true, "people.moveToFolder"), (false, "people.delete"), (true, "people.delete")] {
        let mut rig = Rig::with_a_fourth(ews);
        rig.drop_there("b");
        rig.read(false);
        let left = ["a@example.org", "c@example.org", "d@example.org"];
        let done = rig.s.run(command, &json!({"id": rig.bo, "ids": [rig.bo], "folder": 0})).unwrap();
        if let Some(moved) = done["moved"][0]["id"].as_u64() {
            let moved = rig.s.mailbox.contact(moved).unwrap();
            assert!(moved.waiting.is_empty() && moved.unlisted == 0);
            assert_eq!(Rig::values(&moved.emails), left);
        }
        rig.s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(rig.emails_here(), left);
        assert!(!rig.s.mailbox.contact(rig.bo).unwrap().waiting.is_empty(), "{command}");
        assert_eq!(rig.op().unwrap().fields, BTreeSet::from([ContactField::Emails]), "{command}");
    }
}

/// A contact an Exchange server said it made and doesn't have (#2747) is kept on this computer, with
/// its addresses, and nothing of it waits for that server.
#[test]
fn a_contact_the_server_never_had_waits_for_nothing() {
    let mut rig = Rig::with_a_fourth(true);
    rig.drop_there("b");
    rig.read(false);
    rig.s.mailbox.contact_mut(rig.bo).unwrap().unlisted = NOW - 10;
    let none = ContactsDownload { account: rig.account, email: EMAIL.into(), complete: true, read_at: NOW, ..Default::default() };
    rig.s.run("sync.applyContacts", &json!({"download": none})).unwrap();
    let bo = rig.s.mailbox.contact(rig.bo).unwrap();
    assert!(bo.folder == 0 && bo.unlisted == 0 && bo.waiting.is_empty(), "{bo:?}");
    assert_eq!(rig.emails_here(), ["a@example.org", "c@example.org", "d@example.org"]);
    assert!(rig.op().is_none());
}

/// The owner adds an address the server has no place for, and the change is refused (the contact
/// changed there since, say): the address was never asked of the server, and stays here.
#[test]
fn a_refused_change_leaves_an_address_it_had_no_place_for() {
    for (ews, waits) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut rig = Rig::with_a_fourth(ews);
        if waits {
            rig.drop_there("b");
            rig.read(false);
        }
        let all = [rig.emails_here(), vec!["e@example.org".to_string()]].concat();
        assert!(rig.edit(json!({"emails": all.iter().map(|e| json!({"label": "", "value": e})).collect::<Vec<_>>()})));
        let op = rig.op().unwrap();
        assert_eq!(rig.answer(&op, ContactResult::Refused).len(), 1);
        assert_eq!(rig.emails_here(), all, "ews {ews} waits {waits}");
        assert!(rig.op().is_none(), "refused: not sent again by itself");
        rig.read(true);
        assert_eq!(rig.emails_here(), all);
    }
}

/// What waits is marked as kept on this computer alone until the server has it.
#[test]
fn a_waiting_address_is_marked_as_kept_here_only() {
    let mut rig = Rig::with_a_fourth(false);
    rig.drop_there("b");
    rig.read(false);
    let marked = |rig: &mut Rig| rig.s.run("people.get", &json!({"id": rig.bo})).unwrap()["localOnly"]["emails"].clone();
    assert_eq!(marked(&mut rig), json!([2]));
    let op = rig.op().unwrap();
    rig.answer(&op, ContactResult::Done);
    assert_eq!(marked(&mut rig), Value::Null);
}

#[derive(Clone, Debug)]
enum Step {
    /// The owner adds an address, takes the nth away, puts it first, or writes a note.
    Add,
    Remove(usize),
    First(usize),
    Note,
    /// The server lets the nth address go, or is given one by another device.
    DropThere(usize),
    AddThere,
    /// The queue is full, or has room; the folder may only be read, or be changed.
    Full(bool),
    Shut(bool),
    Read(bool),
    /// What is to go up is answered at once; or it is handed out, and answered (or not) later.
    Send(ContactResult),
    HandOut,
    LoseTheAnswer,
    Undo,
    Redo,
    Restart,
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let answer = prop_oneof![
        3 => Just(ContactResult::Done),
        2 => Just(ContactResult::Refused),
        1 => Just(ContactResult::Denied),
        1 => Just(ContactResult::Failed),
    ];
    let step = prop_oneof![
        3 => Just(Step::Add),
        1 => (0usize..6).prop_map(Step::Remove),
        1 => (0usize..6).prop_map(Step::First),
        1 => Just(Step::Note),
        3 => (0usize..3).prop_map(Step::DropThere),
        1 => Just(Step::AddThere),
        2 => any::<bool>().prop_map(Step::Full),
        1 => any::<bool>().prop_map(Step::Shut),
        5 => any::<bool>().prop_map(Step::Read),
        4 => answer.prop_map(Step::Send),
        2 => Just(Step::HandOut),
        1 => Just(Step::LoseTheAnswer),
        1 => Just(Step::Undo),
        1 => Just(Step::Redo),
        1 => Just(Step::Restart),
    ];
    prop::collection::vec(step, 1..40)
}

/// Plays `steps` on the addresses, or on the `numbers`, and checks after each that:
/// - an entry goes from here only when the owner takes it away (or undoes it), the server deleted
///   it, or the server refused the very edit that added it, and that is said;
/// - one the server deleted, and that a read took in with no edit of the owner's to the list
///   waiting, never goes up again, unless the owner brings it back (an undo);
/// - the list is sent only when the owner changed it or an entry waits, and the notes only when the
///   owner changed those.
///
/// And that once nothing is in the way the server has the entries it has places for.
fn play(ews: bool, numbers: bool, steps: &[Step]) {
    let mut rig = Rig::new(ews, &["s1@example.org", "s2@example.org", "s3@example.org"], &[]);
    if numbers {
        rig = Rig::new(ews, &[], &[("home", "s1@example.org"), ("mobile", "s2@example.org"), ("work", "s3@example.org")]);
    }
    // (Told apart by their text alone; a number's label, which gives it its place, goes by that.)
    let label = |entry: &str| match entry.bytes().filter(u8::is_ascii_digit).map(usize::from).sum::<usize>() % 3 {
        _ if !numbers => "",
        1 => "home",
        2 => "mobile",
        _ => "work",
    };
    let (list, field) = if numbers { ("phones", ContactField::Phones) } else { ("emails", ContactField::Emails) };
    let sent_of = |op: &ContactOp| if numbers { op.values.phones.clone() } else { op.values.emails.clone() };
    let send = |entries: &[String]| json!({list: entries.iter().map(|e| json!({"label": label(e), "value": e})).collect::<Vec<_>>()});
    let mut next = 3u32;
    let mut fresh = |who: &str| {
        next += 1;
        format!("{who}{next}@example.org")
    };
    // Added by the owner and not taken by the server yet; let go by the server; and of those the
    // ones a read took in.
    let (mut unsent, mut let_go, mut dead) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    // Let go while the owner's own change of the list, with them in it, waited: a list the owner
    // changed wins as a whole (field by field), so these are the owner's, written again.
    let mut rewritten: BTreeSet<String> = BTreeSet::new();
    // The owner changed the list, or the notes, and the server hasn't answered that yet.
    let (mut edited, mut noted, mut refusals) = (false, false, false);
    // What is on its way, and what the owner changed (the list, the notes) and added since it went.
    let mut on_its_way: Option<ContactOp> = None;
    let mut since: (bool, bool, BTreeSet<String>) = Default::default();
    // An answer was lost, and nothing read since.
    let mut unheard = false;
    // What such a change gave the server: let go there before a read showed it, it can't be told
    // from one that never arrived, and is kept rather than lost.
    let mut unsure: BTreeSet<String> = BTreeSet::new();
    // How many of the owner's edits can be undone.
    let mut undoable = 0usize;
    for (n, step) in steps.iter().enumerate() {
        let at = format!("step {n}, {step:?} of {steps:?}");
        let before = rig.here(numbers);
        let (mut taken_away, mut told) = (Vec::new(), false);
        match step {
            Step::Add => {
                let new = fresh("o");
                if rig.edit(send(&[before.clone(), vec![new.clone()]].concat())) {
                    unsent.insert(new.clone());
                    since.2.insert(new);
                    (edited, since.0) = (true, true);
                    undoable += 1;
                }
            }
            Step::Remove(at) if *at < before.len() && before.len() > 1 => {
                let mut list = before.clone();
                let gone = list.remove(*at);
                if rig.edit(send(&list)) {
                    (taken_away, edited, since.0) = (vec![gone], true, true);
                    undoable += 1;
                }
            }
            Step::First(at) if (1..before.len()).contains(at) => {
                let mut list = before.clone();
                let first = list.remove(*at);
                list.insert(0, first);
                if rig.edit(send(&list)) {
                    (edited, since.0) = (true, true);
                    undoable += 1;
                }
            }
            Step::Note => {
                if rig.edit(json!({"notes": fresh("note")})) {
                    (noted, since.1) = (true, true);
                    undoable += 1;
                }
            }
            // (An undo or a redo is the owner's change too: what it takes away or brings back is.)
            Step::Undo | Step::Redo => {
                let undo = matches!(step, Step::Undo);
                let command = if undo { "edit.undo" } else { "edit.redo" };
                if !(undo && undoable == 0) && rig.s.run(command, &json!({})).is_ok() {
                    undoable = if undo { undoable - 1 } else { undoable + 1 };
                    let after = rig.here(numbers);
                    taken_away = before.iter().filter(|e| !after.contains(e)).cloned().collect();
                    for back in after.iter().filter(|e| !before.contains(e)) {
                        dead.remove(back);
                        rewritten.insert(back.clone());
                        unsent.insert(back.clone());
                        since.2.insert(back.clone());
                    }
                    (edited, since.0) = (edited || after != before, since.0 || after != before);
                    (noted, since.1) = (true, true);
                }
            }
            Step::DropThere(at) if *at < rig.there(numbers).len() => {
                let gone = rig.there(numbers)[*at].value.clone();
                rig.change_there(|rig| {
                    rig.there(numbers).remove(*at);
                });
                let_go.insert(gone);
            }
            Step::AddThere => {
                let new = fresh("t");
                let more = [rig.there(numbers).clone(), vec![Labeled::new(label(&new), new)]].concat();
                if rig.placed(numbers, &more).len() == more.len() {
                    rig.change_there(|rig| *rig.there(numbers) = more);
                }
            }
            Step::Full(full) => rig.fill(*full),
            Step::Shut(shut) => rig.writable = !shut,
            Step::Read(whole) => {
                let seen = *whole || rig.changed;
                rig.read(*whole);
                unheard &= !seen;
                if seen {
                    rewritten.append(&mut unsure);
                }
                let there = Rig::values(rig.there(numbers));
                let gone = let_go.iter().filter(|e| seen && !there.contains(e));
                if edited {
                    let here = rig.here(numbers);
                    rewritten.extend(gone.filter(|e| here.contains(e)).cloned());
                } else {
                    dead.extend(gone.filter(|e| !rewritten.contains(*e)).cloned());
                }
            }
            Step::HandOut | Step::Send(_) | Step::LoseTheAnswer => {
                if on_its_way.is_none() {
                    on_its_way = rig.op();
                    since = Default::default();
                    if let Some(op) = &on_its_way {
                        let (there, sent) = (Rig::values(rig.there(numbers)), Rig::values(&sent_of(op)));
                        let places = Rig::values(&rig.placed(numbers, &sent_of(op)));
                        if op.fields.contains(&field) {
                            assert!(sent.iter().all(|e| !dead.contains(e)), "{at}: sent back {sent:?}, deleted there {dead:?}");
                            assert!(edited || unheard || places.iter().any(|e| !there.contains(e)), "{at}: {sent:?} sent for nothing");
                        }
                        assert!(noted || !op.fields.contains(&ContactField::Notes), "{at}: a note the owner didn't change");
                    }
                }
                let answered = if matches!(step, Step::HandOut) { None } else { on_its_way.take() };
                if let Some(op) = answered {
                    if let Step::Send(result) = step {
                        let said = rig.answer(&op, *result);
                        told = !said.is_empty();
                        // (An undo of what was on its way has no room to be noted in a full queue.
                        // That is said, and the next read has the server's list.)
                        if said.iter().any(|line| line.starts_with("Too many")) {
                            let there = Rig::values(rig.there(numbers));
                            let_go.extend(rig.here(numbers).into_iter().filter(|e| !there.contains(e)));
                        }
                    } else {
                        // (What it took from the server is gone there, though the owner may be told it isn't.)
                        let there = Rig::values(rig.there(numbers));
                        rig.lose_the_answer(&op);
                        unheard = true;
                        let now = Rig::values(rig.there(numbers));
                        unsure.extend(now.iter().filter(|e| !there.contains(e)).cloned());
                        let_go.extend(there.into_iter().filter(|e| !now.contains(e)));
                    }
                    refusals |= told;
                    let open = rig.s.mailbox.contact_changes.iter().any(|c| c.contact == rig.bo && !c.fields.is_empty() && c.attempts > 0);
                    if !open {
                        (edited, noted) = (since.0, since.1);
                        if !told {
                            unsent.clone_from(&since.2);
                        }
                    }
                }
            }
            Step::Restart => {
                undoable = 0;
                let file = serde_json::to_string(&rig.s.mailbox).unwrap();
                rig.s = Session::at(serde_json::from_str::<Mailbox>(&file).unwrap(), NOW, 0);
            }
            _ => {}
        }
        let after = rig.here(numbers);
        for lost in before.iter().filter(|e| !after.contains(e)) {
            let by_server = matches!(step, Step::Read(_)) && let_go.contains(lost);
            let refused = told && (unsent.contains(lost) || let_go.contains(lost));
            assert!(taken_away.contains(lost) || by_server || refused, "{at}: {lost} is lost: {before:?} -> {after:?}");
        }
    }
    if let Some(op) = on_its_way {
        rig.answer(&op, ContactResult::Failed);
    }
    // Nothing in the way any more. (What was refused is tried again once the contact changed.)
    rig.fill(false);
    rig.writable = true;
    if refusals {
        rig.change_there(|_| {});
    }
    for _ in 0..3 {
        rig.read(false);
        if let Some(op) = rig.op() {
            rig.answer(&op, ContactResult::Done);
        }
    }
    rig.read(true);
    let bo = rig.s.mailbox.contact(rig.bo).unwrap();
    let here = if numbers { bo.phones.clone() } else { bo.emails.clone() };
    let sorted = |list: &[Labeled]| Rig::values(list).into_iter().collect::<BTreeSet<_>>();
    assert_eq!(sorted(&rig.placed(numbers, &here)), sorted(rig.there(numbers)), "in the end, after {steps:?}");
    assert!(rig.op().is_none(), "nothing left to send after {steps:?}");
}

/// Numbers the server lets go before what it was sent was read back: none goes back up (Exchange,
/// with a second mobile kept here).
#[test]
fn a_number_let_go_before_it_was_read_back_is_not_sent_again() {
    use Step::{Add, DropThere, Read, Send};
    let done = Send(ContactResult::Done);
    let steps = [Add, Add, Add, done.clone(), DropThere(0), DropThere(0), DropThere(0), DropThere(1), Read(false), done];
    for ews in [false, true] {
        play(ews, true, &steps);
    }
}

/// The owner changes the addresses while a change of them is on its way, the folder becomes one that
/// may only be read, and the change is refused: what was changed since waits on, and no read takes
/// it away.
#[test]
fn a_refusal_in_a_folder_only_read_by_now_keeps_what_was_changed_since() {
    use Step::{Add, AddThere, DropThere, First, HandOut, Read, Send, Shut};
    let steps = [Add, Add, Shut(true), HandOut, First(3), DropThere(0), Read(false), Send(ContactResult::Done), AddThere, Read(false), Read(true)];
    for ews in [false, true] {
        play(ews, false, &steps);
    }
}

/// The owner undoes a removal while it is on its way, and the folder may only be read by now: what the
/// undo brought back stays, and goes up once the folder may be changed again (#3564).
#[test]
fn an_undone_removal_in_a_folder_only_read_by_now_is_not_lost() {
    use Step::{Full, HandOut, Read, Remove, Send, Shut, Undo};
    let steps = [Remove(0), HandOut, Shut(true), Read(false), Undo, Send(ContactResult::Done), Read(false)];
    for (ews, numbers) in [(false, false), (false, true), (true, false), (true, true)] {
        play(ews, numbers, &steps);
        // With no room for its note it can't be held, and that is said.
        let full = [Remove(0), HandOut, Shut(true), Read(false), Undo, Full(true), Send(ContactResult::Done), Read(false)];
        play(ews, numbers, &full);
    }
}

/// So too the whole contact, whose deletion the server took, or had from elsewhere already.
#[test]
fn an_undone_deletion_in_a_folder_only_read_by_now_is_not_lost() {
    for (ews, result) in [false, true].into_iter().flat_map(|ews| [(ews, ContactResult::Done), (ews, ContactResult::Gone)]) {
        let mut rig = Rig::new(ews, &["a@example.org"], &[]);
        rig.s.run("people.delete", &json!({"id": rig.bo})).unwrap();
        let op = rig.op().unwrap();
        rig.writable = false;
        rig.read(false);
        rig.s.run("edit.undo", &json!({})).unwrap();
        rig.answer(&op, result);
        let folder = Some(RemoteContactFolder { name: "Contacts".into(), writable: false, ..Default::default() });
        let none = ContactsDownload { account: rig.account, email: EMAIL.into(), complete: true, read_at: NOW, folder, ..Default::default() };
        rig.s.run("sync.applyContacts", &json!({"download": none})).unwrap();
        assert_eq!(rig.emails_here(), ["a@example.org"], "ews {ews} {result:?}");
        assert!(rig.op().is_none(), "held while the folder may only be read");
        // Once it may be changed again, the contact goes up as a new one.
        rig.writable = true;
        let folder = Some(RemoteContactFolder { name: "Contacts".into(), writable: true, ..Default::default() });
        let none = ContactsDownload { account: rig.account, email: EMAIL.into(), complete: true, read_at: NOW, folder, ..Default::default() };
        rig.s.run("sync.applyContacts", &json!({"download": none})).unwrap();
        let op = rig.op().unwrap();
        assert!(op.remote.is_empty() && op.kind == ContactChangeKind::Create, "ews {ews} {result:?}: {op:?}");
        assert_eq!(op.values.emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), ["a@example.org"]);
    }
}

/// One kept here is put first as another is let go, and more are added.
#[test]
fn an_address_put_first_as_another_goes_is_kept() {
    use Step::{Add, DropThere, First, Read, Send};
    let done = Send(ContactResult::Done);
    for ews in [false, true] {
        play(ews, false, &[DropThere(2), Add, Add, Add, First(3), Read(false), done.clone(), Read(false), Add, done.clone()]);
    }
}

proptest! {
    #[test]
    fn no_waiting_entry_is_lost_and_no_deleted_one_sent_back(ews in any::<bool>(), numbers in any::<bool>(), steps in steps()) {
        play(ews, numbers, &steps);
    }
}

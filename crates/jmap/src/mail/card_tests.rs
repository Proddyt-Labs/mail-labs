// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A JSContact card read as a contact, made and patched (CS10).

use std::collections::BTreeSet;

use mailcraft_model::contact_sync::{ContactField, ContactOp};
use mailcraft_model::remote::RemoteContact;
use mailcraft_model::{Labeled, PostalAddress};
use mailcraft_time::Date;
use proptest::prelude::*;
use serde_json::{Value, json};

use super::card::{made, patch, read, with_those_that_came};
use crate::connection::tests::any_json;

/// A card as another program wrote it, with what MailCraft doesn't show beside what it does.
fn ada() -> Value {
    json!({
        "@type": "Card", "version": "1.0", "id": "CC1", "uid": "urn:uuid:ada", "kind": "individual",
        "addressBookIds": {"AB1": true},
        "name": {"full": "Ada Lovelace", "components": [
            {"kind": "title", "value": "Countess"}, {"kind": "given", "value": "Ada"},
            {"kind": "given2", "value": "Augusta"}, {"kind": "surname", "value": "Lovelace"}], "isOrdered": true},
        "nicknames": {"k1": {"name": "Ada"}},
        "organizations": {"o1": {"name": "Analytical Engines", "units": [{"name": "Research"}]}},
        "titles": {"t1": {"name": "Programmer"}, "t2": {"name": "Lead", "kind": "role"}},
        "emails": {"e1": {"address": "ada@example.org", "contexts": {"work": true}, "pref": 1},
                   "e2": {"address": "ada@home.example", "contexts": {"private": true}}},
        "phones": {"p1": {"number": "+44 20 7946 0001", "features": {"mobile": true}}},
        "addresses": {"a1": {"components": [{"kind": "number", "value": "12"}, {"kind": "name", "value": "Engine Row"},
                       {"kind": "locality", "value": "London"}, {"kind": "postcode", "value": "N1"}, {"kind": "country", "value": "UK"},
                       {"kind": "apartment", "value": "3"}], "contexts": {"work": true}}},
        "links": {"l1": {"uri": "https://ada.example"}},
        "anniversaries": {"b1": {"kind": "birth", "date": {"@type": "PartialDate", "year": 1815, "month": 12, "day": 10}},
                          "w1": {"kind": "wedding", "date": {"@type": "PartialDate", "year": 1835, "month": 7, "day": 8}}},
        "notes": {"n1": {"note": "Met at the salon.", "author": {"name": "Zoe"}}},
        "keywords": {"VIP": true, "Friends": true},
        "imAddresses": {"i1": {"handle": "ada"}},
    })
}

#[test]
fn a_card_reads_as_the_contact_it_shows() {
    let c = read(&ada()).unwrap();
    assert_eq!(c.id, "CC1");
    assert_eq!((c.display_name.as_str(), c.first.as_str(), c.middle.as_str(), c.last.as_str()), ("Ada Lovelace", "Ada", "Augusta", "Lovelace"));
    assert_eq!(
        (c.nickname.as_str(), c.company.as_str(), c.department.as_str(), c.title.as_str()),
        ("Ada", "Analytical Engines", "Research", "Programmer")
    );
    assert_eq!(c.emails, vec![Labeled::new("work", "ada@example.org"), Labeled::new("home", "ada@home.example")]);
    assert_eq!(c.phones, vec![Labeled::new("mobile", "+44 20 7946 0001")]);
    assert_eq!(
        c.addresses,
        vec![PostalAddress {
            label: "work".into(),
            street: "12 Engine Row".into(),
            city: "London".into(),
            postal_code: "N1".into(),
            country: "UK".into(),
            key: "a1".into(),
            read_as: "work\u{1f}12 Engine Row\u{1f}London\u{1f}\u{1f}N1\u{1f}UK".into(),
            ..Default::default()
        }]
    );
    assert_eq!(c.websites, vec!["https://ada.example".to_string()]);
    assert_eq!(c.birthday, Date::new(1815, 12, 10));
    assert_eq!(c.notes, "Met at the salon.");
    assert_eq!(c.categories, Some(vec!["Friends".to_string(), "VIP".to_string()]));
}

#[test]
fn a_group_is_no_contact_and_a_card_with_no_id_is_none() {
    assert!(read(&json!({"id": "G1", "kind": "group", "members": {"urn:uuid:ada": true}})).is_none());
    assert!(read(&json!({"id": "not an id!", "name": {"full": "X"}})).is_none());
    assert!(read(&json!("a string")).is_none());
}

#[test]
fn a_change_patches_only_the_properties_of_the_fields_changed_and_keeps_what_isnt_shown() {
    let server = ada();
    let mut values = read(&server).unwrap();
    // Nothing changed: nothing to send, whatever fields are named.
    assert!(patch(&server, &values, &ContactField::ALL.into_iter().collect()).is_empty());

    values.last = "King".into();
    values.emails.push(Labeled::new("", "countess@example.org"));
    values.phones = vec![Labeled::new("work", "+44 20 7946 0001")];
    values.notes = "Met at the salon. Wrote the first program.".into();
    let fields: BTreeSet<ContactField> = [ContactField::Last, ContactField::Emails, ContactField::Phones, ContactField::Notes].into();
    let p = patch(&server, &values, &fields);
    let keys: BTreeSet<&str> = p.keys().map(String::as_str).collect();
    assert_eq!(keys, ["emails", "name", "notes", "phones"].into());
    // The name keeps its title part and its full name; only the parts MailCraft keeps change.
    assert_eq!(p["name"]["full"], "Ada Lovelace");
    let parts = p["name"]["components"].as_array().unwrap();
    assert!(parts.contains(&json!({"kind": "title", "value": "Countess"})));
    assert!(parts.contains(&json!({"kind": "surname", "value": "King"})));
    assert!(!parts.iter().any(|p| p["value"] == "Lovelace"));
    // The addresses the card had keep their keys and what else they hold (the preference); the new one
    // gets a key of its own.
    assert_eq!(p["emails"]["e1"], server["emails"]["e1"]);
    assert_eq!(p["emails"]["e2"], server["emails"]["e2"]);
    assert_eq!(p["emails"].as_object().unwrap().len(), 3);
    assert!(p["emails"].as_object().unwrap().values().any(|e| e == &json!({"address": "countess@example.org"})));
    // The number, relabelled, is the same entry with its context instead of its feature.
    assert_eq!(p["phones"], json!({"p1": {"number": "+44 20 7946 0001", "contexts": {"work": true}}}));
    // The one note's text changes; its author stays.
    assert_eq!(p["notes"], json!({"n1": {"note": "Met at the salon. Wrote the first program.", "author": {"name": "Zoe"}}}));
    // A field not named is not sent, though it differs.
    values.company = "Babbage & Co".into();
    assert!(!patch(&server, &values, &fields).contains_key("organizations"));
}

#[test]
fn emptied_fields_take_their_entries_away_and_others_stay() {
    let server = ada();
    let mut values = read(&server).unwrap();
    (values.title, values.department, values.birthday, values.categories) = (String::new(), String::new(), None, Some(vec![]));
    let fields: BTreeSet<ContactField> = [ContactField::Title, ContactField::Department, ContactField::Birthday, ContactField::Categories].into();
    let p = patch(&server, &values, &fields);
    // The role stays; the job title goes.
    assert_eq!(p["titles"], json!({"t2": {"name": "Lead", "kind": "role"}}));
    assert_eq!(p["organizations"], json!({"o1": {"name": "Analytical Engines"}}));
    // The wedding stays.
    assert_eq!(p["anniversaries"], json!({"w1": server["anniversaries"]["w1"]}));
    assert_eq!(p["keywords"], Value::Null);
}

#[test]
fn a_new_contact_is_a_whole_card_in_its_address_book() {
    let values = mailcraft_model::remote::RemoteContact {
        first: "Bo".into(),
        last: "Park".into(),
        emails: vec![Labeled::new("work", "bo@example.org")],
        birthday: Date::new(1990, 2, 3),
        categories: Some(vec!["Team".into()]),
        ..Default::default()
    };
    let card = made(&values, "AB7", "urn:uuid:x");
    assert_eq!(card["@type"], "Card");
    assert_eq!(card["uid"], "urn:uuid:x");
    assert_eq!(card["addressBookIds"], json!({"AB7": true}));
    assert_eq!(card["emails"], json!({"e1": {"address": "bo@example.org", "contexts": {"work": true}}}));
    assert_eq!(card["keywords"], json!({"Team": true}));
    assert!(!card.contains_key("notes") && !card.contains_key("id"));
    // It reads back as what was sent.
    let mut back = read(&Value::Object(card.into_iter().chain([("id".to_string(), json!("CC9"))]).collect())).unwrap();
    back.id.clear();
    assert_eq!(back, values);
}

proptest! {
    #[test]
    fn whatever_a_server_sends_reads_and_patches_without_panicking(card in any_json(), other in any_json()) {
        let _ = read(&card);
        let values = read(&other).unwrap_or_default();
        let _ = patch(&card, &values, &ContactField::ALL.into_iter().collect());
        let _ = super::card::books_of(&card);
    }
}

#[test]
fn a_relabelled_entry_keeps_the_contexts_and_features_mailcraft_does_not_label_with() {
    let mut server = ada();
    server["emails"]["e1"]["contexts"] = json!({"work": true, "billing": true});
    server["phones"]["p1"]["features"] = json!({"mobile": true, "text": true});
    let mut values = read(&server).unwrap();
    values.emails[0].label = "home".into();
    values.phones[0].label = "fax".into();
    let p = patch(&server, &values, &[ContactField::Emails, ContactField::Phones].into());
    assert_eq!(p["emails"]["e1"]["contexts"], json!({"private": true, "billing": true}));
    assert_eq!(p["phones"]["p1"]["features"], json!({"fax": true, "text": true}));
}

#[test]
fn entries_past_those_read_are_kept_by_a_change_of_the_rest() {
    let mut server = ada();
    let emails: serde_json::Map<String, Value> = (0..70).map(|n| (format!("x{n:02}"), json!({"address": format!("a{n}@example.org")}))).collect();
    server["emails"] = Value::Object(emails);
    let keywords: serde_json::Map<String, Value> = (0..70).map(|n| (format!("k{n:02}"), json!(true))).collect();
    server["keywords"] = Value::Object(keywords);
    let mut values = read(&server).unwrap();
    assert_eq!(values.emails.len(), 64);
    values.emails.push(Labeled::new("", "new@example.org"));
    values.categories.as_mut().unwrap().push("New".into());
    let p = patch(&server, &values, &[ContactField::Emails, ContactField::Categories].into());
    let sent = p["emails"].as_object().unwrap();
    assert_eq!(sent.len(), 71, "the 70 the server had and the new one");
    assert_eq!(sent["x69"], json!({"address": "a69@example.org"}));
    let words = p["keywords"].as_object().unwrap();
    assert_eq!(words.len(), 71);
    assert!(words.contains_key("k69") && words.contains_key("New"));
}

#[test]
fn a_changed_name_part_writes_that_part_alone() {
    let server = ada();
    // The queued values have an older first name; only the surname was changed here.
    let mut values = read(&server).unwrap();
    (values.first, values.last) = ("Old".into(), "King".into());
    let p = patch(&server, &values, &[ContactField::Last].into());
    let parts = p["name"]["components"].as_array().unwrap();
    assert!(parts.contains(&json!({"kind": "given", "value": "Ada"})));
    assert!(parts.contains(&json!({"kind": "surname", "value": "King"})));
    assert!(!parts.iter().any(|p| p["value"] == "Old"));
}

#[test]
fn a_changed_display_name_alone_patches_the_full_name_only() {
    let server = ada();
    let mut values = read(&server).unwrap();
    values.display_name = "Countess Lovelace".into();
    let p = patch(&server, &values, &[ContactField::DisplayName].into());
    assert_eq!(p, serde_json::Map::from_iter([("name/full".to_string(), json!("Countess Lovelace"))]));
}

#[test]
fn an_organisation_with_neither_name_nor_units_goes() {
    let mut server = ada();
    server["organizations"] = json!({"o1": {"name": "Analytical Engines", "sortAs": "Engines"}});
    let mut values = read(&server).unwrap();
    values.company.clear();
    let p = patch(&server, &values, &[ContactField::Company].into());
    assert_eq!(p["organizations"], Value::Null);
}

#[test]
fn an_edited_address_keeps_the_parts_mailcraft_does_not_show() {
    let server = ada();
    let mut values = read(&server).unwrap();
    values.addresses[0].street = "14 Engine Row".into();
    let p = patch(&server, &values, &[ContactField::Addresses].into());
    let a1 = &p["addresses"]["a1"];
    let parts = a1["components"].as_array().unwrap();
    assert!(parts.contains(&json!({"kind": "apartment", "value": "3"})));
    assert!(parts.contains(&json!({"kind": "name", "value": "14 Engine Row"})));
    assert!(parts.contains(&json!({"kind": "locality", "value": "London"})));
    assert_eq!(a1["contexts"], json!({"work": true}));
    assert_eq!(p["addresses"].as_object().unwrap().len(), 1);
}

/// A card with addresses at home in Kingston upon Hull: each a street, a postcode and an apartment
/// MailCraft doesn't show (an empty street or postcode left out), keyed `a1`, `a2`… in order.
fn at_home(addresses: &[(&str, &str, &str)]) -> Value {
    let at = |(street, postcode, flat): &(&str, &str, &str)| {
        let mut parts = vec![json!({"kind": "locality", "value": "Kingston upon Hull"}), json!({"kind": "apartment", "value": flat})];
        for (kind, value) in [("name", street), ("postcode", postcode)].into_iter().filter(|(_, v)| !v.is_empty()) {
            parts.push(json!({"kind": kind, "value": value}));
        }
        json!({"components": parts, "contexts": {"private": true}})
    };
    let all: serde_json::Map<String, Value> = addresses.iter().enumerate().map(|(n, a)| (format!("a{}", n + 1), at(a))).collect();
    json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"}, "addresses": all})
}

/// A card with two addresses in one town, each with an apartment MailCraft doesn't show.
fn two_addresses(contexts: [&str; 2]) -> Value {
    let at = |street: &str, flat: &str, context: &str| {
        json!({"components": [{"kind": "name", "value": street}, {"kind": "locality", "value": "Kingston upon Hull"},
            {"kind": "apartment", "value": flat}], "contexts": {context: true}})
    };
    json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"},
        "addresses": {"a1": at("1 Mill Lane", "A", contexts[0]), "a2": at("2 Engine Row", "B", contexts[1])}})
}

/// The apartment of an address entry; empty for none.
fn flat_of(a: &Value) -> String {
    let part = a["components"].as_array().and_then(|c| c.iter().find(|c| c["kind"] == "apartment"));
    part.map_or(String::new(), |part| part["value"].as_str().unwrap_or("").to_string())
}

/// The apartments of `server`'s addresses once `change` is saved, by key: the addresses as the
/// form has them, each knowing which of the server's it was read as.
fn flats(server: &Value, change: impl Fn(&mut Vec<PostalAddress>)) -> Vec<(String, String)> {
    let mut values = read(server).unwrap();
    change(&mut values.addresses);
    let p = patch(server, &values, &[ContactField::Addresses].into());
    // (None written: the card says it already.)
    let after = p.get("addresses").unwrap_or(&server["addresses"]);
    after.as_object().unwrap().iter().map(|(k, a)| (k.clone(), flat_of(a))).collect()
}

/// As [`flats`], with the addresses as text alone (a saved mailbox from before #3036, a command
/// that says no key): which entry each was isn't known.
fn flats_unkeyed(server: &Value, change: impl Fn(&mut Vec<PostalAddress>)) -> Vec<(String, String)> {
    flats(server, |a| {
        a.iter_mut().for_each(|a| *a = a.text());
        change(a);
    })
}

fn is(key: &str, flat: &str) -> (String, String) {
    (key.to_string(), flat.to_string())
}

/// One change to the addresses the form has, in a property test.
#[derive(Clone, Debug)]
enum Step {
    /// The row at (the place, modulo the count) goes.
    Remove(usize),
    /// Its street becomes this.
    Street(usize, String),
    /// Its label becomes this.
    Label(usize, String),
    /// It says just what another row says (the second place).
    Copy(usize, usize),
    /// A new row with this street.
    Add(String),
    /// Its key becomes another row's (a hostile command).
    Steal(usize, usize),
    /// Its key becomes this (one the server may not have).
    Key(usize, String),
    /// Its key goes.
    Forget(usize),
}

fn any_step() -> impl Strategy<Value = Step> {
    let street =
        prop::sample::select(vec!["1 Mill Lane", "1 Mill Lanes", "11 Mill Lane", "2 Engine Row", "9 Quay", "", "1 Mill"]).prop_map(String::from);
    let label = prop::sample::select(vec!["home", "work", "other"]).prop_map(String::from);
    let key = prop::sample::select(vec!["a1", "a2", "a3", "zz", ""]).prop_map(String::from);
    prop_oneof![
        any::<usize>().prop_map(Step::Remove),
        (any::<usize>(), street.clone()).prop_map(|(n, s)| Step::Street(n, s)),
        (any::<usize>(), label).prop_map(|(n, l)| Step::Label(n, l)),
        (any::<usize>(), any::<usize>()).prop_map(|(n, m)| Step::Copy(n, m)),
        street.prop_map(Step::Add),
        (any::<usize>(), any::<usize>()).prop_map(|(n, m)| Step::Steal(n, m)),
        (any::<usize>(), key).prop_map(|(n, k)| Step::Key(n, k)),
        any::<usize>().prop_map(Step::Forget),
    ]
}

fn apply(rows: &mut Vec<PostalAddress>, step: &Step) {
    let at = |n: &usize, len: usize| if len == 0 { None } else { Some(n % len) };
    let len = rows.len();
    match step {
        Step::Remove(n) => {
            if let Some(n) = at(n, len) {
                rows.remove(n);
            }
        }
        Step::Street(n, street) => at(n, len).into_iter().for_each(|n| rows[n].street = street.clone()),
        Step::Label(n, label) => at(n, len).into_iter().for_each(|n| rows[n].label = label.clone()),
        Step::Copy(n, m) => {
            if let (Some(n), Some(m)) = (at(n, len), at(m, len)) {
                rows[n] = PostalAddress { key: rows[n].key.clone(), ..rows[m].clone() };
            }
        }
        Step::Add(street) => rows.push(PostalAddress { label: "home".into(), street: street.clone(), ..Default::default() }),
        Step::Steal(n, m) => {
            if let (Some(n), Some(m)) = (at(n, len), at(m, len)) {
                (rows[n].key, rows[n].read_as) = (rows[m].key.clone(), rows[m].read_as.clone());
            }
        }
        Step::Key(n, key) => at(n, len).into_iter().for_each(|n| rows[n].key = key.clone()),
        Step::Forget(n) => at(n, len).into_iter().for_each(|n| rows[n] = rows[n].text()),
    }
}

proptest! {
    /// #3036, the invariant: a saved address keeps a server entry's key and hidden parts only if it
    /// is the one row that names that entry (as the form carries it from the entry it was read
    /// from), however its text changed; or, where no row names it, if it says word for word what
    /// that entry does and that text and entry are each the only one of their kind. Any other row
    /// is a new entry with nothing hidden; an entry no row keeps goes. Hidden parts never move, and
    /// the order of the rows changes nothing but the order the card reads back in.
    #[test]
    fn a_saved_address_keeps_only_the_hidden_parts_of_the_entry_it_is(
        streets in prop::collection::vec(prop::sample::select(vec!["1 Mill Lane", "1 Mill Lanes", "11 Mill Lane", "2 Engine Row", ""]), 0..4),
        steps in prop::collection::vec(any_step(), 0..8),
    ) {
        let flats = ["A", "B", "C", "D"];
        let shown: Vec<(&str, &str, &str)> = streets.iter().zip(flats).map(|(s, f)| (*s, if s.is_empty() { "HU1 1AA" } else { "" }, f)).collect();
        let server = at_home(&shown);
        let mut rows = read(&server).unwrap().addresses;
        for step in &steps {
            apply(&mut rows, step);
        }
        let had = server["addresses"].as_object().unwrap().clone();
        let text = |a: &PostalAddress| a.text();
        let saved = |rows: &[PostalAddress]| {
            let values = RemoteContact { addresses: rows.to_vec(), ..read(&server).unwrap() };
            let p = patch(&server, &values, &[ContactField::Addresses].into());
            match p.get("addresses") {
                Some(Value::Object(m)) => m.clone(),
                // (Not written: as the server has it.)
                None => server["addresses"].as_object().cloned().unwrap_or_default(),
                _ => serde_json::Map::new(),
            }
        };
        let out = saved(&rows);
        let wanted: Vec<&PostalAddress> = rows.iter().filter(|a| !a.is_empty()).collect();
        let before = read(&server).unwrap().addresses;
        // (Where the card would say just what it says, nothing is written.)
        let sorted = |list: Vec<PostalAddress>| {
            let mut all: Vec<String> = list.iter().map(|a| format!("{a:?}")).collect();
            all.sort();
            all
        };
        let written = sorted(wanted.iter().map(|a| text(a)).collect()) != sorted(before.iter().map(text).collect());
        // Every row is written once.
        if written {
            prop_assert_eq!(out.len(), wanted.len(), "{:?} -> {:?}", rows, out);
        }
        for (key, entry) in out.iter().filter(|_| written) {
            let read_as = read(&json!({"id": "CC1", "addresses": {key.clone(): entry.clone()}})).unwrap().addresses;
            let Some(old) = had.get(key) else {
                // New: nothing hidden in it.
                prop_assert_eq!(flat_of(entry), "", "{} {:?}", key, rows);
                continue;
            };
            // Kept: its own hidden parts, never another's.
            prop_assert_eq!(flat_of(entry), flat_of(old), "{} {:?}", key, rows);
            let named: Vec<&&PostalAddress> = wanted.iter().filter(|a| a.key == *key).collect();
            let was = before.iter().find(|a| a.key == *key).map(text);
            // Which entry a row is holds: named by it alone, and saying then what the entry says.
            let holds = |a: &PostalAddress| {
                !a.key.is_empty()
                    && wanted.iter().filter(|b| b.key == a.key).count() == 1
                    && before.iter().any(|e| e.key == a.key && e.text().said() == a.read_as)
            };
            if named.len() == 1 && holds(named[0]) {
                prop_assert_eq!(read_as.iter().map(text).collect::<Vec<_>>(), vec![text(named[0])]);
            } else {
                // Not named by one row: only an unchanged, unique value keeps it.
                prop_assert_eq!(read_as.iter().map(text).next(), was.clone());
                let open = |a: &&&PostalAddress| !holds(a);
                let twins = wanted.iter().filter(open).filter(|a| Some(text(a)) == was).count();
                prop_assert_eq!(twins, 1, "{} {:?}", key, rows);
                // (Of the entries no row names once.)
                let free = |a: &&PostalAddress| !wanted.iter().any(|b| b.key == a.key && holds(b));
                let copies = before.iter().filter(free).filter(|a| Some(text(a)) == was).count();
                prop_assert_eq!(copies, 1, "{} {:?}", key, rows);
            }
        }
        // The card reads back in the order of the rows.
        let card = json!({"id": "CC1", "addresses": out.clone()});
        let said: Vec<PostalAddress> = read(&card).unwrap().addresses.iter().map(text).collect();
        prop_assert_eq!(said, wanted.iter().map(|a| text(a)).collect::<Vec<_>>(), "{:?} -> {:?}", rows, out);
        // The order changes nothing else.
        let reversed: Vec<PostalAddress> = rows.iter().rev().cloned().collect();
        let mut back = saved(&reversed);
        let mut forth = out.clone();
        // (New keys are given in order: only those the server had are compared.)
        back.retain(|k, _| had.contains_key(k));
        forth.retain(|k, _| had.contains_key(k));
        for entry in forth.values_mut().chain(back.values_mut()) {
            entry.as_object_mut().unwrap().remove("pref");
        }
        prop_assert_eq!(forth, back);
    }
}

/// `server` with its address entries' keys turned round by `by` (the entry under the n-th key goes
/// under the one `by` after it): another device that removed them and added them again.
fn rekeyed(server: &Value, by: usize) -> Value {
    let all = server["addresses"].as_object().unwrap();
    let keys: Vec<&String> = all.keys().collect();
    let entries: Vec<&Value> = all.values().collect();
    let turned: serde_json::Map<String, Value> = (0..keys.len()).map(|n| (keys[(n + by) % keys.len()].clone(), entries[n].clone())).collect();
    let mut out = server.clone();
    out["addresses"] = Value::Object(turned);
    out
}

proptest! {
    /// #3036: the server's card changed between the read the rows came from and the save (another
    /// device removed an address and gave its key to another, or changed what one says): an entry
    /// is edited only by the row read from it while it still says what it said then. Any other
    /// entry kept says just what it said.
    #[test]
    fn a_key_given_to_another_address_since_it_was_read_edits_nothing(
        streets in prop::collection::vec(prop::sample::select(vec!["1 Mill Lane", "1 Mill Lanes", "2 Engine Row", ""]), 1..4),
        by in 0usize..4,
        moved in any::<usize>(),
        steps in prop::collection::vec(any_step(), 0..8),
    ) {
        let flats = ["A", "B", "C", "D"];
        let shown: Vec<(&str, &str, &str)> = streets.iter().zip(flats).map(|(s, f)| (*s, if s.is_empty() { "HU1 1AA" } else { "" }, f)).collect();
        let then = at_home(&shown);
        let mut rows = read(&then).unwrap().addresses;
        for step in &steps {
            apply(&mut rows, step);
        }
        let mut now = rekeyed(&then, by);
        // And one's street changed there.
        if moved % 2 == 0 {
            let all = now["addresses"].as_object_mut().unwrap();
            let key = all.keys().nth(moved / 2 % all.len()).unwrap().clone();
            let parts = all[&key]["components"].as_array_mut().unwrap();
            parts.push(json!({"kind": "name", "value": "9 Oak Ave"}));
            parts.retain(|p| p["kind"] != "name" || p["value"] == "9 Oak Ave");
        }
        let values = RemoteContact { addresses: rows.clone(), ..read(&now).unwrap() };
        let p = patch(&now, &values, &[ContactField::Addresses].into());
        let Some(Value::Object(out)) = p.get("addresses") else { return Ok(()) };
        let had = now["addresses"].as_object().unwrap();
        let said = |e: &Value| read(&json!({"id": "CC1", "addresses": {"k": e}})).unwrap().addresses.first().map(|a| a.text().said());
        for (key, entry) in out {
            let Some(old) = had.get(key) else {
                prop_assert_eq!(flat_of(entry), "", "{} {:?}", key, rows);
                continue;
            };
            prop_assert_eq!(flat_of(entry), flat_of(old));
            if said(entry) != said(old) {
                // Edited: by the one row read from that entry as it says now.
                let by_key: Vec<&PostalAddress> = rows.iter().filter(|r| !r.is_empty() && r.key == *key).collect();
                prop_assert_eq!(by_key.len(), 1, "{} {:?}", key, rows);
                prop_assert_eq!(Some(by_key[0].read_as.clone()), said(old), "{} {:?}", key, rows);
            }
        }
    }
}

#[test]
fn an_edit_waiting_while_another_device_gave_its_key_to_another_address_edits_nothing() {
    // Read: a1 Mill Lane (A), a2 Engine Row (B). The owner edits a2 here; meanwhile another device
    // removes it and adds 9 Oak Ave (C) under a2.
    let then = two_addresses(["private", "work"]);
    let mut values = read(&then).unwrap();
    values.addresses[1].street = "22 Engine Row".into();
    let mut now = then.clone();
    now["addresses"]["a2"] =
        json!({"components": [{"kind": "name", "value": "9 Oak Ave"}, {"kind": "apartment", "value": "C"}], "contexts": {"work": true}});
    let p = patch(&now, &values, &[ContactField::Addresses].into());
    let got: Vec<_> = p["addresses"].as_object().unwrap().iter().map(|(k, a)| (k.clone(), flat_of(a))).collect();
    assert_eq!(got, [is("a1", "A"), is("a3", "")]);
    // An undo that puts its old text back, after a download that gave a2 to Oak Ave: the same.
    let undone = RemoteContact { addresses: read(&then).unwrap().addresses, ..values.clone() };
    let p = patch(&now, &undone, &[ContactField::Addresses].into());
    let got: Vec<_> = p["addresses"].as_object().unwrap().iter().map(|(k, a)| (k.clone(), flat_of(a))).collect();
    assert_eq!(got, [is("a1", "A"), is("a3", "")]);
    // Only a part MailCraft doesn't show changed there: still the same entry, with the new part.
    let mut now = then.clone();
    now["addresses"]["a2"]["components"][2] = json!({"kind": "apartment", "value": "B2"});
    let p = patch(&now, &values, &[ContactField::Addresses].into());
    let got: Vec<_> = p["addresses"].as_object().unwrap().iter().map(|(k, a)| (k.clone(), flat_of(a))).collect();
    assert_eq!(got, [is("a1", "A"), is("a2", "B2")]);
}

#[test]
fn an_edited_address_keeps_its_own_hidden_parts_whatever_its_text_becomes() {
    let (apart, both_home) = (two_addresses(["private", "work"]), two_addresses(["private", "private"]));
    for server in [&apart, &both_home] {
        // The first removed, the second edited: still the second, whether its street is like it or not.
        for street in ["22 Engine Row", "5 Station Lane", "9 Quay", "1 Mill Lane"] {
            let got = flats(server, |a| {
                a.remove(0);
                a[0].street = street.into();
            });
            assert_eq!(got, [is("a2", "B")], "{street}");
        }
        // Edited beyond recognition, both: each its own.
        let got = flats(server, |a| a.iter_mut().for_each(|a| (a.street, a.city) = ("9 Quay".into(), "Bath".into())));
        assert_eq!(got, [is("a1", "A"), is("a2", "B")]);
    }
    // Its label changed with it: still the second.
    let got = flats(&apart, |a| {
        a.remove(0);
        (a[0].street, a[0].label) = ("22 Engine Row".into(), "home".into());
    });
    assert_eq!(got, [is("a2", "B")]);
    // The first replaced by a new one, the second edited: the new one gets nothing of the first.
    let got = flats(&apart, |a| {
        a[0] = PostalAddress { label: "other".into(), street: "9 Quay".into(), ..Default::default() };
        a[1].street = "22 Engine Row".into();
    });
    assert_eq!(got, [is("a2", "B"), is("a3", "")]);
    // Only the town, or only the label: still the one it was.
    assert_eq!(flats(&apart, |a| a[0].city = "Hull".into()), [is("a1", "A"), is("a2", "B")]);
    assert_eq!(flats(&apart, |a| a[0].label = "other".into()), [is("a1", "A"), is("a2", "B")]);
}

#[test]
fn an_address_added_takes_nothing_of_one_removed() {
    let moved = |label: &'static str| {
        move |a: &mut Vec<PostalAddress>| *a = vec![PostalAddress { label: label.into(), street: "9 Quay".into(), ..Default::default() }]
    };
    let (apart, both_home) = (two_addresses(["private", "work"]), two_addresses(["private", "private"]));
    assert_eq!(flats(&apart, moved("work")), [is("a3", "")]);
    assert_eq!(flats(&apart, moved("other")), [is("a3", "")]);
    assert_eq!(flats(&both_home, moved("home")), [is("a3", "")]);
    // One added with the removed one's text word for word: the card says that already.
    let got = flats(&apart, |a| {
        a.remove(0);
        a.push(PostalAddress { label: "home".into(), street: "1 Mill Lane".into(), city: "Kingston upon Hull".into(), ..Default::default() });
    });
    assert_eq!(got, [is("a1", "A"), is("a2", "B")]);
}

#[test]
fn without_its_key_only_an_unchanged_address_keeps_its_entry() {
    let both_home = two_addresses(["private", "private"]);
    // The earlier rounds' scenarios: one removed and the other's street rewritten, in one town.
    for (removed, street) in [(1, "9 Quay"), (0, "5 Station Lane"), (1, "7 Ropery Row"), (0, "22 Engine Row")] {
        let got = flats_unkeyed(&both_home, |a| {
            a.remove(removed);
            a[0].street = street.into();
        });
        assert_eq!(got, [is("a3", "")], "{street}");
    }
    // Unchanged: kept whole; relabelled or edited: new.
    assert_eq!(flats_unkeyed(&both_home, |a| a[1].label = "work".into()), [is("a1", "A"), is("a3", "")]);
    let got = flats_unkeyed(&both_home, |a| {
        a.remove(0);
    });
    assert_eq!(got, [is("a2", "B")]);
}

#[test]
fn a_street_that_contains_another_takes_nothing_from_it() {
    // (A street containing the wanted one outscored a one-character fix, by likeness.)
    let server = at_home(&[("12 Mill Lane", "", "A"), ("2 Mill Lan", "", "B")]);
    let got = flats(&server, |a| a[1].street = "2 Mill Lane".into());
    assert_eq!(got, [is("a1", "A"), is("a2", "B")]);
    let got = flats(&server, |a| {
        a.remove(0);
        a[0].street = "2 Mill Lane".into();
    });
    assert_eq!(got, [is("a2", "B")]);
    let got = flats(&server, |a| {
        a.remove(1);
        a[0].street = "2 Mill Lane".into();
    });
    assert_eq!(got, [is("a1", "A")]);
    let got = flats_unkeyed(&server, |a| a[1].street = "2 Mill Lane".into());
    assert_eq!(got, [is("a1", "A"), is("a3", "")]);
}

#[test]
fn copies_of_one_address_each_keep_their_own() {
    let server = at_home(&[("1 Mill Lane", "", "A"), ("1 Mill Lane", "", "B"), ("12 Mill Lane", "", "C")]);
    // One removed: the other keeps its own, also the one after it.
    assert_eq!(flats(&server, |a| drop(a.remove(0))), [is("a2", "B"), is("a3", "C")]);
    assert_eq!(flats(&server, |a| drop(a.remove(1))), [is("a1", "A"), is("a3", "C")]);
    // One removed and the other edited, and one added: each its own, the new one nothing.
    let got = flats(&server, |a| {
        a.remove(0);
        a[0].street = "1 Mill Lanes".into();
        a[1].street = "12 Mill Lanes".into();
        a.push(PostalAddress { label: "home".into(), street: "9 Quay".into(), ..Default::default() });
    });
    assert_eq!(got, [is("a2", "B"), is("a3", "C"), is("a4", "")]);
    // Without keys, which copy is which is a guess (as is one retired by a guess): neither kept.
    let got = flats_unkeyed(&server, |a| {
        a.remove(0);
    });
    assert_eq!(got, [is("a3", "C"), is("a4", "")]);
    let got = flats_unkeyed(&server, |a| {
        a.remove(0);
        a[0].street = "1 Mill Lanes".into();
    });
    assert_eq!(got, [is("a3", "C"), is("a4", "")]);
}

#[test]
fn the_order_of_the_addresses_saved_does_not_change_which_is_which() {
    let server = at_home(&[("12 Mill Lane", "", "A"), ("1 Mill Lane", "", "B"), ("1 Mill Lane", "", "C")]);
    let edit = |a: &mut Vec<PostalAddress>| {
        a.remove(1);
        (a[0].street, a[1].street) = ("2 Mill Lane".into(), "12 Mill Lane".into());
    };
    assert_eq!(flats(&server, edit), [is("a1", "A"), is("a3", "C")]);
    let got = flats(&server, |a| {
        edit(a);
        a.reverse();
    });
    assert_eq!(got, [is("a1", "A"), is("a3", "C")]);
}

/// The owner's order is what the card reads back in: said by preferences where the keys don't, and
/// what an entry hides goes along with it (#3041).
#[test]
fn the_owners_order_reads_back_from_the_card() {
    let mut server = at_home(&[("1 Mill Lane", "", "A"), ("2 Mill Lane", "", "B"), ("3 Mill Lane", "", "C")]);
    server["emails"] = json!({
        "k1": {"address": "one@example.org", "contexts": {"work": true}, "x": 1},
        "k2": {"address": "two@example.org", "contexts": {"private": true}, "pref": 1},
    });
    server["phones"] = json!({"p1": {"number": "+1 555 0100"}, "p2": {"number": "+1 555 0101"}});
    let mut c = read(&server).unwrap();
    assert_eq!(c.emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), ["two@example.org", "one@example.org"]);
    let fields = [ContactField::Emails, ContactField::Phones, ContactField::Addresses].into();
    // As it is, nothing is written; and an address added at the end leaves the others' entries alone.
    assert!(patch(&server, &c, &fields).is_empty());
    let mut more = c.clone();
    more.phones.push(Labeled::new("work", "+1 555 0102"));
    let phones = &patch(&server, &more, &fields)["phones"];
    assert_eq!((&phones["p1"], &phones["p2"]), (&server["phones"]["p1"], &server["phones"]["p2"]));
    c.emails.swap(0, 1);
    c.phones.swap(0, 1);
    c.addresses.swap(1, 2);
    let written = patch(&server, &c, &fields);
    assert_eq!(written["emails"]["k1"], json!({"address": "one@example.org", "contexts": {"work": true}, "x": 1, "pref": 1}));
    assert_eq!((&written["emails"]["k2"]["pref"], &written["addresses"]["a3"]["pref"]), (&json!(2), &json!(2)));
    for (property, value) in &written {
        server[property.as_str()] = value.clone();
    }
    let back = read(&server).unwrap();
    assert_eq!((&back.emails, &back.phones), (&c.emails, &c.phones));
    assert_eq!(back.addresses.iter().map(PostalAddress::text).collect::<Vec<_>>(), c.addresses.iter().map(PostalAddress::text).collect::<Vec<_>>());
    assert_eq!(flat_of(&server["addresses"]["a3"]), "C");
    // And said so, it is nothing to write again.
    assert!(patch(&server, &back, &fields).is_empty());
}

/// An address another device put first while an edit here waited stays first, unless the owner put
/// the list in another order (#3041).
#[test]
fn a_preference_given_elsewhere_stands_unless_the_order_was_changed_here() {
    let known = read(&at_home(&[("1 Mill Lane", "", "A"), ("2 Mill Lane", "", "B")])).unwrap().addresses;
    let mut server = at_home(&[("1 Mill Lane", "", "A"), ("2 Mill Lane", "", "B"), ("3 Mill Lane", "", "C")]);
    server["addresses"]["a3"]["pref"] = json!(1);
    let order = |change: &dyn Fn(&mut Vec<PostalAddress>)| {
        let mut op = ContactOp { known_addresses: Some(known.clone()), ..Default::default() };
        op.values.addresses = known.clone();
        change(&mut op.values.addresses);
        let p = patch(&server, &with_those_that_came(&server, &op), &[ContactField::Addresses].into());
        let card = json!({"id": "CC1", "addresses": p["addresses"]});
        (read(&card).unwrap().addresses.iter().map(|a| a.street.clone()).collect::<Vec<_>>(), p["addresses"]["a3"] == server["addresses"]["a3"])
    };
    assert_eq!(order(&|a| a[0].street = "11 Mill Lane".into()), (["3 Mill Lane", "11 Mill Lane", "2 Mill Lane"].map(String::from).to_vec(), true));
    assert_eq!(order(&|a| a.swap(0, 1)), (["2 Mill Lane", "1 Mill Lane", "3 Mill Lane"].map(String::from).to_vec(), false));
}

/// Put in another order, copies whose entries are no longer known each keep one, whole (#3041).
#[test]
fn copies_put_in_another_order_lose_nothing_they_hide() {
    let server = at_home(&[("1 Mill Lane", "", "A"), ("1 Mill Lane", "", "B"), ("2 Mill Lane", "", "C")]);
    assert_eq!(flats_unkeyed(&server, |a| a.rotate_right(1)), [is("a1", "A"), is("a2", "B"), is("a3", "C")]);
    // One that says which entry it is gets that one, though a copy that doesn't comes before it.
    let mut values = read(&server).unwrap();
    values.addresses.swap(0, 1);
    values.addresses[0] = values.addresses[0].text();
    values.addresses.swap(1, 2);
    let p = patch(&server, &values, &[ContactField::Addresses].into());
    let pref = |key: &str| p["addresses"][key]["pref"].as_u64();
    assert_eq!((pref("a2"), pref("a3"), pref("a1")), (Some(1), Some(2), Some(3)));
    // The two copies alone change places: they look the same here, and not on the card.
    let mut values = read(&server).unwrap();
    assert!(patch(&server, &values, &[ContactField::Addresses].into()).is_empty());
    values.addresses.swap(0, 1);
    let p = patch(&server, &values, &[ContactField::Addresses].into());
    let back = read(&json!({"id": "CC1", "addresses": p["addresses"]})).unwrap();
    assert_eq!(back.addresses.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), ["a2", "a1", "a3"]);
    assert_eq!([flat_of(&p["addresses"]["a1"]), flat_of(&p["addresses"]["a2"])], ["A", "B"]);
}

/// Another device puts an e-mail address or a number first while a label changed here waits: it
/// stays first. One the owner moved here goes where the owner put it (#3041).
#[test]
fn an_order_given_elsewhere_stands_unless_it_was_changed_here() {
    let mut server = at_home(&[]);
    server["emails"] = json!({"e1": {"address": "one@example.org"}, "e2": {"address": "two@example.org"}, "e3": {"address": "three@example.org"}});
    server["phones"] = json!({"p1": {"number": "+1 555 0100"}, "p2": {"number": "+1 555 0101"}});
    let known = read(&server).unwrap();
    server["emails"]["e2"]["pref"] = json!(1);
    server["phones"]["p2"]["pref"] = json!(1);
    let order = |change: &dyn Fn(&mut RemoteContact)| {
        let mut op =
            ContactOp { known_emails: known.emails.clone(), known_phones: known.phones.clone(), values: known.clone(), ..Default::default() };
        change(&mut op.values);
        let mut card = server.clone();
        for (property, value) in patch(&server, &with_those_that_came(&server, &op), &[ContactField::Emails, ContactField::Phones].into()) {
            card[property.as_str()] = value;
        }
        let back = read(&card).unwrap();
        let said = |list: &[Labeled]| list.iter().map(|l| format!("{} {}", l.label, l.value).trim().to_string()).collect::<Vec<_>>().join(", ");
        (said(&back.emails), said(&back.phones))
    };
    let got = order(&|c| (c.emails[0].label, c.phones[0].label) = ("work".into(), "home".into()));
    assert_eq!(got, ("two@example.org, work one@example.org, three@example.org".into(), "+1 555 0101, home +1 555 0100".into()));
    let got = order(&|c| c.emails.rotate_right(1));
    assert_eq!(got.0, "three@example.org, one@example.org, two@example.org");
    // A postal address deleted there stays where the owner has it, whatever is changed beside it.
    let address = |key: &str, street: &str| PostalAddress { key: key.into(), street: street.into(), ..Default::default() };
    let (mill, dock) = (address("a1", "1 Mill Lane"), address("a2", "2 Dock Road"));
    let one_gone = json!({"id": "CC1", "addresses": {"a2": {"components": [{"kind": "name", "value": "2 Dock Road"}]}}});
    let mut op = ContactOp { known_addresses: Some(vec![mill.clone(), dock.clone()]), ..Default::default() };
    op.values.addresses = vec![mill, address("a2", "3 Dock Road")];
    let streets = with_those_that_came(&one_gone, &op).addresses.iter().map(|a| a.street.clone()).collect::<Vec<_>>();
    assert_eq!(streets, ["1 Mill Lane", "3 Dock Road"]);
    // An address corrected here, with nothing moved anywhere, stays in its place.
    server["emails"]["e2"].as_object_mut().unwrap().remove("pref");
    let mut op = ContactOp { known_emails: known.emails.clone(), values: known.clone(), ..Default::default() };
    op.values.emails[0].value = "first@example.org".into();
    let p = patch(&server, &with_those_that_came(&server, &op), &[ContactField::Emails].into());
    let back = read(&json!({"id": "CC1", "emails": p["emails"]})).unwrap();
    assert_eq!(back.emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), ["first@example.org", "two@example.org", "three@example.org"]);
}

#[test]
fn a_key_the_server_lacks_or_two_rows_claim_keeps_nothing() {
    let server = two_addresses(["private", "work"]);
    // A key the server has no entry under: a new one.
    let got = flats(&server, |a| {
        a.remove(0);
        (a[0].key, a[0].street) = ("zz".into(), "9 Quay".into());
    });
    assert_eq!(got, [is("a3", "")]);
    // Two rows naming one entry: neither has it by its key. The one that says just what it does
    // keeps it as an unchanged one does; the other is new.
    let got = flats(&server, |a| {
        a[1].key = "a1".into();
        a[1].street = "9 Quay".into();
    });
    assert_eq!(got, [is("a1", "A"), is("a3", "")]);
    let got = flats(&server, |a| {
        a[1].key = "a1".into();
        (a[0].street, a[1].street) = ("8 Quay".into(), "9 Quay".into());
    });
    assert_eq!(got, [is("a3", ""), is("a4", "")]);
}

#[test]
fn with_no_street_an_address_is_still_the_one_it_was() {
    let server = at_home(&[("", "HU1 1AA", "A"), ("", "HU9 9ZZ", "B")]);
    let got = flats(&server, |a| {
        a.remove(0);
        a[0].postal_code = "HU1 9AB".into();
    });
    assert_eq!(got, [is("a2", "B")]);
    let got = flats_unkeyed(&server, |a| {
        a.remove(0);
        a[0].postal_code = "HU1 9AB".into();
    });
    assert_eq!(got, [is("a3", "")]);
}

#[test]
fn an_entry_never_shown_stays_as_it_is() {
    // An entry of hidden parts alone reads as no address: it was never in the form, so it stays.
    let server = json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"}, "addresses": {
        "a1": {"components": [{"kind": "apartment", "value": "A"}], "contexts": {"private": true}},
        "a2": {"components": [{"kind": "name", "value": "2 Engine Row"}, {"kind": "apartment", "value": "B"}], "contexts": {"work": true}}}});
    let got = flats(&server, |a| a.push(PostalAddress { label: "other".into(), city: "Kingston upon Hull".into(), ..Default::default() }));
    assert_eq!(got, [is("a1", "A"), is("a2", "B"), is("a3", "")]);
    assert_eq!(flats(&server, Vec::clear), [is("a1", "A")]);
}

/// `server`'s `property` once `change` is saved, each entry as text with its key (`new` for one the
/// server didn't have), in order.
fn settled(server: &Value, property: &str, field: ContactField, change: impl Fn(&mut RemoteContact)) -> Vec<String> {
    let mut values = read(server).unwrap();
    change(&mut values);
    let p = patch(server, &values, &[field].into());
    let had = server[property].as_object().unwrap();
    let mut out: Vec<String> =
        p[property].as_object().unwrap().iter().map(|(k, e)| format!("{} {e}", if had.contains_key(k) { k.as_str() } else { "new" })).collect();
    out.sort();
    out
}

#[test]
fn copies_whose_pairing_is_a_guess_go_to_no_other_address() {
    let at = |flat: &str, context: &str| json!({"components": [{"kind": "name", "value": "1 Mill Lane"}, {"kind": "apartment", "value": flat}], "contexts": {context: true}});
    let server = json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"},
        "addresses": {"a1": at("A", "private"), "a2": at("B", "work")}});
    let at = |label: &str, street: &str| PostalAddress { label: label.into(), street: street.into(), ..Default::default() };
    let wanted = [at("other", "1 Mill Lane"), at("home", "1 Mill Lanes")];
    let forward = settled(&server, "addresses", ContactField::Addresses, |v| v.addresses = wanted.to_vec());
    let backward = settled(&server, "addresses", ContactField::Addresses, |v| v.addresses = wanted.iter().rev().cloned().collect());
    assert_eq!(forward, backward);
    assert!(forward.iter().all(|e| e.starts_with("new ") && !e.contains("apartment")), "{forward:?}");
}

#[test]
fn copies_of_a_phone_both_relabelled_are_new_whatever_their_order() {
    let server = json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"}, "phones": {
        "p1": {"number": "123", "contexts": {"private": true}, "hidden": "A"},
        "p2": {"number": "123", "contexts": {"work": true}, "hidden": "B"}}});
    let wanted = [Labeled::new("mobile", "123"), Labeled::new("fax", "123")];
    let forward = settled(&server, "phones", ContactField::Phones, |v| v.phones = wanted.to_vec());
    let backward = settled(&server, "phones", ContactField::Phones, |v| v.phones = wanted.iter().rev().cloned().collect());
    assert_eq!(forward, backward);
    assert!(forward.iter().all(|e| e.starts_with("new ") && !e.contains("hidden")), "{forward:?}");
}

#[test]
fn of_two_copies_of_an_email_one_kept_takes_neither_hidden_member() {
    let server = json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"}, "emails": {
        "e1": {"address": "ada@example.org", "contexts": {"work": true}, "hidden": "A"},
        "e2": {"address": "ada@example.org", "contexts": {"work": true}, "hidden": "B"}}});
    let got = settled(&server, "emails", ContactField::Emails, |v| v.emails = vec![Labeled::new("work", "ada@example.org")]);
    assert_eq!(got.len(), 1);
    assert!(got.iter().all(|e| e.starts_with("new ") && !e.contains("hidden")), "{got:?}");
}

#[test]
fn a_cleared_full_name_on_a_name_with_no_parts_takes_the_name_away() {
    let server = json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"}});
    let mut values = read(&server).unwrap();
    values.display_name.clear();
    assert_eq!(patch(&server, &values, &[ContactField::DisplayName].into()), serde_json::Map::from_iter([("name".to_string(), Value::Null)]));
    // With parts, the full name alone goes.
    let mut values = read(&ada()).unwrap();
    values.display_name.clear();
    assert_eq!(patch(&ada(), &values, &[ContactField::DisplayName].into()), serde_json::Map::from_iter([("name/full".to_string(), Value::Null)]));
}

#[test]
fn a_cleared_birthday_keeps_a_birth_entry_it_never_showed() {
    let mut server = ada();
    server["anniversaries"]["b2"] = json!({"kind": "birth", "date": {"@type": "PartialDate", "month": 12, "day": 10}, "place": {"full": "London"}});
    let mut values = read(&server).unwrap();
    values.birthday = None;
    let p = patch(&server, &values, &[ContactField::Birthday].into());
    let left = p["anniversaries"].as_object().unwrap();
    assert!(!left.contains_key("b1") && left.contains_key("b2") && left.contains_key("w1"), "{left:?}");
}

#[test]
fn notes_past_those_read_stay_through_an_edit_and_a_clear() {
    let mut server = ada();
    let notes: serde_json::Map<String, Value> = (0..65).map(|n| (format!("n{n:02}"), json!({"note": format!("note {n}")}))).collect();
    server["notes"] = Value::Object(notes);
    let mut values = read(&server).unwrap();
    values.notes = "one".into();
    let p = patch(&server, &values, &[ContactField::Notes].into());
    let sent = p["notes"].as_object().unwrap();
    assert_eq!(sent["n64"], json!({"note": "note 64"}));
    assert_eq!(sent.len(), 2, "the unread one and the edited text: {sent:?}");
    values.notes.clear();
    let p = patch(&server, &values, &[ContactField::Notes].into());
    assert_eq!(p["notes"], json!({"n64": {"note": "note 64"}}));

    // Many more than are read: the edited text is under a key the next read shows.
    let mut server = ada();
    let notes: serde_json::Map<String, Value> = (0..129).map(|n| (format!("n{n:03}"), json!({"note": format!("note {n}")}))).collect();
    server["notes"] = Value::Object(notes);
    let mut values = read(&server).unwrap();
    values.notes = "edited".into();
    let p = patch(&server, &values, &[ContactField::Notes].into());
    server["notes"] = p["notes"].clone();
    assert!(read(&server).unwrap().notes.contains("edited"));
    assert!(server["notes"].as_object().unwrap().contains_key("n128"));
}

#[test]
fn a_corrected_birthday_keeps_its_place() {
    let mut server = ada();
    server["anniversaries"]["b1"]["place"] = json!({"full": "London"});
    let mut values = read(&server).unwrap();
    values.birthday = Date::new(1815, 12, 11);
    let p = patch(&server, &values, &[ContactField::Birthday].into());
    assert_eq!(p["anniversaries"]["b1"]["place"], json!({"full": "London"}));
    assert_eq!(p["anniversaries"]["b1"]["date"]["day"], 11);
    assert_eq!(p["anniversaries"]["w1"], server["anniversaries"]["w1"]);
}

/// #3036: an address sent up and taken reads as the text it was sent with until the next download
/// (MailCraft's own copy, not the card's words for it: a label `Business` the card writes as the
/// `work` context, a street with spaces around it). A second edit still edits that entry, keeping
/// its hidden parts.
#[test]
fn an_address_edited_twice_before_a_download_is_still_its_own_entry() {
    let server = two_addresses(["private", "work"]);
    let mut values = read(&server).unwrap();
    (values.addresses[1].street, values.addresses[1].label) = (" 22 Engine Row ".into(), "Business".into());
    let p = patch(&server, &values, &[ContactField::Addresses].into());
    let mut taken = server.clone();
    taken["addresses"] = p["addresses"].clone();
    // As the engine has it once the server took it: read as what was sent.
    values.addresses[1].read_as = values.addresses[1].said();
    values.addresses[1].street = "23 Engine Row".into();
    let p = patch(&taken, &values, &[ContactField::Addresses].into());
    let got: Vec<_> = p["addresses"].as_object().unwrap().iter().map(|(k, a)| (k.clone(), flat_of(a))).collect();
    assert_eq!(got, [is("a1", "A"), is("a2", "B")]);
}

/// #3036: an entry whose label is the card's own word for it ("Home", " Office ", not trimmed or
/// lower-cased as MailCraft writes one) keeps its key, and its hidden parts, when its street is
/// edited: what it read as is matched as read.
#[test]
fn an_entry_labelled_in_its_own_words_keeps_its_key_when_edited() {
    for label in ["Home", " Office "] {
        let server = json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Ada"}, "addresses": {"a1": {
            "label": label, "components": [{"kind": "name", "value": "1 Hill St"}, {"kind": "apartment", "value": "4B"}],
            "coordinates": "geo:53.74,-0.33"}}});
        let got = flats(&server, |a| a[0].street = "2 Hill St".into());
        assert_eq!(got, [is("a1", "4B")], "{label:?}");
    }
}

/// #3704: a phone's `number` is a URI or free text (RFC 9553 section 2.3.3): of a `tel:` one the
/// number is read, as it is from a vCard. While the number is the same its entry stays as the
/// server wrote it, also for a contact that still has it with its `tel:`.
#[test]
fn a_phone_number_given_as_a_tel_uri_reads_as_the_number() {
    let card = json!({"id": "CC1", "addressBookIds": {"AB1": true}, "name": {"full": "Mei Tanaka"}, "phones": {
        "p1": {"number": "tel:+1-201-555-0123", "contexts": {"work": true}, "pref": 1},
        "p2": {"number": " TEL:\u{1} +44 20 7946 0001"}, "p3": {"number": "sip:mei@example.org"}}});
    let c = read(&card).unwrap();
    let said: Vec<&str> = c.phones.iter().map(|p| p.value.as_str()).collect();
    assert_eq!(said, ["+1-201-555-0123", "+44 20 7946 0001", "sip:mei@example.org"]);
    let phones = BTreeSet::from([ContactField::Phones]);
    assert!(patch(&card, &c, &phones).is_empty(), "nothing changed");
    let mut more = c.clone();
    more.phones.push(Labeled::new("home", "+44 20 7946 0002"));
    more.phones[0].label = "home".into();
    let p = patch(&card, &more, &phones);
    assert_eq!(p["phones"]["p1"], json!({"number": "tel:+1-201-555-0123", "contexts": {"private": true}, "pref": 1}));
    assert_eq!(p["phones"]["p2"], card["phones"]["p2"]);
    // Read before, with its `tel:`, and another number changed since.
    let mut old = c;
    old.phones[0].value = "tel:+1-201-555-0123".into();
    old.phones[1].value = "+44 20 7946 0003".into();
    let p = patch(&card, &old, &phones);
    assert_eq!(p["phones"]["p1"], card["phones"]["p1"]);
    let numbers: Vec<&str> = p["phones"].as_object().unwrap().values().map(|e| e["number"].as_str().unwrap()).collect();
    assert_eq!(numbers, ["tel:+1-201-555-0123", "sip:mei@example.org", "+44 20 7946 0003"]);
}

/// Numbers sent with their `tel:` are the card's all the same: of two alike each keeps its own
/// entry, and the order another device gave them since stands.
#[test]
fn numbers_sent_with_their_tel_are_those_the_card_has() {
    let phone = |number: &str, context: &str| json!({"number": number, "contexts": {context: true}, "features": {"voice": true}});
    let phones = BTreeSet::from([ContactField::Phones]);
    let card = json!({"id": "CC1", "phones": {"p1": phone("tel:+123", "work"), "p2": phone("tel:+123", "private")}});
    let sent = |list: &[(&str, &str)]| list.iter().map(|(label, value)| Labeled::new(*label, *value)).collect::<Vec<_>>();
    let values = RemoteContact { phones: sent(&[("work", "tel:+123"), ("home", "tel:+123"), ("work", "5")]), ..Default::default() };
    let p = patch(&card, &values, &phones);
    assert_eq!((&p["phones"]["p1"], &p["phones"]["p2"]), (&card["phones"]["p1"], &card["phones"]["p2"]));
    assert_eq!(p["phones"].as_object().unwrap().len(), 3);

    let mut card = json!({"id": "CC1", "phones": {"p1": phone("tel:+123", "work"), "p2": phone("tel:+124", "work")}});
    card["phones"]["p2"]["pref"] = json!(1);
    let known_phones = sent(&[("work", "tel:+123"), ("work", "tel:+124")]);
    let values = RemoteContact { phones: [known_phones.clone(), sent(&[("work", "5")])].concat(), ..Default::default() };
    let op = ContactOp { known_phones, values, ..Default::default() };
    let p = patch(&card, &with_those_that_came(&card, &op), &phones);
    assert_eq!((&p["phones"]["p1"], &p["phones"]["p2"]), (&card["phones"]["p1"], &card["phones"]["p2"]));
}

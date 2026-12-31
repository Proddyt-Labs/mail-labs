// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sealed part of the settings (D1). The addresses are invented.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use proptest::prelude::*;

use super::*;
use crate::{SecretError, Services, StoreState, StoreTrouble};

#[derive(Clone, Default)]
struct Store {
    kept: Arc<Mutex<HashMap<String, String>>>,
    /// It can't be used: it says so when asked.
    locked: bool,
    /// What it finds nothing in, with no word of it, is this shut.
    silent: Option<StoreState>,
    /// How often it was asked for something, which has its owner asked to unlock it.
    asked: Arc<Mutex<u32>>,
}

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        *self.asked.lock().unwrap() += 1;
        if self.locked || self.silent.is_some() { None } else { self.kept.lock().unwrap().get(key).cloned() }
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        if self.locked {
            return Err(SecretError::Refused);
        }
        self.kept.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.kept.lock().unwrap().remove(key);
    }
    fn state(&self) -> StoreState {
        self.silent.unwrap_or(StoreState::Open)
    }
    fn take_trouble(&self) -> Option<StoreTrouble> {
        self.locked.then_some(StoreTrouble::Locked)
    }
}

/// Its owner unlocks it just after it was asked for something for the first time.
struct UnlockedMeanwhile(Store, Mutex<bool>);

impl SecretStore for UnlockedMeanwhile {
    fn get(&self, key: &str) -> Option<String> {
        if std::mem::replace(&mut *self.1.lock().unwrap(), true) { self.0.get(key) } else { None }
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        self.0.set(key, secret)
    }
    fn delete(&self, key: &str) {
        self.0.delete(key);
    }
}

#[test]
fn a_store_unlocked_between_two_questions_keeps_the_key_it_has() {
    let store = Store::default();
    let made = key_from(&store, false).unwrap();
    let again = key_from(&UnlockedMeanwhile(store.clone(), Mutex::new(false)), true).unwrap();
    assert!(*made == *again && store.kept.lock().unwrap()[STORE_KEY] == to_hex(&*made));
}

fn window(store: Option<&Store>) -> MailApp {
    let mut a = MailApp::new(mailcraft_engine::Session::new(mailcraft_model::Mailbox::with_local_account("", "")), Services::default());
    a.autosave = false;
    a.seal_settings = true;
    a.services.secrets = store.map(|s| Arc::new(s.clone()) as Arc<dyn SecretStore>);
    a
}

/// Frames until the store has answered.
fn settle(a: &mut MailApp) {
    for _ in 0..500 {
        a.private_settings_tick();
        if !matches!(a.settings_seal, Seal::Asked(_)) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the store never answered");
}

fn names(ui: &mut UiState) {
    ui.picture_senders = vec!["news@shop.example".into()];
    ui.picture_domains = vec!["shop.example".into()];
    ui.recent = vec!["/home/ada/mail/old.mailcraft".into()];
    ui.remembered_keys = vec!["password:ada@example.org".into()];
    ui.confirmed_mailboxes = vec![ConfirmedMailbox { path: "/home/ada/mail/old.mailcraft".into(), fingerprint: "f".into(), ..Default::default() }];
    ui.custom_dictionary = vec!["Lovelace".into()];
    ui.task_account_address = "ada@example.org".into();
}

/// The settings file of a window that had `names` and could seal them.
fn file(store: &Store) -> String {
    let mut a = window(Some(store));
    names(&mut a.ui);
    a.session.prefs.recent_searches = vec!["from:babbage".into()];
    settle(&mut a);
    assert!(a.settings_sealed());
    serde_json::to_string(&a.prefs_to_keep()).unwrap()
}

#[test]
fn the_file_names_nobody_and_the_next_run_has_everything() {
    let store = Store::default();
    let text = file(&store);
    // (Without the sealed part, which is random hexadecimal: it spells "ada" now and then.)
    let sealed = text.split("\"sealed\":\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap();
    assert!(sealed.len() > 100 && sealed.bytes().all(|b| b.is_ascii_hexdigit()));
    let clear = text.replace(sealed, "");
    for said in ["shop.example", "ada", "Lovelace", "babbage", "old.mailcraft"] {
        assert!(!clear.contains(said), "{said}: {clear}");
    }
    assert!(!text.contains(store.kept.lock().unwrap()[STORE_KEY].as_str()), "the key is beside what it seals");

    let mut b = window(Some(&store));
    b.apply_prefs(serde_json::from_str(&text).unwrap());
    assert!(b.ui.picture_senders.is_empty(), "not read yet");
    settle(&mut b);
    assert_eq!(b.ui.picture_senders, ["news@shop.example"]);
    assert_eq!(b.ui.picture_domains, ["shop.example"]);
    assert_eq!(b.ui.recent, ["/home/ada/mail/old.mailcraft"]);
    assert_eq!(b.ui.remembered_keys, ["password:ada@example.org"]);
    assert_eq!(b.ui.confirmed_mailboxes.len(), 1);
    assert_eq!(b.ui.custom_dictionary, ["Lovelace"]);
    assert_eq!(b.session.prefs.recent_searches, ["from:babbage"]);
    assert!(b.ui.sealed.is_empty());
}

#[test]
fn a_locked_store_loses_nothing_and_what_is_added_meanwhile_is_joined_later() {
    let store = Store::default();
    let text = file(&store);
    let mut b = window(Some(&Store { locked: true, ..store.clone() }));
    b.apply_prefs(serde_json::from_str(&text).unwrap());
    settle(&mut b);
    assert!(!b.settings_sealed());
    b.ui.picture_senders.push("kit@example.net".into());
    b.ui.recent.insert(0, "/home/ada/mail/new.mailcraft".into());
    let text = serde_json::to_string(&b.prefs_to_keep()).unwrap();

    let mut c = window(Some(&store));
    c.apply_prefs(serde_json::from_str(&text).unwrap());
    settle(&mut c);
    assert_eq!(c.ui.picture_senders, ["news@shop.example", "kit@example.net"]);
    assert_eq!(c.ui.recent, ["/home/ada/mail/new.mailcraft", "/home/ada/mail/old.mailcraft"]);
    assert!(!serde_json::to_string(&c.prefs_to_keep()).unwrap().contains("kit@example.net"));
}

/// A store that is shut, or partly, may find nothing and say nothing of it (KeePassXC): no new key
/// takes the place of the one the sealed part needs.
#[test]
fn a_store_that_is_shut_without_a_word_keeps_the_key_it_has() {
    let store = Store::default();
    let text = file(&store);
    let key = store.get(STORE_KEY);
    for state in [StoreState::Shut, StoreState::PartlyShut, StoreState::Unreachable] {
        let mut a = window(Some(&Store { silent: Some(state), ..store.clone() }));
        a.apply_prefs(serde_json::from_str(&text).unwrap());
        settle(&mut a);
        assert!(!a.settings_sealed() && !a.ui.sealed.is_empty(), "{state:?}");
        assert_eq!(store.get(STORE_KEY), key, "{state:?}");
    }
}

/// An owner who leaves the store locked is asked once, not at every start, while nothing is sealed
/// and nothing else wants the store; once it is open the settings are sealed.
#[test]
fn a_store_left_locked_is_not_asked_at_every_start() {
    let store = Store::default();
    let shut = Store { silent: Some(StoreState::Shut), ..store.clone() };
    let start = |store: &Store, text: &str, remember: bool| {
        let mut a = window(Some(store));
        if text.is_empty() {
            names(&mut a.ui)
        } else {
            a.apply_prefs(serde_json::from_str(text).unwrap())
        }
        a.ui.remember_sign_in = remember;
        *store.asked.lock().unwrap() = 0;
        settle(&mut a);
        let asked = *store.asked.lock().unwrap() > 0;
        (asked, a.settings_sealed(), serde_json::to_string(&a.prefs_to_keep()).unwrap())
    };
    let (asked, sealed, text) = start(&shut, "", false);
    assert!(asked && !sealed);
    let (asked, sealed, text) = start(&shut, &text, false);
    assert!(!asked && !sealed && text.contains("news@shop.example"));
    assert!(start(&shut, &text, true).0, "its sign-ins are read from there all the same");
    let (asked, sealed, text) = start(&store, &text, false);
    assert!(asked && sealed && !text.contains("news@shop.example"));
    assert!(!serde_json::from_str::<UiState>(&text).unwrap().settings_key_declined, "that it was left locked is over");
    // What is sealed can't be read without it.
    assert!(start(&shut, &text, false).0);
}

#[test]
fn without_a_store_the_settings_are_kept_as_they_were() {
    let mut a = window(None);
    names(&mut a.ui);
    settle(&mut a);
    assert_eq!(a.prefs_to_keep().picture_senders, ["news@shop.example"]);
    assert!(a.prefs_to_keep().sealed.is_empty());
}

#[test]
fn the_store_is_left_alone_when_there_is_nothing_to_seal_or_nobody_asked() {
    let store = Store::default();
    let mut a = window(Some(&store));
    a.private_settings_tick();
    assert!(matches!(a.settings_seal, Seal::Unasked));
    a.seal_settings = false;
    names(&mut a.ui);
    a.private_settings_tick();
    assert!(matches!(a.settings_seal, Seal::Unasked) && store.kept.lock().unwrap().is_empty());
}

#[test]
fn a_key_that_isnt_ours_is_not_written_over() {
    let store = Store::default();
    store.set(STORE_KEY, "something else").unwrap();
    assert!(key_from(&store, false).is_none());
    assert_eq!(store.get(STORE_KEY).as_deref(), Some("something else"));
}

/// The settings file as the next run has it.
fn reopened(store: &Store, text: &str) -> MailApp {
    let mut a = window(Some(store));
    a.apply_prefs(serde_json::from_str(text).unwrap());
    settle(&mut a);
    a
}

/// What the status bar says.
fn said(a: &MailApp) -> String {
    a.status_msg.as_ref().map(|(text, _)| text.clone()).unwrap_or_default()
}

fn written(a: &MailApp) -> String {
    serde_json::to_string(&a.prefs_to_keep()).unwrap()
}

#[test]
fn a_store_without_the_key_costs_nothing_and_the_two_are_joined_where_the_key_is() {
    // Two desktops with a credential store each, and one home folder.
    let (gnome, kde) = (Store::default(), Store::default());
    let first = file(&gnome);
    let mut b = reopened(&kde, &first);
    assert!(b.settings_sealed() && b.ui.picture_senders.is_empty());
    assert_eq!(b.ui.sealed_aside.len(), 1);
    assert!(said(&b).contains("can't be read"), "the owner is told: {}", said(&b));
    b.ui.picture_senders.push("kit@example.net".into());
    let second = written(&b);
    assert!(!second.contains("kit@example.net"));
    // There again: nothing new to tell, and still kept.
    let again = reopened(&kde, &second);
    assert_eq!((again.ui.picture_senders.len(), again.ui.sealed_aside.len()), (1, 1));
    assert!(!said(&again).contains("can't be read"));

    let c = reopened(&gnome, &written(&again));
    assert_eq!(c.ui.picture_senders, ["news@shop.example"]);
    assert_eq!(c.ui.remembered_keys, ["password:ada@example.org"]);
    assert_eq!(c.ui.sealed_aside.len(), 1, "the other desktop's");
    let d = reopened(&kde, &written(&c));
    assert_eq!(d.ui.picture_senders, ["kit@example.net"]);
}

#[test]
fn only_so_many_parts_without_a_key_are_kept() {
    let mut text = file(&Store::default());
    for _ in 0..MAX_ASIDE + 3 {
        let mut a = reopened(&Store::default(), &text);
        a.ui.picture_senders.push("kit@example.net".into());
        text = written(&a);
    }
    assert_eq!(reopened(&Store::default(), &text).ui.sealed_aside.len(), MAX_ASIDE);
}

#[test]
fn remembering_turned_off_before_the_names_are_read_forgets_them_once_they_are() {
    let store = Store::default();
    let text = file(&store);
    store.set("password:ada@example.org", "pw").unwrap();
    let mut b = window(Some(&store));
    b.apply_prefs(serde_json::from_str(&text).unwrap());
    b.execute("ui.rememberSignIn", serde_json::json!({"value": false})).unwrap();
    settle(&mut b);
    assert_eq!(store.get("password:ada@example.org"), None);
    assert!(b.ui.remembered_keys.is_empty());
    assert!(store.get(STORE_KEY).is_some(), "the settings' key is no sign-in");
}

/// The names couldn't be read when it was turned off: the wish outlives its being on again, and what
/// was remembered since stays.
#[test]
fn remembering_turned_off_and_on_again_still_forgets_what_was_sealed() {
    let store = Store::default();
    let text = file(&store);
    store.set("password:ada@example.org", "pw").unwrap();
    let mut b = window(Some(&Store { locked: true, ..store.clone() }));
    b.apply_prefs(serde_json::from_str(&text).unwrap());
    settle(&mut b);
    b.execute("ui.rememberSignIn", serde_json::json!({"value": false})).unwrap();
    assert!(said(&b).contains("can't be read yet"), "{}", said(&b));
    assert!(matches!(b.settings_seal, Seal::Unasked), "asked for once more");
    settle(&mut b);
    b.execute("ui.rememberSignIn", serde_json::json!({"value": true})).unwrap();
    store.set("password:new@example.org", "pw").unwrap();
    b.ui.remembered_keys.push("password:new@example.org".into());

    let c = reopened(&store, &written(&b));
    assert_eq!(store.get("password:ada@example.org"), None);
    assert_eq!(store.get("password:new@example.org").as_deref(), Some("pw"));
    assert_eq!(c.ui.remembered_keys, ["password:new@example.org"]);
    assert!(c.ui.remember_sign_in && c.ui.forget_sign_ins_in.is_empty(), "once");
}

/// With a part of another key aside, the wish to forget stays for that part alone: what is remembered
/// since isn't deleted at each start.
#[test]
fn what_is_remembered_after_it_was_turned_off_and_on_stays_at_every_start() {
    let elsewhere = Store::default();
    let text = file(&elsewhere);
    elsewhere.set("password:ada@example.org", "pw").unwrap();
    let store = Store::default();
    let mut b = reopened(&store, &text);
    assert_eq!(b.ui.sealed_aside.len(), 1);
    b.execute("ui.rememberSignIn", serde_json::json!({"value": false})).unwrap();
    b.execute("ui.rememberSignIn", serde_json::json!({"value": true})).unwrap();
    store.set("password:new@example.org", "pw").unwrap();
    b.ui.remembered_keys.push("password:new@example.org".into());
    let mut text = written(&b);
    for start in 0..3 {
        let c = reopened(&store, &text);
        assert_eq!(store.get("password:new@example.org").as_deref(), Some("pw"), "{start}");
        assert_eq!(c.ui.remembered_keys, ["password:new@example.org"], "{start}");
        assert_eq!(c.ui.forget_sign_ins_in.len(), 1, "{start}: still to be forgotten");
        text = written(&c);
    }
}

/// Remembering is off and names are still noted (a store that was locked then): they come back with the
/// settings, for the owner's button, and no start deletes their entries by itself (#3186).
#[test]
fn no_start_deletes_what_is_noted_while_remembering_is_off() {
    let store = Store::default();
    let mut a = reopened(&store, &file(&store));
    store.set("password:ada@example.org", "pw").unwrap();
    a.ui.remember_sign_in = false;
    let b = reopened(&store, &written(&a));
    assert_eq!(b.ui.remembered_keys, ["password:ada@example.org"]);
    assert_eq!(store.get("password:ada@example.org").as_deref(), Some("pw"));
    assert!(b.kept_notice().is_some());
}

#[test]
fn a_changed_or_foreign_seal_is_not_read() {
    let key = cipher::random_key().unwrap();
    let mut private = Private { picture_senders: vec!["a@example.org".into()], ..Default::default() };
    let sealed = seal(&key, &private).unwrap();
    assert_ne!(sealed, seal(&key, &private).unwrap(), "a nonce was used twice");
    assert_eq!(open(&key, &sealed), Some(std::mem::take(&mut private)));
    assert_eq!(open(&cipher::random_key().unwrap(), &sealed), None);
    let mut other = sealed.clone();
    let last = if other.pop() == Some('0') { '1' } else { '0' };
    other.push(last);
    assert_eq!(open(&key, &other), None);
}

#[test]
fn a_damaged_field_is_left_out_and_the_window_goes_on() {
    let store = Store::default();
    let _ = file(&store);
    let mut b = window(Some(&store));
    b.ui.sealed = "é00zz".into();
    settle(&mut b);
    assert!(b.settings_sealed() && b.ui.picture_senders.is_empty());
    assert_eq!(b.ui.sealed_aside, ["é00zz"], "kept: it may be another key's");
}

#[test]
fn a_file_from_before_is_sealed_and_removing_the_data_forgets_the_key() {
    let store = Store::default();
    let mut a = window(Some(&store));
    let mut old = UiState::default();
    names(&mut old);
    a.apply_prefs(old);
    assert_eq!(a.settings_key_to_forget(), None);
    settle(&mut a);
    assert!(a.prefs_to_keep().picture_senders.is_empty() && !a.prefs_to_keep().sealed.is_empty());
    assert_eq!(a.settings_key_to_forget().as_deref(), Some(STORE_KEY));
}

proptest! {
    #[test]
    fn any_sealed_text_is_safe(text in "\\PC{0,60}", hex in "[0-9a-fA-F]{0,120}") {
        let key = cipher::random_key().unwrap();
        prop_assert_eq!(open(&key, &text), None);
        prop_assert_eq!(open(&key, &hex), None);
    }
}

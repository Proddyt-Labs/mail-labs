// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A credential store that can't be used while its entries are to go (#3186): a name leaves the
//! settings only when the store has shown its entry is gone, the owner is told, a try the owner
//! asks for deletes what was kept, nothing is deleted by itself (a sign-in remembered again would
//! go), and a prompt that was dismissed doesn't come back for every name.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use mailcraft_engine::Session;
use mailcraft_host::SecretError;
use serde_json::json;

use crate::dialogs::Dialog;
use crate::{MailApp, SecretStore, Services, StoreState, StoreTrouble};

const NOW: i64 = 1_791_993_600;
/// Noted for a mailbox that isn't the open one, for a calendar, and for an account here.
const NOTED: [&str; 3] = ["calendar:7:cal.example", "password:avery@mail.example|imap=old", "password:kit@mail.example"];
const SECRET: &str = "invented-secret";

#[derive(Default)]
struct Inner {
    entries: BTreeMap<String, String>,
    /// Every question fails this way, and is a prompt dismissed (or a store not answering).
    broken: Option<StoreTrouble>,
    /// These entries fail with trouble of their own, as macOS has it.
    bad: Vec<&'static str>,
    /// Whether the store can say it is shut (macOS can't).
    tells: bool,
    /// What it says of itself whatever else, and then answers with success and nothing.
    state: Option<StoreState>,
    /// These entries sit in a part that is locked: never found, with no word of it.
    hidden: Vec<String>,
    /// The first question's prompt is answered, and the store opens.
    unlocks: bool,
    /// How many questions it was asked.
    searches: usize,
    /// This entry can't be deleted, nor read back, and the store has no trouble to tell.
    refuses: Option<&'static str>,
    trouble: Option<StoreTrouble>,
    /// The names asked about while the store was broken.
    prompts: Vec<String>,
    threads: Vec<ThreadId>,
    /// After this many questions it locks itself, and says nothing of it.
    locks_after: Option<usize>,
}

impl Inner {
    fn unseen(&self, key: &str) -> bool {
        self.state == Some(StoreState::Shut) || self.hidden.iter().any(|k| k == key)
    }
}

/// A store in memory, as the system's own answers.
#[derive(Clone, Default)]
struct Store(Arc<Mutex<Inner>>);

impl Store {
    fn asked<T>(&self, key: &str, answer: impl FnOnce(&mut Inner) -> T) -> Result<T, SecretError> {
        let mut inner = self.0.lock().unwrap();
        inner.threads.push(std::thread::current().id());
        if inner.locks_after == Some(inner.searches) {
            inner.state = Some(StoreState::Shut);
        }
        inner.searches += 1;
        if inner.unlocks {
            inner.broken = None;
        }
        if let Some(trouble) = inner.broken {
            inner.trouble = Some(trouble);
            inner.prompts.push(key.to_string());
            return Err(SecretError::Refused);
        }
        if inner.bad.contains(&key) {
            inner.trouble = Some(StoreTrouble::Unavailable);
            inner.prompts.push(key.to_string());
            return Err(SecretError::Refused);
        }
        Ok(answer(&mut inner))
    }
    fn breaks(&self, trouble: Option<StoreTrouble>) {
        self.0.lock().unwrap().broken = trouble;
    }
    fn names(&self) -> Vec<String> {
        self.0.lock().unwrap().entries.keys().cloned().collect()
    }
    fn prompted(&self) -> usize {
        let prompts = std::mem::take(&mut self.0.lock().unwrap().prompts);
        prompts.iter().collect::<std::collections::BTreeSet<_>>().len()
    }
}

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.asked(key, |s| if s.refuses == Some(key) || s.unseen(key) { None } else { s.entries.get(key).cloned() }).ok().flatten()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        self.asked(key, |s| s.entries.insert(key.into(), secret.into())).map(|_| ())
    }
    fn delete(&self, key: &str) {
        let _ = self.remove(key);
    }
    fn remove(&self, key: &str) -> Result<(), SecretError> {
        self.remove_found(key).map(|_| ())
    }
    /// (One question, as the system's store stops at the first that is refused.)
    fn remove_found(&self, key: &str) -> Result<bool, SecretError> {
        self.asked(key, |s| {
            if s.refuses == Some(key) {
                return Err(SecretError::Refused);
            }
            Ok(!s.unseen(key) && s.entries.remove(key).is_some())
        })?
    }
    fn state(&self) -> StoreState {
        let inner = self.0.lock().unwrap();
        match (inner.state, inner.broken) {
            (Some(state), _) => state,
            (None, Some(StoreTrouble::Locked)) if inner.tells => StoreState::Shut,
            (None, Some(StoreTrouble::Unavailable)) if inner.tells => StoreState::Unreachable,
            _ => StoreState::Open,
        }
    }
    fn take_trouble(&self) -> Option<StoreTrouble> {
        self.0.lock().unwrap().trouble.take()
    }
}

/// A host whose files are all gone.
struct Host;

impl crate::data_removal::DataWipe for Host {
    fn erase(&self, _: Option<&std::path::Path>) -> crate::data_removal::WipeReport {
        Default::default()
    }
}

const FINGERPRINT: &str = "b218eb030c441424207aa6c010c35688f1ada5a2";

fn imported_key() -> crate::own_keys::ImportedKey {
    crate::own_keys::ImportedKey {
        format: mailcraft_model::digital_signature::SignatureFormat::OpenPgp,
        fingerprint: FINGERPRINT.into(),
        name: "Carol Example <carol@example.org>".into(),
        addresses: vec!["carol@example.org".into()],
        not_after: 0,
        store_key: format!("key:openpgp:{FINGERPRINT}"),
        can_sign: true,
    }
}

/// A window with [`NOTED`] remembered, over `store`, which holds them.
fn app(store: &Store) -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.ui.sign_ins_bound = true;
    a.ui.remember_sign_in = true;
    a.ui.remembered_keys = NOTED.map(String::from).to_vec();
    store.0.lock().unwrap().tells = true;
    store.0.lock().unwrap().entries = NOTED.iter().map(|k| (k.to_string(), SECRET.to_string())).collect();
    a.services.secrets = Some(Arc::new(store.clone()));
    a
}

/// The next start with `a`'s settings.
fn next_start(a: &MailApp, store: &Store) -> MailApp {
    let mut b = app(&Store::default());
    b.ui = serde_json::from_str(&serde_json::to_string(&a.ui).unwrap()).unwrap();
    b.services.secrets = Some(Arc::new(store.clone()));
    b
}

fn turn(a: &mut MailApp, on: bool) {
    a.execute("ui.rememberSignIn", json!({"value": on})).unwrap();
}

fn noted(a: &MailApp, key: &str) -> bool {
    a.ui.remembered_keys.iter().any(|k| k == key)
}

fn said(a: &MailApp) -> String {
    a.status_msg.as_ref().map(|(text, _)| text.clone()).unwrap_or_default()
}

#[test]
fn turning_remembering_off_with_the_store_locked_keeps_the_names_and_says_so() {
    for trouble in [StoreTrouble::Locked, StoreTrouble::Unavailable] {
        let store = Store::default();
        let mut a = app(&store);
        store.breaks(Some(trouble));
        turn(&mut a, false);
        assert!(NOTED.iter().all(|k| noted(&a, k)), "{trouble:?}: {:?}", a.ui.remembered_keys);
        assert!(said(&a).contains("may still be in the system's credential store"), "{trouble:?}: {}", said(&a));
        assert_eq!(store.prompted(), usize::from(trouble == StoreTrouble::Locked), "one prompt dismissed is one");
        // Not asked again by itself, and what was said isn't talked over by another line.
        let told = said(&a);
        for _ in 0..5 {
            a.secrets_tick();
            a.check_secret_store();
        }
        assert_eq!((store.prompted(), said(&a)), (0, told));
        let settings = serde_json::to_string(&a.ui).unwrap();
        assert!(!settings.contains(SECRET));
        let told = a.kept_notice();
        assert!(told.is_some(), "kept in sight in the options");

        // Unlocked, and turned off again: all of it goes, whichever mailbox it was for.
        store.breaks(None);
        turn(&mut a, false);
        assert!(store.names().is_empty() && a.ui.remembered_keys.is_empty(), "{:?}", a.ui.remembered_keys);
    }
}

/// A locked store that can't say so: the second dismissed prompt is the last.
#[test]
fn a_store_that_cant_say_it_is_shut_is_given_up_at_the_second_failure() {
    let store = Store::default();
    let mut a = app(&store);
    store.0.lock().unwrap().tells = false;
    store.breaks(Some(StoreTrouble::Locked));
    turn(&mut a, false);
    assert_eq!(store.prompted(), 2);
    assert!(NOTED.iter().all(|k| noted(&a, k)));
}

/// A store that is open at first and locks itself on the way answers with success and nothing:
/// what wasn't found then isn't gone.
#[test]
fn a_store_that_locks_itself_on_the_way_loses_no_name() {
    for after in 1..8 {
        let store = Store::default();
        let mut a = app(&store);
        store.0.lock().unwrap().locks_after = Some(after);
        turn(&mut a, false);
        let left = store.names();
        assert!(!left.is_empty() || after > 4, "the fake never locked");
        assert!(left.iter().all(|k| noted(&a, k)), "after {after}: {left:?} in the store, {:?} noted", a.ui.remembered_keys);
    }
}

fn add_kit(a: &mut MailApp) -> (u64, String) {
    let account =
        a.execute("account.add", json!({"email": "kit@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    (account, MailApp::secret_key("password", a.session.mailbox.account(account).unwrap()))
}

/// A prompt that is answered: everything goes at once, as it always did.
#[test]
fn unlocking_the_store_when_it_asks_lets_everything_go() {
    let store = Store::default();
    let mut a = app(&store);
    store.breaks(Some(StoreTrouble::Locked));
    store.0.lock().unwrap().unlocks = true;
    turn(&mut a, false);
    assert!(store.names().is_empty() && a.ui.remembered_keys.is_empty() && a.kept_notice().is_none());
}

/// No Secret Service at all: nothing is searched for, and nothing guessed is noted.
#[test]
fn without_a_store_only_noted_names_stay() {
    let store = Store::default();
    let mut a = app(&store);
    a.ui.remembered_keys.clear();
    add_kit(&mut a);
    store.0.lock().unwrap().state = Some(StoreState::Unreachable);
    store.0.lock().unwrap().searches = 0;
    turn(&mut a, false);
    assert!(a.ui.remembered_keys.is_empty() && a.kept_notice().is_none(), "{:?}", a.ui.remembered_keys);
    assert_eq!(said(&a), crate::store_trouble_notice(StoreTrouble::Unavailable));
    a.status("Something else");
    turn(&mut a, false);
    assert_eq!(said(&a), "Something else", "said once");
    a.ui.remembered_keys = vec![NOTED[1].to_string()];
    turn(&mut a, false);
    assert_eq!(a.ui.remembered_keys, [NOTED[1]]);
    assert!(a.kept_notice().is_some());
    assert_eq!(store.0.lock().unwrap().searches, 0);
}

/// The login keyring open and a second one locked: what is found goes and doesn't come back, what
/// was noted and isn't found stays, and nothing guessed is noted; nor is the account named once
/// it is removed (#325).
#[test]
fn with_a_second_keyring_locked_only_what_was_noted_and_not_found_stays() {
    let store = Store::default();
    let mut a = app(&store);
    let (account, key) = add_kit(&mut a);
    a.remember("password", account, SECRET);
    store.0.lock().unwrap().state = Some(StoreState::PartlyShut);
    store.0.lock().unwrap().hidden = vec![NOTED[1].to_string()];
    for _ in 0..3 {
        turn(&mut a, false);
        assert_eq!(a.ui.remembered_keys, [NOTED[1]]);
        assert_eq!(store.names(), [NOTED[1]]);
        assert!(a.kept_notice().is_some());
    }
    a.ui.remembered_keys.clear();
    a.execute("account.remove", json!({"id": account})).unwrap();
    let settings = serde_json::to_string(&a.ui).unwrap();
    assert!(!settings.contains("kit@mail.example") && !noted(&a, &key), "{settings}");
    assert!(a.kept_notice().is_none());
}

/// Everything shut, and every question a dialog that is cancelled with success and nothing
/// (KeePassXC with no database open): one question a time, however many names there are.
#[test]
fn a_store_that_is_shut_is_searched_once() {
    let store = Store::default();
    let mut a = app(&store);
    add_kit(&mut a);
    a.execute("account.add", json!({"email": "lee@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap();
    store.0.lock().unwrap().state = Some(StoreState::Shut);
    for _ in 0..2 {
        store.0.lock().unwrap().searches = 0;
        turn(&mut a, false);
        assert_eq!(store.0.lock().unwrap().searches, 1);
        assert_eq!(a.ui.remembered_keys.len(), NOTED.len(), "{:?}", a.ui.remembered_keys);
        assert!(NOTED.iter().all(|k| noted(&a, k)) && a.kept_notice().is_some());
    }
    store.0.lock().unwrap().state = None;
    turn(&mut a, false);
    assert!(store.names().is_empty() && a.ui.remembered_keys.is_empty());
}

/// Removing an account or a subscribed calendar says when what was noted for it may have stayed.
#[test]
fn removing_one_thing_says_what_may_have_stayed() {
    let store = Store::default();
    let mut a = app(&store);
    let (account, key) = add_kit(&mut a);
    a.remember("password", account, SECRET);
    store.0.lock().unwrap().state = Some(StoreState::Shut);
    a.execute("account.remove", json!({"id": account})).unwrap();
    assert!(said(&a).starts_with("What was remembered may still be"), "{}", said(&a));
    assert!(noted(&a, &key));
    a.status("Something else");
    a.forget_entries(vec![NOTED[0].to_string()]);
    assert!(said(&a).starts_with("What was remembered may still be"), "{}", said(&a));
    a.status("Something else");
    a.forget_entries(vec!["password:never@mail.example".to_string()]);
    assert_eq!(said(&a), "Something else", "nothing noted, nothing to say");
}

/// A read of the store that began before a forget brings answers from before it.
#[test]
fn a_read_overtaken_by_a_forget_brings_nothing_back() {
    let store = Store::default();
    let mut a = app(&store);
    a.ui.remembered_keys = vec![NOTED[1].to_string(), NOTED[2].to_string()];
    store.0.lock().unwrap().refuses = Some(NOTED[2]);
    let (send, receive) = std::sync::mpsc::channel();
    a.secret_read = Some((a.session.openings(), receive));
    turn(&mut a, false);
    let answers = [NOTED[1], NOTED[2]].map(|k| (k.to_string(), Some(SECRET.to_string()))).to_vec();
    send.send(crate::secret_read::SecretRead { answers, moved: Vec::new(), migrated: false, trouble: None, ..Default::default() }).unwrap();
    a.poll_secret_read();
    assert_eq!(a.ui.remembered_keys, [NOTED[2]], "gone stays gone, and what stayed is noted");
    assert!(a.secret_cache.is_empty());
    assert!(a.read_forgotten.is_empty());
}

/// An entry never noted, behind a store that is shut when remembering is turned off, is noted when
/// a read from before brings it: nothing deleted it.
#[test]
fn a_read_under_way_notes_an_entry_the_shut_store_kept() {
    let store = Store::default();
    let mut a = app(&store);
    let (_, key) = add_kit(&mut a);
    a.ui.remembered_keys.clear();
    store.breaks(Some(StoreTrouble::Locked));
    let (send, receive) = std::sync::mpsc::channel();
    a.secret_read = Some((a.session.openings(), receive));
    turn(&mut a, false);
    let answers = vec![(key.clone(), Some(SECRET.to_string()))];
    send.send(crate::secret_read::SecretRead { answers, moved: Vec::new(), migrated: false, trouble: None, ..Default::default() }).unwrap();
    a.poll_secret_read();
    assert_eq!(a.ui.remembered_keys, [key]);
    assert!(a.secret_cache.is_empty(), "remembering is off");
}

/// A subscribed calendar's address goes with the rest, even when its name isn't noted any more.
#[test]
fn a_subscribed_calendars_address_goes_without_its_name_being_noted() {
    let store = Store::default();
    let mut a = app(&store);
    a.execute("calendar.subscribe", json!({"address": "https://cal.example.org/private/T0KEN/basic.ics"})).unwrap();
    store.0.lock().unwrap().entries.retain(|k, _| !NOTED.contains(&k.as_str()));
    assert_eq!(store.names().len(), 1, "{:?}", store.names());
    a.ui.remembered_keys.clear();
    turn(&mut a, false);
    assert!(store.names().is_empty(), "{:?}", store.names());
}

/// An entry whose prompt was dismissed isn't asked about again in the same try.
#[test]
fn a_dismissed_prompt_is_not_followed_by_another_for_the_same_entry() {
    let store = Store::default();
    let mut a = app(&store);
    store.0.lock().unwrap().bad = NOTED[..2].to_vec();
    turn(&mut a, false);
    assert_eq!(store.0.lock().unwrap().prompts, NOTED[..2]);
}

/// The names can be given up, once remembering is off.
#[test]
fn the_names_of_what_stayed_can_be_given_up() {
    let store = Store::default();
    let mut a = app(&store);
    assert!(a.run("ui.rememberSignIn", json!({"forgetNames": true})).is_err());
    assert_eq!(a.ui.remembered_keys, NOTED);
    store.breaks(Some(StoreTrouble::Locked));
    turn(&mut a, false);
    // (By the owner alone: not by an agent, nor by a click it makes.)
    assert!(a.execute("ui.rememberSignIn", json!({"forgetNames": true})).is_err());
    a.driven = true;
    assert!(a.run("ui.rememberSignIn", json!({"forgetNames": true})).is_err());
    a.driven = false;
    assert_eq!(a.ui.remembered_keys.len(), NOTED.len());
    a.run("ui.rememberSignIn", json!({"forgetNames": true})).unwrap();
    assert!(a.ui.remembered_keys.is_empty() && a.kept_notice().is_none() && !a.ui.remember_sign_in);
    assert!(said(&a).contains("may still be in the system's credential store"), "{}", said(&a));
    assert_eq!(store.names(), NOTED);
}

/// Two imported keys that fail leave the sign-ins their turn.
#[test]
fn failing_private_keys_dont_keep_the_sign_ins() {
    let store = Store::default();
    let mut a = app(&store);
    a.services.data_wipe = Some(Box::new(Host));
    let keys = ["a", "b"].map(|end| {
        let mut key = imported_key();
        key.store_key = format!("{}{end}", &key.store_key[..key.store_key.len() - 1]);
        key
    });
    store.0.lock().unwrap().bad = keys.iter().map(|k| &*k.store_key.clone().leak()).collect();
    a.ui.imported_keys = keys.to_vec();
    a.execute("ui.removeAllData", json!({})).unwrap();
    assert!(store.names().is_empty(), "{:?}", store.names());
    assert_eq!(a.ui.imported_keys, keys);
}

/// What stayed is said at the next start too, and nothing is deleted by itself: a sign-in the
/// owner has remembered again stays in the store.
#[test]
fn the_next_start_deletes_nothing_by_itself_and_a_sign_in_remembered_again_stays() {
    let store = Store::default();
    let mut a = app(&store);
    let account =
        a.execute("account.add", json!({"email": "kit@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    a.remember("password", account, "invented-old");
    let key = MailApp::secret_key("password", a.session.mailbox.account(account).unwrap());
    store.breaks(Some(StoreTrouble::Locked));
    turn(&mut a, false);
    let mut b = next_start(&a, &store);
    b.session.replace_mailbox(a.session.mailbox.clone(), None);
    store.breaks(None);
    store.0.lock().unwrap().threads.clear();
    let wait = |b: &mut MailApp| {
        for _ in 0..20 {
            b.secrets_tick();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait(&mut b);
    assert!(store.0.lock().unwrap().threads.is_empty(), "the store was asked by itself");
    assert!(b.kept_notice().is_some());
    turn(&mut b, true);
    assert!(b.kept_notice().is_none());
    wait(&mut b);
    b.remember("password", account, "invented-new");
    wait(&mut b);
    assert_eq!(store.get(&key).as_deref(), Some("invented-new"));
    assert!(noted(&b, &key) && NOTED.iter().all(|k| noted(&b, k)));
    // Off again, with the store working: all of it goes.
    turn(&mut b, false);
    assert!(store.names().is_empty() && b.ui.remembered_keys.is_empty() && b.kept_notice().is_none());
}

/// Entries that fail for their own sake hold nothing else back: one in the same try, more by the next.
#[test]
fn an_entry_that_always_fails_doesnt_keep_the_others() {
    let store = Store::default();
    let mut a = app(&store);
    store.0.lock().unwrap().bad = vec![NOTED[0]];
    turn(&mut a, false);
    assert_eq!(store.names(), [NOTED[0]]);
    assert_eq!(a.ui.remembered_keys, [NOTED[0]]);
    assert!(said(&a).starts_with("Some remembered sign-ins may still be"), "{}", said(&a));

    let store = Store::default();
    let mut a = app(&store);
    store.0.lock().unwrap().bad = vec![NOTED[0], NOTED[1]];
    turn(&mut a, false);
    assert_eq!(store.names(), NOTED, "given up at the second");
    turn(&mut a, false);
    assert_eq!(store.names(), [NOTED[0], NOTED[1]]);
}

/// What the store said of itself is over once it works.
#[test]
fn trouble_that_is_over_is_not_said_any_more() {
    let store = Store::default();
    let mut a = app(&store);
    a.secrets_trouble = Some(StoreTrouble::Locked);
    turn(&mut a, false);
    assert_eq!(a.secrets_trouble, None);

    a.execute("account.add", json!({"email": "kit@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap();
    a.secrets_trouble = Some(StoreTrouble::Locked);
    turn(&mut a, true);
    let started = Instant::now();
    while a.secrets_trouble.is_some() && started.elapsed() < Duration::from_secs(5) {
        a.secrets_tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(a.secrets_trouble, None);
}

#[test]
fn removing_all_data_deletes_what_was_kept_and_lists_what_a_locked_store_holds() {
    let store = Store::default();
    let mut a = app(&store);
    a.services.data_wipe = Some(Box::new(Host));
    store.breaks(Some(StoreTrouble::Locked));
    turn(&mut a, false);
    store.breaks(None);
    a.execute("ui.removeAllData", json!({})).unwrap();
    assert!(store.names().is_empty(), "{:?}", store.names());

    // Locked, by the call that waits and by hand: every noted name is listed, and no other.
    for by_hand in [false, true] {
        let store = Store::default();
        let mut a = app(&store);
        a.services.data_wipe = Some(Box::new(Host));
        a.ui.imported_keys = vec![imported_key()];
        store.breaks(Some(StoreTrouble::Locked));
        if by_hand {
            a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
            let started = Instant::now();
            while a.data_removal.is_some() && started.elapsed() < Duration::from_secs(10) {
                a.poll_data_removal();
                std::thread::sleep(Duration::from_millis(2));
            }
        } else {
            a.execute("ui.removeAllData", json!({})).unwrap();
        }
        let Some(Dialog::Report { lines, .. }) = &a.dialog else { panic!("no report") };
        let lines = lines.join("\n");
        assert!(NOTED.iter().all(|k| lines.contains(k)), "{lines}");
        assert_eq!(lines.matches("credential store: ").count(), NOTED.len() + 2, "{lines}");
        assert!(lines.contains("look for entries named MailCraft"), "{lines}");
        assert_eq!(store.prompted(), 1, "one prompt for the private key and the sign-ins together");
    }
}

/// An error about one entry alone: its name stays, though nothing comes back for it, and the
/// others go.
#[test]
fn an_entry_the_store_wont_delete_keeps_its_name_and_the_others_go() {
    let store = Store::default();
    let mut a = app(&store);
    store.0.lock().unwrap().refuses = Some(NOTED[1]);
    turn(&mut a, false);
    assert_eq!(a.ui.remembered_keys, [NOTED[1]]);
    assert_eq!(store.names(), [NOTED[1]]);
    assert!(said(&a).contains("may still be"), "{}", said(&a));
}

/// Trouble from before, with the store working by now, holds nothing back.
#[test]
fn a_working_store_loses_everything_at_once_and_is_left_alone_afterwards() {
    let store = Store::default();
    let mut a = app(&store);
    store.0.lock().unwrap().trouble = Some(StoreTrouble::Locked);
    turn(&mut a, false);
    assert!(store.names().is_empty() && a.ui.remembered_keys.is_empty());
    assert!(!said(&a).contains("still be"), "{}", said(&a));
    let mut b = next_start(&a, &store);
    store.0.lock().unwrap().threads.clear();
    for _ in 0..5 {
        b.secrets_tick();
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(store.0.lock().unwrap().threads.is_empty(), "asked with nothing noted");
}

#[test]
fn an_imported_private_key_a_locked_store_holds_stays_listed() {
    let store = Store::default();
    let mut a = app(&store);
    let (key, fingerprint) = (imported_key(), FINGERPRINT);
    store.set(&key.store_key, SECRET).unwrap();
    a.ui.imported_keys = vec![key.clone()];
    store.breaks(Some(StoreTrouble::Locked));
    a.run("ui.removePrivateKey", json!({"fingerprint": fingerprint, "confirmed": true})).unwrap();
    assert!(a.security.said.as_ref().is_some_and(|(ok, said)| !ok && said.contains("couldn't be removed")));
    assert_eq!(a.ui.imported_keys, std::slice::from_ref(&key));
    store.breaks(None);
    a.run("ui.removePrivateKey", json!({"fingerprint": fingerprint, "confirmed": true})).unwrap();
    assert!(a.ui.imported_keys.is_empty() && !store.names().iter().any(|k| k.starts_with("key:")));
}

/// An account's entry the store finds nothing of without showing it gone (KeePassXC, locked): the
/// name stays when the account is removed, as it does when remembering is turned off.
#[test]
fn removing_an_account_keeps_the_name_of_an_entry_not_shown_to_be_gone() {
    let store = Store::default();
    let mut a = app(&store);
    let account =
        a.execute("account.add", json!({"email": "kit@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    a.remember("password", account, SECRET);
    let key = MailApp::secret_key("password", a.session.mailbox.account(account).unwrap());
    store.0.lock().unwrap().refuses = Some(key.clone().leak());
    a.execute("account.remove", json!({"id": account})).unwrap();
    assert!(noted(&a, &key));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_button_beside_the_notice_removes_what_stayed() {
    use egui_kittest::kittest::Queryable as _;
    for theme in ["light", "dark"] {
        let store = Store::default();
        let mut a = app(&store);
        store.breaks(Some(StoreTrouble::Locked));
        turn(&mut a, false);
        a.session.driver.set_auto_sync(false);
        a.execute("ui.theme", json!({"value": theme})).unwrap();
        a.execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
        let mut w = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .with_size(egui::vec2(1280.0, 3000.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, a: &mut MailApp| {
                    a.logic(ui.ctx());
                    a.ui(ui);
                },
                a,
            );
        w.run_steps(4);
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            w.render().unwrap().save(std::path::Path::new(&dir).join(format!("kept-sign-ins-{theme}.png"))).unwrap();
        }
        store.breaks(None);
        assert!(w.query_by_label("Stop Tracking").is_some());
        w.get_by_label("Remove Sign-ins").click();
        w.run_steps(4);
        assert!(store.names().is_empty() && w.state().ui.remembered_keys.is_empty());
        assert!(w.query_by_label("Remove Sign-ins").is_none());
    }
}

/// A key whose entry can't be deleted can be taken off the list all the same, by the owner alone.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_key_that_cant_be_deleted_can_be_given_up() {
    use egui_kittest::kittest::Queryable as _;
    for state in [StoreState::Unreachable, StoreState::PartlyShut] {
        let store = Store::default();
        let mut a = app(&store);
        let key = imported_key();
        store.0.lock().unwrap().state = Some(state);
        store.0.lock().unwrap().hidden = vec![key.store_key.clone()];
        a.session.driver.set_auto_sync(false);
        a.ui.imported_keys = vec![key];
        a.execute("ui.removePrivateKey", json!({"fingerprint": FINGERPRINT})).unwrap();
        let mut w = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .with_size(egui::vec2(1280.0, 800.0))
            .build_ui_state(
                |ui, a: &mut MailApp| {
                    a.logic(ui.ctx());
                    a.ui(ui);
                },
                a,
            );
        w.run_steps(45);
        // (A double click on Remove isn't a yes to the question that takes its place.)
        let place = w.get_by_label("Remove").rect();
        for x in [place.left() + 2.0, place.center().x, place.right() - 2.0] {
            for _ in 0..2 {
                for pressed in [true, false] {
                    let (pos, button) = (egui::pos2(x, place.center().y), egui::PointerButton::Primary);
                    w.event(egui::Event::PointerMoved(pos));
                    w.event(egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE });
                    w.run_steps(1);
                }
                w.run_steps(3);
            }
            assert_eq!(w.state().ui.imported_keys.len(), 1, "given up by a double click");
            assert!(w.state().dialog.is_none(), "the second click was on Cancel");
            w.state_mut().execute("ui.removePrivateKey", json!({"fingerprint": FINGERPRINT})).unwrap();
            w.run_steps(45);
        }
        w.get_by_label("Remove").click();
        w.run_steps(4);
        assert_eq!(w.state().ui.imported_keys.len(), 1);
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            w.render().unwrap().save(std::path::Path::new(&dir).join("key-given-up.png")).unwrap();
        }
        let agent = json!({"fingerprint": FINGERPRINT, "confirmed": true, "stopTracking": true});
        assert!(w.state_mut().execute("ui.removePrivateKey", agent).is_err(), "a script never does");
        w.get_by_label("Stop Tracking").click();
        w.run_steps(4);
        assert!(w.state().ui.imported_keys.is_empty() && w.state().dialog.is_none());
        assert!(said(w.state()).contains("no longer keeps track of this key"), "{}", said(w.state()));
    }
}

/// What a thread forgetting calendar passwords found: the names that went go, and what may have
/// stayed is said.
#[test]
fn a_calendar_password_that_stays_is_said_and_the_others_names_go() {
    let store = Store::default();
    let mut a = app(&store);
    let (send, receive) = std::sync::mpsc::channel();
    send.send((vec![NOTED[1].to_string()], Some(StoreTrouble::Locked))).unwrap();
    a.dav_forgetting.push((receive, vec![NOTED[1].to_string(), NOTED[2].to_string()]));
    a.poll_dav_forgetting();
    assert_eq!(a.ui.remembered_keys, [NOTED[0], NOTED[2]]);
    assert!(said(&a).starts_with("What was remembered may still be"), "{}", said(&a));
}

/// An account that goes leaves nothing of it in memory, whatever the store says.
#[test]
fn a_removed_accounts_secrets_leave_memory_with_the_store_locked() {
    let store = Store::default();
    let mut a = app(&store);
    let (account, key) = add_kit(&mut a);
    a.remember("password", account, SECRET);
    assert!(a.secret_cache.contains_key(&key));
    store.breaks(Some(StoreTrouble::Locked));
    a.execute("account.remove", json!({"id": account})).unwrap();
    assert!(a.secret_cache.is_empty() && noted(&a, &key));
}

/// A slow service isn't called a missing one.
#[test]
fn a_store_that_doesnt_answer_isnt_called_missing() {
    assert!(crate::store_trouble_notice(StoreTrouble::Unavailable).starts_with("The system's credential store didn't answer"));
}

/// An entry of an account here that was never noted, and that the store refuses to delete, is in
/// the removal's report; a name that is only guessed isn't, whatever the store is like.
#[test]
fn removing_all_data_reports_an_entry_never_noted_that_is_there() {
    let report = |setup: &dyn Fn(&mut Inner, &'static str)| {
        let store = Store::default();
        let mut a = app(&store);
        a.services.data_wipe = Some(Box::new(Host));
        let (account, key) = add_kit(&mut a);
        a.remember("password", account, SECRET);
        a.ui.remembered_keys.clear();
        store.0.lock().unwrap().entries.retain(|k, _| *k == key);
        setup(&mut store.0.lock().unwrap(), key.clone().leak());
        a.execute("ui.removeAllData", json!({})).unwrap();
        let saved = a.ui.remembered_keys.clone();
        let lines = if let Some(Dialog::Report { lines, .. }) = &a.dialog { lines.join("\n") } else { String::new() };
        let named = lines.contains(&format!("credential store: {key}"));
        assert_eq!(saved, if named { vec![key] } else { Vec::new() }, "only the name of an entry that is there is saved");
        (named, lines.matches("credential store: ").count())
    };
    let (named, lines) = report(&|s, key| s.refuses = Some(key));
    assert!(named && lines <= 2, "{lines}");
    assert!(!report(&|s, _| s.entries.clear()).0);
    assert!(!report(&|s, _| s.state = Some(StoreState::Unreachable)).0);
    assert!(!report(&|s, key| (s.state, s.hidden) = (Some(StoreState::PartlyShut), vec![key.into()])).0);
    for trouble in [StoreTrouble::Unavailable, StoreTrouble::Locked] {
        assert!(!report(&|s, _| (s.broken, s.tells) = (Some(trouble), false)).0);
    }
}

/// An entry that was never noted, and that the store refuses to delete, is noted once it is found:
/// turning remembering off says so, and leaves a way to try again.
#[test]
fn turning_remembering_off_notes_an_entry_it_found_and_couldnt_delete() {
    let store = Store::default();
    let mut a = app(&store);
    let (account, key) = add_kit(&mut a);
    a.remember("password", account, SECRET);
    a.ui.remembered_keys.clear();
    store.0.lock().unwrap().entries.retain(|k, _| *k == key);
    store.0.lock().unwrap().refuses = Some(key.clone().leak());
    turn(&mut a, false);
    assert_eq!(a.ui.remembered_keys, vec![key]);
}

/// The marks of a read that was given up with its mailbox say nothing of the next one's.
#[test]
fn another_mailboxs_read_isnt_held_to_the_marks_of_the_one_before() {
    let store = Store::default();
    let mut a = app(&store);
    a.drop_secrets_if_replaced();
    let (_send, receive) = std::sync::mpsc::channel();
    a.secret_read = Some((a.session.openings(), receive));
    turn(&mut a, false);
    let mailbox = a.session.mailbox.clone();
    a.session.replace_mailbox(mailbox, None);
    a.drop_secrets_if_replaced();
    let (send, receive) = std::sync::mpsc::channel();
    a.secret_read = Some((a.session.openings(), receive));
    let answers = vec![(NOTED[2].to_string(), Some(SECRET.to_string()))];
    send.send(crate::secret_read::SecretRead { answers, moved: Vec::new(), migrated: false, trouble: None, ..Default::default() }).unwrap();
    a.poll_secret_read();
    assert!(a.secret_cache.contains_key(NOTED[2]) && noted(&a, NOTED[2]));
}

/// Names given up while the store is being read don't come back with the answer, guessed ones
/// included.
#[test]
fn a_read_under_way_brings_no_given_up_name_back() {
    let store = Store::default();
    let mut a = app(&store);
    let (_, key) = add_kit(&mut a);
    store.breaks(Some(StoreTrouble::Locked));
    let (send, receive) = std::sync::mpsc::channel();
    a.secret_read = Some((a.session.openings(), receive));
    turn(&mut a, false);
    a.run("ui.rememberSignIn", json!({"forgetNames": true})).unwrap();
    // A later removal that can't delete them either doesn't take that back.
    a.forget_entries(vec![NOTED[2].to_string(), key.clone()]);
    let answers = [NOTED[2], &key].map(|k| (k.to_string(), Some(SECRET.to_string()))).to_vec();
    send.send(crate::secret_read::SecretRead { answers, moved: Vec::new(), migrated: false, trouble: None, ..Default::default() }).unwrap();
    a.poll_secret_read();
    assert!(a.ui.remembered_keys.is_empty() && a.secret_cache.is_empty(), "{:?}", a.ui.remembered_keys);
}

/// Every calendar password of a batch is tried: two that fail don't cost the others their turn.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn two_calendar_passwords_that_fail_dont_keep_the_others() {
    let store = Store::default();
    let mut a = app(&store);
    let names = ["dav:1", "dav:2", "dav:3"];
    a.ui.remembered_keys = names.map(String::from).to_vec();
    store.0.lock().unwrap().entries = names.iter().map(|k| (k.to_string(), SECRET.to_string())).collect();
    store.0.lock().unwrap().bad = names[..2].to_vec();
    a.forget_dav_entries(names.map(String::from).to_vec());
    let started = Instant::now();
    while !a.dav_forgetting.is_empty() && started.elapsed() < Duration::from_secs(10) {
        a.poll_dav_forgetting();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(store.names(), names[..2]);
    assert_eq!(a.ui.remembered_keys, names[..2]);
}

/// The settings' parts that name more sign-ins are sealed with a key in the same store: one that is
/// shut is asked to open once, not again for that key, and the owner hears that names are unknown.
#[test]
fn a_shut_store_is_asked_once_for_the_sealed_names_too() {
    let store = Store::default();
    store.0.lock().unwrap().tells = true;
    store.breaks(Some(StoreTrouble::Locked));
    let keys = NOTED.map(String::from).to_vec();
    let entries = crate::data_removal::forget_in_store(Some(&store), Vec::new(), keys, &["00".into()], Default::default());
    assert!(entries.unread);
    let inner = store.0.lock().unwrap();
    assert_eq!((inner.searches, inner.prompts.as_slice()), (1, &[crate::private_settings::STORE_KEY.to_string()][..]));
}

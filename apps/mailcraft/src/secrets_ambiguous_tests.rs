// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A credential store that finds one entry twice: KDE's Secret Service (ksecretd) can answer a
//! search with the same item listed twice, and the store then calls the lookup ambiguous. A
//! sign-in kept there is still the one sign-in: read, written over and deleted as such. Fake store
//! only.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

use keyring_core::api::{CredentialApi, CredentialStoreApi};
use keyring_core::{Credential, CredentialStore, Entry, Error, Result, mock};
use mailcraft_host::SecretStore;

use super::os::{self, OsStore};

/// keyring's mock store, where an entry that is there is found twice, as ksecretd finds it.
#[derive(Debug)]
struct Twice(Arc<CredentialStore>);

#[derive(Debug)]
struct TwiceEntry {
    store: Arc<CredentialStore>,
    service: String,
    user: String,
}

impl TwiceEntry {
    fn one(&self) -> Result<Entry> {
        self.store.build(&self.service, &self.user, None)
    }

    /// Both of what a search finds, when the entry is there at all.
    fn found(&self) -> Result<Vec<Entry>> {
        self.one()?.get_secret()?;
        Ok(vec![self.one()?, self.one()?])
    }
}

impl CredentialApi for TwiceEntry {
    fn set_secret(&self, secret: &[u8]) -> Result<()> {
        // As the Secret Service store does: one item found is written over, none is made.
        match self.found() {
            Ok(found) => Err(Error::Ambiguous(found)),
            Err(Error::NoEntry) => self.one()?.set_secret(secret),
            Err(e) => Err(e),
        }
    }

    fn get_secret(&self) -> Result<Vec<u8>> {
        Err(Error::Ambiguous(self.found()?))
    }

    fn delete_credential(&self) -> Result<()> {
        Err(Error::Ambiguous(self.found()?))
    }

    fn get_credential(&self) -> Result<Option<Arc<Credential>>> {
        Err(Error::Ambiguous(self.found()?))
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        Some((self.service.clone(), self.user.clone()))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl CredentialStoreApi for Twice {
    fn vendor(&self) -> String {
        "twice".into()
    }

    fn id(&self) -> String {
        "twice".into()
    }

    fn build(&self, service: &str, user: &str, _: Option<&HashMap<&str, &str>>) -> Result<Entry> {
        let entry = TwiceEntry { store: self.0.clone(), service: service.into(), user: user.into() };
        Ok(Entry::new_with_credential(Arc::new(entry)))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn backend() -> (OsStore, Arc<CredentialStore>) {
    let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
    let twice: Arc<CredentialStore> = Arc::new(Twice(mock.clone()));
    (OsStore::with(Box::new(move || Ok(twice.clone()))), mock)
}

fn entry(mock: &Arc<CredentialStore>, name: &str) -> Entry {
    mock.build(os::SERVICE, name, None).unwrap()
}

/// A sign-in kept in two pieces, each found twice, is read back whole: the account syncs.
#[test]
fn a_secret_found_twice_is_read() {
    let (store, mock) = backend();
    let key = "refresh:ada@mailcraft.example";
    entry(&mock, &format!("{key}#n")).set_password("2").unwrap();
    entry(&mock, &format!("{key}#0")).set_password("first-").unwrap();
    entry(&mock, &format!("{key}#1")).set_password("second").unwrap();
    assert_eq!(store.get(key).as_deref(), Some("first-second"));
    assert_eq!(store.take_trouble(), None);
}

/// A new sign-in over one found twice is kept, and nothing of the longer one stays.
#[test]
fn a_secret_found_twice_is_written_over_and_deleted() {
    let (store, mock) = backend();
    let key = "refresh:ada@mailcraft.example";
    entry(&mock, &format!("{key}#n")).set_password("2").unwrap();
    entry(&mock, &format!("{key}#0")).set_password("old-").unwrap();
    entry(&mock, &format!("{key}#1")).set_password("token").unwrap();

    store.set(key, "new").unwrap();
    assert_eq!(store.get(key).as_deref(), Some("new"));
    assert!(matches!(entry(&mock, &format!("{key}#1")).get_password(), Err(Error::NoEntry)));

    store.delete(key);
    assert_eq!(store.get(key), None);
    for part in ["n", "0", "1"] {
        assert!(matches!(entry(&mock, &format!("{key}#{part}")).get_password(), Err(Error::NoEntry)));
    }
    assert_eq!(store.take_trouble(), None, "an item gone after its first listing is no trouble");
}

/// Entries found for one name that hold different things are no secret at all.
#[test]
fn entries_that_disagree_are_not_used() {
    let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
    let a = mock.build(os::SERVICE, "a", None).unwrap();
    let b = mock.build(os::SERVICE, "b", None).unwrap();
    a.set_password("one").unwrap();
    b.set_password("other").unwrap();
    assert_eq!(os::agreed(&[a, b]), Ok(None));
    let same = mock.build(os::SERVICE, "a", None).unwrap();
    assert_eq!(os::agreed(&[mock.build(os::SERVICE, "a", None).unwrap(), same]), Ok(Some("one".to_string())));
    assert_eq!(os::agreed(&[]), Ok(None));
}

/// One item of what a search found: an entry of the mock store, that may refuse as a locked
/// store does, or complain as ksecretd does when it is deleted after it went (#2622 review).
#[derive(Debug)]
struct Item {
    inner: Entry,
    locked_read: bool,
    locked_delete: bool,
    gone_complains: bool,
}

fn locked() -> Error {
    Error::NoStorageAccess(Box::new(std::io::Error::other("locked")))
}

impl CredentialApi for Item {
    fn set_secret(&self, secret: &[u8]) -> Result<()> {
        self.inner.set_secret(secret)
    }

    fn get_secret(&self) -> Result<Vec<u8>> {
        if self.locked_read { Err(locked()) } else { self.inner.get_secret() }
    }

    fn delete_credential(&self) -> Result<()> {
        if self.locked_delete {
            return Err(locked());
        }
        match self.inner.delete_credential() {
            Err(Error::NoEntry) if self.gone_complains => Err(Error::PlatformFailure(Box::new(std::io::Error::other("no such object")))),
            done => done,
        }
    }

    fn get_credential(&self) -> Result<Option<Arc<Credential>>> {
        Ok(None)
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        None
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// How one item of a listing behaves: the mock entry it is, and how it refuses.
#[derive(Clone, Debug, Default)]
struct Kind {
    name: String,
    locked_read: bool,
    locked_delete: bool,
    gone_complains: bool,
}

fn kind(name: &str) -> Kind {
    Kind { name: name.into(), ..Default::default() }
}

/// keyring's mock store, where a name with a listing is found as the items listed (while any of
/// them is there), and any other name as itself.
#[derive(Debug)]
struct Listed {
    mock: Arc<CredentialStore>,
    lists: HashMap<String, Vec<Kind>>,
}

#[derive(Debug)]
struct ListedEntry {
    mock: Arc<CredentialStore>,
    items: Vec<Kind>,
}

impl ListedEntry {
    fn found(&self) -> Result<Vec<Entry>> {
        let entry = |k: &Kind| self.mock.build(os::SERVICE, &k.name, None);
        if !self.items.iter().any(|k| entry(k).is_ok_and(|e| e.get_password().is_ok())) {
            return Err(Error::NoEntry);
        }
        self.items
            .iter()
            .map(|k| {
                let item = Item { inner: entry(k)?, locked_read: k.locked_read, locked_delete: k.locked_delete, gone_complains: k.gone_complains };
                Ok(Entry::new_with_credential(Arc::new(item)))
            })
            .collect()
    }
}

impl CredentialApi for ListedEntry {
    fn set_secret(&self, _: &[u8]) -> Result<()> {
        Err(Error::Ambiguous(self.found()?))
    }

    fn get_secret(&self) -> Result<Vec<u8>> {
        Err(Error::Ambiguous(self.found()?))
    }

    fn delete_credential(&self) -> Result<()> {
        Err(Error::Ambiguous(self.found()?))
    }

    fn get_credential(&self) -> Result<Option<Arc<Credential>>> {
        Err(Error::Ambiguous(self.found()?))
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        None
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl CredentialStoreApi for Listed {
    fn vendor(&self) -> String {
        "listed".into()
    }

    fn id(&self) -> String {
        "listed".into()
    }

    fn build(&self, service: &str, user: &str, modifiers: Option<&HashMap<&str, &str>>) -> Result<Entry> {
        match self.lists.get(user) {
            Some(items) => Ok(Entry::new_with_credential(Arc::new(ListedEntry { mock: self.mock.clone(), items: items.clone() }))),
            None => self.mock.build(service, user, modifiers),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn listed(lists: &[(&str, Vec<Kind>)]) -> (OsStore, Arc<CredentialStore>) {
    let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
    let lists = lists.iter().map(|(name, items)| (name.to_string(), items.clone())).collect();
    let store: Arc<CredentialStore> = Arc::new(Listed { mock: mock.clone(), lists });
    (OsStore::with(Box::new(move || Ok(store.clone()))), mock)
}

const KEY: &str = "refresh:ada@mailcraft.example";

/// A duplicate the store won't read (locked) is the store's trouble, and the owner is told, as
/// for an entry found once.
#[test]
fn a_duplicate_the_store_wont_read_is_told() {
    let n = format!("{KEY}#n");
    let (store, mock) = listed(&[(&n, vec![Kind { locked_read: true, ..kind(&n) }, kind(&n)])]);
    entry(&mock, &n).set_password("1").unwrap();
    entry(&mock, &format!("{KEY}#0")).set_password("token").unwrap();
    assert_eq!(store.get(KEY), None);
    assert_eq!(store.take_trouble(), Some(mailcraft_host::StoreTrouble::Locked));
    // Whoever would make a new one hears that it isn't known, not that there is none.
    assert!(SecretStore::read(&store, KEY).is_err());
}

/// Pieces of a failed write (no count), found twice and holding different things, are still
/// swept away when the sign-in is let go of.
#[test]
fn duplicates_that_disagree_are_swept_away() {
    let zero = format!("{KEY}#0");
    let (store, mock) = listed(&[(&zero, vec![kind("zero-a"), kind("zero-b")])]);
    entry(&mock, "zero-a").set_password("one").unwrap();
    entry(&mock, "zero-b").set_password("other").unwrap();
    store.delete(KEY);
    for name in ["zero-a", "zero-b"] {
        assert!(matches!(entry(&mock, name).get_password(), Err(Error::NoEntry)), "{name} is left");
    }
    assert_eq!(store.take_trouble(), None);
}

/// A duplicate that couldn't be deleted leaves the sign-in readable: the owner is told.
#[test]
fn a_duplicate_left_behind_is_told() {
    let zero = format!("{KEY}#0");
    let (store, mock) = listed(&[(&zero, vec![kind("zero-a"), Kind { locked_delete: true, ..kind("zero-b") }])]);
    entry(&mock, &format!("{KEY}#n")).set_password("1").unwrap();
    entry(&mock, "zero-a").set_password("token").unwrap();
    entry(&mock, "zero-b").set_password("token").unwrap();
    assert!(store.remove(KEY).is_err(), "said to be gone");
    assert!(entry(&mock, "zero-b").get_password().is_ok(), "the locked one stays");
    assert_eq!(store.take_trouble(), Some(mailcraft_host::StoreTrouble::Locked));
}

/// One item listed twice, as ksecretd lists it: deleting it the second time complains, but it is
/// gone, and that is no trouble to tell.
#[test]
fn one_item_listed_twice_is_deleted_without_a_false_alarm() {
    let zero = format!("{KEY}#0");
    let twice = Kind { gone_complains: true, ..kind("zero") };
    let (store, mock) = listed(&[(&zero, vec![twice.clone(), twice])]);
    entry(&mock, &format!("{KEY}#n")).set_password("1").unwrap();
    entry(&mock, "zero").set_password("token").unwrap();
    assert_eq!(store.remove(KEY), Ok(()));
    assert!(matches!(entry(&mock, "zero").get_password(), Err(Error::NoEntry)));
    assert_eq!(store.take_trouble(), None);
}

/// An entry that is there but can't be told is not "nothing kept": whoever asks must not make a new
/// one in its place (the settings' key, which what is sealed with it still needs).
#[test]
fn an_entry_that_cant_be_read_is_not_nothing() {
    let zero = format!("{KEY}#0");
    let (store, mock) = listed(&[(&zero, vec![kind("zero-a"), kind("zero-b")])]);
    assert_eq!(SecretStore::read(&store, KEY), Ok(None), "nothing there yet");
    entry(&mock, &format!("{KEY}#n")).set_password("1").unwrap();
    entry(&mock, "zero-a").set_password("one").unwrap();
    entry(&mock, "zero-b").set_password("other").unwrap();
    assert!(SecretStore::read(&store, KEY).is_err());
    entry(&mock, "zero-b").set_password("one").unwrap();
    assert_eq!(SecretStore::read(&store, KEY), Ok(Some("one".into())));
}

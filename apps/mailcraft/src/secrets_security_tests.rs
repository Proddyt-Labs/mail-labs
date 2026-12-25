// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The OS credential-store backend must wipe fragmented, interrupted refresh writes without
//! touching another account and without echoing credential material in errors. Fake store only.

use std::sync::Arc;

use keyring_core::{CredentialStore, Error, mock};
use mailcraft_host::SecretStore;

use super::os::{self, OsStore};

fn backend() -> (OsStore, Arc<CredentialStore>) {
    let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
    let own = mock.clone();
    (OsStore::with(Box::new(move || Ok(own.clone()))), mock)
}

fn entry(mock: &Arc<CredentialStore>, name: &str) -> keyring_core::Entry {
    mock.build(os::SERVICE, name, None).unwrap()
}

#[test]
fn orphan_pieces_without_completion_marker_are_erased_on_account_cleanup() {
    let (store, mock) = backend();
    let first = "refresh:one@example.org";
    let other = "refresh:two@example.org";
    entry(&mock, &format!("{first}#0")).set_password("partial-token-0").unwrap();
    entry(&mock, &format!("{first}#1")).set_password("partial-token-1").unwrap();
    store.set(other, "other-account-valid-token").unwrap();
    assert!(store.get(first).is_none(), "an incomplete credential is never readable");

    store.delete(first);
    for part in ["0", "1", "n"] {
        assert!(matches!(entry(&mock, &format!("{first}#{part}")).get_password(), Err(Error::NoEntry)));
    }
    assert_eq!(store.get(other).as_deref(), Some("other-account-valid-token"));
}

#[test]
fn underestimated_marker_cannot_leave_an_orphan_part_after_removal() {
    let (store, mock) = backend();
    let first = "refresh:one@example.org";
    entry(&mock, &format!("{first}#n")).set_password("1").unwrap();
    entry(&mock, &format!("{first}#0")).set_password("first").unwrap();
    entry(&mock, &format!("{first}#1")).set_password("stray-secret-part").unwrap();
    store.delete(first);
    for part in ["0", "1", "n"] {
        assert!(matches!(entry(&mock, &format!("{first}#{part}")).get_password(), Err(Error::NoEntry)));
    }
}

#[test]
fn writing_an_empty_secret_deletes_the_old_secret_instead_of_leaving_a_bad_marker() {
    let (store, mock) = backend();
    let key = "refresh:one@example.org";
    store.set(key, "previously-remembered").unwrap();
    assert_eq!(store.get(key).as_deref(), Some("previously-remembered"));
    store.set(key, "").unwrap();
    assert!(store.get(key).is_none());
    for part in ["0", "n"] {
        assert!(matches!(entry(&mock, &format!("{key}#{part}")).get_password(), Err(Error::NoEntry)));
    }
}

#[test]
fn credential_backend_error_must_never_echo_a_private_token() {
    let secret = "audit-refresh-secret-in-platform-error".to_string();
    let attempted = secret.clone();
    let backend = OsStore::with(Box::new(move || Err(Error::PlatformFailure(Box::new(std::io::Error::other(attempted.clone()))))));
    let error = backend.set("refresh:one@example.org", &secret).unwrap_err();
    assert!(!format!("{error:?}").contains(&secret));
    let error = error.to_string();
    assert!(!error.contains(&secret));
    assert!(error.contains("credential store"));
}

/// A locked store is asked once for an entry that is to go, not once for each piece (each could
/// prompt the owner again), and the entry isn't said to be gone; unlocked, it goes (#3186).
#[test]
fn a_locked_store_is_asked_once_and_never_says_an_entry_is_gone() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
    let (locked, asked) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicUsize::new(0)));
    let store = {
        let (mock, locked, asked) = (mock.clone(), locked.clone(), asked.clone());
        OsStore::with(Box::new(move || {
            asked.fetch_add(1, Ordering::SeqCst);
            if locked.load(Ordering::SeqCst) { Err(Error::NoStorageAccess(Box::new(std::io::Error::other("dismissed")))) } else { Ok(mock.clone()) }
        }))
    };
    let key = "password:one@example.org";
    entry(&mock, &format!("{key}#n")).set_password("1").unwrap();
    entry(&mock, &format!("{key}#0")).set_password("invented").unwrap();
    assert!(store.remove(key).is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(store.take_trouble(), Some(mailcraft_host::StoreTrouble::Locked));
    locked.store(false, Ordering::SeqCst);
    assert_eq!(store.remove(key), Ok(()));
    assert!(matches!(entry(&mock, &format!("{key}#0")).get_password(), Err(Error::NoEntry)));
    assert_eq!(store.remove(key), Ok(()), "nothing kept is gone too");
    assert_eq!(store.take_trouble(), None);
}

/// Counts the questions put to keyring's mock store: each entry built is asked about once.
#[derive(Debug)]
struct Counting(Arc<CredentialStore>, Arc<std::sync::atomic::AtomicUsize>);

impl keyring_core::api::CredentialStoreApi for Counting {
    fn vendor(&self) -> String {
        "counting".into()
    }
    fn id(&self) -> String {
        "counting".into()
    }
    fn build(
        &self,
        service: &str,
        user: &str,
        modifiers: Option<&std::collections::HashMap<&str, &str>>,
    ) -> keyring_core::Result<keyring_core::Entry> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.0.build(service, user, modifiers)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Looking up a name nothing is found under is one search: all a store that is shut is asked,
/// since each may open a dialog (#3186).
#[test]
fn a_name_not_found_is_one_search() {
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store: Arc<CredentialStore> = Arc::new(Counting(mock::Store::new().unwrap(), asked.clone()));
    let store = OsStore::with(Box::new(move || Ok(store.clone())));
    assert_eq!(store.get("password:one@example.org"), None);
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// Whether anything was there is told apart, for a store of which only a part is open (#3186).
#[test]
fn an_entry_deleted_is_told_from_nothing_found() {
    let (store, mock) = backend();
    let key = "password:one@example.org";
    assert_eq!(store.remove_found(key), Ok(false));
    store.set(key, "invented").unwrap();
    assert_eq!(store.remove_found(key), Ok(true));
    assert_eq!(store.remove_found(key), Ok(false));
    // Pieces of a write that was never finished are something too.
    entry(&mock, &format!("{key}#0")).set_password("invented").unwrap();
    assert_eq!(store.remove_found(key), Ok(true));
}

#[test]
fn what_can_be_seen_of_the_collections() {
    use mailcraft_host::StoreState;
    let seen =
        |paths: &[&str]| os::seen(paths.iter().map(|p| format!("/org/freedesktop/secrets/collection/{p}")).collect(), |p| p.contains("locked"));
    assert_eq!(seen(&["login", "other"]), StoreState::Open);
    assert_eq!(seen(&["login", "locked"]), StoreState::PartlyShut);
    assert_eq!(seen(&["locked1", "locked2"]), StoreState::Shut);
    assert_eq!(seen(&[]), StoreState::Shut, "no database open");
    assert_eq!(seen(&["session", "locked"]), StoreState::Shut, "the session's own holds nothing of ours");
}

/// A service that doesn't answer is given up in time, however it hangs.
#[test]
fn a_store_that_never_answers_is_not_waited_for() {
    use std::time::Duration;
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let started = std::time::Instant::now();
    let state = os::within(Duration::from_millis(20), move || {
        let _ = held.recv();
        mailcraft_host::StoreState::Open
    });
    assert_eq!(state, mailcraft_host::StoreState::Unreachable);
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(hold);
    assert_eq!(os::within(Duration::from_secs(5), || mailcraft_host::StoreState::Shut), mailcraft_host::StoreState::Shut);
}

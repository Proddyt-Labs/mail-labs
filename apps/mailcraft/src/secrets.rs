// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The operating system's credential store: Windows Credential Manager, the macOS keychain, and
//! on Linux and FreeBSD the desktop's Secret Service (GNOME Keyring, KWallet…) over D-Bus.
//!
//! A password or a refresh token the owner asks to be remembered is kept here, encrypted by the
//! system for this user, and nowhere else: never in the mailbox file, the settings or a log.
//! When the store can't be used (no Secret Service is running, or it stays locked), nothing is
//! remembered between runs, as on systems without a store, and the window is told why
//! ([`SecretStore::take_trouble`]) so that it can say so once.

use mailcraft_host::SecretStore;

/// The store on systems that have one.
pub fn store() -> Option<std::sync::Arc<dyn SecretStore>> {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
    {
        Some(std::sync::Arc::new(os::OsStore::default()))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// Windows keeps at most 2560 bytes per credential (1280 UTF-16 units), and a refresh token can
/// be longer, so a secret is kept in pieces: `<key>#n` holds how many, `<key>#0`… hold them.
/// (The same on every system, so that what is kept looks alike everywhere.)
#[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd", test)), allow(dead_code))]
const PIECE: usize = 1000;
/// More pieces than any secret needs; a count beyond it is damage, not a secret.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd", test)), allow(dead_code))]
const MAX_PIECES: usize = 16;

/// `secret` cut at character boundaries into pieces of at most [`PIECE`] characters.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd", test)), allow(dead_code))]
fn pieces(secret: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = secret.chars().collect();
    let pieces: Vec<String> = chars.chunks(PIECE).map(|c| c.iter().collect()).collect();
    (pieces.len() <= MAX_PIECES).then_some(pieces)
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
mod os {
    use std::sync::{Arc, Mutex};

    use keyring_core::{CredentialStore, Entry, Error};
    use mailcraft_host::{SecretError, SecretStore, StoreState, StoreTrouble};

    use super::{MAX_PIECES, pieces};

    /// What the entries are filed under in the system's store. Together with the entry's name
    /// (`<key>#n`, `<key>#0`…) it is how an entry is found again, so it never changes: on Windows
    /// the credential is `<key>#0.MailCraft`, in the macOS keychain a generic password whose
    /// service is `MailCraft` and account `<key>#0`, and in the Secret Service an item whose
    /// `service` and `username` attributes are the two. (keyring 3, which 0.4 used, filed them
    /// alike; the attributes it added in the Secret Service are not searched on.)
    pub(super) const SERVICE: &str = "MailCraft";

    /// Opens the system's store.
    type Connect = Box<dyn Fn() -> keyring_core::Result<Arc<CredentialStore>> + Send + Sync>;

    /// The system's own store.
    fn connect() -> keyring_core::Result<Arc<CredentialStore>> {
        #[cfg(target_os = "windows")]
        let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new()?;
        #[cfg(target_os = "macos")]
        let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()?;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let store: Arc<CredentialStore> = zbus_secret_service_keyring_store::Store::new()?;
        Ok(store)
    }

    /// What can be seen of the store now, asked without a prompt.
    type State = Box<dyn Fn() -> StoreState + Send + Sync>;

    /// What can be seen of the Secret Service: a service may leave what is locked out of a search
    /// (KeePassXC answers with success and no items), so finding nothing has to be told apart (#3186).
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn secret_service_state() -> StoreState {
        use zbus::{OwnedObjectPath, Proxy, block_on, connection, proxy};
        /// Longest all of it may take, connecting included.
        const WAIT: std::time::Duration = std::time::Duration::from_secs(2);
        const BUS_NAME: &str = "org.freedesktop.secrets";
        let ask = || -> zbus::Result<StoreState> {
            let bus = block_on(connection::Builder::session().method_timeout(WAIT).build())?;
            let at = |path: OwnedObjectPath, interface: &'static str| -> zbus::Result<Proxy<'_>> {
                block_on(
                    proxy::Builder::new(&bus)
                        .destination(BUS_NAME)
                        .path(path)
                        .interface(interface)
                        .cache_properties(proxy::CacheProperties::No)
                        .build(),
                )
            };
            let root = OwnedObjectPath::try_from("/org/freedesktop/secrets")?;
            let collections: Vec<OwnedObjectPath> = block_on(at(root, "org.freedesktop.Secret.Service")?.get_property("Collections"))?;
            let paths = collections.iter().map(|path| path.as_str().to_string()).collect();
            Ok(seen(paths, |path| {
                let locked = || block_on(at(OwnedObjectPath::try_from(path)?, "org.freedesktop.Secret.Collection")?.get_property("Locked"));
                locked().unwrap_or(true)
            }))
        };
        within(WAIT, move || ask().unwrap_or(StoreState::Unreachable))
    }

    /// What `ask` says, on a thread of its own; a store that doesn't answer in `wait` is not reached.
    #[cfg(any(target_os = "linux", target_os = "freebsd", test))]
    pub(super) fn within(wait: std::time::Duration, ask: impl FnOnce() -> StoreState + Send + 'static) -> StoreState {
        let (send, answer) = std::sync::mpsc::channel();
        // (Without a thread the sender is dropped, and nothing is waited for.)
        let _ = std::thread::Builder::new().name("secret-state".into()).spawn(move || send.send(ask()));
        answer.recv_timeout(wait).unwrap_or(StoreState::Unreachable)
    }

    /// What can be seen of these collections, by whether each is locked. None is shut: KeePassXC
    /// with its database closed.
    #[cfg(any(target_os = "linux", target_os = "freebsd", test))]
    pub(super) fn seen(mut collections: Vec<String>, locked: impl Fn(&str) -> bool) -> StoreState {
        // (GNOME Keyring's own for the session is in memory, always open, and nothing of ours is
        // in it. Known by its path alone: another service's collection of that name is left out
        // too, and its being locked isn't seen.)
        collections.retain(|path| !path.ends_with("/collection/session"));
        let shut = collections.iter().filter(|path| locked(path)).count();
        match shut {
            _ if shut == collections.len() => StoreState::Shut,
            0 => StoreState::Open,
            _ => StoreState::PartlyShut,
        }
    }

    /// Whether an error says the store itself can't be used, and how, rather than that nothing is
    /// kept under a key or that one entry is unreadable. Decided from the error's kind alone,
    /// never from its text.
    pub(super) fn trouble(e: &Error) -> Option<StoreTrouble> {
        match e {
            // No store answered: on Linux no Secret Service on the session bus, or no session bus.
            Error::PlatformFailure(_) | Error::NoDefaultStore => Some(StoreTrouble::Unavailable),
            // The store is there but locked, and unlocking it was dismissed or refused.
            Error::NoStorageAccess(_) => Some(StoreTrouble::Locked),
            _ => None,
        }
    }

    /// What a lookup that found more than one entry holds, when they all hold the same.
    ///
    /// KDE's Secret Service (ksecretd) can answer a search with one item twice, under the same
    /// path; the store then calls it ambiguous, and a sign-in that is kept would read as none: the
    /// account left out of every Send/Receive without a word. Entries that agree are one secret;
    /// ones that don't are none, as before, and the log says so (never what they hold). One the
    /// store couldn't read for its own sake (locked, or not reached) is that store's trouble, and
    /// is handed back, to be told as any other (#2622 review).
    pub(super) fn agreed(found: &[Entry]) -> Result<Option<String>, StoreTrouble> {
        let held: Vec<_> = found.iter().map(Entry::get_password).collect();
        if let Some(t) = held.iter().find_map(|got| got.as_ref().err().and_then(trouble)) {
            return Err(t);
        }
        let mut held = held.into_iter();
        let Some(Ok(first)) = held.next() else { return Ok(None) };
        if held.all(|other| other.is_ok_and(|other| other == first)) {
            log::debug!("credential store: one entry found {} times; they agree", found.len());
            Ok(Some(first))
        } else {
            log::warn!("credential store: one entry found {} times, and they don't agree: not used", found.len());
            Ok(None)
        }
    }

    pub struct OsStore {
        /// Why the store couldn't be used the last time, until the window takes it.
        trouble: Mutex<Option<StoreTrouble>>,
        /// The store once opened: not before it is first needed, and opened again after it
        /// couldn't be reached (a Secret Service started, or started again, after the window).
        store: Mutex<Option<Arc<CredentialStore>>>,
        connect: Connect,
        state: State,
    }

    impl Default for OsStore {
        fn default() -> Self {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            let state: State = Box::new(secret_service_state);
            // (Windows and macOS say so themselves, with an error.)
            #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
            let state: State = Box::new(|| StoreState::Open);
            Self::with_state(Box::new(connect), state)
        }
    }

    impl OsStore {
        /// A store that opens what `connect` gives, a mock that is never shut.
        #[cfg(test)]
        pub(super) fn with(connect: Connect) -> Self {
            Self::with_state(connect, Box::new(|| StoreState::Open))
        }

        /// A store that opens what `connect` gives, and of which `state` says what can be seen.
        pub(super) fn with_state(connect: Connect, state: State) -> Self {
            Self { trouble: Mutex::new(None), store: Mutex::new(None), connect, state }
        }

        /// Remember why the store couldn't be used, when that is what `e` says.
        pub(super) fn note(&self, e: &Error) {
            if let Some(t) = trouble(e) {
                self.note_trouble(t);
            }
        }

        /// Remember that the store couldn't be used, and why.
        fn note_trouble(&self, t: StoreTrouble) {
            if let Ok(mut kept) = self.trouble.lock() {
                *kept = Some(t);
            }
            // Unreachable: open it again next time rather than keep a connection that is gone.
            if t == StoreTrouble::Unavailable
                && let Ok(mut store) = self.store.lock()
            {
                *store = None;
            }
        }

        fn store(&self) -> keyring_core::Result<Arc<CredentialStore>> {
            let mut kept = self.store.lock().map_err(|_| Error::NoDefaultStore)?;
            if let Some(store) = kept.as_ref() {
                return Ok(store.clone());
            }
            let store = (self.connect)()?;
            *kept = Some(store.clone());
            Ok(store)
        }

        fn build(&self, key: &str, part: &str) -> keyring_core::Result<Entry> {
            self.store()?.build(SERVICE, &format!("{key}#{part}"), None)
        }

        /// What the store gave, nothing when it has nothing usable, or its trouble (noted).
        fn told<T>(&self, got: keyring_core::Result<T>) -> Result<Option<T>, StoreTrouble> {
            got.map(Some).or_else(|e| {
                self.note(&e);
                trouble(&e).map_or(Ok(None), Err)
            })
        }

        fn entry(&self, key: &str, part: &str) -> Result<Option<Entry>, StoreTrouble> {
            self.told(self.build(key, part))
        }

        fn piece(&self, key: &str, part: &str) -> Result<Option<String>, StoreTrouble> {
            let Some(entry) = self.entry(key, part)? else { return Ok(None) };
            match entry.get_password() {
                Err(Error::Ambiguous(found)) => agreed(&found).inspect_err(|t| self.note_trouble(*t)),
                got => self.told(got),
            }
        }

        /// Whether anything is kept under `<key>#<part>` at all, readable or not: entries found
        /// more than once that don't agree, or one that can't be decoded, are still there to be
        /// swept away (#2622 review). One the store can't be asked about is its trouble.
        fn present(&self, key: &str, part: &str) -> Result<bool, StoreTrouble> {
            let Some(entry) = self.entry(key, part)? else { return Ok(false) };
            match entry.get_password() {
                Err(Error::Ambiguous(_)) => Ok(true),
                Err(Error::NoEntry) => Ok(false),
                // (Nothing given and no trouble: there, but not to be decoded.)
                got => self.told(got).map(|_| true),
            }
        }

        /// Keep `secret` under `<key>#<part>`; where the store finds the entry more than once,
        /// in each of them.
        fn write(&self, key: &str, part: &str, secret: &str) -> keyring_core::Result<()> {
            match self.build(key, part)?.set_password(secret) {
                Err(Error::Ambiguous(found)) => found.iter().try_for_each(|e| e.set_password(secret)),
                done => done,
            }
        }

        fn count(&self, key: &str) -> Result<Option<usize>, StoreTrouble> {
            Ok(self.piece(key, "n")?.and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=MAX_PIECES).contains(n)))
        }

        /// The secret under `key`, put together; nothing when a piece isn't there or can't be read.
        fn whole(&self, key: &str) -> Result<Option<String>, StoreTrouble> {
            let Some(count) = self.count(key)? else { return Ok(None) };
            let mut secret = String::new();
            for i in 0..count {
                let Some(piece) = self.piece(key, &i.to_string())? else { return Ok(None) };
                secret.push_str(&piece);
            }
            Ok(Some(secret))
        }

        /// Delete all that is kept under `key`: whether anything was, or nothing when some of it
        /// couldn't be. The first time the store can't be used is the last it is asked: every
        /// question could prompt again (#3186).
        fn sweep(&self, key: &str) -> Result<Option<bool>, StoreTrouble> {
            // A failed older write may have stored #0, #1... without ever committing #n.
            // A damaged or stale #n can also underestimate the parts. Probe #0 or the
            // first uncounted piece, then sweep the bounded number of parts only if needed.
            // An ordinary missing entry costs one extra lookup, not sixteen round-trips.
            let pieces = match self.count(key)? {
                Some(n) if n < MAX_PIECES && self.present(key, &n.to_string())? => MAX_PIECES,
                Some(n) => n,
                None if self.present(key, "0")? || self.present(key, "n")? => MAX_PIECES,
                None => 0,
            };
            let (mut gone, mut found) = (true, false);
            for part in (0..pieces).map(|i| i.to_string()).chain(["n".to_string()]) {
                let Some(e) = self.entry(key, &part)? else { continue };
                // Nothing kept under the key is what deleting wants anyway; an entry the
                // store finds more than once goes in each place it is found.
                match e.delete_credential() {
                    Err(Error::Ambiguous(items)) => {
                        found = true;
                        // (One item listed twice is gone after the first: the second's
                        // complaint says nothing about the store. So a complaint counts only
                        // while something is still kept under the name: then a sign-in the
                        // owner let go of is still readable, and they are told, #2622 review.)
                        let done: Vec<_> = items.iter().map(Entry::delete_credential).collect();
                        if done.iter().any(Result::is_err) && self.present(key, &part)? {
                            if let Some(t) = done.iter().find_map(|d| d.as_ref().err().and_then(trouble)) {
                                self.note_trouble(t);
                                return Err(t);
                            }
                            log::warn!("credential store: an entry found {} times couldn't all be deleted", items.len());
                            gone = false;
                        }
                    }
                    Err(Error::NoEntry) => {}
                    // (An error that isn't the store's trouble still leaves the entry there.)
                    done => {
                        found = true;
                        gone &= self.told(done)?.is_some();
                    }
                }
            }
            Ok(gone.then_some(found))
        }
    }

    impl SecretStore for OsStore {
        fn get(&self, key: &str) -> Option<String> {
            self.whole(key).ok().flatten()
        }

        /// (An entry that is there and can't be read, such as one found twice that doesn't agree, is
        /// no "nothing there": whoever would then make a new one must not take its place.)
        fn read(&self, key: &str) -> Result<Option<String>, SecretError> {
            // (The first trouble is the last question, and is noted.)
            let read = || -> Result<_, StoreTrouble> {
                match self.whole(key)? {
                    None if self.present(key, "n")? || self.present(key, "0")? => Ok(Err(SecretError::Refused)),
                    got => Ok(Ok(got)),
                }
            };
            read().unwrap_or(Err(SecretError::Refused))
        }

        fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
            // Platform errors may echo the attempted secret, so never return their words.
            let refused = |e: Error| {
                self.note(&e);
                SecretError::Refused
            };
            if secret.is_empty() {
                self.delete(key);
                return Ok(());
            }
            let pieces = pieces(secret).ok_or(SecretError::TooLong)?;
            self.delete(key);
            for (i, piece) in pieces.iter().enumerate() {
                if let Err(e) = self.write(key, &i.to_string(), piece) {
                    // The count marker is deliberately written last. Clean up even an
                    // incomplete write so an account removal cannot leave token fragments.
                    self.delete(key);
                    return Err(refused(e));
                }
            }
            if let Err(e) = self.write(key, "n", &pieces.len().to_string()) {
                self.delete(key);
                return Err(refused(e));
            }
            Ok(())
        }

        fn delete(&self, key: &str) {
            // (What went wrong is noted.)
            let _ = self.sweep(key);
        }

        fn remove(&self, key: &str) -> Result<(), SecretError> {
            self.remove_found(key).map(|_| ())
        }

        fn remove_found(&self, key: &str) -> Result<bool, SecretError> {
            self.sweep(key).ok().flatten().ok_or(SecretError::Refused)
        }

        fn state(&self) -> StoreState {
            (self.state)()
        }

        fn take_trouble(&self) -> Option<StoreTrouble> {
            self.trouble.lock().ok()?.take()
        }
    }
}

#[cfg(test)]
#[path = "secrets_security_tests.rs"]
mod security_tests;

#[cfg(test)]
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
#[path = "secrets_ambiguous_tests.rs"]
mod ambiguous_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_secret_is_cut_at_character_boundaries_and_goes_back_together() {
        let secret: String = "töken-ñ".chars().cycle().take(PIECE * 2 + 7).collect();
        let cut = pieces(&secret).unwrap();
        assert_eq!(cut.len(), 3);
        assert!(cut.iter().all(|p| p.chars().count() <= PIECE));
        assert_eq!(cut.concat(), secret);
        assert_eq!(pieces("short").unwrap(), ["short"]);
        assert_eq!(pieces("").unwrap().len(), 0);
        // Longer than any secret: refused rather than filling the store.
        assert!(pieces(&"x".repeat(PIECE * MAX_PIECES + 1)).is_none());
    }

    /// What each of the store's complaints means for the owner, without a store to complain:
    /// only a store that can't be reached or stays locked is trouble worth telling.
    #[test]
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
    fn only_a_store_that_cant_be_used_is_trouble() {
        use mailcraft_ui_egui::StoreTrouble;
        use os::trouble;
        let boxed = |s: &str| -> Box<dyn std::error::Error + Send + Sync> { Box::new(std::io::Error::other(s.to_string())) };
        // As the Secret Service answers when none is running, and when the owner won't unlock it.
        let none_running = keyring_core::Error::PlatformFailure(boxed("org.freedesktop.DBus.Error.ServiceUnknown"));
        assert_eq!(trouble(&none_running), Some(StoreTrouble::Unavailable));
        assert_eq!(trouble(&keyring_core::Error::NoStorageAccess(boxed("prompt dismissed"))), Some(StoreTrouble::Locked));
        // Nothing kept, or one damaged entry: the store works, and there is nothing to say.
        assert_eq!(trouble(&keyring_core::Error::NoEntry), None);
        assert_eq!(trouble(&keyring_core::Error::BadEncoding(vec![0xff])), None);
        assert_eq!(trouble(&keyring_core::Error::TooLong("password".into(), 10)), None);
        assert_eq!(trouble(&keyring_core::Error::Invalid("user".into(), "empty".into())), None);
        assert_eq!(trouble(&keyring_core::Error::Ambiguous(Vec::new())), None);
    }

    /// The store remembers the last trouble until it is taken, and then has nothing to say.
    #[test]
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
    fn trouble_is_taken_once() {
        use mailcraft_ui_egui::StoreTrouble;
        let store = os::OsStore::default();
        assert_eq!(store.take_trouble(), None);
        let locked = keyring_core::Error::NoStorageAccess(Box::new(std::io::Error::other("locked")));
        store.note(&locked);
        // An entry that isn't there says nothing about the store, and leaves the trouble as it was.
        store.note(&keyring_core::Error::NoEntry);
        assert_eq!(store.take_trouble(), Some(StoreTrouble::Locked));
        assert_eq!(store.take_trouble(), None);
    }

    /// What is kept is filed exactly as 0.4 (keyring 3) filed it, service `MailCraft` and entries
    /// `<key>#n`, `<key>#0`…, so that what an earlier version remembered is found: in keyring's
    /// mock store, never the system's.
    #[test]
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
    fn entries_keep_the_names_earlier_versions_gave_them() {
        use std::sync::Arc;

        use keyring_core::{CredentialStore, mock};
        let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
        let store = {
            let mock = mock.clone();
            os::OsStore::with(Box::new(move || Ok(mock.clone())))
        };
        let entry = |user: &str| mock.build("MailCraft", user, None).unwrap();
        assert_eq!(os::SERVICE, "MailCraft");

        // Kept by an earlier version, in two pieces: found and put back together.
        let key = "refresh:old@mailcraft.example";
        entry(&format!("{key}#n")).set_password("2").unwrap();
        entry(&format!("{key}#0")).set_password("first-").unwrap();
        entry(&format!("{key}#1")).set_password("second").unwrap();
        assert_eq!(store.get(key).as_deref(), Some("first-second"));

        // Kept now: under the same names, and nothing left of the longer one before it.
        store.set(key, "new").unwrap();
        assert_eq!(entry(&format!("{key}#n")).get_password().unwrap(), "1");
        assert_eq!(entry(&format!("{key}#0")).get_password().unwrap(), "new");
        assert!(matches!(entry(&format!("{key}#1")).get_password(), Err(keyring_core::Error::NoEntry)));
        assert_eq!(store.get(key).as_deref(), Some("new"));

        // Nothing kept under a key is nothing remembered, not trouble.
        assert_eq!(store.get("password:nobody@mailcraft.example"), None);
        store.delete(key);
        assert_eq!(store.get(key), None);
        assert_eq!(store.take_trouble(), None);
    }

    /// A store that couldn't be reached is tried again the next time, so that a Secret Service
    /// started after the window is used without starting the window again.
    #[test]
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
    fn a_store_that_couldnt_be_reached_is_tried_again() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use keyring_core::{CredentialStore, Error, mock};
        use mailcraft_ui_egui::StoreTrouble;
        let mock: Arc<CredentialStore> = mock::Store::new().unwrap();
        let tries = Arc::new(AtomicUsize::new(0));
        let store = {
            let (mock, tries) = (mock.clone(), tries.clone());
            os::OsStore::with(Box::new(move || {
                if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(Error::PlatformFailure(Box::new(std::io::Error::other("ServiceUnknown"))))
                } else {
                    Ok(mock.clone())
                }
            }))
        };
        assert_eq!(store.get("password:a@mailcraft.example"), None);
        assert_eq!(store.take_trouble(), Some(StoreTrouble::Unavailable));
        store.set("password:a@mailcraft.example", "secret").unwrap();
        assert_eq!(store.get("password:a@mailcraft.example").as_deref(), Some("secret"));
        assert_eq!(tries.load(Ordering::SeqCst), 2, "opened once more, then kept");
        assert_eq!(store.take_trouble(), None);
    }

    /// Against the real store of the machine running the test, with a made-up key that is removed
    /// again. Run it by name: `cargo test -p mailcraft -- --ignored the_systems_store`. On Linux it
    /// needs a Secret Service running and unlocked (GNOME Keyring, KWallet); without one, the
    /// store's trouble says so.
    #[test]
    #[ignore = "writes to (and cleans up in) this user's credential store"]
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", target_os = "freebsd"))]
    fn the_systems_store_keeps_a_long_secret_and_lets_it_go() {
        let store = store().unwrap();
        let key = "refresh:store-test@mailcraft.example";
        // Longer than one Windows credential holds, like a real refresh token.
        let secret: String = "0.AXoA-made_up.token~".chars().cycle().take(3_300).collect();
        store.delete(key);
        assert_eq!(store.get(key), None);
        assert_eq!(store.take_trouble(), None, "the store can't be used here");
        store.set(key, &secret).unwrap();
        assert_eq!(store.get(key).as_deref(), Some(secret.as_str()));
        // A shorter one over it leaves nothing of the longer one behind.
        store.set(key, "short").unwrap();
        assert_eq!(store.get(key).as_deref(), Some("short"));
        store.delete(key);
        assert_eq!(store.get(key), None);
        store.delete(key);
        assert_eq!(store.take_trouble(), None);
    }
}

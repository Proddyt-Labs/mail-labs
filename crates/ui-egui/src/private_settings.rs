// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The part of the settings that names people and places, encrypted in the settings file (D1).
//!
//! `ui.json` has the senders whose pictures are downloaded, the mailbox files opened lately, what
//! was searched for, the owner's own words. A host that keeps the settings in a file asks for this
//! ([`MailApp::seal_settings`]); that part is then one field, [`crate::UiState::sealed`], sealed with
//! AES-256-GCM under a random key the system's credential store keeps, and its plain fields are
//! empty in the file. In memory, and in what `prefs` answers, nothing changes.
//!
//! - **The store may be locked**, and asking it then waits for the owner: a thread asks
//!   (`secret_read.rs` says why), and only when there is something to seal or to open. Until it has
//!   answered the file's sealed field is written back as it is, with what was added meanwhile beside
//!   it: nothing is lost, and the next answer brings the two together.
//! - **Asked once, not at every start.** An owner who leaves the store locked when it is asked, with
//!   nothing sealed yet, isn't asked again while it is ([`crate::UiState::settings_key_declined`]):
//!   the settings are sealed at the first start that finds it open. What is sealed already can't be
//!   read without the key, so then it is asked for; and so it is for one who has MailCraft remember
//!   sign-ins, which are read from the same store.
//! - **No store, or one that fails**: the settings are kept as they always were, in plain text. The
//!   owner's settings aren't dropped for the want of a store.
//! - **A store that hasn't got the key of what is sealed** (another desktop's keyring with the same
//!   home folder, settings brought back before the keychain was): a new key is made, and what the
//!   old one sealed is kept as it is beside the new ([`crate::UiState::sealed_aside`]), tried again
//!   at each start and joined once its key is there. The owner is told when it is set aside.
//! - The key is no sign-in: it is made whether or not sign-ins are remembered, and goes with
//!   MailCraft's data (File › Info).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc;

use mailcraft_model::Id;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{ConfirmedMailbox, MailApp, SecretStore, StoreState, UiState, own_keys, signature_files};

/// The name of the key in the credential store.
pub(crate) const STORE_KEY: &str = "settings-key";

/// What a sealed field may hold at most, in bytes of the file.
const MAX_SEALED: usize = 32 << 20;

/// How many sealed parts whose key isn't here are kept: one for each credential store the settings
/// were used with. Beyond that the oldest goes.
const MAX_ASIDE: usize = 8;

const KEY: usize = 32;
type Key = Zeroizing<[u8; KEY]>;

/// The settings that are sealed. Each is a field of [`UiState`] or of the engine's preferences.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Private {
    picture_senders: Vec<String>,
    picture_domains: Vec<String>,
    recent: Vec<String>,
    remembered_keys: Vec<String>,
    old_names_ended: Vec<String>,
    confirmed_mailboxes: Vec<ConfirmedMailbox>,
    imported_keys: Vec<own_keys::ImportedKey>,
    custom_dictionary: Vec<String>,
    collapsed_calendar_groups: Vec<String>,
    signature_files: HashMap<String, signature_files::Setting>,
    task_account_address: String,
    people_account_address: String,
    recent_searches: Vec<String>,
    collapsed_groups: BTreeMap<Id, BTreeSet<String>>,
    collapsed_before_kinds: BTreeMap<Id, BTreeSet<String>>,
}

impl Private {
    /// Take them out of `ui`, which has none of them afterwards.
    fn take(ui: &mut UiState) -> Private {
        use std::mem::take;
        Private {
            picture_senders: take(&mut ui.picture_senders),
            picture_domains: take(&mut ui.picture_domains),
            recent: take(&mut ui.recent),
            remembered_keys: take(&mut ui.remembered_keys),
            old_names_ended: take(&mut ui.old_names_ended),
            confirmed_mailboxes: take(&mut ui.confirmed_mailboxes),
            imported_keys: take(&mut ui.imported_keys),
            custom_dictionary: take(&mut ui.custom_dictionary),
            collapsed_calendar_groups: take(&mut ui.collapsed_calendar_groups),
            signature_files: take(&mut ui.signature_files),
            task_account_address: take(&mut ui.task_account_address),
            people_account_address: take(&mut ui.people_account_address),
            recent_searches: take(&mut ui.options.recent_searches),
            collapsed_groups: take(&mut ui.options.collapsed_groups),
            collapsed_before_kinds: take(&mut ui.options.collapsed_before_kinds),
        }
    }

    /// Put them into `ui`, beside what this run added there before they could be read: what the
    /// run has is newer, and stays where the two differ.
    fn give(self, ui: &mut UiState) {
        /// The kept ones, then the new.
        fn join<T: PartialEq>(new: &mut Vec<T>, kept: Vec<T>, same: impl Fn(&T, &T) -> bool) {
            let mut all: Vec<T> = kept.into_iter().filter(|k| !new.iter().any(|n| same(n, k))).collect();
            all.append(new);
            *new = all;
        }
        /// The new ones, then the kept: what was used last comes first.
        fn after<T: PartialEq>(new: &mut Vec<T>, kept: Vec<T>) {
            for k in kept {
                if !new.contains(&k) {
                    new.push(k);
                }
            }
        }
        fn sets(new: &mut BTreeMap<Id, BTreeSet<String>>, kept: BTreeMap<Id, BTreeSet<String>>) {
            for (id, groups) in kept {
                new.entry(id).or_default().extend(groups);
            }
        }
        join(&mut ui.picture_senders, self.picture_senders, |a, b| a.eq_ignore_ascii_case(b));
        join(&mut ui.picture_domains, self.picture_domains, |a, b| a.eq_ignore_ascii_case(b));
        join(&mut ui.remembered_keys, self.remembered_keys, |a, b| a == b);
        join(&mut ui.old_names_ended, self.old_names_ended, |a, b| a == b);
        join(&mut ui.confirmed_mailboxes, self.confirmed_mailboxes, |a, b| a.path == b.path);
        join(&mut ui.imported_keys, self.imported_keys, |a, b| a.store_key == b.store_key);
        join(&mut ui.custom_dictionary, self.custom_dictionary, |a, b| a == b);
        join(&mut ui.collapsed_calendar_groups, self.collapsed_calendar_groups, |a, b| a == b);
        after(&mut ui.recent, self.recent);
        after(&mut ui.options.recent_searches, self.recent_searches);
        for (name, setting) in self.signature_files {
            ui.signature_files.entry(name).or_insert(setting);
        }
        for (new, kept) in [(&mut ui.task_account_address, self.task_account_address), (&mut ui.people_account_address, self.people_account_address)]
        {
            if new.is_empty() {
                *new = kept;
            }
        }
        sets(&mut ui.options.collapsed_groups, self.collapsed_groups);
        sets(&mut ui.options.collapsed_before_kinds, self.collapsed_before_kinds);
    }

    fn is_empty(&self) -> bool {
        *self == Private::default()
    }
}

/// What the store came to.
#[derive(Default)]
pub(crate) struct Answer {
    key: Option<Key>,
    /// It is locked still.
    shut: bool,
}

/// Where the key is.
#[derive(Default)]
pub(crate) enum Seal {
    /// Not asked for: nothing to seal yet, or a host that keeps no settings file.
    #[default]
    Unasked,
    Asked(mpsc::Receiver<Answer>),
    Open(Key),
    /// No store, or it didn't give the key nor take a new one: plain text for this run, and
    /// whatever was sealed is left as it is.
    Without,
}

/// The key `text` says, when it is one of ours.
fn key_of(text: String) -> Option<Key> {
    let text = Zeroizing::new(text);
    from_hex(text.trim()).and_then(|bytes| <[u8; KEY]>::try_from(bytes.as_slice()).ok()).map(Zeroizing::new)
}

/// The key in `store`, made when there is none; nothing when the store is of no use. `sealed`: there
/// are parts that a key was made for.
fn key_from(store: &dyn SecretStore, sealed: bool) -> Option<Key> {
    match store.read(STORE_KEY) {
        // One that isn't ours is not written over: what it sealed may still be wanted.
        Ok(Some(text)) => return key_of(text),
        Ok(None) => {}
        Err(_) => return None,
    }
    // (A store that can't tell "nothing there" from "couldn't look" says the trouble afterwards.
    // It is left to be told to the owner by whoever reads their sign-ins.)
    if store.take_trouble().is_some() {
        return None;
    }
    // (Nor does one that is shut always say so, or that the key may be in a part of it that is: a new
    // one would take the place of what the sealed parts need.)
    match store.state() {
        StoreState::Open => {}
        StoreState::PartlyShut if !sealed => {}
        StoreState::PartlyShut | StoreState::Shut | StoreState::Unreachable => return None,
    }
    // (Open now, but it may have been unlocked since it was read: what it said then was said shut.)
    match store.read(STORE_KEY) {
        Ok(Some(text)) => return key_of(text),
        Ok(None) => {}
        Err(_) => return None,
    }
    if store.take_trouble().is_some() {
        return None;
    }
    let key = cipher::random_key()?;
    let text = Zeroizing::new(to_hex(&*key));
    store.set(STORE_KEY, &text).ok()?;
    // Used only when the store gives it back.
    (store.read(STORE_KEY).ok()??.trim() == text.as_str()).then_some(key)
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn from_hex(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    if text.len() > MAX_SEALED || !text.len().is_multiple_of(2) {
        return None;
    }
    let digit = |b: u8| char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    pairs.iter().map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?)).collect::<Option<Vec<u8>>>().map(Zeroizing::new)
}

/// `private` sealed: a nonce, the ciphertext and its tag, in hexadecimal.
/// The beginning of the sealed part `sealed`: its nonce, which no two have in common.
fn mark_of(sealed: &str) -> String {
    sealed.chars().take(24).collect()
}

fn seal(key: &Key, private: &Private) -> Option<String> {
    let text = Zeroizing::new(serde_json::to_vec(private).ok()?);
    cipher::seal(key, &text).map(|sealed| to_hex(&sealed)).filter(|sealed| sealed.len() <= MAX_SEALED)
}

fn open(key: &Key, sealed: &str) -> Option<Private> {
    let text = cipher::open(key, &from_hex(sealed)?)?;
    serde_json::from_slice(&text).ok()
}

/// The entries of the credential store that sealed parts name.
#[derive(Default)]
pub(crate) struct Named {
    pub(crate) imported: Vec<own_keys::ImportedKey>,
    pub(crate) keys: Vec<String>,
    /// A part couldn't be opened: what it names isn't known.
    pub(crate) unread: bool,
}

/// What `sealed` names in `store`, for the removal of the data: by the key that is there, and none
/// is made. (It may wait for the owner to unlock the store.)
pub(crate) fn named_in(store: Option<&dyn SecretStore>, sealed: &[String]) -> Named {
    let mut named = Named::default();
    if sealed.is_empty() {
        return named;
    }
    let key = store.and_then(|store| store.read(STORE_KEY).ok().flatten()).and_then(key_of);
    for text in sealed {
        match key.as_ref().and_then(|key| open(key, text)) {
            Some(private) => {
                named.imported.extend(private.imported_keys.into_iter().filter(|k| own_keys::is_store_name(&k.store_key)));
                named.keys.extend(private.remembered_keys);
            }
            None => named.unread = true,
        }
    }
    named
}

#[cfg(not(target_arch = "wasm32"))]
mod cipher {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
    use ring::rand::{SecureRandom as _, SystemRandom};
    use zeroize::Zeroizing;

    use super::{KEY, Key};

    /// Goes with everything sealed: this use of the key and no other.
    const LABEL: &[u8] = b"MailCraft settings 1";

    pub(super) fn random_key() -> Option<Key> {
        let mut key = Zeroizing::new([0u8; KEY]);
        SystemRandom::new().fill(&mut *key).ok()?;
        Some(key)
    }

    fn with(key: &Key) -> Option<LessSafeKey> {
        Some(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &**key).ok()?))
    }

    /// (A random nonce each time: the settings are written some thousands of times, and a key
    /// is good for billions.)
    pub(super) fn seal(key: &Key, text: &[u8]) -> Option<Vec<u8>> {
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).ok()?;
        let mut body = text.to_vec();
        with(key)?.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(LABEL), &mut body).ok()?;
        let mut out = nonce.to_vec();
        out.append(&mut body);
        Some(out)
    }

    pub(super) fn open(key: &Key, sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let (nonce, body) = sealed.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut body = Zeroizing::new(body.to_vec());
        let len = with(key)?.open_in_place(nonce, Aad::from(LABEL), &mut body).ok()?.len();
        body.truncate(len);
        Some(body)
    }
}

/// The browser has no credential store to keep a key in, and its host asks for no sealing.
#[cfg(target_arch = "wasm32")]
mod cipher {
    use zeroize::Zeroizing;

    use super::Key;

    pub(super) fn random_key() -> Option<Key> {
        None
    }
    pub(super) fn seal(_: &Key, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
    pub(super) fn open(_: &Key, _: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        None
    }
}

impl MailApp {
    /// Once a frame: ask for the key when there is something to seal or to open, and take in the
    /// answer.
    pub(crate) fn private_settings_tick(&mut self) {
        // (A removal under way reads what is sealed by the key itself, and then takes the key out.)
        if self.data_removal.is_some() {
            return;
        }
        if let Seal::Asked(answer) = &self.settings_seal {
            let Answer { key, shut } = match answer.try_recv() {
                Ok(answer) => answer,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Answer::default(),
            };
            self.ui.settings_key_declined = key.is_none() && (shut || self.ui.settings_key_declined);
            self.settings_seal = Seal::Without;
            if self.data_removed {
                // The settings are gone, and a key made meanwhile goes too.
                if let (Some(_), Some(store)) = (key, &self.services.secrets) {
                    store.delete(STORE_KEY);
                }
            } else if let Some(key) = key {
                self.settings_opened(key);
            } else {
                log::warn!("the settings' key isn't to be had from the credential store: they are kept as they are");
            }
            return;
        }
        if !self.seal_settings || !matches!(self.settings_seal, Seal::Unasked) || self.data_removed || self.is_opening() {
            return;
        }
        if self.ui.sealed.is_empty() && self.ui.sealed_aside.is_empty() && Private::take(&mut self.prefs()).is_empty() {
            return;
        }
        let Some(store) = self.services.secrets.clone() else {
            self.settings_seal = Seal::Without;
            return;
        };
        let sealed = self.has_sealed_settings();
        let may_ask = sealed || self.ui.remember_sign_in || !self.ui.settings_key_declined;
        let (send, answer) = mpsc::channel();
        let wake = self.ctx.clone();
        let asked = std::thread::Builder::new().name("settings-key".into()).spawn(move || {
            // (Looking at its state asks nobody anything.)
            let key = if may_ask || store.state() != StoreState::Shut { key_from(&*store, sealed) } else { None };
            let shut = key.is_none() && store.state() == StoreState::Shut;
            let _ = send.send(Answer { key, shut });
            if let Some(ctx) = wake {
                ctx.request_repaint();
            }
        });
        self.settings_seal = if asked.is_ok() { Seal::Asked(answer) } else { Seal::Without };
    }

    /// The key is here: what was sealed goes back among the settings, and from now on they are
    /// written sealed.
    fn settings_opened(&mut self, key: Key) {
        let newly = !self.ui.sealed.is_empty();
        let mut aside = Vec::new();
        let mut unwanted = Vec::new();
        for (n, sealed) in self.take_sealed().into_iter().enumerate() {
            match open(&key, &sealed) {
                Some(mut private) => {
                    if self.ui.forget_sign_ins_in.contains(&mark_of(&sealed)) {
                        unwanted.append(&mut private.remembered_keys);
                    }
                    self.ui.options = self.session.prefs.clone();
                    private.give(&mut self.ui);
                    self.private_settings_back();
                }
                // Another key's, or damaged, which can't be told apart: kept, not thrown away.
                None => {
                    if newly && n == 0 {
                        log::warn!("a part of the settings couldn't be decrypted with the key in the credential store: it is kept aside");
                        self.status(tl!(
                            "Some of your settings (such as remembered senders and recent files) can't be read: their key isn't in this computer's credential store. MailCraft keeps them, and they come back when the key does."
                        ));
                    }
                    aside.push(sealed);
                }
            }
        }
        if aside.len() > MAX_ASIDE {
            log::warn!("more parts of the settings than are kept couldn't be decrypted: the oldest go");
            aside.truncate(MAX_ASIDE);
        }
        // Remembering was turned off while the names of what was remembered couldn't be read: that goes
        // with the parts that had them. (What was remembered since, with it on again, is wanted.)
        let marks: Vec<String> = aside.iter().map(|sealed| mark_of(sealed)).collect();
        self.ui.forget_sign_ins_in.retain(|mark| marks.contains(mark));
        self.ui.sealed_aside = aside;
        self.settings_seal = Seal::Open(key);
        unwanted.retain(|key| !self.ui.remembered_keys.contains(key));
        if !unwanted.is_empty() && self.services.secrets.is_some() {
            // (What the owner asked for when they turned it off, once. Noted while they go: those that
            // stay are for the button in File › Options, and never tried again by themselves.)
            self.ui.remembered_keys.extend(unwanted.iter().cloned());
            self.forget_entries(unwanted);
        }
    }

    /// Remembering was just turned off: the sign-ins that only sealed parts of the settings name go
    /// once those can be read, which is tried now if it wasn't possible at the start.
    pub(crate) fn forget_sealed_sign_ins(&mut self) {
        if self.ui.sealed.is_empty() && self.ui.sealed_aside.is_empty() {
            return;
        }
        let parts = std::iter::once(&self.ui.sealed).chain(&self.ui.sealed_aside).filter(|sealed| !sealed.is_empty());
        self.ui.forget_sign_ins_in = parts.map(|sealed| mark_of(sealed)).collect();
        if matches!(self.settings_seal, Seal::Without) {
            self.settings_seal = Seal::Unasked;
        }
        self.status(tl!(
            "Part of the settings can't be read yet, so sign-ins remembered for other mailboxes may still be in the credential store. MailCraft removes them once it can read which they are."
        ));
    }

    /// Whether a part of the settings is sealed and not open.
    pub(crate) fn has_sealed_settings(&self) -> bool {
        !self.ui.sealed.is_empty() || !self.ui.sealed_aside.is_empty()
    }

    /// Whether it may still be opened by the key that was asked for.
    pub(crate) fn settings_awaited(&self) -> bool {
        self.has_sealed_settings() && matches!(self.settings_seal, Seal::Asked(_))
    }

    /// Every sealed part that isn't open, the latest first, taken out of the settings.
    pub(crate) fn take_sealed(&mut self) -> Vec<String> {
        let latest = std::mem::take(&mut self.ui.sealed);
        let aside = std::mem::take(&mut self.ui.sealed_aside);
        std::iter::once(latest).chain(aside).filter(|sealed| !sealed.is_empty()).collect()
    }

    /// The preferences as the settings file has them: [`MailApp::prefs`], with what names people and
    /// places sealed once there is a key for it.
    pub fn prefs_to_keep(&self) -> UiState {
        let mut ui = self.prefs();
        if let Seal::Open(key) = &self.settings_seal {
            let mut open = ui.clone();
            let private = Private::take(&mut open);
            if private.is_empty() {
                return open;
            }
            if let Some(sealed) = seal(key, &private) {
                open.sealed = sealed;
                return open;
            }
            log::warn!("a part of the settings couldn't be encrypted");
            ui.sealed.clear();
        }
        ui
    }

    /// Whether the settings are written sealed now: a file written before that is written again.
    pub fn settings_sealed(&self) -> bool {
        matches!(self.settings_seal, Seal::Open(_))
    }

    /// The name of the settings' key in the credential store, when this window has used it: for
    /// the removal of the data.
    pub(crate) fn settings_key_to_forget(&self) -> Option<String> {
        (self.settings_sealed() || !self.ui.sealed.is_empty() || !self.ui.sealed_aside.is_empty()).then(|| STORE_KEY.to_string())
    }
}

#[cfg(test)]
#[path = "private_settings_tests.rs"]
mod tests;

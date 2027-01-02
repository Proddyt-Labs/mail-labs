// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mailbox kept in the browser's storage, and whether a save may write it. Kept apart from
//! `web.rs` so that it is tested on the host.
//!
//! What holds, whatever happens:
//! - **I1** Nothing is written until the stored text has been read and taken as a mailbox
//!   ([`open_stored`]). Once it couldn't be (or the storage couldn't be read), nothing writes it
//!   in this page until the owner chooses to replace it (`ui.replaceStoredMailbox`), and a
//!   storage that couldn't be read isn't replaced at all (nothing is known of what it holds).
//!   Every replace names what it writes over (the fingerprint of the copy downloaded first, or
//!   nothing stored), and writes nothing when that isn't what is stored.
//! - **I2** A save never replaces a mailbox anything else stored since this page read or wrote
//!   it: another tab, or one still running an older version of the page. One tab at a time keeps
//!   the mailbox (the browser's Web Locks, where it has them: `web.rs`); a tab without the lock,
//!   or one still waiting to hear whether it has it, writes and replaces nothing
//!   ([`Keeper::elsewhere`], [`Keeper::granted`]); a tab that hears of another's save is behind
//!   when what is stored really changed ([`Keeper::heard`]); and what is stored is compared with
//!   what this page last saw there before each write. A tab that is behind writes nothing, then
//!   or later, until the owner reloads the page or chooses to replace it.
//! - **I3** A mailbox stored by an older version opens and saves as it always did (nothing is
//!   stored beside it, but for I6); a look around (`?sample`, `?empty`) never writes; a storage that
//!   refuses a write (full) is said as before, leaves the stored mailbox as it was (what I6 keeps
//!   beside it can only have turned to holding it back), and the next save tries again.
//! - **I4** Nothing here panics.
//! - **I5** Once the owner removed MailCraft's data ([`wipe`]), nothing of it is left in the storage
//!   and this page writes none again, neither the mailbox nor the settings; nor does another tab that
//!   was open ([`Keeper::heard`], [`settings_gone`]).
//! - **I6** A mailbox the window holds back until the owner confirms its servers (one opened from
//!   a file) is never trusted because it was stored here. While one is stored, [`UNCONFIRMED_KEY`]
//!   is there beside it, and a start of the page that finds it, or can't tell, holds the window
//!   back again ([`Opened::Mailbox`]). It is put there before such a mailbox is written, and taken
//!   away only after one that isn't held back was. It says nothing of which text it was put there
//!   for: whatever stops between two writes (a full storage, a page that ends, another tab), what
//!   is stored is held back; at worst the owner's own mailbox is, until this window saves it or,
//!   after a new start, its servers are confirmed.
//!
//! The mailbox is one key, written in one go, so a page that opens while another saves reads the
//! old text or the new one, whole.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

/// Where the mailbox lives in the browser's storage.
pub const MAILBOX_KEY: &str = "mailcraft.mailbox.v1";
/// Where the interface settings live there.
pub const UI_KEY: &str = "mailcraft.ui.v1";
/// What every key of MailCraft's begins with, those of older versions too.
const OURS: &str = "mailcraft.";

/// There, whatever it holds, while the stored mailbox is held back until its servers are
/// confirmed (I6).
pub const UNCONFIRMED_KEY: &str = "mailcraft.mailbox.v1.unconfirmed";

/// The browser's storage, as the keeper uses it. An error is what to tell the owner.
pub trait Store {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn remove(&self, key: &str) -> Result<(), String>;
    /// Every key there is, of whoever's.
    fn keys(&self) -> Result<Vec<String>, String>;
}

/// What a removal of everything came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Wiped {
    pub removed: usize,
    /// The keys still there, and why.
    pub failed: Vec<(String, String)>,
}

/// Remove every key of MailCraft's (I5), and look again that each is gone. The keeper writes nothing
/// from here on, whatever comes of it; keys of other programs on the same address are left. What
/// holds the mailbox back goes after it, and stays while it does (I6).
pub fn wipe(keeper: &mut Keeper, store: &impl Store) -> Wiped {
    keeper.mode = Mode::Removed;
    let mut wiped = Wiped::default();
    let ours = |keys: Vec<String>| keys.into_iter().filter(|key| key.starts_with(OURS)).collect::<Vec<_>>();
    let mut keys = match store.keys() {
        Ok(keys) => ours(keys),
        // (What is there isn't known: the ones this version writes, at least.)
        Err(_) => vec![MAILBOX_KEY.to_string(), UI_KEY.to_string(), UNCONFIRMED_KEY.to_string()],
    };
    keys.sort_by_key(|key| key == UNCONFIRMED_KEY);
    for key in keys {
        if key == UNCONFIRMED_KEY && store.get(MAILBOX_KEY) != Ok(None) {
            wiped.failed.push((key, "it stays while the mailbox does".to_string()));
            continue;
        }
        match store.remove(&key).and_then(|()| store.get(&key)) {
            Ok(None) => wiped.removed += 1,
            Ok(Some(_)) => wiped.failed.push((key, "it is still there".to_string())),
            Err(why) => wiped.failed.push((key, why)),
        }
    }
    wiped
}

/// Whether what another tab did to `key` (`None`: the whole storage was cleared), now `value`, is the
/// owner having removed MailCraft's data there: this one keeps no settings from then on either (I5).
pub fn settings_gone(key: Option<&str>, value: Option<&str>) -> bool {
    key.is_none_or(|key| key == UI_KEY) && value.is_none()
}

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    /// `?sample`, `?empty`: never writes.
    LookAround,
    /// Read (its fingerprint, `None` for nothing stored), not yet taken as a mailbox.
    Read(Option<u64>),
    /// What is stored couldn't be taken as a mailbox (its fingerprint), or the storage couldn't be
    /// read (`None`) (I1).
    Held(Option<u64>),
    /// Saves go to storage while what is there is still what this page last saw.
    Kept(Option<u64>),
    /// Another tab saved since (I2).
    Behind,
    /// The owner removed MailCraft's data: never writes again (I5).
    Removed,
}

/// Where the page stands with the stored mailbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing is ever written: a look around.
    LookAround,
    /// Saves go there.
    Kept,
    /// What is stored couldn't be taken as a mailbox, or isn't yet (I1).
    Held,
    /// The storage couldn't be read: nothing is known of what it holds (I1).
    Unreadable,
    /// Another tab saved there since this page read it (I2).
    Behind,
    /// Another tab keeps it (I2): nothing is written or replaced from here meanwhile.
    Elsewhere,
    /// The page doesn't know yet whether another tab keeps it (I2): nothing is written or
    /// replaced from here until the browser says.
    Waiting,
}

/// Why a save wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum Unkept {
    LookAround,
    Held,
    Behind,
    /// A replace of a storage that couldn't be read.
    Unreadable,
    /// Another tab keeps the mailbox.
    Elsewhere,
    /// It isn't known yet whether another tab keeps the mailbox.
    Waiting,
    /// A replace while the page keeps the mailbox as usual: there is nothing to replace.
    NothingToReplace,
    /// What is stored isn't what the replace was told it writes over.
    Changed,
    /// The storage refused, in its words.
    Failed(String),
}

/// What the browser said when the page asked for the lock the tab that keeps the mailbox holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lease {
    /// This tab holds it for as long as it is open.
    Granted,
    /// Another tab holds it.
    Elsewhere,
    /// No Web Locks here, or the browser refused the request: the compare before each save
    /// guards alone.
    Unsupported,
    /// No answer yet: the page opens, and writes nothing until the answer comes.
    Waiting,
}

/// Whether another tab keeps the mailbox, as far as this one knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    /// No: this one holds the lock, or the browser has none.
    Ours,
    Elsewhere,
    /// Not known yet.
    Waiting,
}

#[derive(Debug)]
pub struct Keeper {
    mode: Mode,
    hold: Hold,
}

/// What stands for a stored text when comparing.
// lean: a 64-bit fingerprint (a different text with the same one is one in 2^64); compare the
// texts themselves if that is ever not enough.
pub fn fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Whether what is stored is held back until its servers are confirmed (I6): so too when that
/// can't be read.
fn held_back(store: &impl Store) -> bool {
    store.get(UNCONFIRMED_KEY) != Ok(None)
}

fn hold_back(store: &impl Store) -> Result<(), String> {
    store.set(UNCONFIRMED_KEY, "1")
}

/// What the page found kept in the browser.
#[derive(Debug, PartialEq, Eq)]
pub enum Opened<M> {
    /// A mailbox: saves go there from now on. `held_back`: it was stored while the window held it
    /// back until its servers were confirmed, so this window holds it back too (I6).
    Mailbox { mailbox: M, held_back: bool },
    /// Nothing stored: the first save goes there.
    Nothing,
    /// Left as it is (I1): why, and whether its text was seen (`false`: the storage itself
    /// couldn't be read).
    Held { why: String, original: bool },
}

/// Read what is stored, and take it as a mailbox with `read` (I1): the keeper, and what was
/// found. Every start of the page goes through here.
pub fn open_stored<M>(store: &impl Store, read: impl FnOnce(&str) -> Result<M, String>) -> (Keeper, Opened<M>) {
    // (Looked at before the text and after it: another tab may store one or the other between.)
    let before = held_back(store);
    let (mut keeper, stored) = Keeper::open(store, false);
    let opened = match stored {
        Ok(Some(text)) => match read(&text) {
            Ok(mailbox) => {
                keeper.readable();
                Opened::Mailbox { mailbox, held_back: before || held_back(store) }
            }
            Err(why) => {
                keeper.unreadable();
                Opened::Held { why, original: true }
            }
        },
        Ok(None) => {
            keeper.readable();
            Opened::Nothing
        }
        Err(why) => Opened::Held { why, original: false },
    };
    (keeper, opened)
}

/// The fingerprint of what is stored now (`None`: nothing).
fn stored_now(store: &impl Store) -> Result<Option<u64>, String> {
    Ok(store.get(MAILBOX_KEY)?.as_deref().map(fingerprint))
}

impl Keeper {
    /// Before anything is read nothing is written.
    pub fn held() -> Keeper {
        Keeper { mode: Mode::Held(None), hold: Hold::Ours }
    }

    /// Read what is stored: the keeper, still holding it until [`Keeper::readable`], and the
    /// mailbox's text (`None`: nothing stored), or why the storage couldn't be read.
    pub fn open(store: &impl Store, look_around: bool) -> (Keeper, Result<Option<String>, String>) {
        if look_around {
            return (Keeper { mode: Mode::LookAround, hold: Hold::Ours }, Ok(None));
        }
        match store.get(MAILBOX_KEY) {
            Ok(text) => (Keeper { mode: Mode::Read(text.as_deref().map(fingerprint)), hold: Hold::Ours }, Ok(text)),
            Err(why) => (Keeper::held(), Err(why)),
        }
    }

    /// What was read is a mailbox (or nothing was stored): saves may go there from now on.
    pub fn readable(&mut self) {
        if let Mode::Read(seen) = self.mode {
            self.mode = Mode::Kept(seen);
        }
    }

    /// What was read couldn't be taken as a mailbox: it is left as it is (I1).
    pub fn unreadable(&mut self) {
        self.mode = match self.mode {
            Mode::Read(seen) => Mode::Held(seen),
            _ => Mode::Held(None),
        };
    }

    /// What the browser said of the lock, when the page opened.
    pub fn leased(&mut self, lease: Lease) {
        match lease {
            Lease::Elsewhere => self.elsewhere(),
            Lease::Waiting => self.hold = Hold::Waiting,
            Lease::Granted | Lease::Unsupported => {}
        }
    }

    /// Another tab keeps the mailbox: this one writes and replaces nothing until it is told the
    /// lock is its own ([`Keeper::granted`]) or that there is none ([`Keeper::unsupported`]).
    pub fn elsewhere(&mut self) {
        self.hold = Hold::Elsewhere;
    }

    /// The window put another mailbox in place of the one it opened (File › New, File › Open).
    /// `copy`: the fingerprint of the copy the owner downloaded first (`None`: none). Unless this
    /// tab keeps the stored mailbox and what it last read or wrote there is that copy (or nothing,
    /// and nothing was copied), it is behind: nothing goes over what is stored, then or once the
    /// lock is this tab's, without the owner's replace. A save made after the copy was checked
    /// moves what this tab last wrote away from the copy, so it is behind then too.
    pub fn swapped(&mut self, copy: Option<u64>) {
        if let Mode::Kept(seen) | Mode::Read(seen) = self.mode
            && (self.hold != Hold::Ours || seen != copy)
        {
            self.mode = Mode::Behind;
        }
    }

    /// Behind, whatever it last read: for a swap the page couldn't tell the keeper of in time.
    pub fn behind(&mut self) {
        if matches!(self.mode, Mode::Kept(_) | Mode::Read(_)) {
            self.mode = Mode::Behind;
        }
    }

    /// The lock is this tab's: it keeps the mailbox as usual when what is stored is still what it
    /// read (else it is behind, and may replace it).
    pub fn granted(&mut self, store: &impl Store) {
        self.hold = Hold::Ours;
        if let Mode::Kept(seen) | Mode::Read(seen) = self.mode {
            match stored_now(store) {
                Ok(now) if now == seen => {}
                Ok(_) => self.mode = Mode::Behind,
                // What is there now isn't known: held, as at a start that couldn't read it.
                Err(_) => self.mode = Mode::Held(None),
            }
        }
    }

    /// The browser refused the lock (or has none): the compare before each save guards alone.
    pub fn unsupported(&mut self) {
        self.hold = Hold::Ours;
    }

    /// Another tab wrote the stored mailbox (the `storage` event): behind when what is stored is
    /// really not what this page last saw (an event can come late, for a write this page already
    /// read); one that can't be read now changes nothing until the next save looks.
    pub fn heard(&mut self, store: &impl Store) {
        let Ok(now) = stored_now(store) else { return };
        match self.mode {
            Mode::Kept(seen) | Mode::Read(seen) if now != seen => self.mode = Mode::Behind,
            Mode::Held(Some(seen)) if now != Some(seen) => self.mode = Mode::Behind,
            _ => {}
        }
    }

    pub fn state(&self) -> State {
        match self.mode {
            Mode::LookAround | Mode::Removed => State::LookAround,
            Mode::Held(None) => State::Unreadable,
            _ if self.hold == Hold::Waiting => State::Waiting,
            _ if self.hold == Hold::Elsewhere => State::Elsewhere,
            Mode::Kept(_) => State::Kept,
            Mode::Read(_) | Mode::Held(Some(_)) => State::Held,
            Mode::Behind => State::Behind,
        }
    }

    /// Write `text` when this page may (I1–I3); `unconfirmed`: the window holds it back until its
    /// servers are confirmed (I6).
    // lean: the compare and the write are one synchronous turn of this page, and one tab keeps
    // the mailbox (Web Locks); but another page can write between them: a tab still running an
    // older version of MailCraft (it takes no lock and compares nothing), or, in a browser without
    // Web Locks, another tab saving in the same instant. localStorage has no compare-and-set, so
    // that window can't be closed from here; the other write is found at this page's next save
    // or from the storage event, and from then on this page writes nothing. Reading the stored
    // text back costs as much as writing it, once a save, at most every few seconds.
    pub fn save_as(&mut self, store: &impl Store, text: &str, unconfirmed: bool) -> Result<(), Unkept> {
        let seen = match &self.mode {
            Mode::LookAround | Mode::Removed => return Err(Unkept::LookAround),
            Mode::Read(_) | Mode::Held(_) => return Err(Unkept::Held),
            Mode::Behind => return Err(Unkept::Behind),
            Mode::Kept(_) if self.hold == Hold::Waiting => return Err(Unkept::Waiting),
            Mode::Kept(_) if self.hold == Hold::Elsewhere => return Err(Unkept::Elsewhere),
            Mode::Kept(seen) => *seen,
        };
        let stored = match stored_now(store) {
            Ok(stored) => stored,
            Err(why) => {
                // What is there now isn't known: held, as at a start that couldn't read it.
                self.mode = Mode::Held(None);
                return Err(Unkept::Failed(why));
            }
        };
        if stored != seen {
            self.mode = Mode::Behind;
            return Err(Unkept::Behind);
        }
        self.write(store, text, unconfirmed)
    }

    /// `text` stored, and [`UNCONFIRMED_KEY`] with it as I6 says. Every write of the mailbox is
    /// this one.
    // lean: where two tabs can write at once (no Web Locks, as above), each looks again after its
    // own last write, and puts the key back when the other's came between: the tab whose look is
    // last sees both. Only a page that ends between its removal and its look, in that same
    // instant, is left out; localStorage has nothing to close that with.
    fn write(&mut self, store: &impl Store, text: &str, unconfirmed: bool) -> Result<(), Unkept> {
        if unconfirmed {
            hold_back(store).map_err(Unkept::Failed)?;
        }
        store.set(MAILBOX_KEY, text).map_err(Unkept::Failed)?;
        let ours = Some(fingerprint(text));
        self.mode = Mode::Kept(ours);
        if unconfirmed {
            if store.get(UNCONFIRMED_KEY) == Ok(None) {
                hold_back(store).map_err(Unkept::Failed)?;
            }
        } else if held_back(store) && stored_now(store) == Ok(ours) {
            // (One the storage won't let go of holds this mailbox back at the next start.)
            let _ = store.remove(UNCONFIRMED_KEY);
            if stored_now(store) != Ok(ours) {
                let _ = hold_back(store);
            }
        }
        Ok(())
    }

    /// The owner's choice to write `text` over what is stored, while the page is held or behind
    /// and no other tab keeps the mailbox; `expected`: the fingerprint of what the owner was
    /// shown there and downloaded, or `None` for nothing stored. It is always compared (I1).
    /// `unconfirmed` as for [`Keeper::save_as`].
    pub fn replace_as(&mut self, store: &impl Store, text: &str, expected: Option<u64>, unconfirmed: bool) -> Result<(), Unkept> {
        match self.mode {
            Mode::LookAround | Mode::Removed => return Err(Unkept::LookAround),
            Mode::Held(None) => return Err(Unkept::Unreadable),
            _ if self.hold == Hold::Waiting => return Err(Unkept::Waiting),
            _ if self.hold == Hold::Elsewhere => return Err(Unkept::Elsewhere),
            Mode::Kept(_) | Mode::Read(_) => return Err(Unkept::NothingToReplace),
            Mode::Held(Some(_)) | Mode::Behind => {}
        }
        let now = match stored_now(store) {
            Ok(now) => now,
            // The storage can't be read now: held, as a save or a grant leaves it.
            Err(why) => {
                self.mode = Mode::Held(None);
                return Err(Unkept::Failed(why));
            }
        };
        if now != expected {
            return Err(Unkept::Changed);
        }
        self.write(store, text, unconfirmed)
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};

use crate::keep::*;

/// Something another tab does to what is stored.
type Step = Box<dyn Fn(&mut HashMap<String, String>)>;

/// The browser's storage for one origin, shared by every tab; `full` refuses that many writes.
#[derive(Default)]
struct Fake {
    items: RefCell<HashMap<String, String>>,
    full: Cell<usize>,
    writes: Cell<usize>,
    /// The most text the storage holds, keys and values together, as a browser's quota is.
    quota: Cell<Option<usize>>,
    /// The page ends after this many more changes: none after them is made.
    ends_after: Cell<Option<usize>>,
    /// How often this tab has looked or written, and what another does right after which of those.
    turns: Cell<usize>,
    between: RefCell<VecDeque<(usize, Step)>>,
}

impl Fake {
    /// Whether the next change is made at all.
    fn runs(&self) -> bool {
        match self.ends_after.get() {
            Some(0) => false,
            left => {
                self.ends_after.set(left.map(|n| n - 1));
                true
            }
        }
    }
    /// After each look and write: what another tab does then.
    fn others(&self) {
        self.turns.set(self.turns.get() + 1);
        while self.between.borrow().front().is_some_and(|(after, _)| *after <= self.turns.get()) {
            let step = self.between.borrow_mut().pop_front();
            if let Some((_, step)) = step {
                step(&mut self.items.borrow_mut());
            }
        }
    }
    fn size(&self) -> usize {
        self.items.borrow().iter().map(|(k, v)| k.len() + v.len()).sum()
    }
}

/// A mailbox that isn't held back, saved or put in place of the stored one.
impl Keeper {
    fn save(&mut self, store: &impl Store, text: &str) -> Result<(), Unkept> {
        self.save_as(store, text, false)
    }
    fn replace(&mut self, store: &impl Store, text: &str, expected: Option<u64>) -> Result<(), Unkept> {
        self.replace_as(store, text, expected, false)
    }
}

impl Store for Fake {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let found = self.items.borrow().get(key).cloned();
        self.others();
        Ok(found)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.full.get() > 0 {
            self.full.set(self.full.get() - 1);
            return Err("full".into());
        }
        let others: usize = self.items.borrow().iter().filter(|(k, _)| *k != key).map(|(k, v)| k.len() + v.len()).sum();
        if self.quota.get().is_some_and(|quota| others + key.len() + value.len() > quota) {
            return Err("full".into());
        }
        if self.runs() {
            self.writes.set(self.writes.get() + 1);
            self.items.borrow_mut().insert(key.into(), value.into());
        }
        self.others();
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        if self.runs() {
            self.items.borrow_mut().remove(key);
        }
        self.others();
        Ok(())
    }
    fn keys(&self) -> Result<Vec<String>, String> {
        Ok(self.items.borrow().keys().cloned().collect())
    }
}

impl Fake {
    fn with(text: &str) -> Fake {
        let fake = Fake::default();
        fake.put(text);
        fake
    }
    /// What a page that knows nothing of the keeper (an older version still open) writes.
    fn put(&self, text: &str) {
        self.items.borrow_mut().insert(MAILBOX_KEY.into(), text.into());
    }
    fn mailbox(&self) -> Option<String> {
        self.items.borrow().get(MAILBOX_KEY).cloned()
    }
}

/// A storage that can't be read (a browser without one for the page, or one that refuses).
struct Locked;

impl Store for Locked {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Err("denied".into())
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn remove(&self, _: &str) -> Result<(), String> {
        Err("denied".into())
    }
    fn keys(&self) -> Result<Vec<String>, String> {
        Err("denied".into())
    }
}

/// Open as the page does: read, and taken as a mailbox.
fn opened(store: &impl Store) -> Keeper {
    let (mut tab, _) = Keeper::open(store, false);
    tab.readable();
    tab
}

#[test]
fn a_save_is_kept_and_opens_again() {
    let store = Fake::default();
    let (mut tab, text) = Keeper::open(&store, false);
    assert_eq!(text, Ok(None));
    tab.readable();
    tab.save(&store, "one").unwrap();
    tab.save(&store, "two").unwrap();
    let (mut again, text) = Keeper::open(&store, false);
    assert_eq!(text, Ok(Some("two".into())));
    again.readable();
    again.save(&store, "three").unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("three"));
    assert_eq!(again.state(), State::Kept);
}

#[test]
fn nothing_is_written_until_what_was_read_is_taken_as_a_mailbox() {
    // A page that read the text but never said it was a mailbox writes nothing.
    let store = Fake::with("{not a mailbox");
    let (mut tab, _) = Keeper::open(&store, false);
    assert_eq!(tab.state(), State::Held);
    assert_eq!(tab.save(&store, "sample"), Err(Unkept::Held));
    assert_eq!(store.writes.get(), 0);
}

#[test]
fn an_unreadable_mailbox_is_never_written_until_the_owner_replaces_it() {
    let store = Fake::with("{not a mailbox");
    let (mut tab, _) = Keeper::open(&store, false);
    tab.unreadable();
    assert_eq!(tab.state(), State::Held);
    for _ in 0..3 {
        assert_eq!(tab.save(&store, "sample"), Err(Unkept::Held));
    }
    assert_eq!(store.writes.get(), 0);
    tab.replace(&store, "fresh", Some(fingerprint("{not a mailbox"))).unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("fresh"));
    tab.save(&store, "fresh 2").unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("fresh 2"));
    assert_eq!(tab.state(), State::Kept);
}

#[test]
fn a_replace_after_a_download_writes_only_over_what_was_downloaded() {
    let store = Fake::with("A, unreadable");
    let (mut tab, _) = Keeper::open(&store, false);
    tab.unreadable();
    // Another tab saved B meanwhile: the copy taken of A doesn't cover it.
    store.put("B");
    assert_eq!(tab.replace(&store, "mine", Some(fingerprint("A, unreadable"))), Err(Unkept::Changed));
    assert_eq!(store.mailbox().as_deref(), Some("B"));
    tab.replace(&store, "mine", Some(fingerprint("B"))).unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("mine"));
}

#[test]
fn there_is_nothing_to_replace_while_the_mailbox_is_kept() {
    let store = Fake::with("start");
    let mut tab = opened(&store);
    let mut other = opened(&store);
    other.save(&store, "other's").unwrap();
    assert_eq!(tab.replace(&store, "mine", None), Err(Unkept::NothingToReplace), "never past the compare");
    assert_eq!(store.mailbox().as_deref(), Some("other's"));
    let (mut read, _) = Keeper::open(&store, false);
    assert_eq!(read.replace(&store, "mine", None), Err(Unkept::NothingToReplace));
}

#[test]
fn a_storage_that_cant_be_read_is_never_written() {
    let (mut tab, text) = Keeper::open(&Locked, false);
    assert_eq!(text, Err("denied".into()));
    tab.readable();
    assert_eq!(tab.save(&Locked, "x"), Err(Unkept::Held));
    assert_eq!(tab.state(), State::Unreadable);
    // Nothing is known of what it holds: it isn't replaced either.
    assert_eq!(tab.replace(&Locked, "x", None), Err(Unkept::Unreadable));
}

#[test]
fn a_storage_that_stops_being_readable_holds_the_mailbox() {
    struct Flaky<'a>(&'a Fake, Cell<bool>);
    impl Store for Flaky<'_> {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if self.1.get() { Err("denied".into()) } else { self.0.get(key) }
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.set(key, value)
        }
        fn remove(&self, key: &str) -> Result<(), String> {
            self.0.remove(key)
        }
        fn keys(&self) -> Result<Vec<String>, String> {
            self.0.keys()
        }
    }
    let fake = Fake::with("start");
    let store = Flaky(&fake, Cell::new(false));
    let mut tab = opened(&store);
    store.1.set(true);
    assert_eq!(tab.save(&store, "x"), Err(Unkept::Failed("denied".into())));
    assert_eq!(tab.state(), State::Unreadable);
    assert_eq!(tab.replace(&store, "x", None), Err(Unkept::Unreadable));
    store.1.set(false);
    assert_eq!(tab.save(&store, "x"), Err(Unkept::Held), "readable again, still held");
    assert_eq!(fake.mailbox().as_deref(), Some("start"));
}

#[test]
fn a_full_storage_changes_nothing_and_the_next_save_tries_again() {
    let store = Fake::with("old");
    let mut tab = opened(&store);
    store.full.set(1);
    assert_eq!(tab.save(&store, "new"), Err(Unkept::Failed("full".into())));
    assert_eq!(store.mailbox().as_deref(), Some("old"));
    assert_eq!(tab.state(), State::Kept);
    tab.save(&store, "new").unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("new"));
}

#[test]
fn a_stale_tab_never_writes_over_another_tabs_save() {
    let store = Fake::with("start");
    let mut a = opened(&store);
    let mut b = opened(&store);
    a.save(&store, "a's change").unwrap();
    assert_eq!(b.save(&store, "b's stale copy"), Err(Unkept::Behind));
    assert_eq!(store.mailbox().as_deref(), Some("a's change"));
    assert_eq!(b.state(), State::Behind);
    // And from then on, until the owner chooses.
    a.save(&store, "a's second").unwrap();
    assert_eq!(b.save(&store, "b again"), Err(Unkept::Behind));
    assert_eq!(store.mailbox().as_deref(), Some("a's second"));
    // The owner's choice in b, with a copy of what is there now: now a is the one behind.
    b.replace(&store, "b wins", Some(fingerprint("a's second"))).unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("b wins"));
    assert_eq!(a.save(&store, "a stale"), Err(Unkept::Behind));
}

#[test]
fn a_tab_that_hears_of_another_tabs_save_writes_nothing() {
    let store = Fake::with("start");
    let mut tab = opened(&store);
    store.put("other's");
    tab.heard(&store);
    assert_eq!(tab.state(), State::Behind);
    assert_eq!(tab.save(&store, "x"), Err(Unkept::Behind));
    assert_eq!(store.mailbox().as_deref(), Some("other's"));
    // A held page whose text another tab replaced is behind too: what it saw is gone.
    let store = Fake::with("{bad");
    let (mut held, _) = Keeper::open(&store, false);
    held.unreadable();
    store.put("other's");
    held.heard(&store);
    assert_eq!(held.state(), State::Behind);
    assert_eq!(held.replace(&store, "mine", Some(fingerprint("{bad"))), Err(Unkept::Changed));
}

#[test]
fn a_late_storage_event_for_a_write_already_read_changes_nothing() {
    let store = Fake::with("start");
    // The other tab's write came before this page read it; its event comes after.
    store.put("read at the start");
    let mut tab = opened(&store);
    tab.heard(&store);
    assert_eq!(tab.state(), State::Kept);
    tab.save(&store, "mine").unwrap();
    // And one for this page's own text (another tab that wrote the same) is no change either.
    tab.heard(&store);
    assert_eq!(tab.state(), State::Kept);
}

#[test]
fn a_tab_opened_between_two_saves_of_another_keeps_both_tabs_changes() {
    let store = Fake::with("start");
    let mut a = opened(&store);
    a.save(&store, "a 1").unwrap();
    // c opens while a goes on saving: it reads a's first save, whole.
    let (mut c, text) = Keeper::open(&store, false);
    assert_eq!(text, Ok(Some("a 1".into())));
    c.readable();
    a.save(&store, "a 2").unwrap();
    assert_eq!(c.save(&store, "c from a 1"), Err(Unkept::Behind), "a's second save stays");
    assert_eq!(store.mailbox().as_deref(), Some("a 2"));
}

#[test]
fn a_save_by_an_older_version_of_the_page_is_never_written_over() {
    let store = Fake::with("start");
    let mut tab = opened(&store);
    tab.save(&store, "mine").unwrap();
    store.put("written by a tab with the old page");
    assert_eq!(tab.save(&store, "mine 2"), Err(Unkept::Behind));
    assert_eq!(store.mailbox().as_deref(), Some("written by a tab with the old page"));
}

#[test]
fn a_mailbox_stored_by_an_older_version_opens_and_saves() {
    let store = Fake::with("legacy");
    let mut tab = opened(&store);
    tab.save(&store, "saved").unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("saved"));
    assert_eq!(store.items.borrow().len(), 1, "nothing stored beside it");
}

#[test]
fn a_sample_or_empty_look_around_never_writes() {
    let store = Fake::with("kept");
    let (mut tab, text) = Keeper::open(&store, true);
    assert_eq!(text, Ok(None), "nothing stored is read");
    tab.readable();
    assert_eq!(tab.state(), State::LookAround);
    assert_eq!(tab.save(&store, "sample"), Err(Unkept::LookAround), "never taken for a save");
    assert_eq!(tab.replace(&store, "sample", None), Err(Unkept::LookAround));
    assert_eq!(store.writes.get(), 0);
    assert_eq!(store.mailbox().as_deref(), Some("kept"));
}

#[test]
fn nothing_is_written_before_the_mailbox_is_read() {
    let store = Fake::default();
    assert_eq!(Keeper::held().save(&store, "x"), Err(Unkept::Held));
    assert_eq!(store.writes.get(), 0);
}

#[test]
fn a_tab_another_keeps_the_mailbox_for_replaces_nothing_until_it_lets_go() {
    let store = Fake::with("start");
    let mut keeping = opened(&store);
    let mut late = opened(&store);
    late.elsewhere();
    assert_eq!(late.state(), State::Elsewhere);
    assert_eq!(late.save(&store, "late"), Err(Unkept::Elsewhere));
    assert_eq!(late.replace(&store, "late", Some(fingerprint("start"))), Err(Unkept::Elsewhere), "never races the other tab's saves");
    keeping.save(&store, "kept").unwrap();
    // The other tab is closed: the lock is this one's now, and what is stored changed meanwhile.
    late.granted(&store);
    assert_eq!(late.state(), State::Behind);
    late.replace(&store, "late", Some(fingerprint("kept"))).unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("late"));
    // A tab held at the start, with the lock elsewhere, waits the same way.
    let (mut held, _) = Keeper::open(&Fake::with("{bad"), false);
    held.unreadable();
    held.elsewhere();
    assert_eq!(held.state(), State::Elsewhere);
    assert_eq!(held.replace(&store, "x", Some(fingerprint("late"))), Err(Unkept::Elsewhere));
}

#[test]
fn a_tab_granted_the_lock_with_nothing_changed_keeps_the_mailbox() {
    let store = Fake::with("start");
    let mut tab = opened(&store);
    // No answer yet: nothing is written meanwhile.
    tab.leased(Lease::Waiting);
    assert_eq!(tab.state(), State::Waiting);
    assert_eq!(tab.save(&store, "x"), Err(Unkept::Waiting));
    assert_eq!(tab.replace(&store, "x", Some(fingerprint("start"))), Err(Unkept::Waiting));
    assert_eq!(store.writes.get(), 0);
    tab.granted(&store);
    assert_eq!(tab.state(), State::Kept);
    tab.save(&store, "mine").unwrap();
    // A browser that refused the request: the compare guards alone.
    let mut other = opened(&store);
    other.leased(Lease::Waiting);
    other.unsupported();
    assert_eq!(other.state(), State::Kept);
    assert_eq!(other.save(&store, "stale"), Ok(()), "what it read is still there");
}

#[test]
fn every_replace_compares_with_what_the_owner_was_shown() {
    let store = Fake::with("{bad");
    let (mut tab, _) = Keeper::open(&store, false);
    tab.unreadable();
    // "Nothing stored" while something is: never written over without its copy.
    assert_eq!(tab.replace(&store, "mine", None), Err(Unkept::Changed));
    assert_eq!(tab.replace(&store, "mine", Some(fingerprint("other"))), Err(Unkept::Changed));
    assert_eq!(store.writes.get(), 0);
    // Behind with nothing stored any more: replaced as "nothing stored".
    let store = Fake::with("start");
    let mut tab = opened(&store);
    store.items.borrow_mut().clear();
    tab.heard(&store);
    tab.replace(&store, "mine", None).unwrap();
    assert_eq!(store.mailbox().as_deref(), Some("mine"));
}

#[test]
fn every_start_takes_what_is_stored_as_a_mailbox_or_holds_it() {
    let read = |text: &str| if text.starts_with('{') { Err("not a mailbox".to_string()) } else { Ok(text.len()) };
    let corrupt = Fake::with("{broken");
    let (mut tab, opened) = open_stored(&corrupt, read);
    assert_eq!(opened, Opened::Held { why: "not a mailbox".into(), original: true });
    assert_eq!(tab.state(), State::Held);
    assert_eq!(tab.save(&corrupt, "sample"), Err(Unkept::Held));
    assert_eq!(corrupt.mailbox().as_deref(), Some("{broken"));
    let good = Fake::with("mailbox");
    let (mut tab, opened) = open_stored(&good, read);
    assert_eq!(opened, Opened::Mailbox { mailbox: 7, held_back: false });
    tab.save(&good, "saved").unwrap();
    let empty = Fake::default();
    let (mut tab, opened) = open_stored(&empty, read);
    assert_eq!(opened, Opened::Nothing);
    tab.save(&empty, "first").unwrap();
    let (tab, opened) = open_stored(&Locked, read);
    assert_eq!(opened, Opened::Held { why: "denied".into(), original: false });
    assert_eq!(tab.state(), State::Unreadable);
}

#[test]
fn another_mailbox_opened_before_the_lock_is_ours_is_never_written_once_it_is() {
    for lease in [Lease::Elsewhere, Lease::Waiting] {
        let store = Fake::with("stored");
        let mut tab = opened(&store);
        tab.leased(lease);
        // File › Open, File › New or a dropped mailbox put another one in the window.
        tab.swapped(Some(fingerprint("stored")));
        // The other tab is closed (or the browser answers): what is stored is unchanged, and
        // still nothing goes over it without the owner's replace.
        tab.granted(&store);
        assert_eq!(tab.state(), State::Behind, "{lease:?}");
        assert_eq!(tab.save(&store, "the dropped mailbox"), Err(Unkept::Behind));
        assert_eq!(store.mailbox().as_deref(), Some("stored"));
        assert_eq!(store.writes.get(), 0);
    }
    // With the lock already ours, File › New goes as usual once the copy was taken.
    let store = Fake::with("stored");
    let mut tab = opened(&store);
    tab.swapped(Some(fingerprint("stored")));
    assert_eq!(tab.state(), State::Kept);
    // Without the copy (autosave was off, or a script opened it): never saved over what is
    // stored, whenever autosave writes again.
    let mut tab = opened(&store);
    tab.swapped(None);
    assert_eq!(tab.state(), State::Behind);
    assert_eq!(tab.save(&store, "the other mailbox"), Err(Unkept::Behind));
    assert_eq!(store.mailbox().as_deref(), Some("stored"));
    // Over nothing stored there is nothing to copy.
    let empty = Fake::default();
    let mut tab = opened(&empty);
    tab.swapped(None);
    assert_eq!(tab.state(), State::Kept);
}

#[test]
fn a_grant_that_cant_read_the_storage_holds_the_mailbox() {
    struct Flaky<'a>(&'a Fake, Cell<bool>);
    impl Store for Flaky<'_> {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if self.1.get() { Err("denied".into()) } else { self.0.get(key) }
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.set(key, value)
        }
        fn remove(&self, key: &str) -> Result<(), String> {
            self.0.remove(key)
        }
        fn keys(&self) -> Result<Vec<String>, String> {
            self.0.keys()
        }
    }
    let fake = Fake::with("start");
    let store = Flaky(&fake, Cell::new(false));
    let mut tab = opened(&store);
    tab.elsewhere();
    store.1.set(true);
    tab.granted(&store);
    assert_eq!(tab.state(), State::Unreadable);
    store.1.set(false);
    assert_eq!(tab.save(&store, "x"), Err(Unkept::Held));
    assert_eq!(fake.writes.get(), 0);
}

#[test]
fn a_save_after_the_copy_was_checked_leaves_another_mailbox_behind() {
    // The owner downloaded A; a save of this tab's (mail that arrived) stored B before the
    // other mailbox came in: B has no copy, so nothing goes over it.
    let store = Fake::with("A");
    let mut tab = opened(&store);
    assert_eq!(tab.save(&store, "B"), Ok(()));
    tab.swapped(Some(fingerprint("A")));
    assert_eq!(tab.state(), State::Behind);
    assert_eq!(tab.save(&store, "the other mailbox"), Err(Unkept::Behind));
    assert_eq!(store.mailbox().as_deref(), Some("B"));
    // A swap the page couldn't tell the keeper of in time: behind too.
    let mut tab = opened(&store);
    tab.behind();
    assert_eq!(tab.state(), State::Behind);
}

#[test]
fn a_replace_that_cant_read_the_storage_holds_the_mailbox() {
    struct Flaky<'a>(&'a Fake, Cell<bool>);
    impl Store for Flaky<'_> {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if self.1.get() { Err("denied".into()) } else { self.0.get(key) }
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.set(key, value)
        }
        fn remove(&self, key: &str) -> Result<(), String> {
            self.0.remove(key)
        }
        fn keys(&self) -> Result<Vec<String>, String> {
            self.0.keys()
        }
    }
    let fake = Fake::with("stored");
    let store = Flaky(&fake, Cell::new(false));
    let mut tab = opened(&store);
    tab.swapped(None);
    assert_eq!(tab.state(), State::Behind);
    store.1.set(true);
    assert_eq!(tab.replace(&store, "mine", Some(fingerprint("stored"))), Err(Unkept::Failed("denied".into())));
    assert_eq!(tab.state(), State::Unreadable);
    store.1.set(false);
    assert_eq!(tab.replace(&store, "mine", Some(fingerprint("stored"))), Err(Unkept::Unreadable));
    assert_eq!(fake.writes.get(), 0);
}

/// Remove MailCraft's data (G3): nothing of it is left in the browser, whoever else keeps things at
/// the same address keeps them, and no save brings any of it back, from this tab or another.
#[test]
fn removing_the_data_leaves_nothing_and_nothing_comes_back() {
    let store = Fake::with("years of mail");
    for (key, value) in [(super::keep::UI_KEY, "{}"), ("mailcraft.mailbox.v0", "older"), ("other-program", "theirs"), ("notmailcraft.x", "theirs")] {
        store.set(key, value).unwrap();
    }
    let (mut tab, mut other) = (opened(&store), opened(&store));
    let mut unread = Keeper::held();
    assert_eq!(super::keep::wipe(&mut tab, &store), super::keep::Wiped { removed: 3, failed: Vec::new() });
    let mut left = store.keys().unwrap();
    left.sort();
    assert_eq!(left, ["notmailcraft.x", "other-program"]);

    // This tab: neither a save nor a replace, nor once it hears it has the lock.
    tab.granted(&store);
    assert_eq!(tab.save(&store, "again"), Err(Unkept::LookAround));
    assert_eq!(tab.replace(&store, "again", None), Err(Unkept::LookAround));
    // Another that was open: behind by the event, or by its own look if that never came.
    other.heard(&store);
    assert_eq!(other.save(&store, "again"), Err(Unkept::Behind));
    // One whose stored mailbox couldn't be read is removed the same way.
    assert_eq!(super::keep::wipe(&mut unread, &store).removed, 0);
    assert_eq!(unread.replace(&store, "again", None), Err(Unkept::LookAround));
    assert_eq!(store.mailbox(), None);
}

#[test]
fn a_removal_the_browser_refuses_names_what_is_left() {
    let mut tab = Keeper::held();
    let wiped = super::keep::wipe(&mut tab, &Locked);
    assert_eq!((wiped.removed, wiped.failed.len()), (0, 3));
    assert_eq!(tab.save(&Locked, "x"), Err(Unkept::LookAround), "and still nothing is written");
}

#[test]
fn another_tab_stops_keeping_settings_when_they_are_removed() {
    use super::keep::{UI_KEY, settings_gone};
    assert!(settings_gone(Some(UI_KEY), None) && settings_gone(None, None));
    assert!(!settings_gone(Some(UI_KEY), Some("{}")), "changed there, not removed");
    assert!(!settings_gone(Some(MAILBOX_KEY), None) && !settings_gone(Some("other-program"), None));
}

// I6: a mailbox the window holds back until its servers are confirmed is never trusted because it
// was stored here.

/// What a start of the page finds: the stored text, and whether it is held back.
fn start(store: &impl Store) -> (Option<String>, bool) {
    match open_stored(store, |text| Ok(text.to_string())).1 {
        Opened::Mailbox { mailbox, held_back } => (Some(mailbox), held_back),
        Opened::Nothing => (None, false),
        Opened::Held { why, .. } => panic!("{why}"),
    }
}

#[test]
fn a_mailbox_stored_while_unconfirmed_is_held_back_at_the_next_start() {
    // Nothing stored yet (a first visit): autosave stores the file's mailbox.
    let store = Fake::default();
    let mut tab = opened(&store);
    tab.save_as(&store, "the file's mailbox", true).unwrap();
    assert_eq!(start(&store), (Some("the file's mailbox".into()), true));
    // So is each later save while it waits.
    tab.save_as(&store, "the file's mailbox, changed", true).unwrap();
    assert_eq!(start(&store), (Some("the file's mailbox, changed".into()), true));
    // The owner kept a mailbox of their own, and replaced it with the file's.
    let store = Fake::with("own");
    let (mut tab, _) = Keeper::open(&store, false);
    tab.unreadable();
    tab.replace_as(&store, "the file's mailbox", Some(fingerprint("own")), true).unwrap();
    assert_eq!(start(&store), (Some("the file's mailbox".into()), true));
}

#[test]
fn a_confirmed_mailbox_is_trusted_at_the_next_start() {
    let store = Fake::default();
    let mut tab = opened(&store);
    tab.save_as(&store, "the file's mailbox", true).unwrap();
    // Confirm Servers saves it again, no longer held back.
    tab.save_as(&store, "the file's mailbox", false).unwrap();
    assert_eq!(start(&store), (Some("the file's mailbox".into()), false));
    assert!(store.items.borrow().get(UNCONFIRMED_KEY).is_none());
    // So does a mailbox of the owner's that replaces it (File › New).
    let mut tab = opened(&store);
    tab.save_as(&store, "waits", true).unwrap();
    tab.save(&store, "new and empty").unwrap();
    assert_eq!(start(&store), (Some("new and empty".into()), false));
    // And the owner's Replace the Stored Mailbox with one that isn't held back.
    let (mut tab, _) = Keeper::open(&store, false);
    tab.unreadable();
    tab.replace_as(&store, "waits", Some(fingerprint("new and empty")), true).unwrap();
    assert_eq!(start(&store), (Some("waits".into()), true));
    let (mut tab, _) = Keeper::open(&store, false);
    tab.unreadable();
    tab.replace(&store, "own again", Some(fingerprint("waits"))).unwrap();
    assert_eq!(start(&store), (Some("own again".into()), false));
}

#[test]
fn a_mailbox_stored_with_nothing_beside_it_opens_as_it_always_did() {
    // (Stored by an older version, or by this one while nothing was held back.)
    let store = Fake::with("own");
    assert_eq!(start(&store), (Some("own".into()), false));
    let mut tab = opened(&store);
    tab.save(&store, "own, changed").unwrap();
    assert_eq!(start(&store), (Some("own, changed".into()), false));
    assert_eq!(store.items.borrow().len(), 1, "nothing is stored beside it");
}

/// The file's author sizes it just under the browser's quota, so that the file is stored and the
/// next save of it, a little longer, is refused. What is stored is still the file.
#[test]
fn a_held_back_mailbox_whose_next_save_is_refused_is_still_held_back() {
    let store = Fake::default();
    let mut tab = opened(&store);
    let file = "f".repeat(60);
    tab.save_as(&store, &file, true).unwrap();
    store.quota.set(Some(store.size()));
    for longer in [format!("{file}, read"), format!("{file}, read again")] {
        assert!(matches!(tab.save_as(&store, &longer, true), Err(Unkept::Failed(_))));
        assert_eq!(start(&store), (Some(file.clone()), true));
    }
    // Confirmed, with a save that is refused as well: what is stored still waits.
    assert!(matches!(tab.save(&store, &format!("{file}, confirmed")), Err(Unkept::Failed(_))));
    assert_eq!(start(&store), (Some(file), true));
    // And once there is room, it doesn't.
    store.quota.set(None);
    tab.save(&store, "confirmed").unwrap();
    assert_eq!(start(&store), (Some("confirmed".into()), false));
}

/// The owner's own mailbox, and a file's: what every text of one starts with.
const OWN: &str = "own";
const FILE: &str = "the file's";

/// Every way a tab writes a mailbox: over the owner's or a file's, one that waits or doesn't, as a
/// save or as the owner's replace.
fn every_write() -> Vec<(&'static str, bool, bool, bool)> {
    let mut all = Vec::new();
    for (stored, stored_waits) in [(OWN, false), (FILE, true)] {
        for waits in [false, true] {
            for replace in [false, true] {
                all.push((stored, stored_waits, waits, replace));
            }
        }
    }
    all
}

/// A tab that may save to `store`, or only replace what it holds.
fn ready(store: &Fake, replace: bool) -> Keeper {
    let (mut tab, _) = Keeper::open(store, false);
    if replace {
        tab.unreadable()
    } else {
        tab.readable()
    }
    tab
}

/// One of them made in `store`, which holds `stored` as it was left.
fn write_from(tab: &mut Keeper, store: &Fake, stored: &str, text: &str, waits: bool, replace: bool) -> Result<(), Unkept> {
    if replace { tab.replace_as(store, text, Some(fingerprint(stored)), waits) } else { tab.save_as(store, text, waits) }
}

fn write(store: &Fake, stored: &str, text: &str, waits: bool, replace: bool) -> Result<(), Unkept> {
    write_from(&mut ready(store, replace), store, stored, text, waits, replace)
}

fn holding(stored: &str, waits: bool) -> Fake {
    let store = Fake::with(stored);
    if waits {
        store.set(UNCONFIRMED_KEY, "1").unwrap();
    }
    store
}

/// Whatever is refused and wherever the page ends, a text that waits is never found trusted.
#[test]
fn a_write_cut_short_anywhere_never_leaves_a_waiting_mailbox_trusted() {
    for (stored, stored_waits, waits, replace) in every_write() {
        let new = if waits { "the file's, changed" } else { "own, changed" };
        let safe = |store: &Fake, how: &str| {
            let (text, held) = start(store);
            let text = text.unwrap();
            assert!(held || !text.starts_with(FILE), "{how}: {stored} -> {new} (replace: {replace}): {text} is trusted");
        };
        // The page ends after each change, before the next.
        for changes in 0..4 {
            let store = holding(stored, stored_waits);
            store.ends_after.set(Some(changes));
            let _ = write(&store, stored, new, waits, replace);
            safe(&store, "ends");
        }
        // The storage refuses each write in turn, or has room for so much and no more.
        for refused in 1..4 {
            let store = holding(stored, stored_waits);
            store.full.set(refused);
            let _ = write(&store, stored, new, waits, replace);
            safe(&store, "refuses");
        }
        for room in 0..80 {
            let store = holding(stored, stored_waits);
            store.quota.set(Some(store.size() + room));
            let _ = write(&store, stored, new, waits, replace);
            safe(&store, "full");
        }
    }
}

/// Without the browser's locks two tabs may write in the same instant, each having compared
/// before the other wrote: however the looks and writes of one fall between the other's, a file's
/// mailbox is not left trusted.
#[test]
fn two_tabs_writing_at_once_never_leave_a_waiting_mailbox_trusted() {
    const THEIRS: &str = "the file's, from the other tab";
    const OWN_THERE: &str = "own, from the other tab";
    let put = |items: &mut HashMap<String, String>, key: &str, value: &str| drop(items.insert(key.into(), value.into()));
    let mut tried = 0;
    // What `Keeper::write` does there, a look or a write at a time.
    let steps = |waits: bool| -> Vec<Step> {
        if waits {
            return vec![
                Box::new(move |items| put(items, UNCONFIRMED_KEY, "1")),
                Box::new(move |items| put(items, MAILBOX_KEY, THEIRS)),
                Box::new(move |items| {
                    items.entry(UNCONFIRMED_KEY.into()).or_insert("1".into());
                }),
            ];
        }
        let lets_go = std::rc::Rc::new(Cell::new(false));
        let (looked, removes, again) = (lets_go.clone(), lets_go.clone(), lets_go);
        vec![
            Box::new(move |items| put(items, MAILBOX_KEY, OWN_THERE)),
            Box::new(move |items| looked.set(items.contains_key(UNCONFIRMED_KEY) && items[MAILBOX_KEY] == OWN_THERE)),
            Box::new(move |items| {
                if removes.get() {
                    items.remove(UNCONFIRMED_KEY);
                }
            }),
            Box::new(move |items| {
                if again.get() && items[MAILBOX_KEY] != OWN_THERE {
                    put(items, UNCONFIRMED_KEY, "1");
                }
            }),
        ]
    };
    for (stored, stored_waits, waits, replace) in every_write() {
        let new = if waits { "the file's, changed" } else { "own, changed" };
        for other_waits in [false, true] {
            // Every way to place its steps, in their order, among this tab's.
            let count = steps(other_waits).len();
            for code in 0..9_usize.pow(count as u32) {
                let after: Vec<usize> = (0..count).map(|n| 1 + code / 9_usize.pow(n as u32) % 9).collect();
                if !after.is_sorted() {
                    continue;
                }
                tried += 1;
                let store = holding(stored, stored_waits);
                let mut tab = ready(&store, replace);
                store.turns.set(0);
                *store.between.borrow_mut() = after.iter().copied().zip(steps(other_waits)).collect();
                // (Turn 1 is this tab's compare.)
                let _ = write_from(&mut tab, &store, stored, new, waits, replace);
                store.turns.set(100);
                store.others();
                let (text, held) = start(&store);
                let text = text.unwrap();
                assert!(held || !text.starts_with(FILE), "{stored} -> {new} (replace: {replace}), the other after {after:?}: {text} is trusted");
            }
        }
    }
    assert!(tried > 1000, "{tried}");
}

#[test]
fn a_mailbox_that_couldnt_be_stored_leaves_the_owners_held_back_at_worst() {
    // The storage takes the key and not the mailbox: the owner's own is held back until it is
    // saved, or its servers are confirmed.
    let store = Fake::with("own");
    let mut tab = opened(&store);
    store.quota.set(Some(store.size() + UNCONFIRMED_KEY.len() + 1));
    assert!(matches!(tab.save_as(&store, "the file's mailbox", true), Err(Unkept::Failed(_))));
    assert_eq!(start(&store), (Some("own".into()), true));
    tab.save(&store, "own").unwrap();
    assert_eq!(start(&store), (Some("own".into()), false));
    // One that takes neither leaves all as it was.
    store.full.set(1);
    assert!(matches!(tab.save_as(&store, "the file's mailbox", true), Err(Unkept::Failed(_))));
    assert_eq!(start(&store), (Some("own".into()), false));
    // A tab that may not write changes nothing beside it either.
    let mut behind = opened(&store);
    store.put("another tab's");
    assert_eq!(behind.save_as(&store, "the file's mailbox", true), Err(Unkept::Behind));
    assert!(store.items.borrow().get(UNCONFIRMED_KEY).is_none());
}

#[test]
fn a_hold_that_cant_be_read_holds_the_mailbox_back() {
    struct NoAnswer<'a>(&'a Fake);
    impl Store for NoAnswer<'_> {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if key == UNCONFIRMED_KEY { Err("denied".into()) } else { self.0.get(key) }
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.set(key, value)
        }
        fn remove(&self, key: &str) -> Result<(), String> {
            self.0.remove(key)
        }
        fn keys(&self) -> Result<Vec<String>, String> {
            self.0.keys()
        }
    }
    let fake = Fake::with("stored");
    assert_eq!(start(&NoAnswer(&fake)), (Some("stored".into()), true));
}

/// Remove MailCraft's data: what holds the mailbox back goes after it, and stays when it does.
#[test]
fn a_removal_never_leaves_a_waiting_mailbox_trusted() {
    let store = holding(FILE, true);
    assert_eq!(wipe(&mut Keeper::held(), &store), Wiped { removed: 2, failed: Vec::new() });
    assert!(store.items.borrow().is_empty());
    for changes in 0..2 {
        let store = holding(FILE, true);
        store.ends_after.set(Some(changes));
        let _ = wipe(&mut Keeper::held(), &store);
        assert!(store.mailbox().is_none() || start(&store).1, "ended after {changes}");
    }
    struct KeepsMail<'a>(&'a Fake);
    impl Store for KeepsMail<'_> {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            self.0.get(key)
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.set(key, value)
        }
        fn remove(&self, key: &str) -> Result<(), String> {
            if key == MAILBOX_KEY { Err("denied".into()) } else { self.0.remove(key) }
        }
        fn keys(&self) -> Result<Vec<String>, String> {
            self.0.keys()
        }
    }
    let store = holding(FILE, true);
    let wiped = wipe(&mut Keeper::held(), &KeepsMail(&store));
    assert_eq!((wiped.removed, wiped.failed.len()), (0, 2));
    assert_eq!(start(&store), (Some(FILE.into()), true));
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use crate::keep::*;

/// The browser's storage for one origin, shared by every tab; `full` refuses that many writes.
#[derive(Default)]
struct Fake {
    items: RefCell<HashMap<String, String>>,
    full: Cell<usize>,
    writes: Cell<usize>,
}

impl Store for Fake {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.items.borrow().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.full.get() > 0 {
            self.full.set(self.full.get() - 1);
            return Err("full".into());
        }
        self.writes.set(self.writes.get() + 1);
        self.items.borrow_mut().insert(key.into(), value.into());
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        self.items.borrow_mut().remove(key);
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
    assert_eq!(opened, Opened::Mailbox(7));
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
    assert_eq!((wiped.removed, wiped.failed.len()), (0, 2));
    assert_eq!(tab.save(&Locked, "x"), Err(Unkept::LookAround), "and still nothing is written");
}

#[test]
fn another_tab_stops_keeping_settings_when_they_are_removed() {
    use super::keep::{UI_KEY, settings_gone};
    assert!(settings_gone(Some(UI_KEY), None) && settings_gone(None, None));
    assert!(!settings_gone(Some(UI_KEY), Some("{}")), "changed there, not removed");
    assert!(!settings_gone(Some(MAILBOX_KEY), None) && !settings_gone(Some("other-program"), None));
}

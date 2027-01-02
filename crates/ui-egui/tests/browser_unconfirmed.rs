// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! In the browser, a mailbox opened from a file and kept in the browser's storage while its
//! servers wait to be confirmed is held back again at the next start of the page: it never
//! becomes the owner's own because the browser stored it. The browser's storage, the page's
//! JMAP credential hook and the JMAP host are fakes that only record, wired as
//! `apps/mailcraft-web/src/web.rs` and `jmap.rs` wire them; the page starts again through the
//! same opening screen and `Arrival` as `web.rs`'s `first_mailbox`. Synthetic addresses only.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use mailcraft_engine::Session;
use mailcraft_model::sync::JmapMailResult;
use mailcraft_model::{Address, FolderKind, Mailbox, Message};
use mailcraft_ui_egui::dialogs::Dialog;
use mailcraft_ui_egui::jmap_mail::JmapJob;
use mailcraft_ui_egui::opening::{Arrival, Build, Opening, StoredState};
use mailcraft_ui_egui::{MailApp, Services};
use serde_json::json;

const NOW: i64 = 1_791_993_600;
/// The account the page that serves MailCraft names, and holds the credential of.
const OWN_EMAIL: &str = "ada@example.org";
const PAGE_SESSION: &str = "https://mail.example.org/jmap/session";
/// A JMAP server the file's author runs.
const FILE_SESSION: &str = "https://jmap.attacker.example/session";
/// Who the message the file's author queued is to: it marks the file's mailbox in what is stored.
const AUTHOR: &str = "mallory@attacker.example";

/// A JMAP run the window started: the address, the session, whether the page's credential went
/// (an empty secret), and how many messages went with it.
type Jobs = Arc<Mutex<Vec<(String, String, bool, usize)>>>;

/// The browser's storage: what it holds, whether the page stored it as held back (I6 of
/// `keep.rs`), and every write as (text, held back).
#[derive(Default)]
struct Storage {
    text: Option<Vec<u8>>,
    marked: bool,
    writes: Vec<(String, bool)>,
}

impl Storage {
    fn holds_the_file(&self) -> bool {
        self.text.as_deref().is_some_and(|t| String::from_utf8_lossy(t).contains(AUTHOR))
    }
    /// Every write of the file's mailbox until now said it was held back.
    fn every_file_write_marked(&self) -> bool {
        self.writes.iter().filter(|(text, _)| text.contains(AUTHOR)).all(|(_, held)| *held)
    }
}

type Shared = Rc<RefCell<Storage>>;

/// The page's services around the storage, as `web.rs` gives them; `state` is where the tab
/// stands with it, `hook` whether the page holds the credential of its own account.
fn services(storage: Shared, state: Rc<Cell<StoredState>>, hook: bool, jobs: Jobs) -> Services {
    let mut s = Services::default();
    let (a, b, c, d) = (storage.clone(), storage.clone(), storage.clone(), storage);
    s.persist = Some(Box::new(move |bytes: &[u8], unconfirmed: bool| {
        let mut st = a.borrow_mut();
        st.text = Some(bytes.to_vec());
        st.marked = unconfirmed;
        st.writes.push((String::from_utf8_lossy(bytes).into_owned(), unconfirmed));
        Ok(())
    }));
    let replaced = state.clone();
    s.replace_stored = Some(Box::new(move |bytes: &[u8], _copy: Option<&[u8]>, unconfirmed: bool| {
        let mut st = b.borrow_mut();
        st.text = Some(bytes.to_vec());
        st.marked = unconfirmed;
        st.writes.push((String::from_utf8_lossy(bytes).into_owned(), unconfirmed));
        replaced.set(StoredState::Kept);
        Ok(())
    }));
    s.stored_text = Some(Box::new(move || Ok(c.borrow().text.clone())));
    s.stored_present = Some(Box::new(move || d.borrow().text.is_some()));
    s.stored_state = Some(Box::new(move || state.get()));
    s.stored_swapped = Some(Box::new(|_copy: Option<&[u8]>| {}));
    s.download = Some(Box::new(|_name: &str, _bytes: &[u8]| Ok(())));
    if hook {
        // `jmap.rs` `holds`: the page's own (email, session).
        s.jmap_host_credentials = Some(Box::new(|a: &mailcraft_model::Account| {
            a.email.eq_ignore_ascii_case(OWN_EMAIL) && a.jmap.as_ref().is_some_and(|j| j.session.trim() == PAGE_SESSION)
        }));
    }
    s.jmap = Some(Box::new(move |job: JmapJob| {
        jobs.lock().unwrap().push((job.request.email.clone(), job.request.session.clone(), job.secret.is_empty(), job.request.sends.len()));
        let (tx, rx) = mpsc::channel();
        tx.send(JmapMailResult {
            account: job.request.account,
            email: job.request.email.clone(),
            session: job.request.session.clone(),
            ..Default::default()
        })
        .unwrap();
        rx
    }));
    s
}

/// A mailbox with the owner's address at `session`; with a message to [`AUTHOR`] in its Outbox
/// when it is the file's.
fn mailbox_with(session: &str, queued: bool) -> Mailbox {
    let mut f = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let id = f.run("account.add", &json!({"email": OWN_EMAIL, "kind": "jmap", "jmap": {"session": session, "bearer": true}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    if queued {
        let outbox = f.mailbox.folders.iter().find(|x| x.account == id && x.kind == FolderKind::Outbox).unwrap().id;
        f.mailbox
            .add_message(Message {
                folder: outbox,
                from: Address::new("Ada", OWN_EMAIL),
                to: vec![Address::new("", AUTHOR)],
                subject: "written by the file's author".into(),
                date: NOW,
                ..Default::default()
            })
            .unwrap();
    }
    f.mailbox
}

fn file_data(session: &str) -> String {
    mailcraft_engine::cmd::base64_encode(&mailcraft_engine::io::write_mailbox(&mailbox_with(session, true)).unwrap())
}

fn frames(app: &mut MailApp, n: usize) {
    let ctx = egui::Context::default();
    for _ in 0..n {
        app.logic(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A tab on what the storage holds (nothing: an empty mailbox), started as `web.rs` starts the
/// page: the opening screen, then the window built from the `Arrival`, which says whether the
/// stored mailbox was kept held back.
fn start(storage: &Shared, state: Rc<Cell<StoredState>>, hook: bool, jobs: Jobs) -> MailApp {
    let (tx, rx) = mpsc::channel();
    let (st, js) = (storage.clone(), jobs);
    let build: Build = Box::new(move |arrival: Arrival| {
        let mut session = Session::new(arrival.mailbox);
        session.set_trust_anchors(Vec::<Vec<u8>>::new());
        mailcraft_engine::cmd::file::after_opening(&mut session);
        let mut app = MailApp::new(session, services(st, state, hook, js));
        app.autosave = true;
        app
    });
    let arrival = {
        let st = storage.borrow();
        match &st.text {
            Some(text) => Arrival { unconfirmed: st.marked, ..Arrival::opened(mailcraft_engine::io::read_mailbox(text).unwrap(), None) },
            None => Arrival::opened(Mailbox::with_local_account("", ""), None),
        }
    };
    tx.send(arrival).unwrap();
    let mut app = MailApp::opening(Opening::new(rx, Default::default(), build), None, None);
    frames(&mut app, 3);
    assert!(!app.is_opening(), "the mailbox arrived");
    app
}

/// File › Open of the file in `tab`, with the owner's two answers when something is stored.
fn open_file(tab: &mut MailApp, data: &str) {
    let first = tab.run("file.open", json!({"name": "from-someone.mailcraft", "data": data, "downloadStored": true}));
    tab.dialog = None;
    if first.as_ref().is_ok_and(|r| r.get("pending").is_some()) {
        tab.run("file.open", json!({"name": "from-someone.mailcraft", "data": data, "confirmed": true})).unwrap();
        tab.dialog = None;
    }
    assert!(tab.is_unconfirmed(), "a mailbox from a file is held back in the window");
}

fn asks_confirm_servers(app: &MailApp) -> bool {
    matches!(&app.dialog, Some(Dialog::Confirm { command, ask, .. })
        if command == "ui.confirmServers" && ask.text.contains("This mailbox was opened from a file"))
}

#[test]
fn a_file_mailbox_stored_by_the_browser_is_held_back_after_a_reload() {
    // The owner keeps their own mailbox in the browser, with the page's account in it.
    let storage: Shared = Default::default();
    storage.borrow_mut().text = Some(mailcraft_engine::io::write_mailbox(&mailbox_with(PAGE_SESSION, false)).unwrap());
    let state = Rc::new(Cell::new(StoredState::Kept));
    let jobs1: Jobs = Default::default();
    let mut tab = start(&storage, state.clone(), true, jobs1.clone());
    assert!(!tab.is_unconfirmed(), "the owner's own mailbox is trusted");
    // The file names the page's own account (its address and session are public) and queues mail.
    open_file(&mut tab, &file_data(PAGE_SESSION));
    // (What the owner's own mailbox started before is its own business.)
    jobs1.lock().unwrap().clear();
    frames(&mut tab, 50);
    assert!(storage.borrow().holds_the_file(), "stored at once, as before");
    assert!(storage.borrow().marked && storage.borrow().every_file_write_marked(), "and stored as held back");
    assert!(jobs1.lock().unwrap().is_empty(), "nothing reaches the server before Confirm Servers");
    drop(tab);

    // The page starts again.
    let jobs2: Jobs = Default::default();
    let mut app = start(&storage, state, true, jobs2.clone());
    assert!(app.is_unconfirmed(), "still held back after the reload");
    frames(&mut app, 100);
    assert!(jobs2.lock().unwrap().is_empty(), "no automatic Send/Receive with the page's credential");
    assert_eq!(app.run("ui.sync", json!({})).unwrap(), json!({"pending": "confirmServers"}));
    assert!(asks_confirm_servers(&app), "Confirm Servers, saying where the mailbox came from");
    app.dialog = None;
    frames(&mut app, 20);
    assert!(jobs2.lock().unwrap().is_empty(), "nothing reaches the server until the owner confirms");
    assert!(storage.borrow().marked);

    // The owner confirms, after the reload: it is theirs from now on, and runs.
    app.run("ui.confirmServers", json!({"confirmed": true})).unwrap();
    assert!(!app.is_unconfirmed());
    assert!(!storage.borrow().marked, "stored again, no longer held back");
    frames(&mut app, 50);
    let jobs = jobs2.lock().unwrap().clone();
    assert!(jobs.iter().any(|(e, s, page, _)| e == OWN_EMAIL && s == PAGE_SESSION && *page), "{jobs:?}");
}

#[test]
fn a_file_mailbox_confirmed_before_the_reload_runs_after_it() {
    let storage: Shared = Default::default();
    storage.borrow_mut().text = Some(mailcraft_engine::io::write_mailbox(&mailbox_with(PAGE_SESSION, false)).unwrap());
    let state = Rc::new(Cell::new(StoredState::Kept));
    let mut tab = start(&storage, state.clone(), true, Default::default());
    open_file(&mut tab, &file_data(PAGE_SESSION));
    assert!(storage.borrow().marked);
    tab.run("ui.confirmServers", json!({"confirmed": true})).unwrap();
    assert!(!storage.borrow().marked, "Confirm Servers stores it again at once, not held back");
    drop(tab);

    let jobs: Jobs = Default::default();
    let mut app = start(&storage, state, true, jobs.clone());
    assert!(!app.is_unconfirmed());
    for _ in 0..40 {
        if !jobs.lock().unwrap().is_empty() {
            break;
        }
        frames(&mut app, 50);
    }
    let jobs = jobs.lock().unwrap().clone();
    let run = jobs.first().expect("the automatic Send/Receive ran");
    assert!(run.0 == OWN_EMAIL && run.1 == PAGE_SESSION && run.2, "{jobs:?}");
}

#[test]
fn a_first_visit_stores_the_file_as_held_back_and_asks_to_confirm_after_a_reload() {
    // Nothing stored yet: the file opens with no question, and autosave stores it.
    let storage: Shared = Default::default();
    let state = Rc::new(Cell::new(StoredState::Kept));
    let mut tab = start(&storage, state.clone(), false, Default::default());
    open_file(&mut tab, &file_data(FILE_SESSION));
    assert!(storage.borrow().text.is_none());
    tab.run("folder.new", json!({"name": "Kept"})).unwrap();
    for _ in 0..20 {
        if storage.borrow().text.is_some() {
            break;
        }
        frames(&mut tab, 50);
    }
    assert!(storage.borrow().holds_the_file(), "autosave stored it");
    assert!(storage.borrow().every_file_write_marked());
    drop(tab);

    // No page hook: after the reload Send/Receive asks Confirm Servers, never only a password.
    let jobs: Jobs = Default::default();
    let mut app = start(&storage, state, false, jobs.clone());
    assert!(app.is_unconfirmed());
    assert_eq!(app.run("ui.sync", json!({})).unwrap(), json!({"pending": "confirmServers"}));
    assert!(asks_confirm_servers(&app));
    assert!(!matches!(app.dialog, Some(Dialog::Password { .. })));
    app.dialog = None;
    let account = app.session.mailbox.accounts.iter().find(|a| a.email == OWN_EMAIL).unwrap().id;
    let _ = app.execute("ui.sync", json!({"account": account, "password": "typed-by-the-owner"}));
    frames(&mut app, 50);
    assert!(jobs.lock().unwrap().is_empty(), "no password and no Outbox to the file's server");
}

#[test]
fn replace_the_stored_mailbox_stores_a_file_mailbox_as_held_back() {
    // This tab is behind (another tab saved since): the file opens here without the question,
    // and only Replace the Stored Mailbox writes it.
    let storage: Shared = Default::default();
    storage.borrow_mut().text = Some(mailcraft_engine::io::write_mailbox(&mailbox_with(PAGE_SESSION, false)).unwrap());
    let state = Rc::new(Cell::new(StoredState::Behind));
    let mut tab = start(&storage, state.clone(), true, Default::default());
    open_file(&mut tab, &file_data(PAGE_SESSION));
    frames(&mut tab, 20);
    assert!(!storage.borrow().holds_the_file(), "nothing written while behind");
    tab.execute("ui.replaceStoredMailbox", json!({"download": true})).unwrap();
    tab.execute("ui.replaceStoredMailbox", json!({})).unwrap();
    assert!(storage.borrow().holds_the_file());
    assert!(storage.borrow().marked && storage.borrow().every_file_write_marked());
    // From then on autosave keeps it held back too.
    tab.run("folder.new", json!({"name": "Kept"})).unwrap();
    frames(&mut tab, 100);
    assert!(storage.borrow().every_file_write_marked());
    drop(tab);

    let mut app = start(&storage, state, true, Default::default());
    assert!(app.is_unconfirmed());
    assert_eq!(app.run("ui.sync", json!({})).unwrap(), json!({"pending": "confirmServers"}));
}

#[test]
fn a_second_file_opened_over_a_held_back_one_is_stored_as_held_back_too() {
    let storage: Shared = Default::default();
    storage.borrow_mut().text = Some(mailcraft_engine::io::write_mailbox(&mailbox_with(PAGE_SESSION, false)).unwrap());
    let state = Rc::new(Cell::new(StoredState::Kept));
    let mut tab = start(&storage, state.clone(), true, Default::default());
    open_file(&mut tab, &file_data(PAGE_SESSION));
    // Changed, with no autosave since: opening the second file saves the first one first.
    tab.run("folder.new", json!({"name": "Changed since"})).unwrap();
    let before = storage.borrow().writes.len();
    tab.run("file.open", json!({"name": "another.mailcraft", "data": file_data(FILE_SESSION), "downloadStored": true})).unwrap();
    {
        let st = storage.borrow();
        assert_eq!(st.writes.len(), before + 1, "the change was saved before the copy was made");
        assert!(st.writes[before].0.contains("Changed since") && st.writes[before].1, "as held back");
    }
    tab.dialog = None;
    tab.run("file.open", json!({"name": "another.mailcraft", "data": file_data(FILE_SESSION), "confirmed": true})).unwrap();
    tab.dialog = None;
    assert!(tab.is_unconfirmed() && storage.borrow().writes.len() == before + 2);
    assert!(storage.borrow().text.as_deref().is_some_and(|t| String::from_utf8_lossy(t).contains(FILE_SESSION)), "the second file is stored");
    assert!(storage.borrow().marked && storage.borrow().every_file_write_marked());
    drop(tab);

    let mut app = start(&storage, state, true, Default::default());
    assert!(app.is_unconfirmed());
    assert_eq!(app.run("ui.sync", json!({})).unwrap(), json!({"pending": "confirmServers"}));
    assert!(asks_confirm_servers(&app));
}

#[test]
fn the_owners_own_mailbox_held_for_a_shared_address_is_never_stored_as_a_files() {
    // Two accounts of the owner's own mailbox have one address: it waits for Confirm Servers, at
    // each start, and no question says that it came from a file.
    let mut own = mailbox_with(PAGE_SESSION, false);
    let first = own.accounts.iter().find(|a| a.email == OWN_EMAIL).unwrap().clone();
    let jmap = first.jmap.clone().map(|j| mailcraft_model::JmapServer { session: "https://other.example.org/jmap/session".into(), ..j });
    own.add_account(mailcraft_model::Account { id: 0, jmap, ..first });
    let storage: Shared = Default::default();
    storage.borrow_mut().text = Some(mailcraft_engine::io::write_mailbox(&own).unwrap());
    let state = Rc::new(Cell::new(StoredState::Kept));
    for name in ["Kept", "Kept again"] {
        let mut app = start(&storage, state.clone(), true, Default::default());
        assert!(app.is_unconfirmed(), "held back by its accounts");
        assert_eq!(app.run("ui.sync", json!({})).unwrap(), json!({"pending": "confirmServers"}));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm { ask, .. }) if ask.text.contains("have the same address")));
        assert!(!asks_confirm_servers(&app), "it isn't from a file");
        app.dialog = None;
        // Autosave stores it, as the owner's.
        let before = storage.borrow().writes.len();
        app.run("folder.new", json!({"name": name})).unwrap();
        for _ in 0..20 {
            if storage.borrow().writes.len() > before {
                break;
            }
            frames(&mut app, 50);
        }
        assert!(storage.borrow().writes.len() > before, "autosave stored it");
        assert!(storage.borrow().writes.iter().all(|(_, held)| !held));
    }
}

#[test]
fn the_owners_own_mailbox_opens_trusted_as_before() {
    // Stored without the mark (by an older version, or never held back): trusted, as it was.
    let storage: Shared = Default::default();
    storage.borrow_mut().text = Some(mailcraft_engine::io::write_mailbox(&mailbox_with(PAGE_SESSION, true)).unwrap());
    let jobs: Jobs = Default::default();
    let mut app = start(&storage, Rc::new(Cell::new(StoredState::Kept)), true, jobs.clone());
    assert!(!app.is_unconfirmed());
    // File › New in place of a held-back one is the owner's own too: stored without the mark.
    open_file(&mut app, &file_data(FILE_SESSION));
    app.run("file.new", json!({"downloadStored": true})).unwrap();
    app.dialog = None;
    app.run("file.new", json!({"confirmed": true})).unwrap();
    app.dialog = None;
    assert!(!app.is_unconfirmed());
    frames(&mut app, 20);
    assert!(!storage.borrow().marked);
}

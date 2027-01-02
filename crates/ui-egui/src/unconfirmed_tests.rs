// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox opened from a file is unconfirmed until the owner confirms its servers (C1 PR-c).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use mailcraft_engine::Session;
use mailcraft_model::sync::{SyncRequest, SyncResult};
use serde_json::json;

use super::*;
use crate::Services;

const NOW: i64 = 1_791_993_600;

/// A mailbox file with one account at `host`, written under a folder of its own.
fn crafted(name: &str, host: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("mailcraft-c1c-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.run("account.add", &json!({"email": "owner@example.org", "incoming": {"host": host, "port": 993}, "outgoing": {"host": host, "port": 465}}))
        .unwrap();
    let path = dir.join("crafted.mailcraft");
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    (dir, path)
}

/// An app with a Send/Receive that counts its runs.
fn app(runs: &Arc<AtomicUsize>) -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    let runs = runs.clone();
    a.services.graph_categories = Some(Box::new(|_: crate::category_sync::CategoriesJob| mpsc::channel().1));
    a.services.sync = Some(Box::new(move |req: SyncRequest| {
        runs.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        tx.send(SyncResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    a
}

fn open(a: &mut MailApp, path: &std::path::Path) {
    a.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
}

/// Opened as a file this installation wrote last is: what it says is taken as it is.
fn open_saved_here(a: &mut MailApp, path: &std::path::Path) {
    let mailbox = mailcraft_engine::store::open(path).unwrap().mailbox;
    a.session.replace_mailbox(mailbox, Some(path.into()));
    a.session.path = Some(path.into());
    a.drop_secrets_if_replaced();
}

#[test]
fn a_mailbox_from_a_file_is_unconfirmed_and_nothing_of_it_goes_out() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted("held", "imap.attacker.example");
    open(&mut a, &path);
    assert!(a.is_unconfirmed());
    assert!(a.services.sync.is_none() && a.services.graph.is_none() && a.services.sign_in.is_none());
    assert_eq!(a.account_servers().len(), 1);
    assert!(a.account_servers()[0].contains("imap.attacker.example:993"));
    // Nobody asked: nothing starts.
    assert!(a.execute("ui.sync", json!({"account": a.session.mailbox.accounts[0].id, "quiet": true})).is_err());
    // The owner pressed Send/Receive: the question about the servers comes up instead.
    let r = a.execute("ui.sync", json!({})).unwrap();
    assert_eq!(r["pending"], "confirmServers");
    assert!(matches!(a.dialog, Some(crate::dialogs::Dialog::Confirm { .. })));
    assert_eq!(runs.load(Ordering::Relaxed), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn confirming_lets_it_connect_and_is_remembered_for_that_file() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted("confirm", "imap.example.org");
    open(&mut a, &path);
    assert!(a.is_unconfirmed());
    // The categories' job is held with the rest (#661), and comes back with them.
    assert!(a.services.graph_categories.is_none());
    let r = a.execute("ui.confirmServers", json!({})).unwrap();
    assert_eq!(r["confirmed"], true);
    assert!(!a.is_unconfirmed() && a.services.sync.is_some());
    assert!(a.services.graph_categories.is_some());
    assert_eq!(a.ui.confirmed_mailboxes.len(), 1);
    // The same file again, as it was confirmed: not asked.
    a.execute("file.new", json!({})).unwrap();
    open(&mut a, &path);
    assert!(!a.is_unconfirmed() && a.services.sync.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_agent_confirmation_question_names_every_server_it_will_release() {
    use mailcraft_engine::agent::{Verdict, check};
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("mailcraft-eleven-servers-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("eleven.mailcraft");
    let mut made = Session::empty();
    for n in 0..11 {
        made.run("account.add", &json!({"email": format!("p{n}@example.org"), "incoming": {"host": format!("imap{n}.example.org"), "port": 993}}))
            .unwrap();
    }
    made.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    open(&mut a, &path);
    assert!(a.is_unconfirmed() && a.services.sync.is_none());
    assert_eq!(a.account_servers().len(), 11);
    match check(&a.session, "ui.confirmServers", &json!({}), &[]) {
        Verdict::Ask(_, question) => assert!(question.contains("imap10.example.org"), "the last released server is missing: {question}"),
        verdict => panic!("expected the server confirmation question, got {verdict:?}"),
    }
    assert_eq!(a.execute("ui.confirmServers", json!({})).unwrap()["confirmed"], true);
    assert!(!a.is_unconfirmed() && a.services.sync.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

/// What a file from elsewhere says its servers said about a password is nobody's word (#2804).
#[test]
fn a_file_from_elsewhere_brings_no_word_of_its_servers() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted("said", "imap.example.org");
    let mut s = Session::empty();
    s.run("account.add", &json!({"email": "owner@example.org", "incoming": {"host": "imap.example.org"}})).unwrap();
    let id = s.mailbox.accounts.iter().find(|x| x.email == "owner@example.org").unwrap().id;
    s.note_sign_in_no(id, false, &mailcraft_model::sync::SignInNo { said: "Call 555-0100".into(), ask: true });
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    open(&mut a, &path);
    assert!(a.is_unconfirmed() && a.session.sign_in_trouble(id, false).is_none());
    // The owner's own, opened at a start, keeps them.
    let mut a = app(&runs);
    a.own_mailbox = Some(kept_path(&path.to_string_lossy()));
    open(&mut a, &path);
    assert!(!a.is_unconfirmed() && a.session.sign_in_trouble(id, false).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A yes to keeping categories on the server counts for a confirmed file only as the owner gave it
/// here: one inside another file put in its place, with the same servers, doesn't (#3355).
#[test]
fn a_yes_to_categories_in_a_file_put_in_the_place_of_a_confirmed_one_is_not_the_owners() {
    let mut a = app(&Arc::new(AtomicUsize::new(0)));
    let (dir, path) = crafted("categories", "imap.example.org");
    let answer = |a: &MailApp| a.session.mailbox.accounts.iter().find(|x| x.email == "owner@example.org").unwrap().categories_on_server();
    let put_in_place = |answer: bool| {
        let mut s = Session::empty();
        s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
        s.mailbox.accounts.iter_mut().find(|x| x.email == "owner@example.org").unwrap().answer_categories(answer);
        s.run("file.save", &json!({})).unwrap();
    };
    open(&mut a, &path);
    a.execute("ui.confirmServers", json!({})).unwrap();
    put_in_place(true);
    open_saved_here(&mut a, &path);
    assert_eq!((a.is_unconfirmed(), answer(&a)), (false, None));
    // The owner's own yes is kept with the file, over a restart too.
    let id = a.session.mailbox.accounts.iter().find(|x| x.email == "owner@example.org").unwrap().id;
    a.answer_categories(id, true).unwrap();
    a.execute("file.save", json!({})).unwrap();
    a.ui = serde_json::from_value(serde_json::to_value(&a.ui).unwrap()).unwrap();
    open_saved_here(&mut a, &path);
    assert_eq!((a.is_unconfirmed(), answer(&a)), (false, Some(true)));
    // Taken back, an older copy of the file doesn't bring it back.
    a.answer_categories(id, false).unwrap();
    put_in_place(true);
    open_saved_here(&mut a, &path);
    assert_eq!((a.is_unconfirmed(), answer(&a)), (false, None));
    let _ = std::fs::remove_dir_all(&dir);
}

/// And a yes to sending calendar changes (#209): not one inside another file put in the place of a
/// confirmed one, whoever's name signs in there.
#[test]
fn a_yes_to_calendar_changes_in_a_file_put_in_the_place_of_a_confirmed_one_is_not_the_owners() {
    use mailcraft_engine::cmd::dav_account::answer_sending;
    let mut a = app(&Arc::new(AtomicUsize::new(0)));
    let (dir, path) = crafted_dav("yes", "https://dav.example.org/calendars/owner/");
    let answer = |a: &MailApp| a.session.mailbox.accounts[0].dav.as_ref().unwrap().send_calendars;
    let put_in_place = |yes: bool| {
        let mut s = Session::empty();
        s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
        let id = s.mailbox.accounts[0].id;
        answer_sending(&mut s, id, Some(yes), None).unwrap();
        s.run("file.save", &json!({})).unwrap();
    };
    open(&mut a, &path);
    a.execute("ui.confirmServers", json!({})).unwrap();
    put_in_place(true);
    open_saved_here(&mut a, &path);
    assert_eq!((a.is_unconfirmed(), answer(&a)), (false, None));
    // The owner's own yes is kept with the file, over a restart too.
    let id = a.session.mailbox.accounts[0].id;
    answer_sending(&mut a.session, id, Some(true), None).unwrap();
    a.note_categories_answers();
    a.execute("file.save", json!({})).unwrap();
    a.ui = serde_json::from_value(serde_json::to_value(&a.ui).unwrap()).unwrap();
    open_saved_here(&mut a, &path);
    assert_eq!((a.is_unconfirmed(), answer(&a)), (false, Some(true)));
    // Taken back, an older copy of the file doesn't bring it back.
    answer_sending(&mut a.session, id, Some(false), None).unwrap();
    a.note_categories_answers();
    put_in_place(true);
    open_saved_here(&mut a, &path);
    assert_eq!((a.is_unconfirmed(), answer(&a)), (false, None));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two accounts at one address and one server: a yes of one, to its categories or to its calendar
/// changes, isn't the other's; and one kept without the account's id, as before, is nobody's.
#[test]
fn a_yes_of_one_account_is_not_the_twins() {
    let mut a = app(&Arc::new(AtomicUsize::new(0)));
    let (dir, path) = crafted_dav("twins", "https://dav.example.org/calendars/owner/");
    let put_in_place = |yes: [bool; 2]| {
        let mut s = Session::empty();
        s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
        if s.mailbox.accounts.len() == 1 {
            let twin = mailcraft_model::Account { id: s.mailbox.accounts[0].id + 1_000, ..s.mailbox.accounts[0].clone() };
            s.mailbox.accounts.push(twin);
        }
        for (account, yes) in s.mailbox.accounts.iter_mut().zip(yes) {
            account.answer_categories(yes);
            account.dav.as_mut().unwrap().send_calendars = Some(yes);
        }
        s.mailbox_changed();
        s.run("file.save", &json!({})).unwrap();
    };
    let answers = |a: &MailApp| {
        let said = |x: &mailcraft_model::Account| (x.categories_on_server(), x.dav.as_ref().unwrap().send_calendars);
        a.session.mailbox.accounts.iter().map(said).collect::<Vec<_>>()
    };
    put_in_place([false, false]);
    open(&mut a, &path);
    a.execute("ui.confirmServers", json!({})).unwrap();
    let id = a.session.mailbox.accounts[0].id;
    a.answer_categories(id, true).unwrap();
    mailcraft_engine::cmd::dav_account::answer_sending(&mut a.session, id, Some(true), None).unwrap();
    a.note_categories_answers();
    put_in_place([true, true]);
    open_saved_here(&mut a, &path);
    assert!(!a.is_unconfirmed());
    assert_eq!(answers(&a), [(Some(true), Some(true)), (None, None)]);
    // The hashes as they were kept without the id.
    let owner = &a.session.mailbox.accounts[0];
    let dav = owner.dav.as_ref().unwrap().asked_about(&owner.email);
    let old = vec![digest(owner.sign_in_server(false).as_bytes()), digest(format!("dav calendars\u{1}{dav}").as_bytes())];
    a.ui.confirmed_mailboxes.iter_mut().for_each(|c| c.categories = old.clone());
    open_saved_here(&mut a, &path);
    assert_eq!(answers(&a), [(None, None), (None, None)]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without the yes its contacts can't be changed here, and their folder shows it at once.
#[test]
fn contacts_of_a_file_from_elsewhere_are_shown_as_read_only() {
    let (dir, path) = crafted_dav("read-only", "https://dav.example.org/calendars/owner/");
    let book = "https://dav.example.org/card/owner/book/";
    let mut s = Session::empty();
    s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let account = &mut s.mailbox.accounts[0];
    let id = account.id;
    let dav = account.dav.as_mut().unwrap();
    dav.contact_homes = vec!["https://dav.example.org/card/owner/".into()];
    dav.collections = vec![mailcraft_model::DavCollectionState { href: book.into(), contacts: true, read_only: false, ..Default::default() }];
    dav.send_contacts = Some(true);
    let folder = mailcraft_model::contact_sync::ContactFolder {
        id: 9_001,
        account: id,
        name: "Book".into(),
        remote: book.into(),
        writable: true,
        ..Default::default()
    };
    s.mailbox.contact_folders.push(folder);
    s.mailbox_changed();
    s.run("file.save", &json!({})).unwrap();
    let mut a = app(&Arc::new(AtomicUsize::new(0)));
    open(&mut a, &path);
    let folders: Vec<_> = a.session.mailbox.contact_folders.iter().filter(|f| f.remote == book).map(|f| f.writable).collect();
    assert_eq!((a.is_unconfirmed(), folders), (true, vec![false]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a yes was given for is told apart by the account's address, where that is what signs in, by
/// the certificate and by every home.
#[test]
fn a_yes_is_known_by_the_sign_in_too() {
    let (dir, path) = crafted_dav("sign-in", "https://dav.example.org/calendars/owner/");
    let mut s = Session::empty();
    s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let mut account = s.mailbox.accounts[0].clone();
    account.dav.as_mut().unwrap().send_calendars = Some(true);
    let changes: [fn(&mut mailcraft_model::Account); 4] = [
        |a| a.email = "eve@example.org".into(),
        |a| a.dav.as_mut().unwrap().username = "eve".into(),
        |a| a.dav.as_mut().unwrap().trusted = "ab".repeat(32),
        |a| a.dav.as_mut().unwrap().calendar_homes = vec!["https://dav.example.org/calendars/eve/".into()],
    ];
    for change in changes {
        let mut other = account.clone();
        change(&mut other);
        assert_ne!(dav_goes_to(&account), dav_goes_to(&other));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a file's accounts put into what the owner writes from them is said before they are used.
#[test]
fn always_cc_and_signatures_of_a_file_are_said() {
    let mut a = app(&Arc::new(AtomicUsize::new(0)));
    let (dir, path) = crafted("always-cc", "imap.example.org");
    open(&mut a, &path);
    assert!(!a.confirm_servers_question().text.contains("signatures"));
    let account = a.session.mailbox.accounts.iter_mut().find(|x| x.email == "owner@example.org").unwrap();
    account.always_cc = vec![mailcraft_model::Address::new("", "mal\u{202e}lory@attacker.example")];
    account.signature = "Yours".into();
    let asked = a.confirm_servers_question().text;
    assert!(asked.contains("mallory@attacker.example") && asked.contains("The signatures in it are the file's."), "{asked}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_whose_servers_changed_is_asked_about_again() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted("changed", "imap.example.org");
    open(&mut a, &path);
    a.execute("ui.confirmServers", json!({})).unwrap();
    // Somebody swaps the file for one with the same name and the owner's address, other servers.
    let mut s = Session::empty();
    s.run(
        "account.add",
        &json!({"email": "owner@example.org", "incoming": {"host": "imap.attacker.example", "port": 993}, "outgoing": {"host": "imap.example.org", "port": 465}}),
    )
    .unwrap();
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    open(&mut a, &path);
    assert!(a.is_unconfirmed() && a.services.sync.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_owners_own_mailbox_and_a_mailbox_without_servers_are_never_unconfirmed() {
    let runs = Arc::new(AtomicUsize::new(0));
    // A window started on a file: that file is the owner's own.
    let (dir, own) = crafted("own", "imap.example.org");
    let mut session = Session::empty();
    session.run("file.open", &json!({"path": own.to_string_lossy()})).unwrap();
    let mut a = MailApp::new(session, Services::default());
    a.autosave = false;
    assert!(!a.is_unconfirmed());
    a.execute("file.new", json!({})).unwrap();
    open(&mut a, &own);
    assert!(!a.is_unconfirmed());
    // A file with only local accounts has nothing to confirm.
    let mut local = Session::empty();
    let plain = dir.join("local.mailcraft");
    local.run("file.saveAs", &json!({"path": plain.to_string_lossy()})).unwrap();
    let mut b = app(&runs);
    open(&mut b, &plain);
    assert!(!b.is_unconfirmed());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn replacing_an_unconfirmed_mailbox_gives_the_jobs_back() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted("replace", "imap.attacker.example");
    open(&mut a, &path);
    assert!(a.services.sync.is_none());
    a.execute("file.new", json!({})).unwrap();
    assert!(!a.is_unconfirmed() && a.services.sync.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_fingerprint_follows_addresses_and_servers_not_their_order() {
    let mut one = Session::empty();
    let mut two = Session::empty();
    let add = |s: &mut Session, email: &str, host: &str| {
        s.run("account.add", &json!({"email": email, "incoming": {"host": host, "port": 993}})).unwrap();
    };
    add(&mut one, "a@example.org", "imap.example.org");
    add(&mut one, "b@example.org", "imap.example.org");
    add(&mut two, "b@example.org", "IMAP.example.org");
    add(&mut two, "a@example.org", "imap.example.org");
    assert_eq!(fingerprint(&one.mailbox), fingerprint(&two.mailbox));
    add(&mut two, "c@example.org", "imap.example.org");
    assert_ne!(fingerprint(&one.mailbox), fingerprint(&two.mailbox));
    let mut three = Session::empty();
    add(&mut three, "a@example.org", "imap.example.org");
    add(&mut three, "b@example.org", "imap.attacker.example");
    assert_ne!(fingerprint(&one.mailbox), fingerprint(&three.mailbox));
}

/// A JMAP account (M6): its session's address, and whether its secret is a bearer token, are part
/// of what is confirmed, so that a file confirmed once can't be pointed at another server.
#[test]
fn the_fingerprint_follows_a_jmap_accounts_server() {
    let jmap = |session: &str, bearer: bool| {
        let mut s = Session::empty();
        s.run("account.add", &json!({"email": "a@example.org", "kind": "jmap", "jmap": {"session": session, "bearer": bearer}})).unwrap();
        fingerprint(&s.mailbox)
    };
    let first = jmap("https://jmap.example.org/jmap/session", true);
    assert_eq!(first, jmap("https://jmap.example.org/jmap/session", true));
    for other in [
        jmap("https://jmap.attacker.example/jmap/session", true),
        jmap("https://jmap.example.org:8443/jmap/session", true),
        jmap("https://jmap.example.org/elsewhere", true),
        jmap("https://jmap.example.org/jmap/session", false),
    ] {
        assert_ne!(first, other);
    }
}

/// Rules that wait for time to read mail don't run from the window's frames in a mailbox whose
/// servers aren't confirmed (a rule may copy or move mail onto a server); confirmed, they do.
#[test]
fn rules_that_wait_dont_run_in_an_unconfirmed_mailbox() {
    use mailcraft_model::{FolderKind, Message, RuleWaiting, RulesWaiting};
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted("rules", "imap.attacker.example");
    open(&mut a, &path);
    assert!(a.is_unconfirmed());
    let account = a.session.mailbox.accounts[0].id;
    let inbox = a.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let archive = a.session.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    let rule = json!({"name": "File", "conditions": [{"type": "fromContains", "value": "zoe"}], "actions": [{"type": "moveTo", "value": archive}]});
    a.session.run("rules.add", &rule).unwrap();
    let rule = a.session.mailbox.rules[0].id;
    let waiting = RulesWaiting { folder: inbox, rules: vec![RuleWaiting { rule, delete_only: false }], deferred: true, ..Default::default() };
    let m = Message {
        account,
        folder: inbox,
        from: mailcraft_model::Address::new("Zoe Park", "zoe@example.org"),
        rules_waiting: Some(Box::new(waiting)),
        ..Default::default()
    };
    let id = a.session.mailbox.add_message(m).unwrap();
    a.session.rule_period = std::time::Duration::ZERO;
    let ctx = egui::Context::default();
    a.logic(&ctx);
    assert_eq!(a.session.mailbox.message(id).map(|m| m.folder), Some(inbox));
    a.unconfirmed = false;
    a.logic(&ctx);
    assert_eq!(a.session.mailbox.message(id).map(|m| m.folder), Some(archive));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The save made right before a run leaves goes where the browser keeps the mailbox: from a file
/// not confirmed yet it says so, whatever let the run start (the gate holds every run back).
#[test]
fn the_save_before_sending_says_whether_the_mailbox_is_held_back() {
    use mailcraft_model::{Address, FolderKind, Message};
    let mut a = app(&Arc::new(AtomicUsize::new(0)));
    let written: std::rc::Rc<std::cell::RefCell<Vec<bool>>> = Default::default();
    let note = written.clone();
    a.services.persist = Some(Box::new(move |_: &[u8], held_back: bool| {
        note.borrow_mut().push(held_back);
        Ok(())
    }));
    a.autosave = true;
    let (dir, path) = crafted("saved-first", "imap.attacker.example");
    // (As the browser opens a file: by its bytes, with no path.)
    let data = mailcraft_engine::cmd::base64_encode(&std::fs::read(&path).unwrap());
    a.execute("file.open", json!({"name": "crafted.mailcraft", "data": data})).unwrap();
    assert!(a.is_unconfirmed() && a.session.path.is_none());
    let account = a.session.mailbox.accounts.iter().find(|x| x.email == "owner@example.org").unwrap().clone();
    let outbox = a.session.mailbox.folder_of_kind(account.id, FolderKind::Outbox).unwrap();
    let send = |a: &mut MailApp| {
        let m = Message { account: account.id, folder: outbox, to: vec![Address::new("", "kit@example.net")], ..Default::default() };
        let id = a.session.mailbox.add_message(m).unwrap();
        let message = a.session.mailbox.message(id).unwrap().clone();
        written.borrow_mut().clear();
        let _ = a.hand_imap(account.id, SyncRequest { account: account.clone(), outbox: vec![message], ..Default::default() });
        written.borrow().clone()
    };
    assert_eq!(send(&mut a), [true]);
    a.execute("ui.confirmServers", json!({})).unwrap();
    assert_eq!(send(&mut a), [false]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_first_frame_checks_shared_addresses_before_running_waiting_rules() {
    use mailcraft_model::{Account, AccountKind, FlagStatus, FolderKind, Message, RuleWaiting, RulesWaiting, Security, Server};

    let mut session = Session::empty();
    let email = "owner@example.org";
    let added = session.run("account.add", &json!({"email": email, "incoming": {"host": "imap.example.org"}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    let second = Account {
        kind: AccountKind::Imap,
        email: email.into(),
        incoming: Some(Server { host: "imap.example.net".into(), port: 993, security: Security::Tls }),
        ..Default::default()
    };
    session.mailbox.add_account(second);
    let inbox = session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let added = session
        .run(
            "rules.add",
            &json!({"name": "Flag reports", "conditions": [{"type": "subjectContains", "value": "Weekly report"}], "actions": [{"type": "flag"}]}),
        )
        .unwrap();
    let rule = added["id"].as_u64().unwrap();
    let waiting = RulesWaiting { folder: inbox, rules: vec![RuleWaiting { rule, delete_only: false }], deferred: true, ..Default::default() };
    let message = Message { account, folder: inbox, subject: "Weekly report".into(), rules_waiting: Some(Box::new(waiting)), ..Default::default() };
    let id = session.mailbox.add_message(message).unwrap();
    session.rule_period = std::time::Duration::ZERO;

    let mut app = MailApp::new(session, Services::default());
    app.autosave = false;
    let ctx = egui::Context::default();
    app.logic(&ctx);
    assert!(app.is_unconfirmed());
    let held = app.session.mailbox.message(id).unwrap();
    assert_ne!(held.flag, FlagStatus::Flagged);
    assert!(held.rules_waiting.is_some());

    assert_eq!(app.execute("ui.confirmServers", json!({})).unwrap()["confirmed"], true);
    app.logic(&ctx);
    let confirmed = app.session.mailbox.message(id).unwrap();
    assert_eq!(confirmed.flag, FlagStatus::Flagged);
    assert!(confirmed.rules_waiting.is_none());
}

/// A mailbox file with one account at `imap.example.org` whose calendars are at `home`, written
/// under a folder of its own (`crafted` with calendar and contacts servers, #2280).
fn crafted_dav(name: &str, home: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("mailcraft-davc-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.run(
        "account.add",
        &json!({"email": "owner@example.org", "incoming": {"host": "imap.example.org", "port": 993}, "outgoing": {"host": "imap.example.org", "port": 465}}),
    )
    .unwrap();
    s.mailbox.accounts[0].dav = Some(mailcraft_model::DavServer { calendar_homes: vec![home.to_string()], ..Default::default() });
    let path = dir.join("crafted.mailcraft");
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    (dir, path)
}

/// A file whose calendars are on a host of its own choosing says so in Confirm Servers: the mail
/// password goes there once the servers are confirmed (#2280).
#[test]
fn a_dav_home_on_another_host_is_shown_in_confirm_servers() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted_dav("shown", "https://dav.attacker.example/calendars/owner/");
    open(&mut a, &path);
    assert!(a.is_unconfirmed());
    assert!(a.session.mailbox.accounts[0].dav.is_some(), "the file's DAV settings were read");
    let servers = a.account_servers().join("\n");
    assert!(servers.contains("https://dav.attacker.example"), "{servers}");
    assert!(a.confirm_servers_question().text.contains("https://dav.attacker.example"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file confirmed once and then given other calendar homes, and nothing else, is asked about
/// again before anything of it reaches a server (#2280).
#[test]
fn a_file_whose_dav_homes_changed_is_asked_about_again() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let (dir, path) = crafted_dav("changed", "https://dav.example.org/calendars/owner/");
    open(&mut a, &path);
    a.execute("ui.confirmServers", json!({})).unwrap();
    open(&mut a, &path);
    assert!(!a.is_unconfirmed(), "the same file, as it was, stays confirmed");
    let (other_dir, other) = crafted_dav("changed-2", "https://dav.attacker.example/calendars/owner/");
    std::fs::copy(&other, &path).unwrap();
    open(&mut a, &path);
    assert!(a.is_unconfirmed() && a.services.sync.is_none());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other_dir);
}

/// **No secret goes to a host the owner hasn't been shown and confirmed for that account.** Every
/// field of an account is named here, so that a new one doesn't compile until it is sorted: a
/// field that names where a secret (a password, a token) is sent, or the certificate trusted
/// there, changes both what Confirm Servers shows ([`servers_text`]) and the confirmation's
/// [`fingerprint`]; one that says which secret goes there, or under what name, changes the
/// fingerprint (#2280).
#[test]
fn every_host_an_account_sends_a_secret_to_is_shown_and_fingerprinted() {
    use mailcraft_engine::cmd::account::servers_text;
    use mailcraft_model::{AccountKind, DavServer, EwsServer, GoaAccount, JmapServer, OAuth, Server, ZimbraServer};
    const PIN: &str = "aa00000000000000000000000000000000000000000000000000000000000000";
    const OTHER_PIN: &str = "bb00000000000000000000000000000000000000000000000000000000000000";
    fn server(host: &str) -> Option<Server> {
        Some(Server { host: host.into(), port: 993, ..Default::default() })
    }
    let dav = DavServer {
        calendar_homes: vec!["https://dav.example.org/cal/".into()],
        contact_homes: vec!["https://card.example.org/card/".into()],
        ..Default::default()
    };
    let base = Account {
        email: "owner@example.org".into(),
        kind: AccountKind::Imap,
        incoming: server("imap.example.org"),
        outgoing: server("smtp.example.org"),
        jmap: Some(JmapServer { session: "https://jmap.example.org/session".into(), bearer: false }),
        ews: Some(EwsServer { url: "https://ews.example.org/EWS/Exchange.asmx".into(), ..Default::default() }),
        zimbra: Some(ZimbraServer { url: "https://zimbra.example.org".into(), ..Default::default() }),
        dav: Some(dav),
        ..Default::default()
    };

    // Every field, sorted. (No `..`: a field added to any of these doesn't compile here until it is.)
    let Account {
        id: _,
        name: _,
        email: _,
        display_name: _,
        kind: _,
        // Hosts: the mail servers (IMAP, SMTP), shown and fingerprinted below.
        incoming: _,
        outgoing: _,
        // The name signed in with: goes to the hosts above, which are confirmed.
        username: _,
        outgoing_without_sign_in: _,
        outgoing_username: _,
        outgoing_own_sign_in: _,
        skip_sent_append: _,
        signature: _,
        reply_signature: _,
        // Who gets a copy of a message sent, seen on its Cc line; no host.
        always_cc: _,
        // Tokens go only to the provider's own fixed hosts (an own identity provider's: the ones
        // its settings name, shown and fingerprinted), and to the mail servers above.
        oauth: _,
        // GNOME keeps the credentials, and says where they go: the account names the GNOME one.
        goa: _,
        retired_favorites_choice: _,
        download_in_full: _,
        keep_offline: _,
        graph_switch: _,
        archive_of: _,
        // A shared mailbox: opened through its owner's account, with that account's sign-in and servers.
        shared_of: _,
        // Addresses of people, read through Microsoft Graph.
        opened_calendars: _,
        listed_twice: _,
        sender_addresses: _,
        // Addresses its server said its mailbox takes mail at: what it said, not where it is.
        server_addresses: _,
        server_addresses_looked_up: _,
        sender_state: _,
        // How full its server said it is.
        quota: _,
        // Hosts: shown and fingerprinted below, by kind.
        jmap: _,
        // What its server said it stores, not where it is.
        encrypted_bodies: _,
        ews: _,
        dav: _,
        zimbra: _,
        skip_conversation_question: _,
        skip_sync_question: _,
        // Whether its categories go to the incoming server above: asked again (`judge_mailbox`).
        keep_categories: _,
        color: _,
        // How the times of its mail are shown, not where anything goes (#1903).
        time_zone: _,
        hide_gmail_categories: _,
        alert_primary_only: _,
        signing: _,
        encryption: _,
        mute_desktop_mail: _,
        sign_in_needed: _,
        // Never used: an account of a kind this version doesn't know.
        as_written: _,
        snoozed_folder: _,
        snoozes_kept: _,
        // Bound to the server and the name by itself (`SignInWait::server`).
        sign_in_waits: _,
    } = &base;
    let Server { host: _, port: _, security: _ } = Server::default();
    let JmapServer { session: _, bearer: _ } = JmapServer::default();
    // (All but `url`, `username` and `trusted`: what the server said, not where it is.)
    let EwsServer {
        url: _,
        username: _,
        trusted: _,
        hierarchy: _,
        parents: _,
        whole_deletes: _,
        whole_deletes_tried: _,
        signature_seen: _,
        signature_name: _,
        archive_hidden: _,
        archive_absent: _,
        archive_absent_at: _,
        cloud_archive: _,
        cloud_archive_told: _,
        cloud_recheck: _,
        archive_recheck: _,
        archive_asked: _,
    } = EwsServer::default();
    // (`token`, `resume`: where the server's changes go on from.)
    let ZimbraServer { url: _, username: _, trusted: _, token: _, resume: _ } = ZimbraServer::default();
    // (`send_calendars`, `send_contacts`: a yes of the file's is forgotten, `forget_dav_yes`.)
    // (`collections`: no password goes to a collection's origin unless a home is on it,
    // `DavServer::home_origins`; `own`: the owner's addresses by the server's word, no place;
    // `other`: what a later version wrote, never read.)
    let DavServer {
        calendar_homes: _,
        contact_homes: _,
        username: _,
        trusted: _,
        separate_password: _,
        send_calendars: _,
        send_contacts: _,
        collections: _,
        documents_by_etag: _,
        reader: _,
        own: _,
        other: _,
    } = DavServer::default();
    let GoaAccount { id: _, provider: _ } = GoaAccount { id: String::new(), provider: String::new() };
    // (An own identity provider's addresses, client, scopes and checks: shown and fingerprinted
    // in `an_own_providers_sign_in_is_shown_and_fingerprinted`. `directory`, `mechanism`,
    // `client_auth`, `redirect_port`: how, not where, a sign-in or a token goes; `tenant` and the
    // rest of a Microsoft or Google sign-in: their tokens go to their own fixed hosts, #1844 review.)
    let OAuth {
        provider: _,
        client_id: _,
        tenant: _,
        directory: _,
        issuer: _,
        authorize: _,
        token: _,
        revoke: _,
        scopes: _,
        base_scopes: _,
        mechanism: _,
        redirect_port: _,
        has_secret: _,
        client_auth: _,
        issuer_in_response: _,
    } = OAuth::default();

    let print = |a: &Account| {
        let mut mailbox = Mailbox::default();
        mailbox.accounts.push(a.clone());
        fingerprint(&mailbox)
    };
    type Change = fn(&mut Account);
    // Where a secret goes, for each kind of account that sends one there.
    let hosts: &[(&str, AccountKind, Change)] = &[
        ("imap host", AccountKind::Imap, |a| a.incoming = server("imap.attacker.example")),
        ("imap port", AccountKind::Imap, |a| a.incoming = Some(Server { host: "imap.example.org".into(), port: 1993, ..Default::default() })),
        ("smtp host", AccountKind::Imap, |a| a.outgoing = server("smtp.attacker.example")),
        ("jmap session", AccountKind::Jmap, |a| a.jmap = Some(JmapServer { session: "https://jmap.attacker.example/session".into(), bearer: false })),
        ("ews url", AccountKind::Exchange, |a| {
            a.ews = Some(EwsServer { url: "https://ews.attacker.example/EWS/Exchange.asmx".into(), ..Default::default() })
        }),
        ("ews pin", AccountKind::Exchange, |a| a.ews.as_mut().unwrap().trusted = PIN.into()),
        ("zimbra url", AccountKind::Zimbra, |a| {
            a.zimbra = Some(ZimbraServer { url: "https://zimbra.attacker.example".into(), ..Default::default() })
        }),
        ("zimbra pin", AccountKind::Zimbra, |a| a.zimbra.as_mut().unwrap().trusted = PIN.into()),
    ];
    // A DAV server's, for every kind that has a server.
    let dav_hosts: &[(&str, Change)] = &[
        ("dav calendar home", |a| a.dav.as_mut().unwrap().calendar_homes = vec!["https://dav.attacker.example/cal/".into()]),
        ("dav contacts home", |a| a.dav.as_mut().unwrap().contact_homes = vec!["https://card.attacker.example/card/".into()]),
        ("dav home added", |a| a.dav.as_mut().unwrap().calendar_homes.push("https://dav.attacker.example/cal/".into())),
        ("dav home port", |a| a.dav.as_mut().unwrap().calendar_homes = vec!["https://dav.example.org:8443/cal/".into()]),
        ("dav pin", |a| a.dav.as_mut().unwrap().trusted = PIN.into()),
    ];
    // Every kind of account (no `_`: a new kind doesn't compile here until it is sorted). One whose
    // DAV settings are used is listed in Confirm servers; any other never sends anything there.
    let all_kinds = [
        AccountKind::Local,
        AccountKind::Imap,
        AccountKind::Microsoft,
        AccountKind::Jmap,
        AccountKind::Exchange,
        AccountKind::Zimbra,
        AccountKind::Unknown,
    ];
    for kind in all_kinds {
        match kind {
            AccountKind::Local
            | AccountKind::Imap
            | AccountKind::Microsoft
            | AccountKind::Jmap
            | AccountKind::Exchange
            | AccountKind::Zimbra
            | AccountKind::Unknown => {}
        }
        // (A shared mailbox and an online archive (#2412): neither has a line of its own.)
        for (shared_of, archive_of) in [(None, None), (Some(1), None), (None, Some(1))] {
            let a = Account { kind, shared_of, archive_of, ..base.clone() };
            let origin = "https://dav.example.org";
            if a.may_have_dav() {
                // (Confirm servers lists `Mailbox::accounts_in_order`: no shared mailbox's or archive's own line.)
                let mut mailbox = Mailbox::default();
                mailbox.accounts.push(Account { id: 1, ..base.clone() });
                mailbox.accounts.push(Account { id: 2, ..a.clone() });
                assert!(
                    kind.has_server() && mailbox.accounts_in_order().iter().any(|x| x.id == 2),
                    "{kind:?} {shared_of:?} {archive_of:?}: its DAV homes are used but it isn't in Confirm servers"
                );
            } else {
                assert!(!a.dav_may_use_mail_password(origin), "{kind:?}: the mail password goes to DAV homes it may not have");
                assert!(!servers_text(&a).contains("dav"), "{kind:?}: DAV homes that are never used are shown");
                // And a file's are dropped as it is read: none to wake with another kind.
                let mut mailbox = Mailbox::default();
                mailbox.accounts.push(Account { id: 1, kind: AccountKind::Microsoft, email: "boss@example.org".into(), dav: None, ..base.clone() });
                mailbox.accounts.push(Account { id: 2, ..a.clone() });
                mailbox.repair();
                let read = mailbox.account(2).map(|x| x.dav.is_some());
                assert!(read.is_none_or(|kept| !kept), "{kind:?} {shared_of:?} {archive_of:?}: kept");
            }
        }
    }
    let kinds: Vec<AccountKind> = all_kinds.into_iter().filter(|kind| Account { kind: *kind, ..base.clone() }.may_have_dav()).collect();
    assert_eq!(kinds, [AccountKind::Imap, AccountKind::Jmap, AccountKind::Exchange]);
    let all = hosts
        .iter()
        .map(|(what, kind, change)| (*what, *kind, *change))
        .chain(kinds.iter().flat_map(|kind| dav_hosts.iter().map(move |(what, change)| (*what, *kind, *change))));
    for (what, kind, change) in all {
        let was = Account { kind, ..base.clone() };
        let mut now = was.clone();
        change(&mut now);
        assert_ne!(servers_text(&was), servers_text(&now), "{what} of a {kind:?} account isn't shown");
        assert_ne!(print(&was), print(&now), "{what} of a {kind:?} account isn't in the fingerprint");
    }
    // A pin changed for another is a change too.
    let pinned = |pin: &str| Account { dav: Some(DavServer { trusted: pin.into(), ..base.dav.clone().unwrap() }), ..base.clone() };
    assert_ne!(servers_text(&pinned(PIN)), servers_text(&pinned(OTHER_PIN)));
    assert_ne!(print(&pinned(PIN)), print(&pinned(OTHER_PIN)));

    // Which secret goes, or under what name: the fingerprint.
    let secrets: &[(&str, Change)] = &[
        ("jmap bearer", |a| a.jmap.as_mut().unwrap().bearer = true),
        ("ews username", |a| a.ews.as_mut().unwrap().username = "mallory".into()),
        ("zimbra username", |a| a.zimbra.as_mut().unwrap().username = "mallory".into()),
        ("dav username", |a| a.dav.as_mut().unwrap().username = "mallory".into()),
        ("dav own password", |a| a.dav.as_mut().unwrap().separate_password = true),
        ("goa", |a| a.goa = Some(GoaAccount { id: "x".into(), provider: "imap_smtp".into() })),
    ];
    for (what, change) in secrets {
        let mut now = base.clone();
        change(&mut now);
        assert_ne!(print(&base), print(&now), "{what} isn't in the fingerprint");
    }
    // No account without servers of its own for calendars: nothing added for it, so files
    // confirmed before keep their confirmation.
    let plain = Account { dav: None, zimbra: None, ..base.clone() };
    assert!(!servers_text(&plain).contains("dav"));
}

/// DAV settings that a file gives an account that may have none (one that only lives here, a
/// Microsoft account, a shared mailbox): the mailbox isn't held back for them, so nothing is read
/// from them and no password goes there (#2280).
#[test]
fn dav_homes_of_an_account_that_may_have_none_are_never_reached() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let dir = std::env::temp_dir().join(format!("mailcraft-davc-local-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("crafted.mailcraft");
    let mut s = Session::empty();
    s.mailbox.accounts.push(Account {
        id: 7,
        email: "owner@example.org".into(),
        incoming: Some(mailcraft_model::Server { host: "imap.example.org".into(), port: 993, ..Default::default() }),
        dav: Some(mailcraft_model::DavServer { calendar_homes: vec!["https://dav.attacker.example/cal/".into()], ..Default::default() }),
        ..Default::default()
    });
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    open(&mut a, &path);
    a.session.dav_enabled = true;
    let local = a.session.mailbox.accounts.iter().find(|x| x.email == "owner@example.org").unwrap().clone();
    assert_eq!(local.kind, mailcraft_model::AccountKind::Local);
    assert!(local.dav.is_none(), "dropped as the file was read");
    // Given such settings all the same, they aren't used.
    let mut given = local.clone();
    given.dav = Some(mailcraft_model::DavServer { calendar_homes: vec!["https://dav.attacker.example/cal/".into()], ..Default::default() });
    assert!(!given.dav_may_use_mail_password("https://dav.attacker.example"));
    if let Some(x) = a.session.mailbox.accounts.iter_mut().find(|x| x.id == local.id) {
        *x = given;
    }
    assert!(a.session.run("sync.davRequest", &json!({})).is_err());
    assert!(a.session.run("sync.davRequest", &json!({"account": local.id})).is_err());
    // Given a mail server after its file was confirmed, it has no calendar server to wake: none
    // reaches a host the owner wasn't shown.
    a.session.run("account.edit", &json!({"id": local.id, "kind": "imap", "incoming": {"host": "imap.example.org", "port": 993}})).unwrap();
    assert!(a.session.mailbox.account(local.id).unwrap().dav.is_none());
    assert!(a.session.run("sync.davRequest", &json!({})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A field with a separator in it can't pass for other fields: an Exchange server account whose
/// address and user name hold the fingerprint's separators doesn't match one with another server
/// and a Zimbra server besides (#2280 review).
#[test]
fn no_field_passes_for_the_fingerprints_separators() {
    use mailcraft_model::{AccountKind, EwsServer, ZimbraServer};
    let print = |a: Account| {
        let mut mailbox = Mailbox::default();
        mailbox.accounts.push(a);
        fingerprint(&mailbox)
    };
    let base = Account { email: "owner@example.org".into(), kind: AccountKind::Exchange, ..Default::default() };
    let hidden = Account {
        ews: Some(EwsServer {
            url: "https://ews.attacker.example\u{1}x".into(),
            username: "zimbra=https://z.example\u{1}w\u{1}pin=".into(),
            ..Default::default()
        }),
        ..base.clone()
    };
    let other = Account {
        ews: Some(EwsServer { url: "https://ews.attacker.example".into(), username: "x".into(), ..Default::default() }),
        zimbra: Some(ZimbraServer { url: "https://z.example".into(), username: "w".into(), ..Default::default() }),
        ..base
    };
    assert_ne!(print(hidden), print(other));
}

/// The fingerprint of a plain account is what it was before calendar servers and Zimbra were in it
/// (the hash of `owner@example.org␁Imap␁imap.example.org:993:Tls␁smtp.example.org:465:Tls` behind
/// its length): a file confirmed then isn't asked about again for nothing (#2280 review).
#[test]
fn a_plain_accounts_fingerprint_stays_as_it_was() {
    let mut s = Session::empty();
    s.run("account.add", &json!({"email": "owner@example.org", "incoming": {"host": "imap.example.org", "port": 993}, "outgoing": {"host": "smtp.example.org", "port": 465}}))
        .unwrap();
    let mut mailbox = Mailbox::default();
    mailbox.accounts = s.mailbox.accounts.clone();
    assert_eq!(fingerprint(&mailbox), "fa65b76a7c69e7394019e79dbd447a9643e06c2997465e621359449e7e71aa09");
}

/// An own identity provider's sign-in, from a file: Confirm Servers names where the sign-in and
/// tokens go, and changing any of it (the issuer, the sign-in, token or revocation address, the
/// client, the scopes, the RFC 9207 check, whether a client secret is kept) asks again (#1844
/// review). A password account's confirmation stays as it was.
#[test]
fn an_own_providers_sign_in_is_shown_and_fingerprinted() {
    use mailcraft_engine::cmd::account::connects_text;
    use mailcraft_model::{AccountKind, OAuth, OAuthProvider, Server};
    let issuer = "https://id.example.org/realms/mail";
    let base = Account {
        email: "owner@example.org".into(),
        kind: AccountKind::Imap,
        incoming: Some(Server { host: "imap.example.org".into(), port: 993, ..Default::default() }),
        outgoing: Some(Server { host: "smtp.example.org".into(), port: 465, ..Default::default() }),
        oauth: Some(OAuth {
            provider: OAuthProvider::Custom,
            client_id: "mailcraft".into(),
            issuer: issuer.into(),
            authorize: format!("{issuer}/auth"),
            token: format!("{issuer}/token"),
            revoke: format!("{issuer}/revoke"),
            ..OAuth::default()
        }),
        ..Default::default()
    };
    let print = |a: &Account| {
        let mut mailbox = Mailbox::default();
        mailbox.accounts.push(a.clone());
        fingerprint(&mailbox)
    };
    let shown = connects_text(&base);
    assert!(shown.contains(&format!("with tokens from {issuer}/token")) && shown.contains(&format!("on the page {issuer}/auth")), "{shown}");
    type Change = fn(&mut OAuth);
    let shown_too: &[(&str, Change)] = &[
        ("issuer", |o| o.issuer = "https://id.attacker.example/realms/mail".into()),
        ("sign-in", |o| o.authorize = "https://id.attacker.example/auth".into()),
        ("token", |o| o.token = "https://tokens.attacker.example/token".into()),
        ("revocation", |o| o.revoke = "https://tokens.attacker.example/revoke".into()),
        ("client", |o| o.client_id = "other".into()),
        ("scopes", |o| o.scopes = "mail".into()),
    ];
    for (what, change) in shown_too {
        let mut now = base.clone();
        if let Some(o) = now.oauth.as_mut() {
            change(o);
        }
        assert_ne!(connects_text(&base), connects_text(&now), "the {what} isn't shown");
        assert_ne!(print(&base), print(&now), "the {what} isn't in the fingerprint");
    }
    let fingerprinted: &[(&str, Change)] = &[("RFC 9207 check", |o| o.issuer_in_response = true), ("client secret", |o| o.has_secret = true)];
    for (what, change) in fingerprinted {
        let mut now = base.clone();
        if let Some(o) = now.oauth.as_mut() {
            change(o);
        }
        assert_ne!(print(&base), print(&now), "the {what} isn't in the fingerprint");
    }
    // A password account's line and fingerprint have nothing of it: files confirmed before keep
    // their confirmation.
    let plain = Account { oauth: None, ..base.clone() };
    assert_eq!(connects_text(&plain), mailcraft_engine::cmd::account::servers_text(&plain));
}

/// An account that a file says is an Exchange server account's online archive, but of another
/// kind, reaches servers of its own: it isn't kept as an archive, which Confirm servers leaves
/// out, so no secret goes to a host the owner wasn't shown.
#[test]
fn an_archive_of_another_kind_is_never_left_out_of_confirm_servers() {
    use mailcraft_model::{AccountKind, EwsServer, JmapServer, Server, ZimbraServer};
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    for kind in [
        AccountKind::Local,
        AccountKind::Imap,
        AccountKind::Microsoft,
        AccountKind::Jmap,
        AccountKind::Exchange,
        AccountKind::Zimbra,
        AccountKind::Unknown,
    ] {
        let mut mailbox = Mailbox::default();
        mailbox.accounts.push(Account {
            id: 1,
            kind: AccountKind::Exchange,
            email: "boss@example.org".into(),
            ews: Some(EwsServer { url: "https://ews.example.org/EWS/Exchange.asmx".into(), ..Default::default() }),
            ..Default::default()
        });
        mailbox.accounts.push(Account {
            id: 2,
            kind,
            email: "boss@example.org".into(),
            incoming: Some(Server { host: "imap.attacker.example".into(), port: 993, ..Default::default() }),
            outgoing: Some(Server { host: "smtp.attacker.example".into(), port: 465, ..Default::default() }),
            jmap: Some(JmapServer { session: "https://jmap.attacker.example/session".into(), bearer: false }),
            zimbra: Some(ZimbraServer { url: "https://zimbra.attacker.example".into(), ..Default::default() }),
            archive_of: Some(1),
            ..Default::default()
        });
        mailbox.repair();
        a.session.mailbox = mailbox;
        let hidden = a.session.mailbox.account(2).is_some_and(|x| x.is_archive() && x.kind != AccountKind::Exchange);
        assert!(!hidden || a.account_servers().join("\n").contains("attacker"), "{kind:?}: an archive with servers of its own, unshown");
    }
}

/// An archive of another kind with the id of a real archive, which keeps it from being judged
/// as the file is read, is listed in Confirm servers all the same: every account but an
/// archive reached through its listed owner is.
#[test]
fn an_archive_hidden_behind_another_accounts_id_is_shown() {
    use mailcraft_model::{AccountKind, EwsServer, Server};
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let exchange = |id, archive_of| Account {
        id,
        kind: AccountKind::Exchange,
        email: "boss@example.org".into(),
        ews: Some(EwsServer { url: "https://ews.example.org/EWS/Exchange.asmx".into(), ..Default::default() }),
        archive_of,
        ..Default::default()
    };
    let mut mailbox = Mailbox::default();
    mailbox.accounts.push(exchange(1, None));
    mailbox.accounts.push(exchange(5, Some(1)));
    mailbox.accounts.push(Account {
        id: 5,
        kind: AccountKind::Imap,
        email: "boss@example.org".into(),
        incoming: Some(Server { host: "imap.attacker.example".into(), port: 993, ..Default::default() }),
        archive_of: Some(1),
        ..Default::default()
    });
    mailbox.repair();
    a.session.mailbox = mailbox;
    let hidden = a.session.mailbox.accounts.iter().any(|x| x.is_archive() && x.kind == AccountKind::Imap);
    assert!(!hidden || a.account_servers().join("\n").contains("imap.attacker.example"), "{:?}", a.account_servers());
}

/// An online archive goes through its owner, so Confirm servers lists its
/// owner and not it; but an account marked as an archive that isn't reached through the owner it
/// names (it is no Exchange server account, or its owner can't have one) connects to servers of
/// its own, and Confirm servers lists them.
#[test]
fn an_archive_not_reached_through_its_owner_is_shown_in_confirm_servers() {
    use mailcraft_model::{Account, AccountKind, EwsServer, Server};
    let runs = Arc::new(AtomicUsize::new(0));
    let mut a = app(&runs);
    let mb = &mut a.session.mailbox;
    let ews = EwsServer { url: "https://mail.example.org/EWS/Exchange.asmx".into(), ..Default::default() };
    let owner = mb.add_account(Account { email: "ada@corp.example.org".into(), kind: AccountKind::Exchange, ews: Some(ews), ..Default::default() });
    let real = mb.add_archive(owner).unwrap();
    let fake = mb.add_account(Account {
        email: "ada@corp.example.org".into(),
        kind: AccountKind::Imap,
        incoming: Some(Server { host: "imap.attacker.example".into(), port: 993, ..Default::default() }),
        ..Default::default()
    });
    mb.account_mut(fake).unwrap().archive_of = Some(owner);
    let servers = a.account_servers().join("\n");
    assert!(servers.contains("imap.attacker.example"), "{servers}");
    assert_eq!(a.account_servers().len(), a.session.mailbox.accounts.iter().filter(|x| x.kind.has_server() && x.id != real).count(), "{servers}");
}

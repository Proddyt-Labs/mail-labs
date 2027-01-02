// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What belongs to one mailbox, or to one sign-in, is never used for another that took its place.

use std::sync::{Arc, Mutex, mpsc};

use egui_kittest::Harness;
use mailcraft_engine::Session;
use mailcraft_model::{Id, Mailbox};
use serde_json::{Value, json};

use crate::dialogs::{self, Dialog};
use crate::{MailApp, Services, Tokens};

const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut a = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    a
}

fn tokens() -> Tokens {
    Tokens { access: "invented-access".into(), refresh: "invented-refresh".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() }
}

/// A window with a Microsoft account and two shared mailboxes read with it, all signed in.
fn with_shared() -> (MailApp, Id, [Id; 2]) {
    let mut a = app();
    let owner = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let shared = ["support@example.org", "sales@example.org"]
        .map(|address| a.execute("account.addSharedMailbox", json!({"account": owner, "address": address})).unwrap()["id"].as_u64().unwrap());
    sign_in(&mut a, owner, shared);
    (a, owner, shared)
}

fn sign_in(a: &mut MailApp, owner: Id, shared: [Id; 2]) {
    a.tokens.insert(owner, tokens());
    a.graph_tokens.insert(owner, tokens());
    for id in shared {
        a.graph_tokens.insert(id, tokens());
        a.seed_shared_calendar_token(id, tokens());
        a.shared_refused.insert(id, mailcraft_model::sync::SharedRefusal::NoAccess);
    }
}

fn nothing_kept(a: &MailApp, id: Id) -> bool {
    a.shared_calendar_access(id).is_empty() && !a.tokens.contains_key(&id) && !a.graph_tokens.contains_key(&id) && !a.shared_refused.contains_key(&id)
}

/// The same accounts with the same ids, in another mailbox.
fn twin(a: &MailApp) -> Mailbox {
    let mut twin = Mailbox::with_local_account("", "");
    twin.accounts = a.session.mailbox.accounts.clone();
    twin
}

#[test]
fn a_shared_mailboxs_calendar_sign_in_goes_with_the_mailbox() {
    let (mut a, owner, shared) = with_shared();
    a.drop_secrets_if_replaced();
    assert_eq!(a.shared_calendar_access(shared[0]), "invented-access", "it stays while the mailbox does");
    let other = twin(&a);
    a.session.replace_mailbox(other, None);
    a.drop_secrets_if_replaced();
    assert!(a.session.mailbox.account(shared[0]).is_some(), "the other mailbox has one of that id");
    assert!([owner, shared[0], shared[1]].iter().all(|id| nothing_kept(&a, *id)));
}

#[test]
fn what_an_account_was_signed_in_with_goes_with_it_and_its_shared_mailboxes() {
    let (mut a, _, shared) = with_shared();
    a.execute("account.removeSharedMailbox", json!({"id": shared[0]})).unwrap();
    assert!(nothing_kept(&a, shared[0]));
    assert_eq!(a.shared_calendar_access(shared[1]), "invented-access", "the other one's stays");
    let (mut a, owner, shared) = with_shared();
    a.execute("account.remove", json!({"id": owner})).unwrap();
    assert!([owner, shared[0], shared[1]].iter().all(|id| nothing_kept(&a, *id)));
}

#[test]
fn a_changed_sign_in_takes_its_shared_mailboxes_sign_ins_along_and_so_does_its_undo() {
    let (mut a, owner, shared) = with_shared();
    a.execute("account.edit", json!({"id": owner, "name": "Noor at work"})).unwrap();
    assert_eq!(a.shared_calendar_access(shared[0]), "invented-access", "a name is no sign-in");
    a.execute("account.edit", json!({"id": owner, "clientId": "another-client"})).unwrap();
    assert!([owner, shared[0], shared[1]].iter().all(|id| nothing_kept(&a, *id)), "the edit");
    sign_in(&mut a, owner, shared);
    a.execute("edit.undo", json!({})).unwrap();
    assert!([owner, shared[0], shared[1]].iter().all(|id| nothing_kept(&a, *id)), "the undo");
}

#[test]
fn what_the_next_sign_in_was_to_ask_for_goes_with_the_mailbox() {
    let (mut a, _, shared) = with_shared();
    (a.favorites_next, a.sync_next, a.mail_only_next, a.shared_next) = (true, true, true, Some(shared[0]));
    a.setup_sign_in = Some(Ok(tokens()));
    let other = twin(&a);
    a.session.replace_mailbox(other, None);
    a.drop_secrets_if_replaced();
    assert!(!a.favorites_next && !a.sync_next && !a.mail_only_next && a.shared_next.is_none() && a.setup_sign_in.is_none());
}

/// That removed mail is still in the file was said of the last mailbox's: of this one's it is said anew.
#[test]
fn what_was_said_of_one_mailboxs_file_is_said_again_of_the_next_ones() {
    let (mut a, ..) = with_shared();
    a.stays_said = true;
    a.drop_secrets_if_replaced();
    assert!(a.stays_said, "the same mailbox: once is enough");
    let other = twin(&a);
    a.session.replace_mailbox(other, None);
    a.drop_secrets_if_replaced();
    assert!(!a.stays_said);
}

#[test]
fn no_message_of_another_mailbox_waits_to_be_saved() {
    let (mut a, ..) = with_shared();
    a.drafts_waiting = vec![7];
    a.forget_gone_sign_ins();
    assert_eq!(a.drafts_waiting, [7], "the same mailbox: it still waits");
    let other = twin(&a);
    a.session.replace_mailbox(other, None);
    a.drop_secrets_if_replaced();
    assert!(a.drafts_waiting.is_empty());
}

#[test]
fn removing_the_data_leaves_no_sign_in_in_memory() {
    let (mut a, owner, shared) = with_shared();
    a.client_secrets.insert(owner, (String::new(), "invented".into()));
    a.outgoing_passwords.insert(owner, "invented".into());
    a.forget_kept_of_mailbox();
    assert!([owner, shared[0], shared[1]].iter().all(|id| nothing_kept(&a, *id)));
    assert!(a.client_secrets.is_empty() && a.outgoing_passwords.is_empty());
}

type Went = Arc<Mutex<Vec<(String, String, String)>>>;

/// A window with an Exchange server account whose password is being asked for, and who each run
/// went for, where, and with what.
fn asking() -> (MailApp, Id, Went) {
    let (mut a, went) = (app(), Went::default());
    let log = went.clone();
    a.services.ews = Some(Box::new(move |job| {
        log.lock().unwrap().push((job.request.email.clone(), job.request.url.clone(), job.secret.to_string()));
        mpsc::channel().1
    }));
    let added = a.execute(
        "account.add",
        json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}}),
    );
    let id = added.unwrap()["id"].as_u64().unwrap();
    assert_eq!(a.execute("ui.sync", json!({"account": id})).unwrap()["pending"], "password");
    let Some(Dialog::Password { password, .. }) = &mut a.dialog else { panic!("the password is asked for") };
    *password = "invented-password".into();
    (a, id, went)
}

fn window(app: MailApp) -> Harness<'static, MailApp> {
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

fn enter(h: &mut Harness<'static, MailApp>) {
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
}

#[test]
fn a_password_being_typed_goes_with_its_mailbox() {
    let (mut a, id, went) = asking();
    let mut other = twin(&a);
    let account = other.accounts.iter_mut().find(|a| a.id == id).unwrap();
    account.email = "work@other.example".into();
    account.ews.as_mut().unwrap().url = "https://mail.other.example/EWS/Exchange.asmx".into();
    a.session.replace_mailbox(other, None);
    a.drop_secrets_if_replaced();
    assert!(!matches!(a.dialog, Some(Dialog::Password { .. })), "{:?}", a.dialog.as_ref().map(Dialog::name));
    let _ = a.confirm_servers();
    let mut h = window(a);
    enter(&mut h);
    assert!(went.lock().unwrap().iter().all(|(.., secret)| secret != "invented-password"), "{went:?}");
}

/// Whatever way the account came to be another one while its password was typed, it isn't sent.
#[test]
fn a_typed_password_goes_only_to_the_address_and_server_it_was_asked_for() {
    for changed in [false, true] {
        let (a, id, went) = asking();
        let mut h = window(a);
        if changed {
            let account = h.state_mut().session.mailbox.accounts.iter_mut().find(|a| a.id == id).unwrap();
            account.ews.as_mut().unwrap().url = "https://mail.other.example/EWS/Exchange.asmx".into();
        }
        enter(&mut h);
        assert!(h.state().dialog.is_none());
        let sent = went.lock().unwrap().iter().any(|(.., secret)| secret == "invented-password");
        assert_eq!(sent, !changed, "{went:?}");
        let said = h.state().status_msg.as_ref().map(|(said, _)| said.clone()).unwrap_or_default();
        assert_eq!(said.contains("nothing was sent"), changed, "{said}");
    }
}

/// A dialog about an item or an account closes with the mailbox; one of the program's own stays.
#[test]
fn a_dialog_about_the_mailbox_closes_with_it() {
    let sample = || mailcraft_engine::sample::mailbox(NOW, 0);
    let mut not_open = Vec::new();
    for (name, params, stays) in [
        ("folder", json!({"mode": "rename"}), false),
        ("print", json!({"message": true}), false),
        ("editContact", json!({}), false),
        ("contact", json!({}), false),
        ("event", json!({}), false),
        ("task", json!({}), false),
        ("categories", json!({}), false),
        ("rules", json!({}), false),
        ("junkOptions", json!({}), false),
        ("moveContacts", json!({}), false),
        ("sharedMailbox", json!({}), false),
        ("openCalendar", json!({}), false),
        ("subscribe", json!({}), false),
        ("folderProperties", json!({}), false),
        ("password", json!({}), false),
        ("goToDate", json!({}), true),
        ("commands", json!({}), true),
        ("about", json!({}), true),
        ("reportProblem", json!({}), true),
    ] {
        let mut a = MailApp::new(Session::at(sample(), NOW, 0), Services::default());
        a.autosave = false;
        let account = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].clone();
        a.session.sel.contact = a.session.mailbox.contacts.keys().next().copied();
        let mut asked: Value = params;
        if asked["message"] == true {
            asked = json!({"ids": [a.session.mailbox.messages.keys().next()]});
        }
        asked["account"] = account;
        let Some(dialog) = dialogs::open_dialog(&mut a, name, &asked) else {
            not_open.push(name);
            continue;
        };
        assert_eq!(super::of_the_mailbox::of_the_mailbox(&dialog), !stays, "{name}");
        a.set_dialog(Some(dialog));
        a.session.replace_mailbox(sample(), None);
        a.drop_secrets_if_replaced();
        assert_eq!(a.dialog.is_some(), stays, "{name}");
    }
    assert!(not_open.is_empty(), "{not_open:?}");
}

/// What was typed in a form isn't lost with the mailbox without a word: New and Open wait for it.
#[test]
fn another_mailbox_waits_for_a_form_with_changes() {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    let opening = a.session.openings();
    let form = crate::forms::Form::open("contact", &a, &json!({})).unwrap();
    a.set_dialog(Some(Dialog::Form(form)));
    let mut h = window(a);
    h.event(egui::Event::Text("Nadia".into()));
    h.run_steps(3);
    assert!(matches!(&h.state().dialog, Some(Dialog::Form(form)) if form.changed()));
    assert!(h.state_mut().execute("file.new", json!({})).is_err());
    assert!(matches!(&h.state().dialog, Some(Dialog::Form(form)) if form.changed()));
    assert_eq!(h.state().session.openings(), opening);
}

/// A file chosen in the system's dialog for the mailbox that was open isn't written with the
/// other's message of that id; a mailbox chosen to open is opened all the same.
#[test]
fn a_file_dialog_asked_for_one_mailbox_writes_nothing_of_another() {
    let dir = std::env::temp_dir().join(format!("mailcraft-of-the-mailbox-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for replaced in [false, true] {
        let path = dir.join(format!("{replaced}.eml"));
        let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
        a.autosave = false;
        let answer: Arc<Mutex<Option<mpsc::Sender<Option<Vec<String>>>>>> = Default::default();
        let kept = answer.clone();
        a.services.file_dialog = Some(Box::new(move |_| {
            let (tx, rx) = mpsc::channel();
            *kept.lock().unwrap() = Some(tx);
            rx
        }));
        let message = *a.session.mailbox.messages.keys().next().unwrap();
        a.execute("mail.select", json!({"id": message})).ok();
        a.run("file.exportMessage", json!({"id": message})).unwrap();
        assert!(a.file_dialog.is_some(), "the system's dialog is asked for");
        if replaced {
            a.session.replace_mailbox(mailcraft_engine::sample::mailbox(NOW, 0), None);
            a.drop_secrets_if_replaced();
        }
        answer.lock().unwrap().take().unwrap().send(Some(vec![path.to_string_lossy().into_owned()])).unwrap();
        let came = crate::files::poll(&mut a).expect("it was answered");
        assert_eq!((came.is_ok(), path.exists()), (!replaced, !replaced), "{came:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every kind of window, opened in one mailbox, closes when another takes its place, but for a
/// message file's, which is of none; New and Open wait for what was typed in one.
#[test]
fn a_window_closes_with_the_mailbox_it_was_opened_in() {
    let sample = || mailcraft_engine::sample::mailbox(NOW, 0);
    let message = *sample().messages.keys().next().unwrap();
    let event = sample().events.values().find(|e| e.recurrence.is_none()).unwrap().id;
    for (command, params) in [
        ("ui.openWindow", json!({"message": message})),
        ("ui.openWindow", json!({"event": event})),
        ("ui.openWindow", json!({"new": "appointment"})),
        ("ui.openWindow", json!({"new": "meeting"})),
        ("view.newWindow", json!({"module": "calendar"})),
        ("view.newWindow", json!({"module": "people"})),
    ] {
        let mut a = MailApp::new(Session::at(sample(), NOW, 0), Services::default());
        a.autosave = false;
        a.execute(command, params.clone()).unwrap();
        assert_eq!(a.windows.len(), 1, "{params}");
        a.session.replace_mailbox(sample(), None);
        a.drop_secrets_if_replaced();
        assert_eq!(a.windows.len(), 0, "{params}");
    }
    let mut a = app();
    a.windows.add_file(Default::default(), Default::default(), 0).unwrap();
    a.session.replace_mailbox(sample(), None);
    a.drop_secrets_if_replaced();
    assert_eq!(a.windows.len(), 1, "a file's message is its own");
}

#[test]
fn another_mailbox_waits_for_what_is_typed_in_a_new_appointments_window() {
    let sample = || mailcraft_engine::sample::mailbox(NOW, 0);
    for kind in ["appointment", "meeting"] {
        let mut a = MailApp::new(Session::at(sample(), NOW, 0), Services::default());
        a.autosave = false;
        let mut h = window(a);
        h.state_mut().execute("ui.dismissReminder", json!({"all": true})).ok();
        h.state_mut().execute("ui.openWindow", json!({"new": kind})).unwrap();
        h.run_steps(3);
        h.event(egui::Event::Text("Walk the route".into()));
        h.run_steps(3);
        assert_eq!(h.state().windows.unsaved(), 1, "{kind}");
        let opening = h.state().session.openings();
        for command in ["file.new", "file.open"] {
            assert!(h.state_mut().run(command, json!({"sample": true})).is_err(), "{kind}: {command}");
            let why = h.state_mut().execute(command, json!({"sample": true})).unwrap_err();
            assert!(why.contains("changes that aren't saved"), "{why}");
        }
        h.run_steps(3);
        assert_eq!((h.state().windows.unsaved(), h.state().session.openings()), (1, opening), "{kind}: nothing typed is lost");
        // However the mailbox came to be another, what was typed for the old one isn't saved in it.
        h.state_mut().session.replace_mailbox(sample(), None);
        assert!(h.state_mut().execute("ui.eventWindow", json!({"do": "save"})).is_err());
        h.run_steps(3);
        assert!(h.state().windows.is_empty() && !h.state().session.mailbox.events.values().any(|e| e.title.contains("Walk the route")));
    }
}

/// A reminder put off, or told of, in one mailbox says nothing of the other's event of that number.
#[test]
fn a_reminder_put_off_in_one_mailbox_is_not_put_off_in_another() {
    let sample = || mailcraft_engine::sample::mailbox(NOW, 0);
    let mut a = MailApp::new(Session::at(sample(), NOW, 0), Services::default());
    a.autosave = false;
    a.reminders.snoozed.insert("id:1@2026-10-14T09:00:00".into(), f64::MAX);
    a.session.replace_mailbox(sample(), None);
    a.drop_secrets_if_replaced();
    assert!(a.reminders.snoozed.is_empty());
}

/// What is kept for an account beside its sign-ins: all of it goes with the account; a changed
/// sign-in takes what was read or refused with the old one.
#[test]
fn what_is_kept_for_an_account_is_decided_for_one_removed_and_for_one_changed() {
    for removed in [true, false] {
        let (mut a, owner, shared) = with_shared();
        a.ews_ask_again = Some(owner);
        a.password_ask_again = Some([owner, 0].into());
        a.shared_next = Some(shared[0]);
        a.shared_page_given.insert(owner);
        a.sync_declined.insert(owner);
        let (command, params) =
            if removed { ("account.remove", json!({"id": owner})) } else { ("account.edit", json!({"id": owner, "email": "ada@example.org"})) };
        a.execute(command, params).unwrap();
        assert_eq!((a.ews_ask_again, a.shared_next, a.shared_page_given.len()), (None, None, 0), "removed: {removed}");
        assert!(a.password_ask_again.as_ref().is_none_or(|asks| !asks.contains(&owner)));
        assert_eq!(a.sync_declined.contains(&owner), !removed);
    }
}

/// A Send/Receive that waits for the credential store is the mailbox's it was pressed in: of one
/// account or of all of them, it never goes on in the next.
#[test]
fn a_send_receive_that_waits_for_the_store_goes_with_its_mailbox() {
    struct Empty;
    impl crate::SecretStore for Empty {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) -> Result<(), crate::SecretError> {
            Ok(())
        }
        fn delete(&self, _: &str) {}
    }
    for all in [true, false] {
        let mut a = app();
        a.services.secrets = Some(Arc::new(Empty));
        let runs = Arc::new(Mutex::new(0));
        let count = runs.clone();
        a.services.sync = Some(Box::new(move |_| {
            *count.lock().unwrap() += 1;
            mpsc::channel().1
        }));
        let server = json!({"email": "noor@example.org", "incoming": {"host": "imap.example.org", "port": 993}, "outgoing": {"host": "smtp.example.org", "port": 465}});
        let id = a.execute("account.add", server).unwrap()["id"].as_u64().unwrap();
        let held = a.execute("ui.sync", if all { json!({}) } else { json!({"account": id}) }).unwrap();
        assert_eq!(held["pending"], "secrets");
        let other = twin(&a);
        a.session.replace_mailbox(other, None);
        a.drop_secrets_if_replaced();
        // (Its servers are confirmed, so that nothing else keeps a run from starting.)
        a.execute("ui.confirmServers", json!({})).ok();
        assert!(a.sync_after_secrets.is_empty(), "all {all}");
        crate::secret_read_tests::settle(&mut a);
        assert!(!a.syncing() && *runs.lock().unwrap() == 0 && a.dialog.is_none(), "all {all}: nobody asked for it here");
    }
}

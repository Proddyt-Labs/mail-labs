// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Turning encryption on, off and showing the recovery key are the owner's clicks and nobody
//! else's; the key is written on nothing an agent reads; a mailbox whose key isn't here is asked
//! about and left as it is.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::store;
use mailcraft_host::{SecretError, SecretStore, mailbox_keys};
use mailcraft_model::{Mailbox, Message};

use super::*;
use crate::people_view::testing::{self, Window};

#[derive(Default)]
struct Store(Mutex<HashMap<String, String>>);

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        self.0.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mailbox(subject: &str) -> Mailbox {
    let mut mb = Mailbox::with_local_account("Avery Quinn", "avery@example.org");
    let folder = mb.inbox().unwrap();
    mb.add_message(Message { folder, subject: subject.into(), ..Default::default() }).unwrap();
    mb
}

/// The window on a mailbox kept in a file of its own, File › Info in front, with a host that
/// works at once.
fn window(name: &str) -> (Temp, PathBuf, Arc<Store>, Window) {
    let dir = std::env::temp_dir().join(format!("mailcraft-ui-encryption-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    store::save(&file, &mailbox("Hello")).unwrap();
    let keys = Arc::new(Store::default());
    let mut w = testing::window_on(store::open(&file).unwrap().mailbox, "view.mail");
    let app = w.state_mut();
    app.session.path = Some(file.clone());
    app.autosave = true;
    let kept = keys.clone();
    app.services.mailbox_keys = Some(Box::new(move |job| {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(mailbox_keys::run(job, Some(kept.clone()))).unwrap();
        rx
    }));
    app.run("ui.backstage", json!({"page": "info"})).unwrap();
    w.run_steps(4);
    (Temp(dir), file, keys, w)
}

fn press(w: &mut Window, label: &str) {
    w.get_by_label(label).click();
    w.run_steps(4);
}

fn step(w: &Window) -> Value {
    w.state().mailbox_encryption.inspect()
}

/// Everything the window says to a screen reader, and so to `ui.inspect`.
fn said(w: &Window) -> String {
    format!("{:?}", w.root())
}

#[test]
fn the_owner_turns_it_on_with_the_recovery_key_in_hand_and_off_again() {
    let (_t, file, keys, mut w) = window("on-off");
    press(&mut w, "Encrypt This Mailbox…");
    assert_eq!(step(&w), "turnOn");
    assert!(keys.0.lock().unwrap().is_empty(), "no key before the owner goes on");
    press(&mut w, "Continue");
    assert_eq!(step(&w), "recoveryKey");
    let kept = keys.0.lock().unwrap().values().next().cloned().unwrap();
    assert!(!said(&w).contains(&kept[..4]), "the key is only drawn");
    assert_eq!(store::sealed_id(&file).unwrap(), None);
    press(&mut w, "I have kept it");
    assert_eq!(step(&w), "typeBack");
    // Not without the group asked for.
    let n = match &w.state().mailbox_encryption.step {
        Some(Step::TypeBack { prepared, .. }) => prepared.asked_group(),
        _ => panic!("another page"),
    };
    let type_in = |w: &mut Window, text: &str| {
        w.get_by_label("Group of the recovery key").focus();
        w.run_steps(2);
        testing::text(w, text);
    };
    type_in(&mut w, "UUUU");
    press(&mut w, "Encrypt");
    assert_eq!((step(&w), store::sealed_id(&file).unwrap()), (json!("typeBack"), None));
    if let Some(Step::TypeBack { typed, .. }) = &mut w.state_mut().mailbox_encryption.step {
        typed.clear();
    }
    type_in(&mut w, kept.split('-').nth(n - 1).unwrap());
    press(&mut w, "Encrypt");
    assert_eq!(step(&w), Value::Null);
    assert!(store::sealed_id(&file).unwrap().is_some());
    // Shown again, for the owner; and the mailbox in the clear again.
    press(&mut w, "Show Recovery Key…");
    assert_eq!(step(&w), "recoveryKeyAgain");
    assert!(!said(&w).contains(&kept[..4]));
    press(&mut w, "Close");
    press(&mut w, "Stop Encrypting This Mailbox…");
    press(&mut w, "Stop Encrypting");
    assert_eq!((step(&w), store::sealed_id(&file).unwrap()), (Value::Null, None));
    assert_eq!(store::open(&file).unwrap().mailbox.messages.len(), 1);
}

/// The copy saved before a switch to Graph is in the form the mailbox has then, and would stay in the
/// clear beside one encrypted meanwhile: the one waits for the other.
#[test]
fn encryption_waits_for_the_copy_before_a_switch_to_graph() {
    let (_t, _file, _keys, mut w) = window("graph-copy");
    let app = w.state_mut();
    let added = app.execute(
        "account.add",
        json!({"email": "owner@contoso.example", "auth": "oauth2", "provider": "microsoft", "incoming": {"host": "outlook.office365.com"}, "outgoing": {"host": "smtp.office365.com", "port": 587, "security": "starttls"}}),
    );
    let account = added.unwrap()["id"].as_u64().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let rx = Mutex::new(Some(rx));
    app.services.write_copy = Some(Box::new(move |_, _, _| rx.lock().unwrap().take().unwrap_or_else(|| std::sync::mpsc::channel().1)));
    app.switch_to_graph(account, "switch").unwrap();
    app.by_hand = true;
    for id in ["ui.encryptMailbox", "ui.decryptMailbox"] {
        assert!(asked(app, id).unwrap_err().contains("is being saved for a switch"), "{id}");
    }
    assert!(app.mailbox_encryption.step.is_none());
    // The copy given up, the page comes; and while it is up no copy is begun.
    drop(tx);
    app.poll_graph_switch_copy();
    asked(app, "ui.encryptMailbox").unwrap();
    assert!(app.mailbox_encryption.step.is_some());
    assert!(app.switch_to_graph(account, "switchWithout").is_err());
    app.switch_to_graph(account, "switch").unwrap();
    assert!(app.graph_switch_copy.is_none());
}

/// A mailbox that takes the open one's place while a page is up (one still being read in the
/// background, a file the system hands over) is not the one the owner was asked about.
#[test]
fn another_mailbox_opened_meanwhile_is_neither_converted_nor_loses_its_copies() {
    for pages in [&[][..], &["Continue"], &["Continue", "I have kept it"]] {
        let (t, file, keys, mut w) = window(&format!("moved-{}", pages.len()));
        let other = t.0.join("other.mailcraft");
        store::save(&other, &mailbox("Another")).unwrap();
        let copy = t.0.join("other.mailcraft.format1");
        std::fs::copy(&other, &copy).unwrap();
        press(&mut w, "Encrypt This Mailbox…");
        for page in pages {
            press(&mut w, page);
        }
        w.state_mut().run("file.open", json!({"path": other.to_string_lossy()})).unwrap();
        w.run_steps(4);
        assert_eq!(w.state().session.path.as_deref(), Some(other.as_path()));
        assert_eq!(step(&w), "said", "{pages:?}");
        assert!(keys.0.lock().unwrap().is_empty(), "the key made for it goes");
        press(&mut w, "Close");
        assert_eq!((store::sealed_id(&file).unwrap(), store::sealed_id(&other).unwrap()), (None, None));
        assert!(copy.exists());
    }
}

#[test]
fn turning_it_off_is_called_off_too_when_another_mailbox_is_opened() {
    let (t, _file, _keys, mut w) = window("moved-off");
    let other = t.0.join("other.mailcraft");
    let recovery = encrypted(&other);
    mailbox_keys::unlock(&other, &recovery, None).unwrap();
    w.state_mut().mailbox_encryption.of = Some((t.0.join("mailbox.mailcraft"), w.state().session.openings()));
    w.state_mut().mailbox_encryption.step = Some(Step::TurnOff);
    w.state_mut().run("file.open", json!({"path": other.to_string_lossy()})).unwrap();
    w.run_steps(4);
    assert_eq!(w.state().session.path.as_deref(), Some(other.as_path()));
    assert_eq!(step(&w), "said");
    assert!(store::sealed_id(&other).unwrap().is_some());
}

#[test]
fn calling_it_off_lets_go_of_the_key_and_changes_nothing() {
    let (_t, file, keys, mut w) = window("cancel");
    let before = std::fs::read(&file).unwrap();
    for pages in 0..3 {
        press(&mut w, "Encrypt This Mailbox…");
        for page in ["Continue", "I have kept it"].iter().take(pages) {
            press(&mut w, page);
        }
        press(&mut w, "Cancel");
        assert_eq!(step(&w), Value::Null);
        assert!(keys.0.lock().unwrap().is_empty());
    }
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn nobody_but_the_owner_turns_it_on_or_off_or_sees_the_key() {
    let (_t, file, keys, mut w) = window("agent");
    for id in ["ui.encryptMailbox", "ui.decryptMailbox", "ui.encryptionLeftovers", "ui.showRecoveryKey"] {
        assert!(w.state_mut().execute(id, json!({})).is_err(), "{id}");
        w.state_mut().driven = true;
        assert!(w.state_mut().run(id, json!({})).is_err(), "{id}");
        w.state_mut().driven = false;
        w.state_mut().touch_control();
        assert!(w.state_mut().run(id, json!({})).is_err(), "{id}");
        w.state_mut().control_epoch = None;
        assert_eq!(mailcraft_engine::agent::access(id), Some(mailcraft_engine::agent::Access::Never), "{id}");
        assert_eq!(step(&w), Value::Null);
    }
    // Buttons pressed by input the control channel injected go nowhere.
    let answer = w
        .state_mut()
        .services
        .mailbox_keys
        .as_ref()
        .map(|host| host(Job::Prepare { path: file.clone(), copies: Vec::new() }))
        .unwrap()
        .recv()
        .unwrap();
    let Ok(Answer::Prepared(prepared)) = answer else { panic!("no key") };
    w.state_mut().mailbox_encryption.of = Some((file.clone(), w.state().session.openings()));
    w.state_mut().mailbox_encryption.step = Some(Step::Show(prepared));
    w.run_steps(2);
    for label in ["I have kept it", "Copy", "Cancel"] {
        w.get_by_label(label).click();
        for _ in 0..4 {
            w.state_mut().touch_control();
            w.step();
            let commands = &w.output().platform_output.commands;
            assert!(!commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(_))), "{label}");
        }
        assert_eq!(step(&w), "recoveryKey", "{label}");
    }
    assert_eq!(keys.0.lock().unwrap().len(), 1);
    assert_eq!(store::sealed_id(&file).unwrap(), None);
}

/// The text drawn in the last frame.
fn drawn(w: &Window) -> String {
    fn of(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(all) => all.iter().for_each(|s| of(s, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    w.output().shapes.iter().for_each(|s| of(&s.shape, &mut out));
    out
}

#[test]
fn a_captured_window_shows_dots_for_the_key() {
    let (_t, _file, keys, mut w) = window("captured");
    press(&mut w, "Encrypt This Mailbox…");
    press(&mut w, "Continue");
    let kept = keys.0.lock().unwrap().values().next().cloned().unwrap();
    assert!(kept.split('-').all(|group| drawn(&w).contains(group)));
    w.state_mut().headless_shots = true;
    w.run_steps(2);
    assert!(!kept.split('-').any(|group| drawn(&w).contains(group)));
}

#[test]
fn a_screenshot_hides_the_group_typed_back() {
    let (_t, _file, _keys, mut w) = window("typed-back-agent-shot");
    up_to_the_last_step(&mut w);
    let group = match &w.state().mailbox_encryption.step {
        Some(Step::TypeBack { typed, .. }) => typed.to_string(),
        _ => panic!("another page"),
    };
    assert!(drawn(&w).contains(&group), "the owner sees what they typed");
    let (tx, rx) = std::sync::mpsc::channel();
    w.state_mut().control_rx = Some(rx);
    // An agent is given no picture of it at all; a script's has dots.
    let (request, answer) = crate::ControlRequest::new("ui.screenshot", json!({}));
    tx.send(request.from_agent(Vec::new())).unwrap();
    w.step();
    assert!(answer.try_recv().is_ok_and(|said| said["ok"] == false) && w.state().pending_shots.is_empty());
    let (request, _answer) = crate::ControlRequest::new("ui.screenshot", json!({}));
    tx.send(request).unwrap();
    for frame in 0..8 {
        w.step();
        assert!(!w.state().pending_shots.is_empty(), "it waits for its picture");
        assert!(!drawn(&w).contains(&group), "frame {frame}: the picture would show the typed group");
    }
    w.state_mut().pending_shots.clear();
    w.state_mut().queued_shots.clear();
    w.run_steps(2);
    assert!(drawn(&w).contains(&group), "the owner sees it again afterward");
}

/// While the recovery key is typed, an agent takes neither the page nor the keyboard from it.
#[test]
fn an_agent_leaves_the_field_of_the_recovery_key_alone() {
    let (_t, _file, _keys, mut w) = window("typed-back-agent-keys");
    up_to_the_last_step(&mut w);
    for (command, params) in [("ui.focusSearch", json!({})), ("ui.backstage", json!({"value": false})), ("file.new", json!({}))] {
        let (request, _answer) = crate::ControlRequest::new(command, params);
        let all = mailcraft_engine::agent::Class::ALL.to_vec();
        match crate::control::handle(w.state_mut(), &egui::Context::default(), &request.from_agent(all)) {
            crate::control::Outcome::Done(said) => assert!(said["ok"] == false && said["error"].as_str().unwrap().contains("is typing"), "{said}"),
            _ => panic!("{command} is refused at once"),
        }
    }
    assert!(w.state().mailbox_encryption.asks_for_a_secret());
}

fn encrypted(path: &Path) -> Zeroizing<String> {
    use store::seal::{MailboxId, MailboxKey};
    store::save(path, &mailbox("Another")).unwrap();
    let key = MailboxKey::random().unwrap();
    store::convert::encrypt(path, MailboxId::random().unwrap(), &key, &Default::default(), &Default::default()).unwrap();
    store::lock_again(path).unwrap();
    key.recovery()
}

#[test]
fn opening_another_encrypted_mailbox_asks_for_its_recovery_key() {
    let (t, file, keys, mut w) = window("open");
    let other = t.0.join("other.mailcraft");
    let recovery = encrypted(&other);
    let before = std::fs::read(&other).unwrap();
    w.state_mut().services.read_ahead = Some(Box::new(|path, progress| {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(store::open_ahead(&path, &progress)).unwrap();
        rx
    }));
    let open = json!({"path": other.to_string_lossy()});
    w.state_mut().run("file.open", open.clone()).unwrap();
    w.run_steps(4);
    assert_eq!(step(&w), "unlock");
    let typed = |w: &mut Window, text: &str| {
        if let Some(Step::Unlock { typed, .. }) = &mut w.state_mut().mailbox_encryption.step {
            *typed = Zeroizing::new(text.to_string());
        }
        w.run_steps(2);
        press(w, "Open");
        w.run_steps(6);
    };
    typed(&mut w, "not a key");
    assert_eq!(step(&w), "unlock", "asked again");
    assert_eq!(w.state().session.path.as_deref(), Some(file.as_path()), "the one open stays");
    assert_eq!(std::fs::read(&other).unwrap(), before);
    typed(&mut w, &recovery);
    assert_eq!(step(&w), Value::Null);
    assert_eq!(w.state().session.path.as_deref(), Some(other.as_path()));
    assert_eq!(keys.0.lock().unwrap().values().next(), Some(&*recovery), "and kept for the next time");
}

/// A file in the clear in an encrypted mailbox's place is opened only on its owner's click.
#[test]
fn a_file_in_an_encrypted_mailboxs_place_is_asked_about() {
    let (t, file, _keys, mut w) = window("plain-here");
    let other = t.0.join("other.mailcraft");
    // (Large enough to keep content beside its file.)
    let mut mb = mailbox("Old");
    let folder = mb.inbox().unwrap();
    let mut long = Message { folder, subject: "Long".into(), ..Default::default() };
    long.body.text = "words ".repeat(4000);
    mb.add_message(long).unwrap();
    store::save(&other, &mb).unwrap();
    let key = store::seal::MailboxKey::random().unwrap();
    store::convert::encrypt(&other, store::seal::MailboxId::random().unwrap(), &key, &Default::default(), &Default::default()).unwrap();
    store::lock_again(&other).unwrap();
    store::save(&t.0.join("new.mailcraft"), &mailbox("New")).unwrap();
    std::fs::copy(t.0.join("new.mailcraft"), &other).unwrap();
    w.state_mut().services.read_ahead = Some(Box::new(|path, progress| {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(store::open_ahead(&path, &progress)).unwrap();
        rx
    }));
    w.state_mut().run("file.open", json!({"path": other.to_string_lossy()})).unwrap();
    w.run_steps(4);
    assert_eq!(step(&w), "plainHere");
    assert_eq!(w.state().session.path.as_deref(), Some(file.as_path()));
    w.state_mut().driven = true;
    press(&mut w, "Use It without Encryption");
    assert!(store::convert::in_sealed_place(&other), "not for the control channel");
    w.state_mut().driven = false;
    press(&mut w, "Use It without Encryption");
    w.run_steps(6);
    assert_eq!(w.state().session.path.as_deref(), Some(other.as_path()));
}

#[test]
fn what_the_engine_and_the_host_say_is_what_is_translated() {
    use store::convert;
    use store::seal;
    let said = [
        seal::LOCKED,
        seal::WRONG_KEY,
        &seal::BadRecovery::Check.to_string(),
        mailbox_keys::NO_STORE,
        mailbox_keys::NOT_KEPT,
        convert::AWAY,
        convert::COPY_AWAY,
        convert::NOTE_AWAY,
        convert::ELSEWHERE,
        convert::REMAINS,
        convert::UNSHOWN,
        convert::LEFT_ALONE,
        convert::UNFIT,
        convert::PLAIN_HERE,
        convert::REPLACED,
        convert::UNNAMEABLE,
        convert::MOVED,
    ]
    .map(str::to_string);
    assert_eq!(said.map(|s| s.to_string()), SAID_ELSEWHERE.map(str::to_string));
}

#[test]
fn enter_goes_on_and_escape_calls_it_off() {
    let (_t, file, keys, mut w) = window("keys");
    press(&mut w, "Encrypt This Mailbox…");
    press(&mut w, "Continue");
    press(&mut w, "I have kept it");
    w.key_press(egui::Key::Escape);
    w.run_steps(4);
    // (The first may only take the keyboard out of the field.)
    if step(&w) != Value::Null {
        w.key_press(egui::Key::Escape);
        w.run_steps(4);
    }
    assert_eq!(step(&w), Value::Null);
    assert!(keys.0.lock().unwrap().is_empty());
    let recovery = encrypted(&file);
    w.state_mut().mailbox_encryption.step = Some(Step::Unlock { path: file, typed: Zeroizing::default(), shown: false, why: String::new() });
    w.run_steps(4);
    w.get_by_label("Recovery key").focus();
    w.run_steps(2);
    testing::text(&mut w, &recovery);
    w.key_press(egui::Key::Enter);
    w.run_steps(6);
    assert_eq!(keys.0.lock().unwrap().values().next(), Some(&*recovery), "Enter opened it");
}

/// Each page fits the window, in both looks (written as pictures with `MAILCRAFT_SHOTS_DIR`).
#[test]
fn the_pages_fit_in_both_looks() {
    for theme in ["light", "dark"] {
        let (_t, file, _keys, mut w) = window(&format!("looks-{theme}"));
        w.state_mut().headless_shots = true;
        w.state_mut().run("ui.theme", json!({"value": theme})).unwrap();
        w.run_steps(4);
        let mut page = 0;
        let mut look = |w: &mut Window, button: &str| {
            let (screen, at) = (w.ctx.content_rect(), w.get_by_label(button).rect());
            assert!(screen.contains_rect(at), "{theme} {button}: {at:?}");
            if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
                w.render().unwrap().save(Path::new(&dir).join(format!("encryption-{theme}-{page}.png"))).unwrap();
            }
            page += 1;
        };
        look(&mut w, "Encrypt This Mailbox…");
        press(&mut w, "Encrypt This Mailbox…");
        look(&mut w, "Continue");
        press(&mut w, "Continue");
        look(&mut w, "I have kept it");
        press(&mut w, "I have kept it");
        look(&mut w, "Encrypt");
        press(&mut w, "Cancel");
        w.state_mut().mailbox_encryption.of = Some((file.clone(), w.state().session.openings()));
        w.state_mut().mailbox_encryption.step = Some(Step::Missing { lost: Lost::default(), gone: false, prepared: None });
        w.run_steps(4);
        look(&mut w, "It Is Gone for Good");
        press(&mut w, "Cancel");
        let copies: Vec<PathBuf> = ["mailbox.mailcraft.damaged-17", "mailbox (backup 2026-10-16).mailcraft"].map(PathBuf::from).into();
        let unsure = vec![PathBuf::from("archive import report 2026-10-16T09-00-00Z.txt")];
        w.state_mut().mailbox_encryption.step = Some(Step::TurnOn { leaning: copies.iter().take(1).cloned().collect(), copies, unsure });
        w.run_steps(4);
        look(&mut w, "Mailbox Encryption");
        w.state_mut().mailbox_encryption.step = Some(Step::PlainHere(file.clone()));
        w.run_steps(4);
        look(&mut w, "Use It without Encryption");
        press(&mut w, "Cancel");
        let known = Known {
            encrypted: true,
            left_alone: true,
            left: vec!["/home/you/.config/mailcraft/mailbox.mailcraft.blobs".into()],
            in_the_clear: vec!["/home/you/.config/mailcraft/mailbox.mailcraft.format1".into()],
            aside: vec!["/home/you/.config/mailcraft/mailbox.mailcraft.sealed.aside-1766480000".into()],
            until: None,
        };
        w.state_mut().mailbox_encryption.known = Some((file.clone(), w.state().session.openings(), known));
        w.run_steps(4);
        look(&mut w, "Show Recovery Key…");
        let files = ["mailbox.mailcraft.blobs", "mailbox.mailcraft.converting"].map(PathBuf::from).to_vec();
        for fit in [true, false] {
            w.state_mut().mailbox_encryption.of = Some((file.clone(), w.state().session.openings()));
            w.state_mut().mailbox_encryption.step = Some(Step::Left { files: files.clone(), fit });
            w.run_steps(4);
            look(&mut w, "Move Them Aside");
            press(&mut w, "Cancel");
        }
        w.state_mut().mailbox_encryption.step = Some(Step::Unlock { path: file, typed: Zeroizing::default(), shown: false, why: String::new() });
        w.run_steps(4);
        look(&mut w, "Open");
    }
}

/// Turn encryption on as far as the last button.
fn up_to_the_last_step(w: &mut Window) {
    press(w, "Encrypt This Mailbox…");
    press(w, "Continue");
    press(w, "I have kept it");
    if let Some(Step::TypeBack { prepared, typed, .. }) = &mut w.state_mut().mailbox_encryption.step {
        *typed = prepared.recovery().split('-').nth(prepared.asked_group() - 1).unwrap().to_string();
    }
    w.run_steps(2);
}

#[test]
fn missing_mail_is_asked_about_and_nothing_is_changed_until_the_owner_goes_on() {
    let (t, file, keys, mut w) = window("missing");
    // Every content file but one, damaged.
    let mut mb = mailbox("Hello");
    let folder = mb.inbox().unwrap();
    for n in 0..3 {
        let html = Some(format!("<p>{n}</p>").repeat(400));
        mb.add_message(Message { folder, body: mailcraft_model::Body { html, ..Default::default() }, ..Default::default() }).unwrap();
    }
    store::save(&file, &mb).unwrap();
    let content = t.0.join("mailbox.mailcraft.blobs");
    let all: Vec<PathBuf> = std::fs::read_dir(&content)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .flat_map(|sub| std::fs::read_dir(sub.path()).unwrap().flatten().map(|e| e.path()))
        .collect();
    assert_eq!(all.len(), 3);
    for file in &all[1..] {
        std::fs::write(file, b"short").unwrap();
    }
    up_to_the_last_step(&mut w);
    press(&mut w, "Encrypt");
    assert_eq!(step(&w), "missing");
    assert!(said(&w).contains("2 bodies, attachments or headers"));
    press(&mut w, "Cancel");
    assert_eq!((step(&w), store::sealed_id(&file).unwrap()), (Value::Null, None));
    assert!(keys.0.lock().unwrap().is_empty(), "the key goes with the question");
    up_to_the_last_step(&mut w);
    press(&mut w, "Encrypt");
    press(&mut w, "Go On Without Them");
    assert_eq!(step(&w), "said");
    assert!(store::sealed_id(&file).unwrap().is_some());
    assert_eq!(all.iter().filter(|f| f.exists()).count(), 2, "the damaged ones are the only ones there are");
}

/// A saver that is busy for as long as it is told to be, and that nobody may wait for.
struct Busy(Arc<std::sync::atomic::AtomicBool>);

impl mailcraft_engine::io::BackgroundSave for Busy {
    fn follow(&self, _: &Path) {}
    fn submit(&self, _: &Path, _: &Mailbox, _: u64) {}
    fn reports(&self) -> Vec<mailcraft_engine::io::SaveReport> {
        Vec::new()
    }
    fn progress(&self) -> Option<mailcraft_engine::io::SaveProgress> {
        self.0.load(std::sync::atomic::Ordering::Relaxed).then(Default::default)
    }
    fn flush(&self) {
        panic!("the window waited for a save");
    }
}

#[test]
fn a_save_under_way_goes_first_and_the_window_does_not_wait_for_it() {
    let (_t, file, _keys, mut w) = window("busy");
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(true));
    w.state_mut().services.saver = Some(Box::new(Busy(busy.clone())));
    up_to_the_last_step(&mut w);
    press(&mut w, "Encrypt");
    w.run_steps(6);
    assert_eq!((step(&w), store::sealed_id(&file).unwrap()), (json!("converting"), None));
    busy.store(false, std::sync::atomic::Ordering::Relaxed);
    w.run_steps(6);
    assert_eq!(step(&w), Value::Null);
    assert!(store::sealed_id(&file).unwrap().is_some());
}

#[test]
fn every_button_can_be_reached_in_a_small_window() {
    let (_t, _file, _keys, mut w) = window("small");
    w.set_size(egui::vec2(520.0, 260.0));
    w.run_steps(4);
    let _ = asked(w.state_mut(), "ui.encryptMailbox");
    w.run_steps(4);
    let bottom = |w: &Window| w.get_by_label("Continue").rect().max.y;
    assert!(bottom(&w) > 260.0, "it doesn't fit: {}", bottom(&w));
    w.get_by_label("Continue").scroll_to_me();
    w.run_steps(20);
    assert!(bottom(&w) <= 260.0, "{}", bottom(&w));
    press(&mut w, "Continue");
    assert_eq!(step(&w), "recoveryKey");
}

/// A whole folder of content that isn't there: the owner says that it is gone for good first, and
/// then that they go on without it.
#[test]
fn content_that_looks_away_is_asked_about_twice() {
    let (_t, file, _keys, mut w) = window("away");
    let mut mb = mailbox("Hello");
    let folder = mb.inbox().unwrap();
    let html = Some("<p>long</p>".repeat(400));
    mb.add_message(mailcraft_model::Message { folder, body: mailcraft_model::Body { html, ..Default::default() }, ..Default::default() }).unwrap();
    store::save(&file, &mb).unwrap();
    std::fs::remove_dir_all(file.with_file_name("mailbox.mailcraft.blobs")).unwrap();
    encrypted_away(&mut w);
    assert_eq!(step(&w), "away");
    press(&mut w, "It Is Gone for Good");
    assert_eq!(step(&w), "missing");
    assert_eq!(store::sealed_id(&file).unwrap(), None);
    press(&mut w, "Go On Without Them");
    w.run_steps(4);
    assert!(store::sealed_id(&file).unwrap().is_some());
}

/// As far as the first answer of the host to a conversion.
fn encrypted_away(w: &mut Window) {
    for page in ["Encrypt This Mailbox…", "Continue", "I have kept it"] {
        press(w, page);
    }
    let Some(Step::TypeBack { prepared, typed, .. }) = &mut w.state_mut().mailbox_encryption.step else { panic!("another page") };
    *typed = prepared.recovery().split('-').nth(prepared.asked_group() - 1).unwrap().into();
    w.run_steps(2);
    press(w, "Encrypt");
    w.run_steps(4);
}

/// Something of another form beside the mailbox, as an interrupted change leaves it: told, listed, and
/// moved aside or kept as the owner says, and for nobody else.
#[test]
fn what_a_change_left_is_the_owners_to_see_to() {
    let (_t, file, _keys, mut w) = window("left");
    let folder = file.with_file_name("mailbox.mailcraft.sealed");
    std::fs::create_dir_all(folder.join("ab")).unwrap();
    std::fs::write(folder.join("ab").join("ab".repeat(32)), "mail").unwrap();
    std::fs::write(file.with_file_name("mailbox.mailcraft.converting"), "sealed\nrun 1\n").unwrap();
    w.state_mut().mailbox_encryption = State::default();
    w.run_steps(4);
    assert!(w.state().status_msg.as_ref().is_some_and(|(said, _)| said.contains("File › Info")));
    // Turning it on says why not, and names no folder.
    w.state_mut().driven = true;
    press(&mut w, "Remove or Move Them Aside…");
    assert_eq!(step(&w), Value::Null, "not for the control channel");
    w.state_mut().driven = false;
    press(&mut w, "Remove or Move Them Aside…");
    assert_eq!(step(&w), "leftovers");
    assert!(w.query_by_label("Remove Them").is_none(), "it doesn't fit: removing isn't offered");
    press(&mut w, "Cancel");
    // Turning it on leads here first, before any key is written down.
    press(&mut w, "Encrypt This Mailbox…");
    assert_eq!(step(&w), "leftovers");
    press(&mut w, "Move Them Aside");
    assert_eq!(step(&w), "said");
    let folder_of = file.parent().unwrap().to_string_lossy().into_owned();
    match &w.state().mailbox_encryption.step {
        Some(Step::Said(lines)) => {
            assert!(lines.iter().any(|l| l.starts_with("mailbox.mailcraft.sealed.aside-")) && !lines.iter().any(|l| l.contains(&folder_of)))
        }
        _ => panic!("another page"),
    }
    assert!(!folder.exists() && !store::convert::unfinished(&file));
    // It is told of from then on, with how to put it back.
    press(&mut w, "Close");
    let listed = said(&w);
    assert!(listed.contains("mailbox.mailcraft.sealed.aside-") && listed.contains("give the folder its old name again"));
    // Which of several, once there is one that fits the mailbox as it is kept now.
    let which = "in a folder with “.blobs.aside-” in its name";
    assert!(!listed.contains(which));
    std::fs::create_dir_all(file.with_file_name("mailbox.mailcraft.blobs.aside-1766480000")).unwrap();
    w.state_mut().mailbox_encryption = State::default();
    w.run_steps(4);
    assert!(said(&w).contains(which));
}

/// While the files beside the mailbox are seen to, the window stays open and opens no other.
#[test]
fn the_window_waits_for_leftovers_to_be_seen_to() {
    let (_t, file, _keys, mut w) = window("clearing");
    let app = w.state_mut();
    app.mailbox_encryption.step = Some(Step::Clearing);
    assert!(app.mailbox_encryption.converting() && !app.close_requested());
    assert!(app.run("file.open", json!({"path": file.to_string_lossy()})).is_err());
}

/// The mailbox file was replaced meanwhile: that is said, and not that it is encrypted now.
#[test]
fn a_mailbox_replaced_meanwhile_is_not_said_to_be_encrypted() {
    let (_t, _file, _keys, mut w) = window("replaced");
    let done = Converted { replaced: true, ..Converted::default() };
    super::converted(w.state_mut(), &done, true);
    match &w.state().mailbox_encryption.step {
        Some(Step::Said(lines)) => assert!(lines.len() == 1 && lines[0].contains("replaced by another one"), "{lines:?}"),
        _ => panic!("another page"),
    }
}

/// Copies whose folder was exchanged are said with where they are now: the same names are in the folder that took its place.
#[test]
fn copies_whose_folder_was_moved_are_said_by_where_they_are() {
    let (t, _file, _keys, mut w) = window("moved");
    let now = t.0.join("links (old)").join("m (backup).mailcraft.blobs");
    let done = Converted { moved: vec![now.clone()], ..Converted::default() };
    super::converted(w.state_mut(), &done, true);
    match &w.state().mailbox_encryption.step {
        Some(Step::Said(lines)) => {
            assert!(
                lines.iter().any(|l| l.contains("not in the folder that took its place")) && lines.contains(&now.display().to_string()),
                "{lines:?}"
            );
        }
        _ => panic!("it isn't said"),
    }
}

/// What the engine and the system say of a file names it, and not where it is.
#[test]
fn an_error_of_a_change_names_no_folder() {
    let (_t, file, _keys, mut w) = window("paths");
    let why = format!("{}: the disk is full", file.display());
    let answer = move |_| {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Err(why.clone())).unwrap();
        rx
    };
    w.state_mut().services.mailbox_keys = Some(Box::new(answer));
    for (sealed, changed) in [(false, false), (true, true)] {
        if sealed {
            encrypted(&file);
        }
        w.state_mut().mailbox_encryption.of = Some((file.clone(), w.state().session.openings()));
        let progress = Arc::new(ConvertProgress::default());
        convert(w.state_mut(), Job::Recovery { path: file.clone() }, progress, true);
        w.run_steps(4);
        let Some(Step::Said(lines)) = &w.state().mailbox_encryption.step else { panic!("another page") };
        assert_eq!(lines.last().unwrap(), "mailbox.mailcraft: the disk is full");
        assert_eq!(lines.iter().any(|l| l.contains("wasn't changed")), !changed, "only what is so is said");
        press(&mut w, "Close");
    }
}

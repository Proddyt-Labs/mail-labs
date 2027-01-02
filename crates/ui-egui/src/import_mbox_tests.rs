// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A large mbox file imported from the window (#3366): read off its thread behind a dialog, put in
//! as one step, cancelled without a trace, and what didn't come in said. (Small in tests: larger
//! than 64 KB.)

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mailcraft_engine::Session;
use serde_json::{Value, json};

use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

struct File(PathBuf);

impl File {
    fn new(name: &str, messages: usize) -> File {
        let path = std::env::temp_dir().join(format!("mailcraft-ui-mbox-{}-{name}.mbox", std::process::id()));
        let one = |i: usize| {
            format!(
                "From a@example.org Mon Oct 12 10:00:00 2026\nFrom: a@example.org\nSubject: Old {i}\nMessage-ID: <old-{i}@example.org>\nDate: Mon, 12 Oct 2026 10:00:00 +0000\n\n{}\n\n",
                "Words. ".repeat(150)
            )
        };
        std::fs::write(&path, (0..messages).map(one).collect::<String>()).unwrap();
        File(path)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn window() -> Harness<'static, MailApp> {
    let app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h
}

fn until(h: &mut Harness<'static, MailApp>, what: &str, done: impl Fn(&MailApp) -> bool) {
    let started = Instant::now();
    while !done(h.state()) {
        assert!(started.elapsed() < Duration::from_secs(30), "waited for {what}");
        std::thread::sleep(Duration::from_millis(5));
        h.run_steps(1);
    }
}

fn count(h: &Harness<'static, MailApp>) -> usize {
    h.state().session.mailbox.messages.len()
}

#[test]
fn a_large_file_is_read_behind_a_dialog_and_comes_in_as_one_step() {
    let file = File::new("large", 200);
    let mut h = window();
    let before = count(&h);
    let r = h.state_mut().run("file.import", json!({"path": file.0})).unwrap();
    assert_eq!(r["pending"], "importMbox");
    assert_eq!(count(&h), before, "nothing yet");
    until(&mut h, "the import", |app| app.dialog.is_none());
    assert_eq!(count(&h), before + 200);
    assert!(!h.state().session.importing());
    h.state_mut().run("edit.undo", Value::Null).unwrap();
    assert_eq!(count(&h), before);
}

/// A file dropped on the window or opened by the system: the yes to its question adds a parameter.
#[test]
fn a_large_file_asked_about_first_is_read_behind_the_dialog_too() {
    let file = File::new("opened", 200);
    let mut h = window();
    let before = count(&h);
    h.state_mut().opened_waiting.push_back(file.0.to_string_lossy().into_owned());
    until(&mut h, "the question", |app| app.dialog.is_some());
    h.run_steps(45);
    h.get_by_label("Import").click();
    h.run_steps(1);
    assert!(matches!(h.state().dialog, Some(crate::dialogs::Dialog::ImportMbox(_))), "read off the window's thread");
    until(&mut h, "the import", |app| app.dialog.is_none());
    assert_eq!(count(&h), before + 200);
}

#[test]
fn cancelling_changes_nothing() {
    let file = File::new("cancelled", 200);
    let mut h = window();
    let before = count(&h);
    h.state_mut().run("file.import", json!({"path": file.0})).unwrap();
    h.state_mut().set_dialog(None);
    until(&mut h, "the reading to stop", |app| !app.session.importing());
    h.run_steps(4);
    assert_eq!(count(&h), before);
}

/// Escape or a click of Cancel, with `then` done just before the frame that sees it.
pub(crate) fn call_off(h: &mut Harness<'static, MailApp>, by_key: bool, then: impl FnOnce()) {
    let modifiers = egui::Modifiers::NONE;
    let last = if by_key {
        egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers }
    } else {
        let pos = h.get_by_label("Cancel").rect().center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
        h.input_mut().events.extend([egui::Event::PointerMoved(pos), button(true)]);
        h.run_steps(1);
        button(false)
    };
    then();
    h.input_mut().events.push(last);
    h.run_steps(4);
}

/// The reading ends in the very frame Escape or Cancel is pressed in: called off, it doesn't come in.
#[test]
fn called_off_as_the_reading_ends_nothing_comes_in() {
    let file = File::new("escaped", 200);
    for by_key in [true, false] {
        let mut h = window();
        let before = count(&h);
        let path = file.0.to_string_lossy().into_owned();
        let job = mailcraft_engine::import_mbox::job(&h.state().session, &path, &path, None).unwrap();
        let read = mailcraft_engine::import_mbox::read(job, &super::Progress::default()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let dialog = super::ImportMbox {
            name: "old.mbox".into(),
            phase: super::Phase::Reading(rx),
            progress: std::sync::Arc::default(),
            opening: h.state().session.openings(),
        };
        h.state_mut().set_dialog(Some(crate::dialogs::Dialog::ImportMbox(Box::new(dialog))));
        h.run_steps(4);
        call_off(&mut h, by_key, || tx.send(Ok(read)).unwrap());
        assert!(h.state().dialog.is_none());
        assert_eq!(count(&h), before);
    }
}

#[test]
fn a_file_that_goes_wrong_says_why_until_it_is_closed() {
    let file = File::new("empty", 0);
    std::fs::write(&file.0, "\n".repeat(100_000)).unwrap();
    let mut h = window();
    h.state_mut().run("file.import", json!({"path": file.0})).unwrap();
    until(&mut h, "the answer", |app| !app.session.importing());
    h.run_steps(4);
    assert!(h.query_by_label_contains("has no messages").is_some());
    let folder = file.0.parent().unwrap().to_string_lossy().into_owned();
    assert!(h.query_by_label_contains(&folder).is_none(), "the file's name, not where it is");
    let drawn = format!("{:?}", h.output().shapes);
    let t = crate::theme::Tokens::get(&h.ctx);
    assert!(drawn.contains(&format!("{:?}", t.orange)), "a mark beside what went wrong, not only words");
    let name = crate::files::file_name(&file.0.to_string_lossy());
    assert!(
        h.output().shapes.iter().any(|s| match &s.shape {
            egui::Shape::Text(text) => {
                text.galley.text() == name
                    && text.galley.job.sections.iter().all(|s| s.format.font_id.family == egui::FontFamily::Name("semibold".into()))
            }
            _ => false,
        }),
        "the file's name is in the heavier face"
    );
    h.get_by_label("Close").click();
    h.run_steps(4);
    assert!(h.state().dialog.is_none());
}

#[test]
fn a_small_file_is_imported_at_once() {
    let file = File::new("small", 3);
    let mut h = window();
    assert_eq!(h.state_mut().run("file.import", json!({"path": file.0})).unwrap()["messages"], 3);
    assert!(h.state().dialog.is_none());
}

#[test]
fn what_did_not_come_in_is_said_wherever_the_mail_went() {
    let mut v = json!({"messages": 2, "already": 0, "notRead": 7, "tooLarge": 1, "local": false});
    for local in [false, true] {
        v["local"] = json!(local);
        let said = crate::feedback("file.import", &v).unwrap();
        assert!(said.contains("2 messages") && said.contains("7 more messages") && said.contains("larger than 512 MB"), "{said}");
    }
    let nothing_new = json!({"messages": 0, "tooLarge": 1});
    assert!(crate::feedback("file.import", &nothing_new).unwrap().contains("1 message is left out"));
    assert!(crate::files::left_out(&json!({"messages": 2, "notRead": 0, "tooLarge": 0, "noRoom": 0, "unchecked": 0})).is_none());
}

/// Encrypted mail left out, and signatures that can't be checked, in both imports' words.
#[test]
fn mail_with_no_room_for_the_bytes_it_came_as_is_said() {
    let v = json!({"messages": 2, "noRoom": 3, "unchecked": 1, "name": "Mail", "stopped": true});
    let file = crate::feedback("file.import", &v).unwrap();
    assert!(file.contains("3 Encrypted messages are left out") && file.contains("The signature of 1 message can't be checked"), "{file}");
    let folder = crate::feedback("file.importFolderTree", &v).unwrap();
    assert!(folder.contains("not everything came in") && folder.contains("The signature of 1 message can't be checked"), "{folder}");
}

#[test]
fn the_browser_reads_no_file_it_could_not_hold() {
    use crate::files::{MOST_IMPORTED_IN_A_PAGE, unread_import};
    assert!(unread_import(MOST_IMPORTED_IN_A_PAGE).is_none());
    assert!(matches!(unread_import(MOST_IMPORTED_IN_A_PAGE + 1), Some(crate::Unread::Failed(why)) if why.contains("256 MB")));
}

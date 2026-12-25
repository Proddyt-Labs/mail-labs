// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Remove MailCraft's data from this computer, by hand (#1876): the files go on a thread of their
//! own, so the window stays alive and shows how far it has got, and nothing writes meanwhile.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::json;

use super::tests::{Host, Store, app, finish};
use super::*;
use crate::SecretStore;

/// One side waits until the other says go.
#[derive(Default)]
struct Latch(Mutex<bool>, Condvar);

impl Latch {
    fn open(&self) {
        *self.0.lock().unwrap() = true;
        self.1.notify_all();
    }
    fn wait(&self, up_to: Duration) -> bool {
        let (open, _) = self.1.wait_timeout_while(self.0.lock().unwrap(), up_to, |open| !*open).unwrap();
        *open
    }
}

/// A host that is removing until it is let go: `erase` is called, says so, and goes on only
/// when `release` is opened. It has done some of the work by then.
#[derive(Clone, Default)]
struct Slow {
    entered: Arc<Latch>,
    release: Arc<Latch>,
    answer: Arc<Mutex<WipeReport>>,
    log: Arc<Mutex<Vec<&'static str>>>,
}

impl DataWipe for Slow {
    fn erase(&self, mailbox: Option<&Path>) -> WipeReport {
        self.erase_reporting(mailbox, &WipeProgress::default())
    }
    fn erase_reporting(&self, _: Option<&Path>, progress: &WipeProgress) -> WipeReport {
        self.log.lock().unwrap().push("files");
        progress.enter(Area::Logs);
        progress.counted();
        progress.counted();
        progress.counted();
        self.entered.open();
        assert!(self.release.wait(Duration::from_secs(10)), "never let go");
        self.answer.lock().unwrap().clone()
    }
}

fn started(slow: &Slow, store: &Store) -> MailApp {
    let mut a = app(&Host::default(), store);
    a.services.data_wipe = Some(Box::new(slow.clone()));
    a
}

/// The text the window paints for the removal in one frame.
fn shown(ctx: &egui::Context, a: &MailApp) -> String {
    // (A window is laid out in a first pass, and painted from the second.)
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| a.show_data_removal(ui.ctx()));
    out.textures_delta.clear();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| a.show_data_removal(ui.ctx()));
    let said = out
        .shapes
        .iter()
        .filter_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None })
        .collect::<Vec<_>>()
        .join("\n");
    out.textures_delta.clear();
    said
}

fn frames(a: &mut MailApp, n: usize) {
    let ctx = egui::Context::default();
    for _ in 0..n {
        a.logic(&ctx);
    }
}

#[test]
fn by_hand_the_window_is_not_held_while_the_files_go() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    let said = a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert_eq!(said["pending"], "removing");
    // The files are going, and the window got its turn.
    assert!(slow.entered.wait(Duration::from_secs(10)));
    assert!(a.data_removal.is_some() && a.data_removed);
    frames(&mut a, 3);
    assert!(a.data_removal.is_some(), "the removal was taken for done before it was");
    assert!(!a.quit_requested, "quit with the files still going");
    slow.release.open();
    finish(&mut a);
    a.data_removal_tick();
    assert!(a.quit_requested);
}

#[test]
fn what_is_going_and_how_far_is_shown_while_it_runs() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(slow.entered.wait(Duration::from_secs(10)));
    let progress = a.data_removal.as_ref().map(|r| r.progress.clone()).unwrap();
    assert_eq!((progress.area(), progress.removed()), (Area::Logs, 3));
    let ctx = egui::Context::default();
    let said = shown(&ctx, &a);
    assert!(said.contains(&Area::Logs.text()) && said.contains("3 files and folders removed") && !said.contains("Cancel"), "{said}");
    slow.release.open();
    finish(&mut a);
    // Nothing is drawn once it is done.
    assert!(!shown(&ctx, &a).contains("files and folders removed"));
}

#[test]
fn nothing_writes_or_starts_and_the_window_stays_open_while_the_files_go() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap();
    a.session.path = Some(std::path::PathBuf::from("/somewhere/mailbox.mailcraft"));
    a.autosave = true;
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(slow.entered.wait(Duration::from_secs(10)));
    assert!(a.session.path.is_none() && !a.autosave);
    assert_eq!(a.save_on_exit(), Ok(()));
    // Not again, by hand or by script, and no run of Send/Receive.
    assert!(a.run("ui.removeAllData", json!({"confirmed": true})).is_err());
    assert!(a.execute("ui.removeAllData", json!({})).is_err());
    assert!(!a.enabled("ui.sync") && a.run("ui.sync", json!({})).is_err());
    // Closing the window now would leave half of the files: it is held, and the platform's own
    // hiding to the tray is told so; no command, key or file handed over gets in either.
    assert!(a.removing_data() && !a.close_requested());
    assert!(!crate::keys::takes_commands(&a));
    let refused = a.execute("mail.flag", json!({"id": 1}));
    assert!(refused.as_ref().is_err_and(|e| e.contains("is being removed")), "{refused:?}");
    // (A path of its own: what is handed over is not read, not even to be told it is no file.)
    a.open_from_system("/nowhere/at-all/x.eml");
    assert!(a.status_msg.as_ref().is_some_and(|(said, _)| said.contains("is being removed")), "{:?}", a.status_msg);
    assert!(a.dialog.is_none() && a.session.compose_id().is_none());
    // Nothing is enabled, and what is pressed is said in the status bar, never in a box that
    // would hold the quit.
    assert!(!a.enabled("file.print") && !a.enabled("mail.new"));
    a.status_msg = None;
    assert!(a.run("file.print", json!({})).is_err());
    assert!(a.status_msg.as_ref().is_some_and(|(said, _)| said.contains("is being removed")));
    assert!(a.dialog.is_none() && a.refused.is_none());
    frames(&mut a, 3);
    assert!(a.data_removal.is_some() && !a.quit_requested);
    assert_eq!(slow.log.lock().unwrap().len(), 1, "the host was asked again");
    slow.release.open();
    finish(&mut a);
    assert!(!a.removing_data());
    a.data_removal_tick();
    assert!(a.quit_requested, "it did not quit by itself when it was done");
}

#[test]
fn the_sign_ins_go_after_the_files_are_gone_not_while_they_go() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap();
    store.set("password:avery@mail.example|imap=imap.mail.example:0|smtp=none", "pw").unwrap();
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(slow.entered.wait(Duration::from_secs(10)));
    frames(&mut a, 3);
    assert!(store.get("password:avery@mail.example|imap=imap.mail.example:0|smtp=none").is_some(), "a sign-in went before the files");
    slow.release.open();
    finish(&mut a);
    assert!(store.0.lock().unwrap().is_empty());
}

#[test]
fn the_report_follows_as_it_did_and_the_window_waits_for_it_to_be_read() {
    let (slow, store) = (Slow::default(), Store::default());
    *slow.answer.lock().unwrap() = WipeReport {
        removed: 3,
        failed: vec![("/home/ada/.config/mailcraft/logs/mailcraft.log".into(), Why::Io("permission denied".into()))],
        left: vec![("/usb/mail.mailcraft".into(), Why::KeptByOwner)],
    };
    let mut a = started(&slow, &store);
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(slow.entered.wait(Duration::from_secs(10)));
    assert!(a.dialog.is_none(), "a report before there was one");
    slow.release.open();
    finish(&mut a);
    let Some(Dialog::Report { name, lines, .. }) = &a.dialog else { panic!("no report") };
    assert_eq!(*name, "dataRemoval");
    let text = lines.join("\n");
    assert!(text.contains("mailcraft.log") && text.contains("permission denied") && text.contains("/usb/mail.mailcraft"), "{text}");
    a.data_removal_tick();
    assert!(!a.quit_requested, "quit before the report was read");
    a.dialog = None;
    a.data_removal_tick();
    assert!(a.quit_requested);
    // The host is back where it was kept.
    assert!(a.services.data_wipe.is_some());
}

#[test]
fn the_checks_still_come_first_and_leave_everything_as_it_was() {
    let (host, store) = (Host::default(), Store::default());
    let mut a = app(&host, &store);
    a.session.path = Some(std::path::PathBuf::from("/somewhere/mailbox.mailcraft"));
    store.set("password:avery@lumen.example", "pw").unwrap();
    a.services.saver = Some(Box::new(super::tests::Busy));
    let refused = a.run("ui.removeAllData", json!({"confirmed": true}));
    assert!(refused.is_err(), "{refused:?}");
    // Said where the owner looks, as every refusal by hand is.
    assert!(a.status_msg.as_ref().is_some_and(|(said, _)| said.contains("save of the mailbox is still running")), "{:?}", a.status_msg);
    assert!(a.data_removal.is_none() && !a.data_removed && a.session.path.is_some());
    assert!(host.asked.lock().unwrap().is_empty() && store.get("password:avery@lumen.example").is_some());
    assert!(a.services.data_wipe.is_some());
    a.services.saver = None;
    a.services.data_wipe = None;
    assert!(a.run("ui.removeAllData", json!({"confirmed": true})).is_err());
    assert!(a.data_removal.is_none() && !a.data_removed && a.session.path.is_some());
}

#[test]
fn a_script_still_gets_the_report_in_the_answer() {
    let (host, store) = (Host::default(), Store::default());
    host.answer.lock().unwrap().removed = 4;
    let mut a = app(&host, &store);
    let said = a.execute("ui.removeAllData", json!({})).unwrap();
    assert_eq!(said["removed"], 4);
    assert!(a.data_removal.is_none());
}

#[test]
fn the_window_is_woken_when_the_files_and_sign_ins_are_gone() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    let ctx = egui::Context::default();
    a.ctx = Some(ctx.clone());
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = woken.clone();
    ctx.set_request_repaint_callback(move |_| {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(slow.entered.wait(Duration::from_secs(10)));
    let before = woken.load(std::sync::atomic::Ordering::SeqCst);
    slow.release.open();
    let waited = std::time::Instant::now();
    while woken.load(std::sync::atomic::Ordering::SeqCst) == before {
        assert!(waited.elapsed() < Duration::from_secs(10), "the window was never woken");
        std::thread::sleep(Duration::from_millis(2));
    }
    finish(&mut a);
}

/// A host whose thread dies.
struct Dies;

impl DataWipe for Dies {
    fn erase(&self, _: Option<&Path>) -> WipeReport {
        panic!("the host's thread dies")
    }
}

#[test]
fn a_thread_that_dies_is_said_and_the_window_still_quits_once_it_is_read() {
    let store = Store::default();
    let mut a = app(&Host::default(), &store);
    a.services.data_wipe = Some(Box::new(Dies));
    // The thread dies on the files and never reaches the sign-ins: the window takes them out.
    store.set("password:avery@mail.example", "pw").unwrap();
    a.ui.remembered_keys = vec!["password:avery@mail.example".into()];
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    finish(&mut a);
    assert!(store.get("password:avery@mail.example").is_none(), "a sign-in was left behind by a dead thread");
    assert!(a.ui.remembered_keys.is_empty());
    assert!(a.data_removal.is_none());
    let Some(Dialog::Report { lines, .. }) = &a.dialog else { panic!("no report") };
    assert!(lines.join("\n").contains("the removal stopped before it was done"), "{lines:?}");
    a.data_removal_tick();
    assert!(!a.quit_requested);
    a.dialog = None;
    a.data_removal_tick();
    assert!(a.quit_requested);
}

/// A store that never lets go of an entry.
struct Stuck(Arc<Mutex<Vec<String>>>);

impl SecretStore for Stuck {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().push(key.to_string());
        Some("still here".into())
    }
    fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
        Ok(())
    }
    fn delete(&self, _: &str) {}
}

#[test]
fn an_entry_that_stays_is_listed_and_kept_noted_when_the_store_is_asked_on_the_thread() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    a.services.secrets = Some(Arc::new(Stuck(Arc::default())));
    a.ui.remembered_keys = vec!["password:avery@mail.example".into()];
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(a.ui.remembered_keys.is_empty(), "the notes were not taken before the thread");
    slow.release.open();
    finish(&mut a);
    assert!(a.ui.remembered_keys.contains(&"password:avery@mail.example".to_string()), "{:?}", a.ui.remembered_keys);
    let Some(Dialog::Report { lines, .. }) = &a.dialog else { panic!("no report") };
    assert!(lines.join("\n").contains("password:avery@mail.example"), "{lines:?}");
}

#[test]
fn the_sign_ins_go_on_the_thread_after_the_files_in_that_order() {
    struct Watching(Arc<Mutex<Vec<&'static str>>>, Arc<Mutex<Vec<std::thread::ThreadId>>>);
    impl SecretStore for Watching {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
            Ok(())
        }
        fn delete(&self, _: &str) {
            self.1.lock().unwrap().push(std::thread::current().id());
            let mut log = self.0.lock().unwrap();
            if log.last() != Some(&"sign-ins") {
                log.push("sign-ins");
            }
        }
    }
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    let threads: Arc<Mutex<Vec<std::thread::ThreadId>>> = Arc::default();
    a.services.secrets = Some(Arc::new(Watching(slow.log.clone(), threads.clone())));
    a.ui.remembered_keys = vec!["password:avery@mail.example".into()];
    slow.release.open();
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    finish(&mut a);
    assert_eq!(slow.log.lock().unwrap().as_slice(), ["files", "sign-ins"]);
    let threads = threads.lock().unwrap();
    assert!(!threads.is_empty() && threads.iter().all(|t| *t != std::thread::current().id()), "the store was asked on the window's thread");
}

/// A store that waits, in its delete, until it is let go.
struct Waiting(Arc<Latch>, Arc<Latch>);

impl SecretStore for Waiting {
    fn get(&self, _: &str) -> Option<String> {
        None
    }
    fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
        Ok(())
    }
    fn delete(&self, _: &str) {
        self.0.open();
        assert!(self.1.wait(Duration::from_secs(10)), "never let go");
    }
}

#[test]
fn the_window_says_it_is_at_the_sign_ins_while_the_store_is_asked() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    let (asked, go) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
    a.services.secrets = Some(Arc::new(Waiting(asked.clone(), go.clone())));
    a.ui.remembered_keys = vec!["password:avery@mail.example".into()];
    slow.release.open();
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(asked.wait(Duration::from_secs(10)));
    let progress = a.data_removal.as_ref().map(|r| r.progress.clone()).unwrap();
    assert_eq!(progress.area(), Area::SignIns);
    let said = shown(&egui::Context::default(), &a);
    assert!(said.contains("Sign-ins in the system's credential store"), "{said}");
    go.open();
    finish(&mut a);
}

#[test]
fn a_report_brings_the_window_forward_by_hand_and_a_script_leaves_it_be() {
    let report = WipeReport { failed: vec![("/x/mailcraft".into(), Why::IsLink)], ..Default::default() };
    for by_hand in [true, false] {
        let (host, store) = (Host::default(), Store::default());
        *host.answer.lock().unwrap() = report.clone();
        let mut a = app(&host, &store);
        let ctx = egui::Context::default();
        a.ctx = Some(ctx.clone());
        let mut input = egui::RawInput::default();
        input.viewports.entry(egui::ViewportId::ROOT).or_default().minimized = Some(true);
        let mut out = ctx.run_logic(&input, |_| {
            if by_hand {
                a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
                finish(&mut a);
            } else {
                a.execute("ui.removeAllData", json!({})).unwrap();
            }
        });
        let commands = out.viewport_commands.remove(&egui::ViewportId::ROOT).unwrap_or_default();
        assert_eq!(commands.contains(&egui::ViewportCommand::Focus), by_hand, "{commands:?}");
        assert_eq!(commands.contains(&egui::ViewportCommand::Visible(true)), by_hand);
        assert_eq!(commands.contains(&egui::ViewportCommand::Minimized(false)), by_hand, "{commands:?}");
    }
}

#[test]
fn without_a_thread_it_is_the_call_that_waits_and_nothing_was_touched_before() {
    let (host, store) = (Host::default(), Store::default());
    host.answer.lock().unwrap().removed = 7;
    let mut a = app(&host, &store);
    a.session.path = Some(std::path::PathBuf::from("/somewhere/mailbox.mailcraft"));
    super::NO_THREAD.with(|n| n.set(true));
    let answered = a.run("ui.removeAllData", json!({"confirmed": true}));
    super::NO_THREAD.with(|n| n.set(false));
    assert!(answered.is_ok(), "{answered:?}");
    assert_eq!(answered.unwrap()["removed"], 7);
    assert!(a.data_removal.is_none() && a.data_removed);
    assert_eq!(host.asked.lock().unwrap().as_slice(), [Some(std::path::PathBuf::from("/somewhere/mailbox.mailcraft"))]);
    a.data_removal_tick();
    assert!(a.quit_requested);
    // And the refusals are still before anything is touched, with no thread either.
    let (host, store) = (Host::default(), Store::default());
    let mut a = app(&host, &store);
    a.services.saver = Some(Box::new(super::tests::Busy));
    super::NO_THREAD.with(|n| n.set(true));
    let refused = a.run("ui.removeAllData", json!({"confirmed": true}));
    super::NO_THREAD.with(|n| n.set(false));
    assert!(refused.is_err() && !a.data_removed && host.asked.lock().unwrap().is_empty());
}

/// A store that is locked once, after its delete: the thread that asks it is told only when
/// the window has had its frames.
struct Troubled {
    asked: Arc<Latch>,
    go: Arc<Latch>,
    flagged: Arc<Latch>,
    frames_done: Arc<Latch>,
    locked: std::sync::atomic::AtomicBool,
    window: std::thread::ThreadId,
}

impl SecretStore for Troubled {
    fn get(&self, _: &str) -> Option<String> {
        None
    }
    fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
        Ok(())
    }
    fn delete(&self, _: &str) {
        self.asked.open();
        assert!(self.go.wait(Duration::from_secs(10)), "never let go");
        self.locked.store(true, std::sync::atomic::Ordering::SeqCst);
        self.flagged.open();
    }
    fn take_trouble(&self) -> Option<crate::StoreTrouble> {
        // (Asked before the delete too, when there is nothing to tell.)
        if std::thread::current().id() != self.window && self.locked.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(self.frames_done.wait(Duration::from_secs(10)), "the window never had its frames");
        }
        self.locked.swap(false, std::sync::atomic::Ordering::SeqCst).then_some(crate::StoreTrouble::Locked)
    }
}

#[test]
fn a_store_that_says_it_is_locked_while_the_thread_asks_is_heard_in_the_report_and_not_by_the_window() {
    let (slow, store) = (Slow::default(), Store::default());
    let mut a = started(&slow, &store);
    let latch = || Arc::new(Latch::default());
    let (asked, go, flagged, frames_done) = (latch(), latch(), latch(), latch());
    a.services.secrets = Some(Arc::new(Troubled {
        asked: asked.clone(),
        go: go.clone(),
        flagged: flagged.clone(),
        frames_done: frames_done.clone(),
        locked: Default::default(),
        window: std::thread::current().id(),
    }));
    a.ui.remembered_keys = vec!["password:avery@mail.example".into()];
    slow.release.open();
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    assert!(asked.wait(Duration::from_secs(10)));
    go.open();
    // The store is locked now, and the thread has not asked what it says yet: the window's frames
    // run, and none of them may take it.
    assert!(flagged.wait(Duration::from_secs(10)));
    frames(&mut a, 5);
    frames_done.open();
    finish(&mut a);
    let Some(Dialog::Report { lines, .. }) = &a.dialog else { panic!("it quit with nothing said") };
    assert!(lines.join("\n").contains("The system's credential store"), "{lines:?}");
    a.data_removal_tick();
    assert!(!a.quit_requested, "quit before the report was read");
}

#[test]
fn a_dead_thread_has_its_sign_ins_taken_out_on_a_thread_and_the_removal_stays_under_way_until_then() {
    let store = Store::default();
    let mut a = app(&Host::default(), &store);
    a.services.data_wipe = Some(Box::new(Dies));
    let (asked, go) = (Arc::new(Latch::default()), Arc::new(Latch::default()));
    let threads: Arc<Mutex<Vec<std::thread::ThreadId>>> = Arc::default();
    struct Watched(Arc<Latch>, Arc<Latch>, Arc<Mutex<Vec<std::thread::ThreadId>>>);
    impl SecretStore for Watched {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
            Ok(())
        }
        fn delete(&self, _: &str) {
            self.2.lock().unwrap().push(std::thread::current().id());
            self.0.open();
            assert!(self.1.wait(Duration::from_secs(10)), "never let go");
        }
    }
    a.services.secrets = Some(Arc::new(Watched(asked.clone(), go.clone(), threads.clone())));
    a.ui.remembered_keys = vec!["password:avery@mail.example".into()];
    a.run("ui.removeAllData", json!({"confirmed": true})).unwrap();
    // The first thread dies; the window finds out, and the recovery asks the store.
    let waited = std::time::Instant::now();
    while !asked.wait(Duration::from_millis(5)) {
        assert!(waited.elapsed() < Duration::from_secs(10), "the sign-ins were never asked for");
        a.poll_data_removal();
    }
    // Under way still: shown, and the window can't close, while the store is being asked.
    a.poll_data_removal();
    assert!(a.removing_data() && !a.close_requested());
    assert!(a.dialog.is_none());
    go.open();
    finish(&mut a);
    let threads = threads.lock().unwrap();
    assert!(!threads.is_empty() && threads.iter().all(|t| *t != std::thread::current().id()), "the window's thread asked the store");
    assert!(matches!(a.dialog, Some(Dialog::Report { .. })));
}

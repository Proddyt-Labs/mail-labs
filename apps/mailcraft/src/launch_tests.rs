// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mailcraft_model::{Address, Message};

use super::*;

/// A folder of its own under the system's temporary one, removed when the test is over.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("mailcraft-launch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mailbox(n: usize) -> Mailbox {
    let mut mb = Mailbox::with_local_account("Avery Quinn", "avery@example.org");
    let inbox = mb.inbox().unwrap();
    for i in 0..n {
        let m = Message {
            folder: inbox,
            subject: format!("Note {i}"),
            from: Address::new("Blake Rivera", "blake@example.org"),
            date: 1_700_000_000 + i as i64,
            ..Default::default()
        };
        mb.add_message(m).unwrap();
    }
    mb
}

/// Every file under `dir`, with its bytes.
fn everything(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            } else {
                out.push((e.path(), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_panic_while_opening_is_a_mailbox_that_couldnt_be_read() {
    let woken = Arc::new(AtomicBool::new(false));
    let wake = woken.clone();
    let rx = start(|| panic!("a bug in reading"), move || wake.store(true, Ordering::SeqCst));
    let arrival = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(arrival.trouble, Some(Trouble::Stopped));
    assert!(arrival.path.is_none(), "nothing is written over the file");
    assert!(arrival.mailbox.messages.is_empty());
    // (The window is woken just after the mailbox is sent.)
    for _ in 0..500 {
        if woken.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(woken.load(Ordering::SeqCst));
}

#[test]
fn a_mailbox_file_opens_on_its_thread_and_counts_what_it_reads_and_writes_nothing() {
    let tmp = Temp::new("good");
    let file = tmp.0.join("mailbox.mailcraft");
    mailcraft_engine::store::save(&file, &mailbox(6)).unwrap();
    let before = everything(&tmp.0);
    let progress = Arc::new(OpenProgress::default());
    let (path, counted) = (file.clone(), progress.clone());
    let rx = start(move || first_mailbox(false, Some(path), &counted, None, None), || {});
    let arrival = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(arrival.trouble, None);
    assert_eq!(arrival.path.as_deref(), Some(file.as_path()));
    assert_eq!(arrival.mailbox.messages.len(), 6);
    let len = std::fs::metadata(&file).unwrap().len();
    assert_eq!((progress.read(), progress.total()), (len, len));
    // Opening only reads: the window closed meanwhile would leave the file as it was.
    drop(arrival);
    assert_eq!(everything(&tmp.0), before);
}

#[test]
fn a_file_that_isnt_a_mailbox_says_why_and_is_kept_nowhere() {
    let tmp = Temp::new("bad");
    let file = tmp.0.join("mailbox.mailcraft");
    std::fs::write(&file, b"{ this is not a mailbox").unwrap();
    let arrival = first_mailbox(false, Some(file.clone()), &OpenProgress::default(), None, None);
    match &arrival.trouble {
        Some(Trouble::Unreadable(why)) => assert!(why.contains("isn't a MailCraft mailbox"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(arrival.path.is_none());
    assert_eq!(std::fs::read(&file).unwrap(), b"{ this is not a mailbox");
}

/// A credential store in memory.
#[derive(Default)]
struct Store(std::sync::Mutex<std::collections::HashMap<String, String>>);

impl mailcraft_host::SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
        self.0.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

#[test]
fn an_encrypted_mailbox_without_its_key_is_kept_nowhere_and_opens_with_the_recovery_key() {
    use mailcraft_engine::store::{self, convert, seal};
    let tmp = Temp::new("encrypted");
    let file = tmp.0.join("mailbox.mailcraft");
    let mut mb = mailcraft_model::Mailbox::with_local_account("Avery Quinn", "avery@example.org");
    let folder = mb.inbox().unwrap();
    mb.add_message(mailcraft_model::Message { folder, subject: "Hello".into(), ..Default::default() }).unwrap();
    store::save(&file, &mb).unwrap();
    let (id, key) = (seal::MailboxId::random().unwrap(), seal::MailboxKey::random().unwrap());
    convert::encrypt(&file, id, &key, &Default::default(), &Default::default()).unwrap();
    store::lock_again(&file).unwrap();
    let before = everything(&tmp.0);
    let keys: std::sync::Arc<dyn mailcraft_host::SecretStore> = std::sync::Arc::new(Store::default());
    let start = |keys: Option<&_>, typed: Option<&str>| {
        first_mailbox(false, Some(file.clone()), &OpenProgress::default(), keys, typed.map(|t| zeroize::Zeroizing::new(t.to_string())))
    };
    // No store, a store without the key, a store that holds nonsense, a wrong key, no key at all.
    let wrong = seal::MailboxKey::random().unwrap().recovery();
    for (keys, typed) in [(None, None), (Some(&keys), None), (Some(&keys), Some(wrong.as_str())), (Some(&keys), Some("nonsense"))] {
        let arrival = start(keys, typed);
        assert!(matches!(&arrival.trouble, Some(Trouble::Locked(_))), "{:?}", arrival.trouble);
        assert!(arrival.path.is_none() && arrival.mailbox.messages.is_empty(), "an empty mailbox that is kept nowhere");
        assert_eq!(everything(&tmp.0), before);
    }
    assert!(keys.get(&mailcraft_host::mailbox_keys::entry(&id)).is_none(), "a wrong key isn't kept");
    let arrival = start(Some(&keys), Some(&key.recovery()));
    assert_eq!((arrival.trouble, arrival.mailbox.messages.len()), (None, 1));
    assert_eq!(arrival.path.as_deref(), Some(file.as_path()));
    // From then on the store has it.
    store::lock_again(&file).unwrap();
    assert_eq!(start(Some(&keys), None).mailbox.messages.len(), 1);
}

/// Its encrypted content without its file, or beside one in the clear, is no first start.
#[test]
fn an_encrypted_mailbox_whose_file_is_gone_is_not_begun_anew() {
    let tmp = Temp::new("sealed-gone");
    let file = tmp.0.join("mailbox.mailcraft");
    std::fs::create_dir_all(tmp.0.join("mailbox.mailcraft.sealed/ab")).unwrap();
    std::fs::write(tmp.0.join("mailbox.mailcraft.sealed/ab").join(format!("ab{}", "0".repeat(62))), "x").unwrap();
    let start = || first_mailbox(false, Some(file.clone()), &OpenProgress::default(), None, None);
    let arrival = start();
    assert_eq!(arrival.trouble, Some(Trouble::PlainHere(file.clone())));
    assert!(arrival.path.is_none() && !file.exists());
    mailcraft_engine::store::convert::accept_plain(&file);
    assert_eq!(start().path.as_deref(), Some(file.as_path()));
}

#[test]
fn a_mailbox_not_there_yet_starts_empty_where_it_will_be_kept() {
    let tmp = Temp::new("new");
    let file = tmp.0.join("mailbox.mailcraft");
    let arrival = first_mailbox(false, Some(file.clone()), &OpenProgress::default(), None, None);
    assert_eq!(arrival.trouble, None);
    assert_eq!(arrival.path.as_deref(), Some(file.as_path()));
    assert!(!file.exists());
}

#[test]
fn the_sample_is_kept_nowhere() {
    let arrival = first_mailbox(true, None, &OpenProgress::default(), None, None);
    assert!(arrival.path.is_none());
    assert!(!arrival.mailbox.messages.is_empty());
}

#[test]
fn a_window_closed_while_opening_writes_no_settings() {
    let _flag = crate::settings_unread_tests::left_in_place();
    let tmp = Temp::new("prefs");
    let file = tmp.0.join("ui.json");
    let (_tx, rx) = channel();
    let build: mailcraft_ui_egui::opening::Build =
        Box::new(|a: Arrival| mailcraft_ui_egui::MailApp::new(mailcraft_engine::Session::new(a.mailbox), Default::default()));
    let opening = mailcraft_ui_egui::opening::Opening::new(rx, Arc::new(OpenProgress::default()), build);
    let app = mailcraft_ui_egui::MailApp::opening(opening, None, None);
    crate::save_prefs_at(&app, &file);
    assert!(!file.exists(), "nothing of the waiting window is written");
    let open = mailcraft_ui_egui::MailApp::new(mailcraft_engine::Session::new(mailbox(1)), Default::default());
    crate::save_prefs_at(&open, &file);
    assert!(file.exists(), "a window with its mailbox writes them");
}

/// A choice made in the window is on disk without the window being closed, so a window that
/// stops any other way doesn't lose it; and nothing is written while nothing changed.
#[test]
fn a_changed_setting_is_written_while_the_window_is_open() {
    let _flag = crate::settings_unread_tests::left_in_place();
    let tmp = Temp::new("prefs-changed");
    let file = tmp.0.join("ui.json");
    let mut app = mailcraft_ui_egui::MailApp::new(mailcraft_engine::Session::new(mailbox(1)), Default::default());
    let mut seen = None;
    let now = std::time::Duration::ZERO;
    let look = |app: &mailcraft_ui_egui::MailApp, file: &Path, seen: &mut Option<crate::PrefsSeen>, every: Duration| {
        crate::save_prefs_when_changed_at(app, file, seen, every)
    };
    assert_eq!(look(&app, &file, &mut seen, now), crate::Look::Same, "the first look only notes the settings");
    assert!(!file.exists());
    assert_eq!(look(&app, &file, &mut seen, now), crate::Look::Same, "nothing changed, nothing written");
    app.session.prefs.preview_lines = if app.session.prefs.preview_lines == 0 { 3 } else { 0 };
    let chosen = app.session.prefs.preview_lines;
    assert_eq!(look(&app, &file, &mut seen, now), crate::Look::Saved);
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["options"]["previewLines"], chosen, "{written}");
    assert_eq!(look(&app, &file, &mut seen, now), crate::Look::Same, "written once");
    // Looked at again only after the time given, which is then said, so the window is woken for it.
    app.session.prefs.preview_lines = 2;
    assert!(matches!(look(&app, &file, &mut seen, Duration::from_secs(3600)), crate::Look::Wait(left) if left > Duration::from_secs(3000)));
    assert_eq!(look(&app, &file, &mut seen, now), crate::Look::Saved, "the change made in the wait is written at the next look");
}

/// A write that fails is tried again at the next look, not taken for done.
#[test]
fn a_setting_that_could_not_be_written_is_written_at_the_next_look() {
    let _flag = crate::settings_unread_tests::left_in_place();
    let tmp = Temp::new("prefs-failed");
    let blocker = tmp.0.join("settings");
    std::fs::write(&blocker, b"a file where the folder should be").unwrap();
    let file = blocker.join("ui.json");
    let mut app = mailcraft_ui_egui::MailApp::new(mailcraft_engine::Session::new(mailbox(1)), Default::default());
    let mut seen = None;
    let now = Duration::ZERO;
    assert_eq!(crate::save_prefs_when_changed_at(&app, &file, &mut seen, now), crate::Look::Same);
    app.session.prefs.preview_lines = if app.session.prefs.preview_lines == 0 { 3 } else { 0 };
    assert_eq!(crate::save_prefs_when_changed_at(&app, &file, &mut seen, now), crate::Look::Failed);
    assert_eq!(crate::save_prefs_when_changed_at(&app, &file, &mut seen, now), crate::Look::Failed, "still tried");
    std::fs::remove_file(&blocker).unwrap();
    assert_eq!(crate::save_prefs_when_changed_at(&app, &file, &mut seen, now), crate::Look::Saved);
    assert!(file.exists());
}

/// A mailbox file whose presence can't be told is no first start: nothing is kept in its place,
/// so nothing can be saved over it (#1425). (A file standing where its folder should be makes
/// the look fail on Unix; Windows says "not found" for that.)
#[cfg(unix)]
#[test]
fn a_mailbox_that_cant_be_looked_at_is_never_taken_for_a_first_start() {
    let tmp = Temp::new("cant-look");
    let not_a_folder = tmp.0.join("settings");
    std::fs::write(&not_a_folder, b"a file, not a folder").unwrap();
    let path = not_a_folder.join("mailbox.mailcraft");
    let arrival = first_mailbox(false, Some(path), &OpenProgress::default(), None, None);
    assert!(arrival.path.is_none(), "an empty mailbox is never kept where the real one may be");
    assert!(matches!(arrival.trouble, Some(Trouble::Unreadable(_))), "the owner is told: {:?}", arrival.trouble);
    // Nothing was written or made.
    assert_eq!(std::fs::read(&not_a_folder).unwrap(), b"a file, not a folder");
}

/// Starting with `file`, which isn't there: the mailbox begun, as the window has it.
#[cfg(unix)]
fn begun(file: &Path) -> Arrival {
    first_mailbox(false, Some(file.to_path_buf()), &OpenProgress::default(), None, None)
}

/// A mailbox begun where no file was is saved there, not where a link put there since leads.
#[cfg(unix)]
#[test]
fn a_mailbox_begun_is_saved_where_it_was_begun() {
    for theirs_is_a_mailbox in [false, true] {
        let tmp = Temp::new(&format!("begun-{theirs_is_a_mailbox}"));
        let (file, theirs) = (tmp.0.join("mailbox.mailcraft"), tmp.0.join("theirs"));
        match theirs_is_a_mailbox {
            true => drop(mailcraft_engine::store::save(&theirs, &mailbox(3)).unwrap()),
            false => std::fs::write(&theirs, "theirs").unwrap(),
        }
        let before = std::fs::read(&theirs).unwrap();
        let arrival = begun(&file);
        std::os::unix::fs::symlink(&theirs, &file).unwrap();
        let mut s = mailcraft_engine::Session::new(arrival.mailbox);
        s.path = arrival.path;
        assert!(s.run("file.save", &serde_json::json!({})).unwrap_err().to_string().contains("leads to another place"));
        assert_eq!(std::fs::read(&theirs).unwrap(), before);
        // What another program put there meanwhile is kept beside it.
        std::fs::remove_file(&file).unwrap();
        mailcraft_engine::store::save(&tmp.0.join("other"), &mailbox(2)).unwrap();
        std::fs::rename(tmp.0.join("other"), &file).unwrap();
        s.run("file.save", &serde_json::json!({})).unwrap();
        assert!(everything(&tmp.0).iter().any(|(f, _)| f.to_string_lossy().contains(".changed-")));
    }
}

/// A mailbox whose name is a link that leads nowhere is not begun there: the owner is told where it leads.
#[cfg(unix)]
#[test]
fn nothing_is_begun_where_a_link_leads_nowhere() {
    let tmp = Temp::new("nowhere");
    let (file, nowhere) = (tmp.0.join("mailbox.mailcraft"), tmp.0.join("nowhere.mailcraft"));
    std::os::unix::fs::symlink("nowhere.mailcraft", &file).unwrap();
    let arrival = begun(&file);
    assert!(arrival.path.is_none());
    assert!(format!("{:?}", arrival.trouble).contains("nowhere.mailcraft"));
    // Its folder, too.
    std::os::unix::fs::symlink(tmp.0.join("gone"), tmp.0.join("mail")).unwrap();
    assert!(begun(&tmp.0.join("mail/mailbox.mailcraft")).path.is_none());
    // A link to a mailbox that is there opens it (#2432).
    mailcraft_engine::store::save(&nowhere, &mailbox(3)).unwrap();
    let arrival = begun(&file);
    assert!(arrival.path.is_some() && arrival.mailbox.messages.len() == 3);
}

/// What a start of the program finds held in its mailbox: messages, and whether its rules are off.
/// Each start is a process of its own with the settings folder `home`, as [`note_saves`] is said once in
/// a run.
fn a_start(home: &Path, used_before: bool, named: Option<&Path>, no_prefs: bool) -> String {
    let mut run = std::process::Command::new(std::env::current_exe().unwrap());
    run.args(["--exact", "launch::launch_tests::the_first_start_after_an_update_is_told_by_the_mailboxs_place", "--nocapture"]);
    for var in ["XDG_CONFIG_HOME", "HOME", "APPDATA"] {
        run.env(var, home);
    }
    run.env("MAILCRAFT_TEST_START", if used_before { "used" } else { "new" }).env_remove("MAILCRAFT_NO_PREFS");
    if let Some(named) = named {
        run.env("MAILCRAFT_TEST_NAMED", named);
    }
    if no_prefs {
        run.env("MAILCRAFT_NO_PREFS", "1");
    }
    let out = run.output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let found = said.lines().find_map(|l| l.split_once("found: ").map(|(_, found)| found.to_string()));
    found.unwrap_or_else(|| panic!("{said}{}", String::from_utf8_lossy(&out.stderr)))
}

/// As `main` begins, up to the mailbox it opens.
fn started() {
    let used = std::env::var("MAILCRAFT_TEST_START").unwrap() == "used";
    if let Some(settings) = mailcraft_control_key::settings_dir().filter(|_| crate::prefs_enabled()) {
        note_saves(&settings, used);
    }
    let named = std::env::var_os("MAILCRAFT_TEST_NAMED").map(PathBuf::from);
    let mb = first_mailbox(false, named, &OpenProgress::default(), None, None).mailbox;
    println!("found: {} {} {:?}", mailcraft_engine::cmd::from_file::held_mail(&mb).len(), mb.from_file.rules_off, mb.from_file.why);
}

/// Only the mailbox in the place the settings have for it is taken for one from before the update, once:
/// what waits in it is asked about, and its rules go on. One that was named to start with, and any in a
/// run that keeps nothing, is from elsewhere.
#[test]
fn the_first_start_after_an_update_is_told_by_the_mailboxs_place() {
    if std::env::var_os("MAILCRAFT_TEST_START").is_some() {
        return started();
    }
    let mut mb = mailbox(1);
    let (account, blocked) = (mb.accounts[0].id, "mallory@example.net".to_string());
    mb.add_folder(account, None, "Outbox").ok();
    let outbox = mb.folder_of_kind(account, mailcraft_model::FolderKind::Outbox).unwrap();
    mb.add_message(Message { folder: outbox, account, subject: "Waits".into(), ..Default::default() }).unwrap();
    mb.junk_lists_mut(account).blocked.push(blocked);
    let (own, from_elsewhere) = ("1 false Update", "1 true Elsewhere");
    let computer = |name: &str| {
        let t = Temp::new(name);
        let settings = if cfg!(target_os = "macos") {
            t.0.join("Library/Application Support/MailCraft")
        } else {
            t.0.join(if cfg!(windows) { "MailCraft" } else { "mailcraft" })
        };
        std::fs::create_dir_all(&settings).unwrap();
        let kept = settings.join("mailbox.mailcraft");
        mailcraft_engine::store::save(&kept, &mb).unwrap();
        (t, kept)
    };

    let (t, kept) = computer("update");
    assert_eq!(a_start(&t.0, true, None, true), "0 false Elsewhere", "a run that keeps nothing opens no mailbox of its own");
    assert_eq!(a_start(&t.0, true, Some(&kept), true), from_elsewhere);
    // Started with another first: that isn't the mailbox from before, and takes nothing from it.
    let other = t.0.join("other.mailcraft");
    mailcraft_engine::store::save(&other, &mb).unwrap();
    assert_eq!(a_start(&t.0, true, Some(&other), false), from_elsewhere);
    assert_eq!(a_start(&t.0, true, None, false), own);
    // Put in its place afterwards, a file is from elsewhere.
    let (t, kept) = (t, kept);
    std::fs::remove_file(&kept).unwrap();
    mailcraft_engine::store::save(&kept, &mailbox(3)).unwrap();
    assert_eq!(a_start(&t.0, true, None, false), "0 false Elsewhere");
    let (_u, again) = computer("put-there");
    std::fs::copy(&again, &kept).unwrap();
    assert_eq!(a_start(&t.0, true, None, false), from_elsewhere);

    // An installation that wasn't used before has no mailbox from before.
    let (new, _) = computer("new");
    assert_eq!(a_start(&new.0, false, None, false), from_elsewhere);
    // Named, also by the path of its own.
    let (named, kept) = computer("named");
    assert_eq!(a_start(&named.0, true, Some(&kept), false), from_elsewhere);
}

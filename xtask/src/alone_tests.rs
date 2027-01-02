// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// A lock file of this test's own, so that a real run of the tests on this machine is not waited on.
fn lock_named(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("mailcraft-xtask-alone-{}-{name}.lock", std::process::id()))
}

/// Waits for the lock at `path` on another thread: what it says it waits for, then when it has it.
fn waiter(path: &Path) -> (mpsc::Receiver<Option<Option<u32>>>, std::thread::JoinHandle<()>) {
    let (said, heard) = mpsc::channel();
    let path = path.to_path_buf();
    let thread = std::thread::spawn(move || {
        let waiting = said.clone();
        let held = hold(&path, true, move |holder| waiting.send(Some(holder)).unwrap()).unwrap();
        said.send(None).unwrap();
        drop(held);
    });
    (heard, thread)
}

const SOON: Duration = Duration::from_secs(30);

#[test]
fn nobody_else_holding_it_is_no_wait() {
    let path = lock_named("free");
    let held = hold(&path, true, |_| panic!("waited for nobody")).unwrap();
    assert!(held.is_some());
    assert_eq!(noted(&note_beside(&path)), Some(std::process::id()));
    drop(held);
    assert!(!note_beside(&path).exists(), "the note goes with the lock");
    // Let go of, it is had again at once, by one that doesn't wait too.
    assert!(hold(&path, true, |_| panic!("waited for a lock let go of")).unwrap().is_some());
    assert!(hold(&path, false, |_| panic!("waited, and was told not to")).unwrap().is_some());
    let _ = std::fs::remove_file(&path);
}

/// A program started by another thread has the lock's file open too, until it is itself: letting go
/// doesn't wait for that.
#[test]
fn let_go_of_it_is_free_whoever_else_has_the_file_open() {
    let path = lock_named("inherited");
    let held = hold(&path, true, |_| panic!("waited for nobody")).unwrap().unwrap();
    let inherited = held.lock.try_clone().unwrap();
    drop(held);
    assert!(hold(&path, false, |_| panic!("waited, and was told not to")).unwrap().is_some());
    drop(inherited);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_second_holder_waits_for_the_first_to_let_go() {
    let path = lock_named("taken");
    let first = hold(&path, true, |_| panic!("waited for nobody")).unwrap();
    let (heard, second) = waiter(&path);
    assert_eq!(heard.recv_timeout(SOON), Ok(Some(Some(std::process::id()))), "says who it waits for");
    // Not while the first holds it; and said once.
    assert!(heard.recv_timeout(LOOK * 3).is_err());
    drop(first);
    assert_eq!(heard.recv_timeout(SOON), Ok(None));
    second.join().unwrap();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn told_not_to_wait_it_goes_on_without_the_lock() {
    let path = lock_named("no-wait");
    let first = hold(&path, true, |_| panic!("waited for nobody")).unwrap();
    assert!(hold(&path, false, |_| panic!("waited, and was told not to")).unwrap().is_none());
    assert_eq!(noted(&note_beside(&path)), Some(std::process::id()), "the holder's note is left alone");
    drop(first);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_wait_says_when_the_lock_is_somebody_elses_now() {
    let path = lock_named("passed");
    let note = note_beside(&path);
    let first = hold(&path, true, |_| panic!("waited for nobody")).unwrap();
    // As left by a run that was killed, until whoever has the lock now has noted itself.
    let before = std::process::id().wrapping_add(1);
    std::fs::write(&note, format!("{before}\n")).unwrap();
    let (heard, second) = waiter(&path);
    assert_eq!(heard.recv_timeout(SOON), Ok(Some(Some(before))));
    write_note(&note);
    assert_eq!(heard.recv_timeout(SOON), Ok(Some(Some(std::process::id()))));
    // A note that went is nobody else's.
    std::fs::remove_file(&note).unwrap();
    assert!(heard.recv_timeout(LOOK * 3).is_err());
    drop(first);
    assert_eq!(heard.recv_timeout(SOON), Ok(None));
    second.join().unwrap();
    let _ = std::fs::remove_file(&path);
}

/// Whatever is where the note goes, the lock is had, and waited for, without it.
#[test]
fn a_note_that_cant_be_read_or_written_stops_nobody() {
    let path = lock_named("unreadable");
    let note = note_beside(&path);
    for junk in ["", "12", "twelve\n", "-3\n", "99999999999\n", "7\n8\n", "1234567890123456789012345\n"] {
        std::fs::write(&note, junk).unwrap();
        assert_eq!(noted(&note), None, "{junk:?}");
    }
    // One left by a killed run is no reason to wait, and is replaced.
    std::fs::write(&note, "4242\n").unwrap();
    let held = hold(&path, true, |_| panic!("waited for a note")).unwrap();
    assert_eq!(noted(&note), Some(std::process::id()));
    drop(held);
    // A folder there: no note can be written.
    std::fs::create_dir(&note).unwrap();
    let first = hold(&path, true, |_| panic!("waited for a folder")).unwrap();
    assert!(first.is_some());
    let (heard, second) = waiter(&path);
    assert_eq!(heard.recv_timeout(SOON), Ok(Some(None)), "waits, for somebody it can't name");
    drop(first);
    assert_eq!(heard.recv_timeout(SOON), Ok(None));
    second.join().unwrap();
    let _ = std::fs::remove_dir(&note);
    let _ = std::fs::remove_file(&path);
}

/// A named pipe where the lock goes, which opening would wait on for good, is an error at once.
#[cfg(unix)]
#[test]
fn a_pipe_in_the_locks_place_holds_nobody_up() {
    let path = lock_named("pipe");
    assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
    let (said, heard) = mpsc::channel();
    let at = path.clone();
    std::thread::spawn(move || said.send(hold(&at, true, |_| {}).is_err()));
    assert_eq!(heard.recv_timeout(SOON), Ok(true));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn what_turns_the_waiting_off() {
    for on in ["1", "true", " yes "] {
        assert!(no_wait(Some(on)), "{on:?}");
    }
    for off in [None, Some(""), Some(" "), Some("0")] {
        assert!(!no_wait(off), "{off:?}");
    }
}

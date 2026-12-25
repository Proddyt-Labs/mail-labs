// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::mailbox_lock::{Taken, beside, lock, lock_path, share};

#[test]
fn a_held_mailbox_is_taken_until_the_lock_is_dropped() {
    let dir = std::env::temp_dir().join(format!("mailcraft-lock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mailbox = dir.join("m.mailcraft");
    let held = lock(&mailbox).unwrap();
    assert!(held.is_some());
    assert_eq!(lock(&mailbox).unwrap_err(), Taken);
    drop(held);
    assert!(lock(&mailbox).unwrap().is_some(), "let go of with the file");
    assert_eq!(beside(&mailbox, "lock"), dir.join("m.mailcraft.lock"));
    #[cfg(unix)]
    {
        // Two names of one mailbox share one lock.
        let alias = dir.join("alias.mailcraft");
        std::fs::write(&mailbox, b"").unwrap();
        std::os::unix::fs::symlink(&mailbox, &alias).unwrap();
        let held = lock(&mailbox).unwrap();
        assert_eq!(lock(&alias).unwrap_err(), Taken);
        drop(held);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn work_beside_a_mailbox_shares_the_lock_this_program_has_and_no_others() {
    let dir = std::env::temp_dir().join(format!("mailcraft-lock-share-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mailbox = dir.join("m.mailcraft");
    // Held here: shared, and held for as long as either is.
    let held = lock(&mailbox).unwrap();
    let shared = share(&mailbox).unwrap();
    assert!(shared.is_some());
    drop(held);
    assert_eq!(lock(&mailbox).unwrap_err(), Taken);
    drop(shared);
    // Taken for that work alone: who opens the mailbox meanwhile gets it, once.
    let lent = share(&mailbox).unwrap();
    let held = lock(&mailbox).unwrap();
    assert!(held.is_some());
    assert_eq!(lock(&mailbox).unwrap_err(), Taken);
    drop((lent, held));
    // Another program's.
    let other = std::fs::OpenOptions::new().write(true).open(lock_path(&mailbox)).unwrap();
    other.try_lock().unwrap();
    assert_eq!(share(&mailbox).unwrap_err(), Taken);
    drop(other);
    assert!(share(&mailbox).unwrap().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

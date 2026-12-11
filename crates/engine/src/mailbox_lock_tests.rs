// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::mailbox_lock::{Taken, beside, lock};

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

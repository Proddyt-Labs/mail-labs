// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox file in an older format, opened from a folder someone else can write, is kept as it
//! was before its first save in this format (`<file>.before-<version>`). Where no second name can
//! be made for the file, a copy is written at `<file>.before-<version>.part`; a link left there to
//! a file of the owner's elsewhere is never written through, and the copy is the owner's alone.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use mailcraft_engine::io::{INDEX_MAGIC, OpenProgress};
use mailcraft_engine::test_support::without_second_names;
use mailcraft_engine::{store, store_before};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("before-part-link-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// An empty mailbox saved at `file`, its format number set one below this version's (the records'
/// checksums don't cover it), with `mode`. Its bytes.
fn older_mailbox(file: &Path, mode: u32) -> Vec<u8> {
    store::save(file, &mailcraft_model::Mailbox::default()).unwrap();
    let mut bytes = fs::read(file).unwrap();
    let at = INDEX_MAGIC.len();
    bytes[at..at + 4].copy_from_slice(&(store::INDEX_VERSION - 1).to_le_bytes());
    fs::write(file, &bytes).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    assert_eq!(store_before::format_on_disk(file).unwrap(), Some(store::INDEX_VERSION - 1));
    bytes
}

/// A file of the owner's outside the mailbox's folder.
fn owners_file(root: &Path) -> PathBuf {
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let file = home.join("notes.txt");
    fs::write(&file, b"the owner's own file").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    file
}

#[test]
fn opening_an_older_mailbox_never_writes_through_a_link_left_at_the_copys_name() {
    let root = scratch("attack");
    let victim = owners_file(&root);
    let shared = root.join("shared");
    fs::create_dir_all(&shared).unwrap();
    let file = shared.join("x.mailcraft");
    // The author's file is open to everyone.
    let old = older_mailbox(&file, 0o666);
    std::os::unix::fs::symlink(&victim, shared.join(format!("x.mailcraft.before-{VERSION}.part"))).unwrap();

    // The window opens it, and saves it in this format at once. No second name is to be had for the
    // file: its author used them all up (65 000 on ext4), it isn't the owner's to link
    // (`fs.protected_hardlinks`), or the file system has none.
    without_second_names(|| store::open_for_window(&file, &OpenProgress::default())).unwrap();

    assert_eq!(fs::read(&victim).unwrap(), b"the owner's own file", "the owner's file is as it was");
    assert_eq!(fs::metadata(&victim).unwrap().permissions().mode() & 0o777, 0o600, "and its mode too");
    let kept = shared.join(format!("x.mailcraft.before-{VERSION}"));
    let meta = fs::symlink_metadata(&kept).unwrap();
    assert!(meta.is_file(), "the kept copy is a file of its own, not the link");
    assert_eq!(meta.permissions().mode() & 0o777, 0o600, "the copy is the owner's alone");
    assert_eq!(fs::read(&kept).unwrap(), old, "the copy holds the file as it was");
    assert_eq!(store_before::format_on_disk(&file).unwrap(), Some(store::INDEX_VERSION));
    // Going back puts it in the mailbox file's place.
    assert!(store_before::put_back(&file, VERSION).unwrap());
    assert_eq!(fs::read(&file).unwrap(), old);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn with_a_second_name_to_be_had_the_link_left_at_the_copys_name_is_never_opened() {
    let root = scratch("control");
    let victim = owners_file(&root);
    let shared = root.join("shared");
    fs::create_dir_all(&shared).unwrap();
    let file = shared.join("x.mailcraft");
    let old = older_mailbox(&file, 0o600);
    std::os::unix::fs::symlink(&victim, shared.join(format!("x.mailcraft.before-{VERSION}.part"))).unwrap();
    store::open_for_window(&file, &OpenProgress::default()).unwrap();
    assert_eq!(fs::read(&victim).unwrap(), b"the owner's own file");
    assert_eq!(fs::read(shared.join(format!("x.mailcraft.before-{VERSION}"))).unwrap(), old);
    let _ = fs::remove_dir_all(&root);
}

/// A link at the name the file is kept under isn't the file as it was: it goes, whatever it leads
/// to stays, and the file is kept, by a second name or by a copy.
#[test]
fn a_link_left_at_the_kept_files_name_is_replaced_by_the_file_as_it_was() {
    for second_names in [true, false] {
        let root = scratch(&format!("kept-{second_names}"));
        let victim = owners_file(&root);
        let shared = root.join("shared");
        fs::create_dir_all(&shared).unwrap();
        for target in [victim.clone(), root.join("home").join("not-there")] {
            let file = shared.join("x.mailcraft");
            let old = older_mailbox(&file, 0o600);
            let kept = shared.join(format!("x.mailcraft.before-{VERSION}"));
            let _ = fs::remove_file(&kept);
            std::os::unix::fs::symlink(&target, &kept).unwrap();
            let open = || store::open_for_window(&file, &OpenProgress::default()).map(|_| ());
            if second_names { open() } else { without_second_names(open) }.unwrap();
            assert!(fs::symlink_metadata(&kept).unwrap().is_file());
            assert_eq!(fs::read(&kept).unwrap(), old);
            assert_eq!(store_before::format_on_disk(&file).unwrap(), Some(store::INDEX_VERSION));
            assert_eq!(fs::read(&victim).unwrap(), b"the owner's own file");
            assert_eq!(fs::read_dir(root.join("home")).unwrap().count(), 1, "nothing was made where the link leads");
        }
        let _ = fs::remove_dir_all(&root);
    }
}

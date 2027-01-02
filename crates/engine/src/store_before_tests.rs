// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy kept before a newer format, where no second name can be made for the mailbox file:
//! written at `<file>.before-<version>.part`, which someone who can write the mailbox's folder
//! may have left as a link to a file of the owner's elsewhere. Nothing is written through it.

use std::fs;
use std::path::PathBuf;

use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mailcraft-before-part-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// An index file of format 3.
fn format_3() -> Vec<u8> {
    let mut index = INDEX_MAGIC.to_vec();
    index.extend_from_slice(&3u32.to_le_bytes());
    index.extend_from_slice(&[0; 4]);
    index
}

#[test]
fn the_copy_is_made_and_named_as_kept() {
    let dir = scratch("plain");
    let path = dir.join("m.mailcraft");
    fs::write(&path, format_3()).unwrap();
    let (part, kept) = (dir.join("m.mailcraft.before-0.6.0.part"), dir.join("m.mailcraft.before-0.6.0"));
    copy(&path, &part, &kept).unwrap();
    assert_eq!(fs::read(&kept).unwrap(), format_3());
    assert!(fs::symlink_metadata(&kept).unwrap().is_file());
    assert!(fs::symlink_metadata(&part).is_err(), "nothing left at the copy's name");
    assert_eq!(fs::read(&path).unwrap(), format_3(), "the mailbox file is as it was");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_link_left_at_the_copys_name_is_never_written_through_and_the_copy_is_the_owners_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = scratch("link");
    let shared = dir.join("shared");
    let home = dir.join("home");
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir_all(&home).unwrap();
    // A file of the owner's outside the mailbox's folder.
    let victim = home.join("notes.txt");
    fs::write(&victim, b"the owner's own file").unwrap();
    fs::set_permissions(&victim, fs::Permissions::from_mode(0o600)).unwrap();
    // The author's mailbox, open to everyone, and the link left beside it.
    let path = shared.join("x.mailcraft");
    fs::write(&path, format_3()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    let (part, kept) = (shared.join("x.mailcraft.before-0.6.0.part"), shared.join("x.mailcraft.before-0.6.0"));
    std::os::unix::fs::symlink(&victim, &part).unwrap();

    copy(&path, &part, &kept).unwrap();

    assert_eq!(fs::read(&victim).unwrap(), b"the owner's own file");
    assert_eq!(fs::metadata(&victim).unwrap().permissions().mode() & 0o777, 0o600);
    let meta = fs::symlink_metadata(&kept).unwrap();
    assert!(meta.is_file(), "the kept copy is a file of its own, not the link");
    assert_eq!(meta.permissions().mode() & 0o777, 0o600, "the copy takes no mode from the author's file");
    assert_eq!(fs::read(&kept).unwrap(), format_3());
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_second_name_for_a_file_elsewhere_left_at_the_copys_name_is_not_written_into() {
    let dir = scratch("hard");
    let victim = dir.join("notes.txt");
    fs::write(&victim, b"the owner's own file").unwrap();
    let path = dir.join("x.mailcraft");
    fs::write(&path, format_3()).unwrap();
    let (part, kept) = (dir.join("x.mailcraft.before-0.6.0.part"), dir.join("x.mailcraft.before-0.6.0"));
    fs::hard_link(&victim, &part).unwrap();
    copy(&path, &part, &kept).unwrap();
    assert_eq!(fs::read(&victim).unwrap(), b"the owner's own file");
    assert_eq!(fs::read(&kept).unwrap(), format_3());
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_link_left_at_the_copys_name_to_a_file_that_is_not_there_makes_nothing_there() {
    let dir = scratch("dangling");
    let shared = dir.join("shared");
    fs::create_dir_all(&shared).unwrap();
    let target = dir.join("made-by-the-link");
    let path = shared.join("x.mailcraft");
    fs::write(&path, format_3()).unwrap();
    let (part, kept) = (shared.join("x.mailcraft.before-0.6.0.part"), shared.join("x.mailcraft.before-0.6.0"));
    std::os::unix::fs::symlink(&target, &part).unwrap();
    copy(&path, &part, &kept).unwrap();
    assert!(fs::symlink_metadata(&target).is_err(), "no file was made where the link points");
    assert_eq!(fs::read(&kept).unwrap(), format_3());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_copy_that_fails_leaves_nothing_at_its_name_and_no_kept_file() {
    let dir = scratch("fails");
    let path = dir.join("m.mailcraft");
    fs::write(&path, format_3()).unwrap();
    let part = dir.join("m.mailcraft.before-0.6.0.part");
    // Renamed into a folder that isn't there: the rename fails after the copy is written.
    let kept = dir.join("missing").join("m.mailcraft.before-0.6.0");
    assert!(copy(&path, &part, &kept).is_err());
    assert!(fs::symlink_metadata(&part).is_err());
    assert!(fs::symlink_metadata(&kept).is_err());
    let _ = fs::remove_dir_all(&dir);
}

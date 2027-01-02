// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A file MailCraft always makes new, opened as itself, and whose it is ([`regular_file_itself`],
//! [`is_this_users_alone`]).

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::io::{ReadError, is_this_users_alone, regular_file, regular_file_itself};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mailcraft-itself-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_private(path: &Path) {
    std::fs::write(path, "{}").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn a_link_or_a_second_name_is_not_the_file_itself() {
    let dir = folder("links");
    let file = dir.join("file");
    write_private(&file);
    assert!(is_this_users_alone(&regular_file_itself(&file).unwrap()).unwrap());
    let link = dir.join("link");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(matches!(regular_file_itself(&link), Err(ReadError::NotAFile)));
    // Links are followed where a file is named by its user.
    assert!(regular_file(&link).is_ok());
    let second = dir.join("second");
    std::fs::hard_link(&file, &second).unwrap();
    assert!(matches!(regular_file_itself(&second), Err(ReadError::NotAFile)));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// On a volume that ignores ownership macOS says of every file that it is whoever's looks at it.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "makes and mounts a disk image"]
fn a_volume_that_ignores_ownership_says_nothing_of_whose_a_file_is() {
    let dir = folder("volume");
    let (image, volume) = (dir.join("image.dmg"), dir.join("volume"));
    std::fs::create_dir(&volume).unwrap();
    let hdiutil = |args: &[&str]| assert!(std::process::Command::new("hdiutil").args(args).status().unwrap().success(), "{args:?}");
    let (image, at) = (image.to_str().unwrap(), volume.to_str().unwrap());
    hdiutil(&["create", "-size", "10m", "-fs", "HFS+", "-volname", "mailcraft-test", image]);
    let alone = ["off", "on"].map(|owners| {
        hdiutil(&["attach", "-nobrowse", "-owners", owners, "-mountpoint", at, image]);
        let file = volume.join("file");
        write_private(&file);
        let alone = regular_file_itself(&file).map(|file| is_this_users_alone(&file).unwrap());
        let _ = std::fs::remove_file(&file);
        hdiutil(&["detach", "-force", at]);
        alone.unwrap()
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(alone, [false, true], "ownership ignored, ownership kept");
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cache of downloaded pictures with something else in its folder's place.

use super::*;

#[test]
fn pictures_are_only_kept_in_and_removed_from_the_caches_own_folder() {
    let dir = std::env::temp_dir().join(format!("mailcraft-pictures-linked-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (own, elsewhere) = (dir.join(FOLDER), dir.join("elsewhere"));
    let old = SystemTime::now() - std::time::Duration::from_secs(400 * 24 * 60 * 60);
    fs::create_dir_all(elsewhere.join("aa")).unwrap();
    let theirs = [elsewhere.join("aa").join("a".repeat(64)), elsewhere.join("index"), elsewhere.join("index.part")];
    for file in &theirs {
        fs::write(file, b"theirs").unwrap();
        fs::OpenOptions::new().write(true).open(file).unwrap().set_modified(old).unwrap();
    }
    std::os::unix::fs::symlink(&elsewhere, &own).unwrap();
    let cache = Cache::at(own.clone());
    let png = b"\x89PNG\r\n\x1a\nabc".to_vec();
    let _ = cache.put("https://example.org/a.png", &png);
    cache.tidy();
    assert!(cache.clear().is_err(), "said: it wasn't cleared");
    assert!(theirs.iter().all(|file| fs::read(file).unwrap() == b"theirs"));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 3, "nothing was written there");
    // With its own folder back, all goes on.
    fs::remove_file(&own).unwrap();
    assert!(cache.put("https://example.org/a.png", &png));
    cache.clear().unwrap();
    assert!(!own.exists());
    let _ = fs::remove_dir_all(&dir);
}

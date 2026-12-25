// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! With keeping pictures turned off (#1346), the host reads and writes no picture cache, even for
//! a download that took the cache before it was turned off.

use std::sync::atomic::Ordering;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000000000000000";

fn folder(name: &str) -> (std::path::PathBuf, Arc<Cache>) {
    let dir = std::env::temp_dir().join(format!("mailcraft-memonly-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = Cache::at(dir.join(FOLDER));
    (dir, cache)
}

#[test]
fn a_write_after_turning_keeping_off_is_skipped() {
    let (dir, cache) = folder("put");
    let switch = cache.memory_only_switch();
    // The handle was taken while keeping was on; the owner then turns it off.
    switch.store(true, Ordering::SeqCst);
    assert!(!cache.put("https://img.example/a.png", PNG));
    assert!(cache.get("https://img.example/a.png").is_none());
    cache.flush();
    assert!(!dir.exists());
    // On again: kept as ever.
    switch.store(false, Ordering::SeqCst);
    assert!(cache.put("https://img.example/a.png", PNG));
    assert!(cache.get("https://img.example/a.png").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sender_image_that_arrives_after_turning_keeping_off_is_not_kept() {
    let (dir, cache) = folder("sender");
    let switch = cache.memory_only_switch();
    let alive = Arc::new(());
    let fetch = |_: &str| {
        switch.store(true, Ordering::SeqCst);
        Ok::<_, String>(PNG.to_vec())
    };
    let got = crate::sender_images::look_up("ada@example.org", Some(&cache), &Arc::downgrade(&alive), fetch);
    assert_eq!(got.as_deref(), Ok(PNG));
    cache.flush();
    assert!(!dir.exists());
}

#[test]
fn an_index_write_pending_when_keeping_is_turned_off_waits_for_it_to_come_on() {
    let (dir, cache) = folder("index");
    let switch = cache.memory_only_switch();
    assert!(cache.put("https://img.example/a.png", PNG));
    // Keeping off first, so no writer (the delayed one included) can write from here on; then
    // a known pending index: none on disk, and something to write.
    switch.store(true, Ordering::SeqCst);
    let index = dir.join(FOLDER).join("index");
    let _ = std::fs::remove_file(&index);
    cache.lock().dirty = true;
    cache.flush();
    assert!(!index.exists(), "no index written while keeping is off");
    switch.store(false, Ordering::SeqCst);
    cache.flush();
    assert!(index.exists(), "the pending index is written once keeping is on");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A picture of an opened Encrypted message (#2413) is downloaded in memory only, whatever the
/// switch says: the cache is neither looked in nor written to, and no folder or index appears.
#[test]
fn a_picture_not_to_be_kept_leaves_no_trace_on_disk() {
    let (dir, cache) = folder("decrypted");
    let fetch = |_: &str| Ok::<_, String>(PNG.to_vec());
    assert_eq!(picture_with("https://img.example/secret.png", Some(&cache), false, fetch).as_deref(), Ok(PNG));
    cache.flush();
    assert!(!dir.exists(), "pictures.cache was written for a picture not to be kept");
    // One kept before for another message is not read either: the server is asked again.
    assert!(cache.put("https://img.example/a.png", PNG));
    let asked = std::cell::Cell::new(false);
    let fetch = |_: &str| {
        asked.set(true);
        Ok::<_, String>(PNG.to_vec())
    };
    assert!(picture_with("https://img.example/a.png", Some(&cache), false, fetch).is_ok());
    assert!(asked.get(), "the cache was read for a picture not to be kept");
    // An ordinary message's is kept as ever.
    assert!(picture_with("https://img.example/b.png", Some(&cache), true, |_: &str| Ok::<_, String>(PNG.to_vec())).is_ok());
    assert!(cache.get("https://img.example/b.png").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The window offers a picture without encryption when it reads these words, and only then.
#[test]
fn the_window_knows_the_words_for_a_server_without_https() {
    assert_eq!(mailcraft_net::pictures::PictureError::NoHttps.to_string(), mailcraft_ui_egui::reading::NO_HTTPS);
}

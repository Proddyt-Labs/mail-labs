// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The places by themselves; what a run does with its own is in `ews_many_downloads_tests.rs`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::*;

#[test]
fn a_place_is_given_back_however_its_run_ends() {
    let places = Places::of(1);
    drop(places.wait(&|| false).unwrap());
    assert_eq!(places.counts(), (0, 0, 1));
    // A run that breaks down in the middle gives it back too, and the next one has it.
    let its = places.clone();
    let broken = std::thread::spawn(move || {
        let _place = its.wait(&|| false).unwrap();
        panic!("a run that breaks down");
    });
    assert!(broken.join().is_err());
    let place = places.wait(&|| false).unwrap();
    assert_eq!(places.counts(), (1, 0, 1));
    drop(place);
    assert_eq!(places.counts(), (0, 0, 1));
}

#[test]
fn a_wait_for_a_place_ends_when_its_run_is_called_off() {
    let places = Places::of(1);
    let held = places.wait(&|| false).unwrap();
    let off = Arc::new(AtomicBool::new(false));
    let (its, stop) = (places.clone(), off.clone());
    let waits = std::thread::spawn(move || its.wait(&|| stop.load(Ordering::Relaxed)).is_none());
    let began = Instant::now();
    while places.counts().1 == 0 && !waits.is_finished() && began.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(places.counts(), (1, 1, 1), "it waits");
    off.store(true, Ordering::Relaxed);
    assert!(waits.join().unwrap(), "it has none");
    assert_eq!(places.counts(), (1, 0, 1), "and the one taken is still its owner's");
    // One called off before it asks gets none either, though there is one.
    drop(held);
    assert!(places.wait(&|| true).is_none());
    assert_eq!(places.counts(), (0, 0, 1));
}

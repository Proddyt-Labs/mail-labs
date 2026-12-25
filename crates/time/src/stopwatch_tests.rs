// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::stopwatch::{Stopwatch, browser_period_elapsed};
use std::time::Duration;

#[test]
fn a_stopwatch_counts_up_from_zero() {
    let watch = Stopwatch::start();
    let first = watch.so_far();
    assert!(first < Duration::from_secs(60), "{first:?}");
    std::thread::sleep(Duration::from_millis(5));
    let later = watch.so_far();
    assert!(later >= first && later >= Duration::from_millis(5), "{first:?} then {later:?}");
}

#[test]
fn a_browser_period_starts_again_after_the_clock_goes_back() {
    let period = Duration::from_secs(1);
    let started = 10_000.0;
    assert!(!browser_period_elapsed(started, 10_999.0, period));
    assert!(browser_period_elapsed(started, 11_000.0, period));

    let clock_reset = 5_000.0;
    assert!(browser_period_elapsed(started, clock_reset, period));
    assert!(!browser_period_elapsed(clock_reset, 5_999.0, period));
    assert!(browser_period_elapsed(clock_reset, 6_000.0, period));
}

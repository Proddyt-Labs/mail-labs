// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The least size of a window of the system, held to the screen it is on (#287).

use egui::vec2;

use super::{MIN_SIZE, held_to_screen};
use crate::window_places::monitor;

#[test]
fn a_least_size_is_held_to_the_smallest_screen() {
    let calendar = [616.0, 508.0];
    let held = |screens: &[[u32; 2]], scale: f64| {
        let monitors: Vec<_> = screens.iter().map(|s| monitor([0, 0], *s, scale, false)).collect();
        held_to_screen(calendar, &monitors, 1.0)
    };
    assert_eq!(held(&[[1920, 1080]], 1.0), vec2(616.0, 508.0));
    assert_eq!(held(&[[1024, 768]], 1.0), vec2(616.0, 508.0));
    // 1366x768 at 150 %: 512 points high, less the title bar and taskbar.
    assert_eq!(held(&[[1366, 768]], 1.5).y, 432.0);
    assert_eq!(held(&[[1920, 1080], [1366, 768]], 1.5).y, 432.0);
    // Never under the least of any window; none listed: as asked.
    assert_eq!(held(&[[640, 480]], 2.0), vec2(MIN_SIZE[0], MIN_SIZE[1]));
    assert_eq!(held(&[], 1.0), vec2(616.0, 508.0));
}

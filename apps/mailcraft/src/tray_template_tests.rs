// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The menu bar template artwork is monochrome, visible, and the unread dot is a clean corner change.

use super::*;

fn alpha_at(icon: &egui::IconData, x: u32, y: u32) -> u8 {
    let index = (y as usize * icon.width as usize + x as usize) * 4 + 3;
    icon.rgba.get(index).copied().unwrap_or(0)
}

fn pixels(icon: &egui::IconData) -> impl Iterator<Item = (u32, u32, [u8; 4])> + '_ {
    icon.rgba.as_chunks::<4>().0.iter().enumerate().map(|(i, p)| ((i % SIDE as usize) as u32, (i / SIDE as usize) as u32, *p))
}

#[test]
fn both_icons_are_square_and_black_with_alpha_only() {
    for icon in template_icons() {
        assert_eq!((icon.width, icon.height), (SIDE, SIDE));
        assert_eq!(icon.rgba.len(), (SIDE * SIDE * 4) as usize);
        assert!(pixels(&icon).all(|(_, _, p)| p[..3] == [0, 0, 0]), "a template image must carry its artwork in alpha only");
    }
}

#[test]
fn the_glyph_is_visible_but_leaves_most_of_the_icon_clear() {
    let [plain, _] = template_icons();
    let solid = pixels(&plain).filter(|(_, _, p)| p[3] == 255).count();
    let partial = pixels(&plain).filter(|(_, _, p)| p[3] > 0 && p[3] < 255).count();
    let clear = pixels(&plain).filter(|(_, _, p)| p[3] == 0).count();
    assert!(solid > 60, "solid pixels: {solid}");
    assert!(partial > 20, "anti-aliased edge pixels: {partial}");
    assert!(clear > plain.rgba.len() / 4 / 2, "clear pixels: {clear}");
}

#[test]
fn unread_differs_only_around_the_top_right_dot_and_has_a_clear_ring() {
    let [plain, badged] = template_icons();
    assert_ne!(plain.rgba, badged.rgba);
    for ((x, y, before), (_, _, after)) in pixels(&plain).zip(pixels(&badged)) {
        if before != after {
            let distance = (x as f32 + 0.5 - DOT_CENTER.0).hypot(y as f32 + 0.5 - DOT_CENTER.1);
            assert!(distance <= GAP_RADIUS + 1.0, "pixel {x},{y} changed outside the dot's corner");
        }
    }
    let (cx, cy) = (DOT_CENTER.0 as u32, DOT_CENTER.1 as u32);
    assert_eq!(alpha_at(&badged, cx, cy), 255, "the dot is solid");
    let ring = |icon: &egui::IconData| {
        pixels(icon)
            .filter(|(x, y, _)| {
                let d = (*x as f32 + 0.5 - DOT_CENTER.0).hypot(*y as f32 + 0.5 - DOT_CENTER.1);
                d > DOT_RADIUS + 1.5 && d < GAP_RADIUS - 0.5
            })
            .map(|(_, _, p)| p[3])
            .collect::<Vec<_>>()
    };
    assert!(ring(&plain).iter().any(|a| *a > 0), "the glyph passes through the dot's corner, so the ring has something to cut");
    assert!(ring(&badged).iter().all(|a| *a == 0), "the ring around the dot is transparent");
}

#[test]
fn alpha_stays_in_range_far_from_the_glyph() {
    for badged in [false, true] {
        for p in [(-1e30, 1e30), (f32::MIN, f32::MAX), (0.0, 0.0), (-36.0, 72.0)] {
            let alpha = pixel_alpha(p, badged);
            assert!((0.0..=1.0).contains(&alpha), "{p:?}: {alpha}");
        }
    }
}

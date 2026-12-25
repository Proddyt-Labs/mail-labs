// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A rendered page fits the largest texture the graphics card takes.

use super::*;

#[test]
fn a_page_larger_than_the_card_takes_is_scaled_down() {
    // A Raspberry Pi 5 on OpenGL takes 4096-pixel textures at most, and older chips 2048 (#2069).
    let page = egui::ColorImage::filled([2400, 3072], egui::Color32::WHITE);
    let fitted = fit_texture(page, 2048);
    assert_eq!(fitted.size, [1600, 2048]);
    assert_eq!(fitted.pixels.first(), Some(&egui::Color32::WHITE));
}

#[test]
fn a_page_that_fits_is_unchanged() {
    let page = egui::ColorImage::filled([2400, 3072], egui::Color32::WHITE);
    assert_eq!(fit_texture(page.clone(), 8192), page);
    assert_eq!(fit_texture(page.clone(), 3072), page);
    // Nothing is ever asked to be less than one pixel.
    assert_eq!(fit_texture(page, 0).size, [1, 1]);
}

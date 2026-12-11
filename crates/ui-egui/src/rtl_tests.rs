// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The right-to-left helpers (#1683) never hand egui a NaN or negative size, whatever the width
//! they are given: unbounded (a horizontal scroll area) or none at all.

use egui::{Context, Layout, RawInput, Ui};

use crate::i18n::{Lang, RestoreLanguage};
use crate::rtl;

/// Runs every helper in `ui`, which may be of any width. (The bare layouts, `row_layout` and the two
/// edge layouts, are egui's own: right to left over an infinite width is a NaN there, so a caller
/// gives them a finite one.)
fn every_helper(ui: &mut Ui) {
    rtl::row(ui, |ui| ui.label("a"));
    rtl::column(ui, |ui| ui.label("a"));
    rtl::body(ui, |ui| ui.label("a"));
    rtl::line(ui, |ui| ui.label("a"));
    rtl::centered(ui, |ui| ui.label("a"));
    rtl::line_wrapped(ui, |ui| ui.label("a"));
    ui.with_layout(rtl::column_layout(), |ui| ui.label("a"));
    ui.with_layout(Layout::top_down(egui::Align::Max), |ui| rtl::line(ui, |ui| ui.label("a")));
}

fn frame(ctx: &Context, add: impl FnMut(&mut Ui)) {
    let mut add = add;
    let mut out = ctx.run_ui(RawInput::default(), |ui| add(ui));
    out.textures_delta.clear();
}

#[test]
fn the_helpers_survive_an_unbounded_or_empty_width() {
    let _language = RestoreLanguage::hold();
    for lang in [Lang::Hebrew, Lang::English] {
        crate::i18n::set_current(lang);
        let ctx = Context::default();
        // A horizontal scroll area: the width left is infinite.
        frame(&ctx, |ui| {
            egui::ScrollArea::horizontal().show(ui, every_helper);
        });
        // An infinite width laid out directly, and one with none left.
        frame(&ctx, |ui| {
            ui.set_max_width(f32::INFINITY);
            every_helper(ui);
        });
        frame(&ctx, |ui| {
            ui.set_max_size(egui::vec2(0.0, 0.0));
            every_helper(ui);
        });
    }
}

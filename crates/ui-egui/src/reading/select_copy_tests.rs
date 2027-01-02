// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a copy has of a header field that shows only part of its text (#3071), by where the
//! selection in it starts and ends.

use std::sync::Arc;

use super::{HeaderField, Surface};

const SHOWN: &str = "Cc: Ada; Bo…; and 2 more";
const WHOLE: &str = "Cc: Ada; Bob; Cy; and 2 more";
/// Where the "…" is.
const CUT: usize = 11;

fn written(part: std::ops::Range<usize>) -> String {
    written_of(SHOWN, WHOLE, CUT, part)
}

fn written_of(shown: &str, whole: &str, cut: usize, part: std::ops::Range<usize>) -> String {
    let ctx = egui::Context::default();
    let mut galley = None;
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        galley = Some(ui.painter().layout_no_wrap(shown.to_string(), egui::FontId::default(), egui::Color32::WHITE));
    });
    // Nothing is painted here.
    frame.textures_delta.clear();
    let field = HeaderField { galley: galley.expect("laid out"), written: None, join: "\n", whole: Some((Arc::new(whole.to_string()), cut)) };
    let mut out = String::new();
    [field].write(&mut out, 0, part, true);
    out
}

#[test]
fn a_selection_to_the_end_from_what_both_have_takes_the_whole_text_from_there() {
    let end = SHOWN.chars().count();
    assert_eq!(written(0..end), WHOLE);
    assert_eq!(written(4..end), "Ada; Bob; Cy; and 2 more");
    assert_eq!(written(CUT - 1..end), "ob; Cy; and 2 more");
}

#[test]
fn a_selection_from_the_cut_on_or_short_of_the_end_takes_what_is_shown() {
    let end = SHOWN.chars().count();
    assert_eq!(written(CUT..end), "…; and 2 more");
    assert_eq!(written(CUT + 3..end), "and 2 more");
    assert_eq!(written(4..end - 1), "Ada; Bo…; and 2 mor");
}

#[test]
fn a_name_that_goes_on_like_the_end_of_the_line_is_not_taken_for_it() {
    // (The first name is cut just before a "…" of its own.)
    let (shown, whole) = ("Cc: Bo…; and 2 more", "Cc: Bo…; and 2 moreZ; Cy; and 2 more");
    let end = shown.chars().count();
    assert_eq!(written_of(shown, whole, 6, end - 4..end), "more");
    assert_eq!(written_of(shown, whole, 6, 6..end), "…; and 2 more");
    assert_eq!(written_of(shown, whole, 6, 5..end), "o…; and 2 moreZ; Cy; and 2 more");
}

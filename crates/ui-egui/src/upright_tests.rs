// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2909: a number or a Latin word in a run written from the right is handed to egui turned round,
//! so that it is drawn in its order, and only where egui would draw it mirrored. The text is made
//! up. egui's own fonts have no Arabic letters, so an Arabic letter is drawn as a box in the first
//! font, in one run with the digits around it: as with a font that has both (Segoe UI), the run
//! is shaped from the right.

use egui::epaint::text::{FontDefinitions, Fonts, TextOptions};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};

use crate::upright::{Written, job, text};

fn fonts() -> Fonts {
    Fonts::new(TextOptions::default(), FontDefinitions::default())
}

fn format() -> TextFormat {
    TextFormat { font_id: FontId::proportional(14.0), color: Color32::WHITE, ..Default::default() }
}

/// The characters of `job` in the order egui draws them, left to right (the glyphs that take room).
fn drawn(fonts: &mut Fonts, job: LayoutJob) -> String {
    let galley = fonts.with_pixels_per_point(1.0).layout_job(job);
    let glyphs = galley.rows.iter().flat_map(|row| row.row.glyphs.iter());
    glyphs.filter(|g| g.advance_width > 0.0).map(|g| g.chr).collect()
}

fn one(text: &str) -> LayoutJob {
    LayoutJob::single_section(text.to_string(), format())
}

#[test]
fn a_year_in_arabic_is_drawn_in_its_order() {
    let mut fonts = fonts();
    let written = "فاتورة 2026";
    // As egui draws it by itself: the whole run from the right, the year mirrored.
    assert!(drawn(&mut fonts, one(written)).contains("6202"), "{}", drawn(&mut fonts, one(written)));
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one(written));
    assert_eq!(kept.as_ref().map(Written::text), Some(written), "a copy gives the text as it was written");
    let drawn = drawn(&mut fonts, shown);
    assert!(drawn.starts_with("2026"), "the year at the left and in its order: {drawn:?}");
}

#[test]
fn the_examples_of_the_report_come_out_the_right_way() {
    let mut fonts = fonts();
    for (written, parts) in [
        ("فاتورة شهر 11 لسنة 2026 بمبلغ 2,800 دولار بتاريخ 2026-12-16", &["11", "2026", "2,800", "2026-12-16"][..]),
        ("فاتورة 2026 - تعديل", &["2026"]),
        ("كشف 2026.pdf", &["2026", "pdf"]),
        ("مرحبا ACME Corp اليوم", &["ACME", "Corp"]),
    ] {
        let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one(written));
        assert_eq!(kept.as_ref().map(Written::text), Some(written));
        let drawn = drawn(&mut fonts, shown);
        for part in parts {
            assert!(drawn.contains(part), "{part:?} in {drawn:?}");
        }
        // The name of a file reads `pdf.2026` from the left, as in a browser: its parts in their
        // order, the line from the right.
        if written.ends_with(".pdf") {
            assert!(drawn.starts_with("pdf.2026"), "{drawn:?}");
        }
    }
}

#[test]
fn brackets_inside_a_latin_run_are_swapped_for_the_shaper_to_swap_back() {
    let mut fonts = fonts();
    let written = "شركة ACME (UK) Ltd";
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one(written));
    assert_eq!(kept.as_ref().map(Written::text), Some(written));
    // What is handed over is each word turned round with its brackets the other way about. Shaped
    // from the right, each bracket is drawn as its mirror (the glyph keeps the name of the bracket
    // written), so each word reads from the left: `ACME`, `(UK)`, `Ltd`, in the order of the line,
    // from the right (#483).
    assert!(shown.text.starts_with("شركة EMCA (KU) dtL"), "{:?}", shown.text);
    assert!(drawn(&mut fonts, shown).starts_with("Ltd )UK( ACME"));
}

#[test]
fn what_egui_already_draws_the_right_way_is_left_alone() {
    let mut fonts = fonts();
    // No text from the right: nothing to turn, and nothing is laid out to see.
    for written in ["Invoice 2026", "", "2,800"] {
        let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one(written));
        assert_eq!((shown.text.as_str(), kept), (written, None));
    }
    // A Latin line with an Arabic word in it is shaped from the left: its year is right already.
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one("Invoice فاتورة 2026"));
    assert_eq!((shown.text.as_str(), kept), ("Invoice فاتورة 2026", None));
    // A year in a section of its own is a run of its own, shaped from the left: with a font for
    // the digits and another for the letters, it is drawn the right way, and is not turned.
    let mut two = LayoutJob::default();
    two.append("فاتورة ", 0.0, format());
    two.append("2026", 0.0, TextFormat { color: Color32::RED, ..format() });
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), two);
    assert_eq!((shown.text.as_str(), kept), ("فاتورة 2026", None));
    assert!(drawn(&mut fonts, shown).ends_with("2026"));
}

#[test]
fn every_line_of_a_paragraph_and_every_section_is_looked_at() {
    let mut fonts = fonts();
    let mut written = LayoutJob::default();
    written.append("سنة 2026\nمبلغ ", 0.0, format());
    written.append("2,800 دولار", 0.0, TextFormat { italics: true, ..format() });
    let text = written.text.clone();
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), written);
    assert_eq!(kept.as_ref().map(Written::text), Some(text.as_str()));
    assert_eq!(shown.sections.len(), 2, "the sections stay as they were");
    let drawn = drawn(&mut fonts, shown);
    assert!(drawn.contains("2026") && drawn.contains("2,800"), "{drawn:?}");
}

#[test]
fn a_text_in_one_font_gives_the_text_to_hand_over() {
    let mut fonts = fonts();
    let (shown, written) = text(&mut fonts.with_pixels_per_point(1.0), "كشف 2026.pdf", FontId::proportional(12.0));
    assert_eq!(shown, "كشف 6202.fdp", "each run turned round in its place, the characters the same");
    assert_eq!(written.as_ref().map(Written::text), Some("كشف 2026.pdf"));
    assert_eq!(shown.chars().count(), "كشف 2026.pdf".chars().count());
}

#[test]
fn a_letter_keeps_its_marks_when_its_word_is_turned() {
    let mut fonts = fonts();
    let written = "مرحبا cafe\u{301} اليوم";
    let (shown, _) = job(&mut fonts.with_pixels_per_point(1.0), one(written));
    assert!(shown.text.contains("e\u{301}fac"), "{:?}", shown.text);
}

#[test]
fn a_copy_of_part_of_a_turned_number_gives_the_digits_highlighted() {
    let mut fonts = fonts();
    let written = "م 1234";
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one(written));
    assert_eq!(shown.text, "م 4321");
    let kept = kept.expect("the number is turned");
    // The `4` handed over (the 3rd character) is drawn where the written `4` is, at the number's
    // right end: a copy of it gives `4`, and of the two before it `34`, as written.
    assert_eq!(kept.part(2..3), "4");
    assert_eq!(kept.part(2..4), "34");
    assert_eq!(kept.part(0..6), written);
    assert_eq!(kept.part(4..99), "12", "a part past the end stops at it");
    assert_eq!(kept.stretches(2..4), vec![4..6], "the written `34`");
    assert_eq!(kept.stretches(0..2), vec![0..2], "what isn't turned is where it is");
    assert_eq!(kept.stretches(0..3), [0..2, 5..6], "`م ` and the `4` shown beside it, not the digits between");
    // A search finds `23` as written, at characters 3..5, and marks it where it is drawn: 3..5 of
    // `م 4321` too, the same two digits the other way about; `12` is marked over `21`.
    let (two_three, one_two) = (3..5, 2..4);
    assert_eq!(kept.shown(std::slice::from_ref(&two_three)), vec![3..5]);
    assert_eq!(kept.shown(std::slice::from_ref(&one_two)), vec![4..6]);
    assert_eq!(kept.shown(&[0..1, 2..6]), vec![0..1, 2..6]);
    let (from, to) = (5, 2);
    assert_eq!(kept.part(from..to), "", "a part that ends before it starts is nothing");
    // A letter keeps its mark when its word is turned, and a part with the letter has both.
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one("مرحبا cafe\u{301}"));
    let kept = kept.expect("the word is turned");
    let at = shown.text.chars().position(|c| c == 'e').expect("the e");
    assert_eq!(kept.part(at..at + 2), "e\u{301}");
}

#[test]
fn a_mirrored_number_is_turned_though_the_same_number_is_drawn_right_in_another_section() {
    let mut fonts = fonts();
    // The year in the first section is drawn mirrored (one run from the right); in the second,
    // a section of its own, it is drawn the right way. Each is looked at on its own.
    let mut two = LayoutJob::default();
    two.append("فاتورة 2026 ", 0.0, format());
    two.append("2026", 0.0, TextFormat { color: Color32::RED, ..format() });
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), two);
    assert_eq!(shown.text, "فاتورة 6202 2026");
    assert_eq!(kept.as_ref().map(Written::text), Some("فاتورة 2026 2026"));
}

#[test]
fn a_number_and_its_digits_the_other_way_round_in_one_line_are_both_turned() {
    let mut fonts = fonts();
    // `12` is drawn as `21` and `21` as `12`: the row has both. The line reads from the right
    // from its first letter on, so both were drawn mirrored.
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one("رقم 12 و 21"));
    assert_eq!(shown.text, "رقم 21 و 12");
    assert_eq!(kept.as_ref().map(Written::text), Some("رقم 12 و 21"));
    // A line that begins with a Latin word is shaped from the left: neither is turned.
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one("Ref 12 رقم 21"));
    assert_eq!((shown.text.as_str(), kept), ("Ref 12 رقم 21", None));
}

#[test]
fn a_latin_phrase_that_wraps_keeps_its_words_in_reading_order() {
    // A phrase turned whole would be wrapped in its turned order, its last words first. Each word
    // is turned on its own, so wherever the line wraps, each row reads from the right in the
    // phrase's order. (egui stacks the rows of a wrapped line that reads from the right from the
    // bottom up, with or without a Latin word in it: that stays with #483.)
    let mut fonts = fonts();
    let written = "يرجى الاطلاع Please find the attached invoice for this month شكرا";
    let mut narrow = one(written);
    narrow.wrap.max_width = 90.0;
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), narrow);
    assert_eq!(kept.as_ref().map(Written::text), Some(written));
    let galley = fonts.with_pixels_per_point(1.0).layout_job(shown);
    assert!(galley.rows.len() > 2, "it wraps");
    let mut read: Vec<String> = Vec::new();
    for row in galley.rows.iter().rev() {
        let drawn: String = row.row.glyphs.iter().filter(|g| g.advance_width > 0.0).map(|g| g.chr).collect();
        let latin = drawn.split_whitespace().rev().filter(|w| w.chars().all(|c| c.is_ascii_alphabetic()));
        read.extend(latin.map(str::to_string));
    }
    assert_eq!(read, ["Please", "find", "the", "attached", "invoice", "for", "this", "month"]);
}

#[test]
fn a_long_paragraph_of_numbers_is_read_once() {
    // Thousands of numbers in one paragraph: each line and each row is read once, not once for
    // each number (which took minutes at this length).
    let mut fonts = fonts();
    let written: String = (0..6_000).map(|n| format!("رقم {} ", 1_000 + n)).collect();
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), one(&written));
    assert_eq!(kept.as_ref().map(Written::text), Some(written.as_str()));
    assert!(shown.text.starts_with("رقم 0001 رقم 1001"), "{:?}", shown.text.get(..40));
}

#[test]
fn a_link_that_ends_inside_a_number_keeps_its_own_digits() {
    // A link is a section of its own, and a number is turned inside each section it is in: a link
    // that ends inside `1234` keeps `12` (drawn from `21`), so its underline and its click stay on
    // the digits it was written over, and `34` beyond it is turned on its own.
    let mut fonts = fonts();
    let mut two = LayoutJob::default();
    two.append("الطلب رقم 12", 0.0, TextFormat { color: Color32::LIGHT_BLUE, ..format() });
    two.append("34 جاهز", 0.0, format());
    let link = two.sections[0].byte_range.start.0..two.sections[0].byte_range.end.0;
    let rest = two.sections[1].byte_range.start.0..two.sections[1].byte_range.end.0;
    let (shown, kept) = job(&mut fonts.with_pixels_per_point(1.0), two);
    assert!(kept.is_some());
    assert_eq!(shown.text.get(link), Some("الطلب رقم 21"));
    assert_eq!(shown.text.get(rest), Some("43 جاهز"));
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #603: a paragraph's direction from its first strong letter, and the side it stands at. The
//! text is made up: Hebrew and Arabic words with Latin, digits and marks round them.

use super::{AlignFrom, Dir, MAX_LTR_RUNS, first_strong, has_right_to_left, ltr_runs, placed, rtl};
use crate::Align;

fn strong(text: &str) -> Option<Dir> {
    first_strong(text.chars())
}

#[test]
fn the_first_letter_that_has_a_direction_decides() {
    assert_eq!(strong("שלום, מה נשמע?"), Some(Dir::Rtl));
    assert_eq!(strong("مرحبا بالعالم"), Some(Dir::Rtl));
    assert_eq!(strong("ܫܠܡܐ"), Some(Dir::Rtl), "Syriac");
    assert_eq!(strong("ދިވެހި"), Some(Dir::Rtl), "Thaana");
    assert_eq!(strong("ߒߞߏ"), Some(Dir::Rtl), "N'Ko");
    assert_eq!(strong("Hello שלום"), Some(Dir::Ltr));
    assert_eq!(strong("Grüße"), Some(Dir::Ltr));
    assert_eq!(strong("Привет"), Some(Dir::Ltr));
    assert_eq!(strong("こんにちは"), Some(Dir::Ltr));
}

#[test]
fn digits_punctuation_and_marks_say_nothing() {
    assert_eq!(strong("123 שלום"), Some(Dir::Rtl));
    assert_eq!(strong("12:30 – Meeting"), Some(Dir::Ltr));
    assert_eq!(strong("«2024» ١٢٣ مرحبا"), Some(Dir::Rtl), "Arabic-Indic digits are weak");
    assert_eq!(strong("١٢٣"), None);
    assert_eq!(strong("۱۲۳ hello"), Some(Dir::Ltr), "extended Arabic-Indic digits are weak");
    assert_eq!(strong("\u{05B8}\u{05D0}"), Some(Dir::Rtl), "a Hebrew point before the letter");
    assert_eq!(strong("\u{064E}abc"), Some(Dir::Ltr), "an Arabic mark before a Latin letter");
    assert_eq!(strong("  ... !? 42 "), None);
    assert_eq!(strong(""), None);
}

#[test]
fn direction_marks_count_and_isolates_are_skipped() {
    assert_eq!(strong("\u{200F}Invoice 42"), Some(Dir::Rtl), "a right-to-left mark");
    assert_eq!(strong("\u{200E}שלום"), Some(Dir::Ltr), "a left-to-right mark");
    assert_eq!(strong("\u{061C}abc"), Some(Dir::Rtl), "an Arabic letter mark");
    assert_eq!(strong("\u{2068}Example Ltd\u{2069} שלום"), Some(Dir::Rtl), "a Latin name in an isolate");
    assert_eq!(strong("\u{2066}\u{2067}abc\u{2069}def\u{2069}שלום"), Some(Dir::Rtl), "nested isolates");
    assert_eq!(strong("\u{2067}שלום"), None, "an isolate that never ends hides the rest");
    assert_eq!(strong("\u{2069}\u{2069}abc"), Some(Dir::Ltr), "a stray end of isolate");
}

#[test]
fn what_the_message_says_beats_the_first_letter() {
    assert!(rtl(Dir::Rtl, "Hello".chars()));
    assert!(!rtl(Dir::Ltr, "שלום".chars()));
    assert!(rtl(Dir::Auto, "שלום Hello".chars()));
    assert!(!rtl(Dir::Auto, "Hello שלום".chars()));
    assert!(!rtl(Dir::Auto, "2024".chars()), "nothing strong reads left to right");
}

#[test]
fn only_an_alignment_that_follows_the_direction_turns_round() {
    use Align::{Center, Left, Right};
    assert_eq!(placed(Left, AlignFrom::Nothing, true), Right);
    assert_eq!(placed(Left, AlignFrom::Nothing, false), Left);
    assert_eq!(placed(Left, AlignFrom::Flow, true), Right, "start, justify");
    assert_eq!(placed(Right, AlignFrom::Flow, true), Left, "end");
    assert_eq!(placed(Right, AlignFrom::Flow, false), Right);
    assert_eq!(placed(Center, AlignFrom::Flow, true), Center);
    assert_eq!(placed(Left, AlignFrom::Side, true), Left, "left is left");
    assert_eq!(placed(Right, AlignFrom::Side, true), Right);
}

#[test]
fn the_dir_attribute_is_read_in_any_case_and_direction_in_css() {
    assert_eq!(Dir::attr("RTL"), Some(Dir::Rtl));
    assert_eq!(Dir::attr(" ltr "), Some(Dir::Ltr));
    assert_eq!(Dir::attr("Auto"), Some(Dir::Auto));
    assert_eq!(Dir::attr("right"), None);
    assert_eq!(Dir::css("rtl"), Some(Dir::Rtl));
    assert_eq!(Dir::css("auto"), None, "CSS has no auto");
}

/// The pieces of `text` that [`ltr_runs`] finds.
fn runs(text: &str) -> Vec<&str> {
    ltr_runs(text).into_iter().map(|r| text.get(r).unwrap_or("?")).collect()
}

#[test]
fn numbers_keep_their_separators_and_signs() {
    // #2909's own examples: a year, an amount, a date.
    assert_eq!(runs("فاتورة شهر 11 لسنة 2026 بمبلغ 2,800 دولار بتاريخ 2026-12-16"), ["11", "2026", "2,800", "2026-12-16"]);
    assert_eq!(runs("خصم 50% على 1.5 كغ"), ["50%", "1.5"]);
    assert_eq!(runs("المبلغ $120 فقط"), ["$120"]);
    assert_eq!(runs("الساعة 10:30، غدا"), ["10:30"], "a comma after a number is not part of it");
    assert_eq!(runs("رقم ٢٠٢٦ و۱۲۳"), ["٢٠٢٦", "۱۲۳"], "Arabic-Indic digits too");
    assert_eq!(runs("المبلغ ٢٫٥"), ["٢٫٥"], "the Arabic decimal separator");
    assert_eq!(runs("- 5 -"), ["5"], "a dash that is not between digits is not the number's");
}

#[test]
fn latin_words_are_one_run_with_what_stands_between_them() {
    assert_eq!(runs("مرحبا ACME Corp اليوم"), ["ACME Corp"]);
    assert_eq!(runs("راسلنا على info@example.org الآن"), ["info@example.org"]);
    assert_eq!(runs("الفاتورة Invoice 2026 جاهزة"), ["Invoice 2026"], "a number after a Latin word goes with it (W7)");
    assert_eq!(runs("كشف 2026.pdf"), ["2026", "pdf"], "after Arabic the number stands alone, as in a browser");
    assert_eq!(runs("Grüße 2026"), ["Grüße 2026"], "a whole Latin line is one run");
    assert_eq!(runs("café\u{301} مرحبا"), ["café\u{301}"], "a combining mark stays with its letter");
}

#[test]
fn nothing_is_joined_across_a_line_or_right_to_left_letters() {
    assert_eq!(runs("ABC\nDEF"), ["ABC", "DEF"]);
    assert_eq!(runs("ABC مرحبا DEF"), ["ABC", "DEF"]);
    assert_eq!(runs("שלום 2026 עולם"), ["2026"], "Hebrew too");
    assert!(runs("مرحبا بالعالم").is_empty());
    assert!(runs("").is_empty());
}

#[test]
fn only_text_from_the_right_can_be_drawn_mirrored() {
    assert!(has_right_to_left("فاتورة 2026"));
    assert!(has_right_to_left("Total ٢٠٢٦"), "an Arabic-Indic digit is shaped as Arabic");
    assert!(!has_right_to_left("Invoice 2026 — Grüße"));
}

#[test]
fn hostile_text_is_bounded_and_never_panics() {
    let many = "1 ".repeat(MAX_LTR_RUNS * 2);
    assert_eq!(ltr_runs(&many).len(), MAX_LTR_RUNS);
    for text in ["\u{301}", "%", "-1-", "1,", ",1", "\u{301}1\u{301}", "a\u{301}\u{301}", "%%%", "$-$", "1\u{0}2"] {
        for r in ltr_runs(text) {
            assert!(text.get(r.clone()).is_some(), "{text:?} {r:?}");
        }
    }
}

#[test]
fn a_long_run_of_signs_is_read_in_one_pass() {
    // A subject can be 64 KiB: a run of signs with no number after it is read once, not once for
    // each sign (which took minutes for a run this long).
    let signs = "%".repeat(200_000);
    assert!(ltr_runs(&signs).is_empty());
    assert_eq!(runs(&format!("{signs}5")), ["%".repeat(200_000) + "5"]);
    assert_eq!(runs("%% فاتورة %5"), ["%5"]);
}

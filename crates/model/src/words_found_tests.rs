// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where the words of a search are in a text, to tint them (#2086).

use crate::search::Query;
use crate::words::{self, BODY, SUBJECT, each, each_at, found_in, words as split};

fn found<'t>(text: &'t str, wanted: &str) -> Vec<&'t str> {
    found_in(text, &split(wanted)).into_iter().map(|r| text.get(r).unwrap()).collect()
}

#[test]
fn each_at_gives_the_same_words_as_each_with_where_they_are() {
    for text in ["Budget review: Q4", "Gvožđar  café cafe\u{301}", "Q4会議の資料", "soft\u{ad}ware zero\u{200b}width", "", " !! "] {
        let mut plain = Vec::new();
        each(text, |w| {
            plain.push(w.to_string());
            false
        });
        let mut placed = Vec::new();
        each_at(text, |w, at| {
            placed.push((w.to_string(), text.get(at).unwrap().to_string()));
            false
        });
        assert_eq!(placed.iter().map(|(w, _)| w.clone()).collect::<Vec<_>>(), plain, "{text}");
        // Each place, folded, is its word.
        for (w, shown) in &placed {
            assert_eq!(&words::fold(shown), w, "{text}");
        }
    }
}

#[test]
fn a_word_is_found_where_it_starts_a_word_whatever_its_case_and_accents() {
    assert_eq!(found("The Meeting and the meet-up", "meet"), ["Meeting", "meet"]);
    assert_eq!(found("Café, CAFE and cafe\u{301}", "cafe"), ["Café", "CAFE", "cafe\u{301}"]);
    assert_eq!(found("Straße", "strasse"), ["Straße"]);
    assert!(found("Remeet", "meet").is_empty(), "not inside a word");
}

#[test]
fn several_words_are_found_one_after_another() {
    assert_eq!(found("Budget review, then the budget. Review!", "budget rev"), ["Budget review", "budget. Review"]);
    assert!(found("review budget", "budget review").is_empty());
    // A run ends where the next may start: no word is tinted twice.
    assert_eq!(found("go go go go", "go go"), ["go go", "go go"]);
}

#[test]
fn chinese_and_japanese_words_are_found_by_their_characters() {
    assert_eq!(found("明日の会議について", "会議"), ["会議"]);
}

#[test]
fn a_hostile_text_is_found_in_no_further_than_the_cap() {
    let text = "a ".repeat(words::MAX_FOUND * 3);
    assert_eq!(found_in(&text, &split("a")).len(), words::MAX_FOUND);
    assert!(found_in("anything", &[]).is_empty());
}

#[test]
fn the_words_to_tint_are_those_that_look_in_that_part() {
    let q = Query::parse("atlas subject:budget -draft body:\"next week\" from:ada@example.org is:unread");
    let subject: Vec<Vec<String>> = q.found_words(SUBJECT).into_iter().map(<[String]>::to_vec).collect();
    assert_eq!(subject, [split("atlas"), split("budget")]);
    let body: Vec<Vec<String>> = q.found_words(BODY).into_iter().map(<[String]>::to_vec).collect();
    assert_eq!(body, [split("atlas"), split("next week")], "a negated word and an address aren't tinted");
}

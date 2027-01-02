// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Links as you type: a web address becomes a link when a space or a line end follows it.

use super::*;

/// The linked stretches of the text, each with its address.
fn links(body: &RichBody) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for p in body.text().paragraphs() {
        let mut last: Option<&str> = None;
        for run in &p.runs {
            let link = run.style.link.as_deref();
            match (link, out.last_mut()) {
                (Some(url), Some((text, _))) if last == Some(url) => text.push_str(&run.text),
                (Some(url), _) => out.push((run.text.clone(), url.to_string())),
                _ => {}
            }
            last = link;
        }
    }
    out
}

/// Type `text`, then `end` (a space or a line end) as the keyboard does, and what is linked.
fn typed(text: &str, end: &str) -> (RichBody, Vec<(String, String)>) {
    let mut body = RichBody::default();
    body.type_text(text).unwrap();
    body.type_text(end).unwrap();
    body.auto_link().unwrap();
    let found = links(&body);
    (body, found)
}

fn one(text: &str, url: &str) -> Vec<(String, String)> {
    vec![(text.to_string(), url.to_string())]
}

#[test]
fn a_web_address_becomes_a_link_after_a_space_or_a_line_end() {
    for end in [" ", "\n", "\u{2028}"] {
        let (body, found) = typed("see https://example.org/a?b=1#c", end);
        assert_eq!(found, one("https://example.org/a?b=1#c", "https://example.org/a?b=1#c"), "{end:?}");
        // (Plain text shows a manual line break as a line end.)
        assert_eq!(body.plain(), format!("see https://example.org/a?b=1#c{}", if end == " " { " " } else { "\n" }), "{end:?}");
    }
    assert_eq!(typed("HTTP://Example.org", " ").1, one("HTTP://Example.org", "HTTP://Example.org"));
    // `www.` gets a scheme in the address; the text stays as typed.
    assert_eq!(typed("www.example.org/docs", " ").1, one("www.example.org/docs", "https://www.example.org/docs"));
}

#[test]
fn what_is_typed_next_is_not_part_of_the_link() {
    for end in [" ", "\n"] {
        let (mut body, _) = typed("https://example.org", end);
        body.type_text("next").unwrap();
        assert_eq!(links(&body), one("https://example.org", "https://example.org"), "{end:?}");
    }
}

#[test]
fn punctuation_around_the_address_stays_outside_the_link() {
    assert_eq!(typed("It is at https://example.org.", " ").1, one("https://example.org", "https://example.org"));
    assert_eq!(typed("(see https://example.org/a),", " ").1, one("https://example.org/a", "https://example.org/a"));
    assert_eq!(typed("<https://example.org>", " ").1, one("https://example.org", "https://example.org"));
    assert_eq!(typed("\"www.example.org\"?!", " ").1, one("www.example.org", "https://www.example.org"));
    // A bracket the address opened is its own.
    assert_eq!(
        typed("https://example.org/Rust_(language)", " ").1,
        one("https://example.org/Rust_(language)", "https://example.org/Rust_(language)")
    );
    assert_eq!(
        typed("(https://example.org/Rust_(language))", " ").1,
        one("https://example.org/Rust_(language)", "https://example.org/Rust_(language)")
    );
}

#[test]
fn undo_leaves_the_address_as_text() {
    let (mut body, found) = typed("https://example.org", " ");
    assert_eq!(found.len(), 1);
    assert!(body.undo());
    assert_eq!(links(&body), vec![]);
    assert_eq!(body.plain(), "https://example.org ");
    assert!(body.redo());
    assert_eq!(links(&body).len(), 1);
}

#[test]
fn other_words_stay_text() {
    for text in [
        "example.org",
        "http://",
        "https://",
        "www.",
        "www.example",
        "www..org",
        "httpsx://example.org",
        "mailto:maya@lumen.example",
        "nothttps://example.org",
        "https:///path",
        "a https://example.org b",
    ] {
        let (body, found) = typed(text, " ");
        assert_eq!(found, vec![], "{text}");
        assert_eq!(body.plain(), format!("{text} "), "{text}");
    }
    // Only the word the separator follows: nothing at the start, with a selection, or mid-word.
    let mut body = RichBody::default();
    assert!(!body.auto_link().unwrap());
    body.type_text("https://example.org x").unwrap();
    body.select(0, 5).unwrap();
    assert!(!body.auto_link().unwrap());
    body.select(5, 5).unwrap();
    assert!(!body.auto_link().unwrap());
    assert_eq!(links(&body), vec![]);
}

#[test]
fn a_word_that_is_a_link_already_is_left_alone() {
    let mut body = RichBody::default();
    body.type_text("https://example.org").unwrap();
    body.select(0, 19).unwrap();
    body.format(Format::Link(Some("https://elsewhere.example/".to_string()))).unwrap();
    body.select(19, 19).unwrap();
    body.type_text(" ").unwrap();
    assert!(!body.auto_link().unwrap());
    assert_eq!(links(&body).first().map(|(_, url)| url.as_str()), Some("https://elsewhere.example/"));
}

#[test]
fn an_address_in_a_later_paragraph_or_after_accented_letters_is_found() {
    let (_, found) = typed("one\ntwo https://example.org", " ");
    assert_eq!(found, one("https://example.org", "https://example.org"));
    let (_, found) = typed("á é https://example.org/ü", " ");
    assert_eq!(found, one("https://example.org/ü", "https://example.org/ü"));
}

#[test]
fn a_link_inside_the_address_is_kept() {
    let mut body = RichBody::default();
    body.type_text("https://example.org").unwrap();
    body.select(8, 15).unwrap();
    body.format(Format::Link(Some("https://elsewhere.example/".to_string()))).unwrap();
    body.select(19, 19).unwrap();
    body.type_text(" ").unwrap();
    assert!(!body.auto_link().unwrap());
    assert_eq!(links(&body), one("example", "https://elsewhere.example/"));
}

#[test]
fn a_word_too_long_for_an_address_is_not_looked_at() {
    let (_, found) = typed(&format!("https://example.org/{}", ")".repeat(3 * MAX_LINK)), " ");
    assert_eq!(found, vec![]);
}

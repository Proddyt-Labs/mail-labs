// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `cid:` addresses of the `<img>` elements the reading pane reads ([`cid_sources`]): at most
//! the tokens asked for, and then said to be cut ([`CidSources::cut`]); never cut where the pane
//! itself stops reading, nor for a body with no `<img>`.

use super::{BlockKind, MAX_INPUT, cid_sources, images, parse};

/// The addresses `html` gives within `most` tokens, and whether it was cut.
fn read(html: &str, most: usize) -> (Vec<String>, bool) {
    let mut sources = cid_sources(html, most);
    let srcs = sources.by_ref().collect();
    (srcs, sources.cut())
}

/// The `cid:` addresses of the pictures the pane draws of `html`.
fn drawn(html: &str) -> Vec<String> {
    images(&parse(html))
        .into_iter()
        .filter_map(|b| match &b.kind {
            BlockKind::Image { src, .. } if src.starts_with("cid:") => Some(src.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn it_reads_at_most_the_tokens_asked_for() {
    let html = "<img src=cid:a><b><img src=cid:b>";
    assert_eq!(read(html, 2), (vec!["cid:a".to_string()], true));
    assert_eq!(read(html, 3), (vec!["cid:a".to_string(), "cid:b".to_string()], false));
    assert_eq!(read(html, 0), (Vec::new(), true));
    // Text and end tags are tokens too.
    assert_eq!(read("Hi <b>there</b><img src=cid:a>", 4), (Vec::new(), true));
    assert_eq!(read("Hi <b>there</b><img src=cid:a>", 5), (vec!["cid:a".to_string()], false));
}

#[test]
fn a_body_with_no_img_is_never_cut() {
    for html in ["<b>".repeat(10_000), "Hello ".repeat(10_000), "<image src=cid:a>".repeat(1_000), String::new()] {
        assert_eq!(read(&html, 1), (Vec::new(), false), "{}", html.get(..20).unwrap_or(&html));
    }
}

#[test]
fn it_stops_where_the_pane_stops_reading_and_is_not_cut() {
    let past = format!("<p>{}</p><img src=\"cid:a\">", "a".repeat(MAX_INPUT));
    assert!(drawn(&past).is_empty());
    assert_eq!(read(&past, usize::MAX), (Vec::new(), false));
    // The text of a picture written into the message (`data:`) is not counted, as in the pane.
    let written = format!("<img src=\"data:image/png;base64,{}\"><p>{}</p><img src=\"cid:a\">", "A".repeat(64 * 1024), "a".repeat(MAX_INPUT - 1024));
    assert_eq!(drawn(&written), ["cid:a"]);
    assert_eq!(read(&written, usize::MAX), (vec!["cid:a".to_string()], false));
    // Nor is one behind a table (#601).
    let behind = format!(
        "<table background=\"data:image/png;base64,{}\"><tr><td>x</td></tr></table><p>{}</p><img src=\"cid:a\">",
        "A".repeat(64 * 1024),
        "a".repeat(MAX_INPUT - 1024)
    );
    assert_eq!(drawn(&behind), ["cid:a"]);
    assert_eq!(read(&behind, usize::MAX), (vec!["cid:a".to_string()], false));
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The picture mark (U+FFFC) written by HTML itself, literally or as a character reference, never
//! makes a picture: only a picture the caller's `claim` took stands in the text, once for each
//! time it took it. Every way HTML becomes rich text is in the table below, so a new one is
//! checked as soon as it is listed.

use mailcraft_mime_model::rich::{ImgRef, from_html, from_html_for_compose, from_html_with_pasted_pictures, from_html_with_pictures};
use mailcraft_model::RichText;

/// The id the one real picture (`cid:real@example.org`) is taken as.
const REAL: u32 = 7;

fn claim(img: &ImgRef) -> Option<u32> {
    (img.cid == "real@example.org").then_some(REAL)
}

type Entry = (&'static str, fn(&str) -> RichText);

const ENTRIES: [Entry; 5] = [
    ("from_html", from_html),
    ("from_html_for_compose", from_html_for_compose),
    ("from_html_with_pictures", |html| from_html_with_pictures(html, &mut claim)),
    ("from_html_with_pasted_pictures, no tables", |html| from_html_with_pasted_pictures(html, false, &mut claim)),
    ("from_html_with_pasted_pictures, tables", |html| from_html_with_pasted_pictures(html, true, &mut claim)),
];

#[test]
fn a_picture_mark_written_by_the_html_never_becomes_a_picture() {
    let forged = ["&#65532;9&#65532;", "&#xFFFC;9&#xfffc;", "&#x0fffc;9&#00065532;", "&#65532;9&#65532", "\u{fffc}9\u{fffc}", "&#65532;7&#65532;"];
    for (name, read) in ENTRIES {
        for mark in forged {
            for html in [
                format!("<p>a {mark} b</p>"),
                format!("<p><img src=\"cid:real@example.org\"> a {mark} b</p>"),
                format!("<p>a {mark} <img src=\"cid:real@example.org\"> b</p>"),
                format!("<p>{mark}<b>{mark}</b></p><table><tr><td>{mark}</td><td>x</td></tr></table>"),
                format!("<p>&#65532;{mark}&#65532;<img src=\"cid:real@example.org\">&#65532;</p>"),
            ] {
                let pictures = read(&html).pictures();
                let real = html.contains("cid:real") && !name.starts_with("from_html_for") && name != "from_html";
                assert!(pictures.iter().all(|id| *id == REAL), "{name} {html}: {pictures:?}");
                assert!(pictures.len() <= usize::from(real), "{name} {html}: {pictures:?}");
            }
        }
    }
}

#[test]
fn a_picture_taken_twice_stands_twice() {
    // A draft that shows the same picture twice reads it back twice (`claim` answers it twice).
    let html = "<p><img src=\"cid:real@example.org\"> and <img src=\"cid:real@example.org\"></p>";
    assert_eq!(from_html_with_pictures(html, &mut claim).pictures(), vec![REAL, REAL]);
}

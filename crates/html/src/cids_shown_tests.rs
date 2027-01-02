// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which of the `cid:` addresses a message asks for some look of it has a place for
//! ([`cids_shown`], #2806): drawn in one look or more, or a spacer; never one hidden in all.

use std::collections::HashSet;

use super::{MAX_BLOCKS, MAX_INPUT, MAX_MEDIA_ENVS, cid_sources, cids_shown};

/// The addresses of `html` some look has a place for, sorted, and whether every look was asked.
fn shown(html: &str) -> (Vec<String>, bool) {
    let asked: HashSet<String> = cid_sources(html, usize::MAX).collect();
    let (shown, every, _) = cids_shown(html, &asked);
    assert!(shown.is_subset(&asked));
    let mut shown: Vec<String> = shown.into_iter().collect();
    shown.sort();
    (shown, every)
}

#[test]
fn a_picture_hidden_in_every_look_has_no_place() {
    let html = "<style>.h { display: none }</style><img src=cid:a><template><img src=cid:b></template><img hidden src=cid:c>\
                <p class=h><img src=cid:d></p><div style='display:none'><img src=cid:e></div>";
    assert_eq!(shown(html), (vec!["cid:a".to_string()], true));
    // Named twice, once where it is drawn.
    assert_eq!(shown("<div hidden><img src=cid:a></div><img src=cid:a>").0, ["cid:a"]);
    let past = format!("<img src=cid:a>{}<img src=cid:b>", "<p>x</p>".repeat(MAX_BLOCKS));
    assert_eq!(shown(&past), (vec!["cid:a".to_string()], true));
}

#[test]
fn a_picture_one_look_draws_has_a_place() {
    let html = "<style>.n { display: none } @media (max-width: 600px) { .n { display: block } .w { display: none } }\
                @media (prefers-color-scheme: dark) { .d { display: block !important } } .d { display: none }</style>\
                <img class=w src=cid:wide><img class=n src=cid:narrow><img class=d src=cid:dark>";
    assert_eq!(shown(html), (vec!["cid:dark".to_string(), "cid:narrow".into(), "cid:wide".into()], true));
}

#[test]
fn a_spacer_has_a_place_unless_it_is_hidden() {
    assert_eq!(shown("<img src=cid:a width=1 height=1><img src=cid:b style='width:2px'>").0, ["cid:a", "cid:b"]);
    assert!(shown("<img hidden width=1 src=cid:a><div hidden><img width=1 src=cid:b></div>").0.is_empty());
}

/// With more looks than are told apart, a picture none of those read draws may be drawn by another.
#[test]
fn past_the_most_looks_not_every_one_was_asked() {
    let rules: String = (0..MAX_MEDIA_ENVS * 2).map(|i| format!("@media (max-width: {}px) {{ .x{i} {{ color: red }} }}", 300 + i * 10)).collect();
    let html = format!("<style>.h {{ display: none }} {rules}</style><img src=cid:a><p class=h><img src=cid:b></p>");
    assert_eq!(shown(&html), (vec!["cid:a".to_string()], false));
    // So with a long message of more looks than are laid out: a sender can't have it laid out again and again.
    let long = format!(
        "<style>.h {{ display: none }} @media (max-width: 600px) {{ p {{ color: red }} }} @media (max-width: 400px) {{ p {{ color: blue }} }}</style>\
         <img src=cid:a><p class=h><img src=cid:b></p>{}",
        "x".repeat(MAX_INPUT)
    );
    assert_eq!(shown(&long), (vec!["cid:a".to_string()], false));
    assert_eq!(shown(&long.replace("xxxx", "")), (vec!["cid:a".to_string()], true));
    // Each found: the others need not be asked.
    assert!(shown(&format!("<style>{rules}</style><img src=cid:a>")).1);
}

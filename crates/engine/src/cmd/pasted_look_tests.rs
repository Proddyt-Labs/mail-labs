// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A paste that brings a look of its own (a colour, a font, a size…) offers to take that look off
//! that text alone: written as the rest of the message is, one undo step, links and lists kept.

use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{Compose, Session, sample};

const GREY: &str = "<span style=\"color:#EAECF0\">grey words</span>";

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn compose(s: &Session) -> &Compose {
    s.compose.as_ref().unwrap()
}

/// A new message with "Hello " typed and `html` pasted after it: the paste is characters 6 to 6 + n.
fn pasted(html: &str) -> Session {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    run(&mut s, "compose.type", json!({"text": "Hello "}));
    run(&mut s, "edit.paste", json!({"html": html}));
    s
}

fn grey(s: &Session, from: usize, to: usize) -> bool {
    compose(s).body.text().all(from, to, |st| st.color.as_deref() == Some("#eaecf0")).unwrap()
}

fn plain_look(s: &Session, from: usize, to: usize) -> bool {
    compose(s).body.text().all(from, to, |st| st.color.is_none() && st.font.is_none() && st.size.is_none() && st.highlight.is_none()).unwrap()
}

#[test]
fn taking_the_look_off_a_paste_changes_that_text_alone() {
    let mut s = pasted(GREY);
    assert!(s.enabled("edit.pastedLook"));
    assert!(grey(&s, 6, 16));
    run(&mut s, "edit.pastedLook", json!({"keep": false}));
    assert!(plain_look(&s, 0, 16));
    assert!(compose(&s).body.plain().starts_with("Hello grey words"));
    assert!(!s.enabled("edit.pastedLook"));
    // One undo step puts the look back.
    run(&mut s, "compose.undo", json!({}));
    assert!(grey(&s, 6, 16));
    assert!(compose(&s).body.plain().starts_with("Hello grey words"));
}

#[test]
fn keeping_the_look_drops_the_offer_and_leaves_the_text() {
    let mut s = pasted(GREY);
    run(&mut s, "edit.pastedLook", json!({"keep": true}));
    assert!(!s.enabled("edit.pastedLook"));
    assert!(grey(&s, 6, 16));
    assert!(s.run("edit.pastedLook", &json!({"keep": false})).is_err());
}

#[test]
fn the_offer_ends_with_the_next_edit_or_the_next_paste() {
    let mut s = pasted(GREY);
    run(&mut s, "compose.type", json!({"text": "x"}));
    assert!(!s.enabled("edit.pastedLook"));
    let mut s = pasted(GREY);
    run(&mut s, "edit.paste", json!({"html": "<p>plain words</p>"}));
    assert!(!s.enabled("edit.pastedLook"), "a paste with no look of its own offers nothing");
    // An undo of the paste takes the offer away, and the redo brings the same one back.
    let mut s = pasted(GREY);
    run(&mut s, "compose.undo", json!({}));
    assert!(!s.enabled("edit.pastedLook"));
    run(&mut s, "compose.redo", json!({}));
    assert!(s.enabled("edit.pastedLook"));
}

#[test]
fn a_link_alone_is_no_look_and_a_link_keeps_its_address() {
    let s = pasted("<a href=\"https://example.org/x\">site</a>");
    assert!(!s.enabled("edit.pastedLook"));
    let mut s = pasted("<a href=\"https://example.org/x\" style=\"color:red\"><b>site</b></a> and <i>more</i>");
    assert!(s.enabled("edit.pastedLook"));
    run(&mut s, "edit.pastedLook", json!({"keep": false}));
    let runs: Vec<_> = compose(&s).body.text().paragraphs().iter().flat_map(|p| &p.runs).cloned().collect();
    assert!(runs.iter().any(|r| r.style.link.as_deref() == Some("https://example.org/x")), "{runs:?}");
    assert!(runs.iter().all(|r| r.style.color.is_none() && !r.style.bold && !r.style.italic), "{runs:?}");
}

#[test]
fn bold_italic_and_underline_are_a_look_and_go_with_the_rest() {
    let mut s = pasted("<b>Heading</b>");
    assert!(s.enabled("edit.pastedLook"), "a bold paste is offered too");
    run(&mut s, "edit.pastedLook", json!({"keep": false}));
    assert!(compose(&s).body.text().all(0, compose(&s).body.text().len(), |st| !st.bold).unwrap());
    let html =
        "<span style=\"font-family:Georgia;font-size:20pt;color:#EAECF0;background-color:#000000\"><b>Big</b> <i>slanted</i> <u>under</u></span>";
    let mut s = pasted(html);
    assert!(s.enabled("edit.pastedLook"));
    run(&mut s, "edit.pastedLook", json!({"keep": false}));
    let len = compose(&s).body.text().len();
    assert!(plain_look(&s, 0, len));
    assert!(compose(&s).body.text().all(0, len, |st| !st.bold && !st.italic && !st.underline).unwrap());
}

#[test]
fn a_plain_text_message_and_junk_params_offer_and_do_nothing() {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    run(&mut s, "compose.formatPlain", json!({}));
    run(&mut s, "edit.paste", json!({"html": GREY}));
    assert!(!s.enabled("edit.pastedLook"));
    assert!(s.run("edit.pastedLook", &json!({"keep": false})).is_err());
    let mut s = pasted(GREY);
    for junk in [json!({}), json!({"keep": 5}), json!({"keep": "no"}), json!(null)] {
        assert!(s.run("edit.pastedLook", &junk).is_err(), "{junk}");
    }
    assert!(s.enabled("edit.pastedLook"));
}

const TABLE: &str = "<table><tr><td style=\"background-color:#000000\"><span style=\"color:#EAECF0\">grey <b>cell</b></span> <a href=\"https://example.org/\">link</a></td></tr></table>";

/// Whether any table in the message has a cell whose text has a look of its own.
fn styled_cells(s: &Session) -> bool {
    compose(s).body.text().paragraphs().iter().flat_map(|p| &p.runs).filter_map(|r| r.table.as_ref()).any(|t| t.has_look())
}

#[test]
fn a_paste_whose_look_is_in_a_table_alone_is_offered_and_its_cells_written_plainly() {
    let mut s = pasted(TABLE);
    assert!(s.enabled("edit.pastedLook"), "grey text in a pasted table is offered too");
    assert!(styled_cells(&s));
    run(&mut s, "edit.pastedLook", json!({"keep": false}));
    assert!(!styled_cells(&s), "the cells are written as the rest of the message");
    let cell = compose(&s).body.text().paragraphs().iter().flat_map(|p| &p.runs).find_map(|r| r.table.clone()).unwrap();
    let pieces: Vec<_> = cell.rows().iter().flatten().flat_map(|c| c.lines.iter().flatten()).collect();
    assert!(pieces.iter().any(|p| p.text.contains("grey")));
    assert!(pieces.iter().all(|p| !p.style.bold), "bold goes in a cell too: {pieces:?}");
    assert!(pieces.iter().any(|p| p.style.link.as_deref() == Some("https://example.org/")), "the link keeps its address");
    assert!(cell.rows().iter().flatten().all(|c| c.background.is_none()), "a dark cell goes with its pale text");
    // One undo step puts the look back in the cells.
    run(&mut s, "compose.undo", json!({}));
    assert!(styled_cells(&s));
}

#[test]
fn an_undone_paste_whose_redo_is_gone_offers_nothing() {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    run(&mut s, "compose.set", json!({"subject": "See you tomorow"}));
    run(&mut s, "compose.type", json!({"text": "Hello "}));
    run(&mut s, "edit.paste", json!({"html": GREY}));
    run(&mut s, "compose.undo", json!({}));
    // Correcting the Subject drops what the body could still redo.
    run(&mut s, "compose.replaceSubject", json!({"from": 8, "to": 15, "expected": "tomorow", "text": "tomorrow"}));
    assert!(!s.enabled("edit.pastedLook"), "the paste is gone for good: nothing is left to offer");
}

#[test]
fn a_paste_that_changes_nothing_while_redo_waits_offers_nothing() {
    // Bold "ABC" becomes styled "XYZ", and Undo brings "ABC" back with "XYZ" to redo.
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    run(&mut s, "edit.paste", json!({"html": "<span style=\"color:#EAECF0\">ABC</span>"}));
    run(&mut s, "edit.pastedLook", json!({"keep": true}));
    run(&mut s, "compose.select", json!({"from": 0, "to": 3}));
    run(&mut s, "edit.paste", json!({"html": "<span style=\"color:#EAECF0\">XYZ</span>"}));
    run(&mut s, "compose.undo", json!({}));
    // The same "ABC" pasted over itself changes nothing, and Redo still waits.
    run(&mut s, "compose.select", json!({"from": 0, "to": 3}));
    run(&mut s, "edit.paste", json!({"html": "<span style=\"color:#EAECF0\">ABC</span>"}));
    assert!(!s.enabled("edit.pastedLook"));
    run(&mut s, "compose.redo", json!({}));
    assert!(!s.enabled("edit.pastedLook"), "a redo must not turn the offer onto other text");
}

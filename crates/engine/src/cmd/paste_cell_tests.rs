// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #3249: one spreadsheet cell pasted where a message is written goes into the line it is pasted in.

use mailcraft_model::rich::{Align, ListKind};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{Session, sample};

/// One cell as Windows hands it over: a number Excel shows at the right.
const CELL: &str = "\r\n <tr height=20>\r\n  <td height=20 align=right width=64><b>12.30</b></td>\r\n </tr>\r\n";
const LINES: &str = "<td height=40>one<br>\r\n  two</td>";

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A message that says `body`, `[from, to)` of it selected.
fn writing(body: &str, from: usize, to: usize) -> Session {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    run(&mut s, "compose.set", json!({"body": body}));
    run(&mut s, "compose.select", json!({"from": from, "to": to}));
    s
}

fn plain(s: &Session) -> String {
    s.compose.as_ref().unwrap().body.plain()
}

#[test]
fn a_cell_goes_into_the_sentence_at_the_cursor_and_one_undo_takes_it_out() {
    for (body, at, after) in
        [("It costs  today", 9, "It costs 12.30 today"), (" is the price", 0, "12.30 is the price"), ("Price: ", 7, "Price: 12.30")]
    {
        let mut s = writing(body, at, at);
        run(&mut s, "edit.paste", json!({"html": CELL, "text": "12.30\r\n"}));
        assert_eq!(plain(&s), after);
        let text = s.compose.as_ref().unwrap().body.text();
        assert!(text.all(at, at + 5, |st| st.bold).unwrap());
        assert_eq!(text.paragraphs()[0].align, Align::Left, "{body}");
        run(&mut s, "compose.undo", json!({}));
        assert_eq!(plain(&s), body);
    }
}

#[test]
fn a_cell_takes_the_place_of_the_selection() {
    let mut s = writing("It costs nothing today", 9, 16);
    run(&mut s, "edit.paste", json!({"html": CELL}));
    assert_eq!(plain(&s), "It costs 12.30 today");
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(plain(&s), "It costs nothing today");
}

#[test]
fn a_cell_of_two_lines_breaks_the_line_where_it_does() {
    let mut s = writing("a  b", 2, 2);
    run(&mut s, "edit.paste", json!({"html": LINES}));
    assert_eq!(plain(&s), "a one\ntwo b");
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(plain(&s), "a  b");
}

#[test]
fn a_cell_pasted_in_a_list_item_or_an_aligned_line_leaves_them_as_they_are() {
    let mut s = writing("first ", 6, 6);
    run(&mut s, "format.bullets", json!({}));
    run(&mut s, "edit.paste", json!({"html": CELL}));
    let text = s.compose.as_ref().unwrap().body.text();
    assert_eq!((text.to_plain().as_str(), text.list_at(3)), ("- first 12.30", ListKind::Bullet));
    let mut s = writing("sum ", 0, 0);
    run(&mut s, "format.align", json!({"value": "center"}));
    run(&mut s, "edit.paste", json!({"html": CELL}));
    let text = s.compose.as_ref().unwrap().body.text();
    assert_eq!((text.to_plain().as_str(), text.paragraphs()[0].align), ("12.30sum ", Align::Center));
}

#[test]
fn a_plain_text_message_and_paste_text_only_take_the_text_as_before() {
    let mut s = writing("a  b", 2, 2);
    run(&mut s, "compose.formatPlain", json!({}));
    run(&mut s, "edit.paste", json!({"html": CELL, "text": "12.30"}));
    assert_eq!(plain(&s), "a 12.30 b");
    run(&mut s, "compose.undo", json!({}));
    // With no text beside it, the cell's own.
    run(&mut s, "compose.select", json!({"from": 2}));
    run(&mut s, "edit.paste", json!({"html": CELL}));
    assert_eq!(plain(&s), "a 12.30 b");
    // Paste Text Only hands over the text alone.
    let mut s = writing("a  b", 2, 2);
    run(&mut s, "edit.paste", json!({"text": "12.30"}));
    assert_eq!(plain(&s), "a 12.30 b");
    assert!(!s.compose.as_ref().unwrap().body.text().all(2, 7, |st| st.bold).unwrap());
}

#[test]
fn an_address_in_a_cell_is_a_link_in_the_line() {
    let mut s = writing("See  please", 4, 4);
    run(&mut s, "edit.paste", json!({"html": "<td>https://example.org/pc55</td>"}));
    assert_eq!(plain(&s), "See https://example.org/pc55 please");
    assert!(s.compose.as_ref().unwrap().body.text().all(4, 28, |st| st.link.as_deref() == Some("https://example.org/pc55")).unwrap());
}

/// An empty cell holds nothing: what is pasted is the text the spreadsheet puts beside it, and
/// with none the selection stays.
#[test]
fn an_empty_cell_changes_nothing_by_itself() {
    let mut s = writing("keep this", 0, 4);
    run(&mut s, "edit.paste", json!({"html": "<td height=20 class=xl65></td>"}));
    assert_eq!(plain(&s), "keep this");
}

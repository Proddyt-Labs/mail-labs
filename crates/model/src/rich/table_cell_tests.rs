// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Typing in a cell of a table ([`PastedTable::with_cell_text`], [`RichBody::set_table_cell`]).

use std::sync::Arc;

use super::*;

fn cell(runs: &[(&str, bool)]) -> TableCell {
    let line = runs.iter().map(|(text, bold)| CellText { text: (*text).into(), style: Style { bold: *bold, ..Style::default() } }).collect();
    TableCell { lines: vec![line], header: false, colspan: 1, rowspan: 1, background: None, alignment: CellAlignment::Left }
}

fn runs(table: &PastedTable, row: usize, cell: usize) -> Vec<(String, bool)> {
    table.rows()[row][cell].lines.iter().flatten().map(|r| (r.text.clone(), r.style.bold)).collect()
}

fn table() -> PastedTable {
    PastedTable::new(2, vec![vec![cell(&[("Mon ", true), ("closed", false)]), cell(&[("ok", false)])]]).unwrap()
}

#[test]
fn what_stays_keeps_its_look_and_what_is_new_takes_the_one_before_it() {
    let t = table().with_cell_text(0, 0, "Mon 14 closed").unwrap();
    assert_eq!(runs(&t, 0, 0), [("Mon 14 ".into(), true), ("closed".into(), false)]);
    let t = t.with_cell_text(0, 0, "Mon 14 closed\nagain").unwrap();
    assert_eq!(t.cell_text(0, 0).unwrap(), "Mon 14 closed\nagain");
    assert_eq!(t.rows()[0][0].lines.len(), 2);
    assert_eq!(runs(&t, 0, 1), [("ok".into(), false)], "the other cell is as it was");
    let empty = t.with_cell_text(0, 0, "").unwrap();
    assert_eq!(empty.cell_text(0, 0).unwrap(), "");
    assert_eq!(empty.with_cell_text(0, 0, "àè").unwrap().cell_text(0, 0).unwrap(), "àè");
    assert!(t.with_cell_text(1, 0, "x").is_none() && t.with_cell_text(0, 2, "x").is_none());
    assert!(t.with_cell_text(0, 0, &"x".repeat(MAX_CHARS + 1)).is_none());
}

#[test]
fn typing_in_one_cell_is_one_step_and_another_cell_starts_a_new_one() {
    let mut body = RichBody::new(RichText::from_paragraphs(vec![Paragraph::new(vec![Run::table(Arc::new(table()))], ListKind::None)]));
    let text = |b: &RichBody, c| b.text().table_at(0).unwrap().cell_text(0, c).unwrap();
    body.set_table_cell(0, 0, 1, "ok1", false).unwrap();
    body.set_table_cell(0, 0, 1, "ok12", true).unwrap();
    body.set_table_cell(0, 0, 0, "Tue", true).unwrap();
    assert!(body.undo());
    assert_eq!((text(&body, 0), text(&body, 1)), ("Mon closed".into(), "ok12".into()));
    assert!(body.undo());
    assert_eq!(text(&body, 1), "ok");
    assert!(body.set_table_cell(5, 0, 0, "x", false).is_err());
}

#[test]
fn a_row_and_a_column_are_added_empty_at_the_ends_and_undo_takes_each_back() {
    let mut body = RichBody::new(RichText::from_paragraphs(vec![Paragraph::new(vec![Run::table(Arc::new(table()))], ListKind::None)]));
    let at = |b: &RichBody| b.text().table_at(0).unwrap().clone();
    body.grow_table(0, false).unwrap();
    let t = at(&body);
    assert_eq!((t.rows().len(), t.columns()), (2, 2));
    assert_eq!((t.cell_text(1, 0).unwrap(), t.cell_text(1, 1).unwrap()), (String::new(), String::new()));
    body.grow_table(0, true).unwrap();
    let t = at(&body);
    assert_eq!((t.rows().len(), t.columns()), (2, 3));
    assert_eq!(t.cell_text(0, 2).unwrap(), "");
    assert_eq!(t.cell_text(0, 1).unwrap(), "ok", "the old cells are as they were");
    body.set_table_cell(0, 1, 2, "new", false).unwrap();
    assert_eq!(at(&body).cell_text(1, 2).unwrap(), "new");
    assert!(body.undo() && body.undo());
    assert_eq!(at(&body).columns(), 2);
    assert!(body.undo());
    assert_eq!(at(&body).rows().len(), 1);
    assert!(body.grow_table(5, false).is_err());
}

#[test]
fn a_table_at_its_caps_does_not_grow() {
    let wide = PastedTable::new(MAX_PASTED_COLUMNS as u16, vec![(0..MAX_PASTED_COLUMNS).map(|_| cell(&[("x", false)])).collect()]).unwrap();
    assert!(wide.with_column_added().is_none());
    assert!(wide.with_row_added().is_some());
    let tall = PastedTable::new(1, (0..MAX_PASTED_ROWS).map(|_| vec![cell(&[("x", false)])]).collect()).unwrap();
    assert!(tall.with_row_added().is_none());
    assert!(tall.with_column_added().is_some());
}

#[test]
fn a_cell_spanning_rows_in_the_last_column_still_takes_a_new_column() {
    let tall = TableCell { rowspan: 2, ..cell(&[("b", false)]) };
    let t = PastedTable::new(2, vec![vec![cell(&[("a", false)]), tall], vec![cell(&[("c", false)])]]).unwrap();
    let t = t.with_column_added().unwrap();
    assert_eq!((t.columns(), t.rows()[0].len(), t.rows()[1].len()), (3, 3, 2));
}

fn linked(text: &str) -> CellText {
    CellText { text: text.into(), style: Style { link: Some("https://example.org/".into()), ..Style::default() } }
}

fn links(table: &PastedTable) -> Vec<(String, bool)> {
    table.rows()[0][0].lines.iter().flatten().map(|r| (r.text.clone(), r.style.link.is_some())).collect()
}

#[test]
fn a_link_goes_on_only_into_what_stays_of_it_after_the_new_text() {
    let plain = CellText { text: "c".into(), style: Style::default() };
    let one = |line: Vec<CellText>| PastedTable::new(1, vec![vec![TableCell { lines: vec![line], ..cell(&[]) }]]).unwrap();
    // The b that went was linked, the c that stays isn't: the X is not linked.
    let t = one(vec![linked("ab"), plain.clone()]).with_cell_text(0, 0, "aXc").unwrap();
    assert_eq!(links(&t), [("a".into(), true), ("Xc".into(), false)]);
    // Between two characters of one link, the new text is in the link.
    let t = one(vec![linked("ab"), plain]).with_cell_text(0, 0, "aXbc").unwrap();
    assert_eq!(links(&t), [("aXb".into(), true), ("c".into(), false)]);
}

#[test]
fn a_new_column_is_the_rightmost_in_a_short_row_too() {
    let t = PastedTable::new(2, vec![vec![cell(&[("A", false)]), cell(&[("B", false)])], vec![cell(&[("C", false)])]]).unwrap();
    let t = t.with_column_added().unwrap();
    assert_eq!((t.columns(), t.rows()[0].len(), t.rows()[1].len()), (3, 3, 3));
    assert_eq!((t.cell_text(1, 0).unwrap(), t.cell_text(1, 1).unwrap(), t.cell_text(1, 2).unwrap()), ("C".into(), String::new(), String::new()));
}

#[test]
fn a_cell_grows_only_as_far_as_the_whole_message_may() {
    let two = |a: &str, b: &str| {
        let t = |text: &str| Run::table(Arc::new(PastedTable::new(1, vec![vec![cell(&[(text, false)])]]).unwrap()));
        RichText::from_paragraphs(vec![Paragraph::new(vec![t(a)], ListKind::None), Paragraph::new(vec![t(b)], ListKind::None)])
    };
    let third = MAX_CHARS / 3;
    let mut text = two(&"x".repeat(third), &"y".repeat(third));
    // Room for the first cell alone, not beside the second table.
    assert!(text.set_table_cell(0, 0, 0, &"x".repeat(2 * third)).is_err());
    assert!(text.set_table_cell(0, 0, 0, &"x".repeat(third + 10)).is_ok());
}

#[test]
fn after_an_undo_and_a_redo_the_next_change_of_a_cell_is_a_step_of_its_own() {
    let mut body = RichBody::new(RichText::from_paragraphs(vec![Paragraph::new(vec![Run::table(Arc::new(table()))], ListKind::None)]));
    let text = |b: &RichBody| b.text().table_at(0).unwrap().cell_text(0, 1).unwrap();
    body.set_table_cell(0, 0, 1, "B", false).unwrap();
    assert!(body.undo() && body.redo());
    body.set_table_cell(0, 0, 1, "C", true).unwrap();
    assert!(body.undo());
    assert_eq!(text(&body), "B");
}

#[test]
fn a_cell_change_that_changes_nothing_does_not_join_the_step_before_it() {
    let mut body = RichBody::new(RichText::default());
    body.paste(&RichText::from_paragraphs(vec![Paragraph::new(vec![Run::table(Arc::new(table()))], ListKind::None)])).unwrap();
    let at = (0..body.text().len()).find(|i| body.text().table_at(*i).is_some()).unwrap();
    body.set_table_cell(at, 0, 1, "ok", false).unwrap();
    body.set_table_cell(at, 0, 1, "ok!", true).unwrap();
    assert!(body.undo());
    // The cell is back as it was, and the table is still there.
    assert_eq!(body.text().table_at(at).unwrap().cell_text(0, 1).unwrap(), "ok");
}

#[test]
fn replacing_a_whole_cell_keeps_its_look() {
    let t = PastedTable::new(1, vec![vec![cell(&[("ab", true)])]]).unwrap();
    let t = t.with_cell_text(0, 0, "XY").unwrap();
    assert_eq!(runs(&t, 0, 0), [("XY".into(), true)], "what replaces bold text is bold");
}

#[test]
fn a_row_added_under_a_cell_that_spans_columns_looks_as_that_cell() {
    let wide = TableCell { colspan: 2, background: Some("#336699".into()), alignment: CellAlignment::Right, ..cell(&[("total", false)]) };
    let t = PastedTable::new(2, vec![vec![cell(&[("a", false)]), cell(&[("b", false)])], vec![wide]]).unwrap();
    let t = t.with_row_added().unwrap();
    let added = &t.rows()[2];
    assert_eq!(added.len(), 2);
    for c in added {
        assert_eq!((c.background.as_deref(), c.alignment), (Some("#336699"), CellAlignment::Right));
    }
}

#[test]
fn a_column_added_beside_a_cell_that_spans_rows_looks_as_that_cell_in_each_row() {
    let tall = TableCell { rowspan: 2, background: Some("#336699".into()), alignment: CellAlignment::Right, ..cell(&[("b", false)]) };
    let t = PastedTable::new(2, vec![vec![cell(&[("a", false)]), tall], vec![cell(&[("c", false)])]]).unwrap();
    let t = t.with_column_added().unwrap();
    for row in 0..2 {
        let added = t.rows()[row].last().unwrap();
        assert_eq!((added.background.as_deref(), added.alignment), (Some("#336699"), CellAlignment::Right), "row {row}");
    }
}

#[test]
fn setting_a_cell_to_its_own_text_changes_nothing() {
    let t = PastedTable::new(1, vec![vec![cell(&[("a", false), ("b", false)])]]).unwrap();
    assert_eq!(t.with_cell_text(0, 0, "ab").unwrap(), t, "its runs stay as they are");
    let mut body = RichBody::new(RichText::from_paragraphs(vec![Paragraph::new(vec![Run::table(Arc::new(t))], ListKind::None)]));
    body.set_table_cell(0, 0, 0, "ab", false).unwrap();
    assert!(!body.undo(), "no undo step for it");
}

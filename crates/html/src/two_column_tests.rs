// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2163: a two-column signature.

use crate::{BlockKind, Insets, Length, Table, parse};

const SIGNATURE: &str = r##"<table cellpadding="0" cellspacing="0" border="0" style="border-collapse:collapse;"><tr>
  <td width="185" style="width:185px;vertical-align:top;padding:0 45px 0 0;">
    <div style="font-size:18px;font-weight:600;line-height:24px;">Jane Example</div>
    <div style="font-size:13px;line-height:22px;">Project Manager</div>
    <table cellpadding="0" cellspacing="0" border="0" width="183" style="border-collapse:collapse;width:183px;"><tr><td style="padding:16px 0 14px 0;">
      <table cellpadding="0" cellspacing="0" border="0" width="183" style="border-collapse:collapse;width:183px;"><tr><td style="border-top:1px solid #d40000;font-size:1px;line-height:1px;padding:0;">&nbsp;</td></tr></table>
    </td></tr></table>
    <table cellpadding="0" cellspacing="0" border="0" width="183" style="border-collapse:collapse;width:183px;">
      <tr>
        <td width="30" style="width:30px;padding:4px 0;vertical-align:middle;"><img src="https://example.org/icon-phone.png" alt="Phone" width="18" height="18" style="display:block;width:18px;height:18px;border:0;"></td>
        <td style="padding:4px 0;vertical-align:middle;font-size:12px;line-height:16px;"><a href="tel:+10000000000">+1 000 000 00 00</a></td>
      </tr>
    </table>
  </td>
  <td width="99" style="width:99px;vertical-align:top;padding:0;">
    <img src="https://example.org/logo.png" alt="Logo" width="99" height="99" style="display:block;width:99px;height:99px;border:0;">
    <table cellpadding="0" cellspacing="0" border="0" style="border-collapse:collapse;">
      <tr><td colspan="3" style="padding:27px 0 0 0;font-size:1px;line-height:1px;">&nbsp;</td></tr>
      <tr>
        <td style="padding:0;"><img src="https://example.org/facebook.png" alt="Facebook" width="44" height="44" style="display:block;width:44px;height:44px;border:0;"></td>
        <td width="11" style="width:11px;padding:0;font-size:1px;line-height:1px;">&nbsp;</td>
        <td style="padding:0;"><img src="https://example.org/instagram.png" alt="Instagram" width="44" height="44" style="display:block;width:44px;height:44px;border:0;"></td>
      </tr>
    </table>
  </td>
</tr></table>"##;

/// The cells of a table's first row.
fn cells(table: &Table) -> &[crate::Cell] {
    table.rows.first().map_or(&[], |row| &row.cells)
}

fn table_in(blocks: &[crate::Block], at: usize) -> Option<&Table> {
    blocks.iter().filter_map(|b| if let BlockKind::Table(t) = &b.kind { Some(t) } else { None }).nth(at)
}

#[test]
fn the_columns_keep_their_widths_and_their_padding() {
    let blocks = parse(SIGNATURE);
    let outer = table_in(&blocks, 0).expect("the signature is a table");
    let [left, right] = cells(outer) else { panic!("two columns: {outer:?}") };
    assert_eq!(left.width, Some(Length::Px(185)));
    assert_eq!(left.padding, Some(Insets { top: 0, right: 45, bottom: 0, left: 0 }));
    assert_eq!(right.width, Some(Length::Px(99)));
    let contacts = table_in(&left.blocks, 1).expect("the contact rows are a table of their own");
    let [icon, text] = cells(contacts) else { panic!("an icon and a text: {contacts:?}") };
    assert_eq!(icon.width, Some(Length::Px(30)));
    assert!(matches!(icon.blocks.first().map(|b| &b.kind), Some(BlockKind::Image { .. })));
    assert_eq!(text.blocks.first().map(|b| b.text()).as_deref(), Some("+1 000 000 00 00"));
    let social = table_in(&right.blocks, 0).expect("the social icons are a table");
    let spacer = social.rows.first().and_then(|row| row.cells.first()).expect("a spacer row");
    assert_eq!((spacer.colspan, spacer.padding), (3, Some(Insets { top: 27, right: 0, bottom: 0, left: 0 })));
}

fn tables_of(html: &str) -> usize {
    parse(html).iter().filter(|b| matches!(b.kind, BlockKind::Table(_))).count()
}

#[test]
fn a_blank_cell_is_a_spacer_only_by_padding_its_own_style_gives() {
    assert_eq!(tables_of(r#"<table cellpadding="4"><tr><td></td><td>&nbsp;</td></tr></table>"#), 0);
    assert_eq!(tables_of(r#"<table border="1" cellpadding="4"><tr><td></td></tr><tr><td></td></tr></table>"#), 0);
    let spaced = parse(r#"<table><tr><td>A</td><td>B</td></tr><tr><td colspan="2" style="padding:27px 0 0 0">&nbsp;</td></tr></table>"#);
    let table = table_in(&spaced, 0).expect("a table");
    assert_eq!(table.rows.len(), 2, "{table:?}");
    assert!(table.rows.iter().flat_map(|r| &r.cells).any(|c| c.spacer));
}

#[test]
fn a_spacer_row_in_a_column_of_one_keeps_its_room() {
    let html = r#"<table><tr><td>Example Ltd</td></tr><tr><td style="padding:27px 0 0 0;font-size:1px;line-height:1px">&nbsp;</td></tr><tr><td><img src="cid:a@quillon.example" width="44" height="44"></td></tr></table>"#;
    let blocks = parse(html);
    let picture = blocks.iter().find(|b| matches!(b.kind, BlockKind::Image { .. })).expect("the picture");
    assert!(picture.gap >= 27, "{blocks:?}");
}

#[test]
fn a_spacer_row_in_a_column_of_one_is_as_tall_as_its_padding_and_spacers_add_up() {
    let picture_gap = |spacers: &str| {
        let html = format!(
            r#"<table><tr><td>Example Ltd</td></tr>{spacers}<tr><td><img src="cid:a@quillon.example" width="44" height="44"></td></tr></table>"#
        );
        let blocks = parse(&html);
        blocks.iter().find(|b| matches!(b.kind, BlockKind::Image { .. })).map(|b| b.gap).expect("the picture")
    };
    let spacer = |padding: &str| format!(r#"<tr><td style="padding:{padding};font-size:1px;line-height:1px">&nbsp;</td></tr>"#);
    assert!(picture_gap(&spacer("10px 0 20px")) >= 30);
    assert!(picture_gap(&format!("{}{}", spacer("10px 0 0"), spacer("10px 0 0"))) >= 20);
}

#[test]
fn every_read_keeps_the_same_spacers() {
    for html in [
        r#"<table><tr><td>A</td><td>B</td></tr><tr><td colspan="2" style="padding:20px;font-size:0">X</td></tr></table>"#,
        r#"<table><tr><td>A</td><td>B</td></tr><tr><td colspan="2" style="padding:20px;font-size:1px">&nbsp;</td></tr></table>"#,
    ] {
        let rows = |blocks: &[crate::Block]| table_in(blocks, 0).map(|t| t.rows.len());
        let pane = rows(&parse(html));
        assert_eq!(rows(&crate::parse_text(html)), pane, "{html}");
        assert_eq!(rows(&crate::parse_text_with_tables(html, None)), pane, "{html}");
    }
}

const FOOT_SPACER: &str = r#"<table><tr><td style="padding:10px 0 20px;font-size:1px;line-height:1px">&nbsp;</td></tr></table>"#;

#[test]
fn a_spacer_row_at_the_foot_of_a_cell_keeps_its_room_below_it() {
    for table in ["<table>", r#"<table cellpadding="0">"#] {
        let html = format!(r#"{table}<tr><td>Example Ltd{FOOT_SPACER}</td></tr></table><img src="cid:a@quillon.example" width="44" height="44">"#);
        let blocks = parse(&html);
        let picture = blocks.iter().find(|b| matches!(b.kind, BlockKind::Image { .. })).expect("the picture");
        assert!(picture.gap >= 30, "{table}: {blocks:?}");
    }
}

#[test]
fn a_spacer_row_at_the_foot_of_a_column_is_room_at_the_foot_of_its_cell() {
    let html = format!(r#"<table cellpadding="0"><tr><td>Example Ltd{FOOT_SPACER}</td><td>B</td></tr></table>"#);
    let blocks = parse(&html);
    let table = table_in(&blocks, 0).expect("a table");
    let first = cells(table).first().expect("a cell");
    assert_eq!((first.room_below, first.padding.map(|p| p.bottom)), (30, Some(0)), "{table:?}");
}

#[test]
fn a_margin_at_the_foot_of_a_cell_is_no_room_below_it() {
    let html = r#"<table><tr><td><p style="margin:0 0 20px">Example Ltd</p></td><td>B</td></tr></table>"#;
    let blocks = parse(html);
    let table = table_in(&blocks, 0).expect("a table");
    let first = cells(table).first().expect("a cell");
    assert_eq!((first.room_below, first.padding), (0, None), "{table:?}");
}

#[test]
fn a_cell_that_says_nothing_of_its_room_keeps_the_readers_room_under_a_spacer_row() {
    let html = format!(r##"<table bgcolor="#eeeeee"><tr><td>Example Ltd{FOOT_SPACER}</td><td>B</td></tr></table>"##);
    let blocks = parse(&html);
    let table = table_in(&blocks, 0).expect("a table");
    let first = cells(table).first().expect("a cell");
    assert_eq!((first.room_below, first.padding), (30, None), "{table:?}");
}

#[test]
fn a_cell_of_nothing_but_a_spacer_table_is_a_spacer_row() {
    let spacer = r#"<table><tr><td style="padding:27px 0 0 0;font-size:1px;line-height:1px">&nbsp;</td></tr></table>"#;
    let picture = r#"<img src="cid:a@quillon.example" width="44" height="44">"#;
    let blocks = parse(&format!("<table><tr><td>Example Ltd</td></tr><tr><td>{spacer}</td></tr><tr><td>{picture}</td></tr></table>"));
    let shown = blocks.iter().find(|b| matches!(b.kind, BlockKind::Image { .. })).expect("the picture");
    assert!(shown.gap >= 27, "{blocks:?}");
    let grid = parse(&format!("<table><tr><td>A</td><td>B</td></tr><tr><td colspan=\"2\">{spacer}</td></tr><tr><td>C</td><td>D</td></tr></table>"));
    let table = table_in(&grid, 0).expect("a table");
    assert_eq!(table.rows.len(), 3, "{table:?}");
    assert!(table.rows.get(1).is_some_and(|r| r.cells.iter().any(|c| c.spacer)), "{table:?}");
}

#[test]
fn spacer_room_at_the_foot_of_a_cell_outlasts_the_tables_round_it() {
    let column = format!(r#"<table><tr><td>Example Ltd{FOOT_SPACER}</td></tr></table>"#);
    let html = format!(r#"<table><tr><td>{column}</td><td>B</td></tr></table>"#);
    let blocks = parse(&html);
    let table = table_in(&blocks, 0).expect("a table");
    assert_eq!(cells(table).first().map(|c| c.room_below), Some(30), "{table:?}");
}

#[test]
fn spacer_room_and_padding_together_stay_within_the_most_room_a_cell_has() {
    let html = format!(r#"<table><tr><td style="padding:0 0 60px">Example Ltd{FOOT_SPACER}</td><td>B</td></tr></table>"#);
    let blocks = parse(&html);
    let table = table_in(&blocks, 0).expect("a table");
    let first = cells(table).first().expect("a cell");
    let bottom = first.padding.map_or(0, |p| p.bottom);
    assert_eq!(u16::from(bottom) + u16::from(first.room_below), u16::from(crate::MAX_BOX_PX), "{table:?}");
}

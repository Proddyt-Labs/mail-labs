// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The composer's table read (`parse_text_with_tables`) gives its grid only where it shows
//! nothing the reading pane's read leaves out.

use super::*;

fn own(link: &str) -> Option<String> {
    Some(link.to_string())
}

/// The paste and the draft of `html` (its tables marked as a draft's own), each with the pane's
/// read of it.
fn reads(html: &str) -> [(Vec<Block>, Vec<Block>, &'static str); 2] {
    let draft = html.replace("<table", "<table data-mailcraft-grid=\"1\"");
    [
        (parse_text_with_tables(html, None), parse_text(html), "a paste"),
        (parse_text_with_tables(&draft, Some(own)), parse_text_own(&draft, own), "a draft"),
    ]
}

fn grid(blocks: &[Block]) -> Option<&Table> {
    blocks.iter().find_map(|b| match &b.kind {
        BlockKind::Table(t) if t.compose_grid => Some(t),
        _ => None,
    })
}

#[test]
fn what_the_pane_hides_in_a_table_is_neither_shown_nor_linked_in_the_composer() {
    let inputs = [
        // A row group's tag in a cell's hidden element.
        "<table><tr><td>shown <div hidden></tbody>SECRET</div> after</td></tr></table>",
        // A picture's description under a row's tiny font, the row ended at a row group's tag.
        "<table><tr style=\"font-size:0\"><td></tbody><img alt=\"SECRET\"></td></tr></table>",
        // A link the pane doesn't give the word.
        "<table><td><table></table><tbody><a href=\"https://example.org/SECRET\"><tr>word",
    ];
    for html in inputs {
        for (read, pane, name) in reads(html) {
            assert!(!format!("{pane:?}").contains("SECRET"), "the pane hides it: {html}");
            assert!(!format!("{read:?}").contains("SECRET"), "{name} of {html}: {read:?}");
        }
    }
}

#[test]
fn a_table_that_shows_nothing_gives_the_composer_no_table() {
    for html in [
        "<p>hi</p><table hidden style=\"border:2px solid #A10005\" cellpadding=\"9\"><tr><td>s1</td><td>s2</td></tr><tr><td>s3</td></tr></table>",
        "<p>hi</p><div style=\"display:none\"><table border=\"1\"><tr><td>s</td><td>t</td></tr></table></div>",
        "<p>hi</p><table style=\"visibility:hidden\"><tr><td>x</td></tr></table>",
        "<p>hi</p><table><tr><td style=\"font-size:0\">a</td><td style=\"font-size:0\">b</td></tr></table>",
    ] {
        for (read, pane, name) in reads(html) {
            assert!(!pane.iter().any(|b| matches!(b.kind, BlockKind::Table(_))), "the pane shows no table: {html}");
            assert!(!read.iter().any(|b| matches!(b.kind, BlockKind::Table(_))), "{name} of {html}: {read:?}");
            assert!(!format!("{read:?}").contains("Rgb(161, 0, 5)"), "{name} of {html}: {read:?}");
        }
    }
}

#[test]
fn what_else_the_pane_doesnt_show_falls_back_too() {
    // A written-out list number the pane hides, a list's start it doesn't give the item, and a
    // frame's colour it leaves out.
    let inputs = [
        (
            "<table><tr><td><div hidden></tbody><p style=\"mso-list:l0 level1 lfo1\"><span style=\"mso-list:Ignore\">4242.</span></td>visible</p></tr></table>",
            "4242",
        ),
        ("<table><ol start=123><tr><td></tbody><li>word", "Number(123)"),
        ("<table><td>t</tbody><figure style=\"border:1px solid #A10017\"></th>u", "Rgb(161, 0, 23)"),
    ];
    for (html, word) in inputs {
        for (read, pane, name) in reads(html) {
            assert!(!format!("{pane:?}").contains(word), "the pane leaves it out: {html}");
            assert!(!format!("{read:?}").contains(word), "{name} of {html}: {read:?}");
        }
    }
}

/// A written-out marker the grid shows and the pane doesn't is more, whatever else agrees (the
/// list number above is also caught as a number).
#[test]
fn a_written_out_marker_only_the_grid_shows_is_more() {
    let seen = |after: Vec<(usize, String)>| Seen { put: vec![false; 4], after, ..Seen::default() };
    let (grid, pane) = (seen(vec![(2, "4242.\u{a0}".to_string())]), seen(Vec::new()));
    assert!(!shows_no_more(&grid, &[], &pane, &[]));
    assert!(shows_no_more(&pane, &[], &grid, &[]));
}

#[test]
fn a_link_on_white_space_a_text_colour_and_a_rule_the_pane_leaves_out_fall_back() {
    let inputs = [
        (
            "<table><td></tbody><a href=\"https://example.org/SECRET\"><table style=\"display:none\" role=\"presentation\"><table></table></table></tr>&nbsp;<a href=\"https://example.org/ok\">visible</a>",
            "SECRET",
        ),
        ("<table><td><thead hidden><table></table><label style=\"color:#5a0020\"><table></table><td>visible", "Rgb(90, 0, 32)"),
        ("<style>tr{display:none}</style><table><tr></tfoot><td colspan=\"9\"><hr>", "compose_grid: true"),
    ];
    for (html, word) in inputs {
        for (read, pane, name) in reads(html) {
            assert!(!format!("{pane:?}").contains(word), "the pane leaves it out: {html}");
            assert!(!format!("{read:?}").contains(word), "{name} of {html}: {read:?}");
        }
    }
}

/// Each part of [`shows_no_more`] on its own: a grid read holding one thing more than the pane's
/// is more, and the same reads otherwise are not.
#[test]
fn each_part_of_the_check_holds_on_its_own() {
    let seen = || Seen { put: vec![false; 3], ..Seen::default() };
    let red = Some(Rgb(1, 2, 3));
    let picture = |src: &str| {
        Some(Box::new(BgPicture {
            src: src.to_string(),
            data: None,
            repeat: Default::default(),
            position: Default::default(),
            size: Default::default(),
        }))
    };
    let para = |span: Span| Block::new(BlockKind::Paragraph, vec![span]);
    let table = |table: Table| Block::new(BlockKind::Table(table), Vec::new());
    let cell = |cell: Cell| table(Table { rows: vec![Row { cells: vec![cell] }], ..Table::default() });
    let line = Line { color: red, ..Line::THIN };
    // What a block shows is in its look, token by token: each of these has another.
    let look = |b: &Block| (block_key(b), b.spans.iter().map(span_key).collect::<Vec<_>>());
    let x = Span::plain("x");
    let looked: Vec<(&str, Block)> = vec![
        ("block line", Block { line, ..para(x.clone()) }),
        ("font", para(Span { font: Some("Serif".into()), ..x.clone() })),
        ("text colour", para(Span { color: red, ..x.clone() })),
        ("span background", para(Span { background: red, ..x.clone() })),
        ("size", para(Span { size: Some(30), ..x.clone() })),
        ("bold", para(Span { bold: true, ..x.clone() })),
        ("italic", para(Span { italic: true, ..x.clone() })),
        ("underline", para(Span { underline: true, ..x.clone() })),
        ("alignment", Block { align: Align::Right, ..para(x.clone()) }),
        ("indent", Block { inset: [20, 0], ..para(x.clone()) }),
        ("quote", Block { quote: 1, ..para(x.clone()) }),
        ("heading", Block::new(BlockKind::Heading(1), vec![x.clone()])),
        ("bullet", Block::new(BlockKind::ListItem { marker: Marker::Bullet, depth: 0 }, vec![x.clone()])),
        ("label", Block::new(BlockKind::ListItem { marker: Marker::Label("L".into()), depth: 0 }, vec![x.clone()])),
        ("number", Block::new(BlockKind::ListItem { marker: Marker::Number(7), depth: 0 }, vec![x.clone()])),
        ("picture", Block::new(BlockKind::Image { src: "cid:p".into(), width: None, height: None, link: None, data: None }, vec![x.clone()])),
    ];
    let plain = para(x.clone());
    for (name, block) in looked {
        assert_ne!(look(&block), look(&plain), "{name}");
    }
    let number = |n| Block::new(BlockKind::ListItem { marker: Marker::Number(n), depth: 0 }, vec![x.clone()]);
    assert_ne!(look(&number(7)), look(&number(8)), "another number");
    let lined = |line| Block { line, ..para(x.clone()) };
    assert_ne!(look(&lined(line)), look(&lined(Line::THIN)), "a line's colour");
    // The tables' own marks.
    let cases: Vec<(&str, Block)> = vec![
        ("table background", table(Table { background: red, ..Table::default() })),
        ("table lines", table(Table { lines: [line; 4], ..Table::default() })),
        ("table picture", table(Table { bg_picture: picture("cid:t"), ..Table::default() })),
        ("cell background", cell(Cell { background: red, ..Cell::default() })),
        ("cell lines", cell(Cell { lines: [line; 4], ..Cell::default() })),
        ("cell picture", cell(Cell { bg_picture: picture("cid:c"), ..Cell::default() })),
        ("in a cell", cell(Cell { blocks: vec![cell(Cell { background: red, ..Cell::default() })], ..Cell::default() })),
    ];
    let plain = [para(Span::plain("x"))];
    assert!(shows_no_more(&seen(), &plain, &seen(), &plain));
    for (name, block) in cases {
        assert!(!shows_no_more(&seen(), &[block], &seen(), &plain), "{name}");
    }
    let cut = Seen { cut: Some(1), ..seen() };
    assert!(!shows_no_more(&cut, &plain, &seen(), &plain), "cut");
    let short = Seen { put: vec![false; 2], ..seen() };
    assert!(!shows_no_more(&short, &plain, &seen(), &plain), "fewer tokens");
    let put = Seen { put: vec![false, true, false], ..seen() };
    assert!(!shows_no_more(&put, &plain, &seen(), &plain), "a token put");
    let linked = Seen { links: vec![(1, "https://example.org/".into())], ..seen() };
    assert!(!shows_no_more(&linked, &plain, &seen(), &plain), "a link");
    let looks = Seen { looks: vec![(1, span_key(&x), block_key(&para(x.clone())))], ..seen() };
    assert!(!shows_no_more(&looks, &plain, &seen(), &plain), "a look");
    assert!(shows_no_more(&seen(), &plain, &looks, &plain), "a look the pane has");
    let unshown = Seen { unshown_cell: true, ..seen() };
    assert!(!shows_no_more(&unshown, &plain, &seen(), &plain), "a cell not all shown");
}

#[test]
fn past_the_rows_or_columns_read_the_pane_read_is_given() {
    // (The last row one too many, and empty: the cap of rows is what stops the read.)
    let rows = format!("<table>{}<tr></tr><tr></tr></table>", "<tr><td>x</td><td>y</td></tr>".repeat(MAX_TABLE_ROWS - 1));
    let columns = format!("<table><tr>{}</tr><tr><td>y</td></tr></table>", "<td>x</td>".repeat(MAX_TABLE_COLUMNS + 1));
    for html in [rows, columns] {
        for (read, _, name) in reads(&html) {
            assert!(grid(&read).is_none(), "{name}");
        }
    }
}

/// A grid given only where every token keeps the look the pane gives it, and every cell kept
/// shows all it holds.
#[test]
fn a_look_or_a_cell_the_pane_doesnt_give_falls_back() {
    let inputs = [
        // A size of a paragraph the pane's read had ended.
        "<table><td><td colspan=\"2\">A<td> </span><tbody><button>B</button><p style=\"font-size:61px\"></td></td><font color=\"#2662ca\" face=\"F\"> C <sup>D</sup>",
        // A font the pane's read gives another.
        "<table>A<font face=\"X\"> <td><img alt=\"P\" src=\"https://e.example/p.png\" width=\"20\" height=\"20\"><font face=\"Y\"><tfoot>B",
        // A list's number the pane doesn't give this word, though it gives it another.
        "<ol start=123><li>safe</li></ol><table><ol start=123><tr><td></tbody><li>word",
        // Cells whose text the pane hides, and their spans and header.
        "<table><tr><td>Hi</td></tr><tr><th style=\"font-size:0\" colspan=\"7\" rowspan=\"3\" align=\"right\">SECRET</th></tr><tr><td style=\"visibility:hidden\" colspan=\"5\">S2</td></tr></table>",
        // A row of no cells.
        "<table><tr><td>a</td></tr><tr></tr><tr><td>b</td></tr></table>",
        // A cell holding something hidden, hidden alike in both reads.
        "<table><tr><td>a<span hidden>S</span></td><td>b</td></tr></table>",
        // An empty cell hidden in its place, and one whose text is too small.
        "<table><tr><td>Hi</td><td style=\"visibility:hidden\" colspan=\"5\"></td></tr></table>",
        "<table><tr><td>Hi</td><td style=\"font-size:1px\" colspan=\"5\">x</td></tr></table>",
        // A link on blank text too small to read.
        "<table><tr><td>Hi</td></tr><tr><td style=\"font-size:1px\"><a href=\"https://example.org/SECRET\">&nbsp;</a></td></tr></table>",
    ];
    for html in inputs {
        for (read, pane, name) in reads(html) {
            assert_eq!(read, pane, "{name} of {html}");
        }
    }
}

#[test]
fn a_link_the_pane_gives_another_word_doesnt_come_to_this_one() {
    let html = "<a href=\"https://example.org/target\">safe</a><table><td><table></table><tbody><a href=\"https://example.org/target\"><tr>word";
    for (read, pane, name) in reads(html) {
        let linked = |blocks: &[Block]| {
            let mut spans: Vec<&Span> = Vec::new();
            let mut todo = vec![blocks];
            while let Some(blocks) = todo.pop() {
                for block in blocks {
                    spans.extend(&block.spans);
                    if let BlockKind::Table(t) = &block.kind {
                        todo.extend(t.rows.iter().flat_map(|r| &r.cells).map(|c| &c.blocks[..]));
                    }
                }
            }
            spans.iter().any(|s| s.text.contains("word") && s.link.is_some())
        };
        assert!(!linked(&pane), "the pane leaves the word unlinked");
        assert!(!linked(&read), "{name}: {read:?}");
    }
}

#[test]
fn past_the_cells_read_the_pane_read_is_given() {
    let row = format!("<tr>{}</tr>", "<td>x</td>".repeat(25));
    let html = format!("<table>{}<tr><td><div hidden></tbody>SECRET</div></td></tr></table>", row.repeat(MAX_CELLS / 25 + 1));
    for (read, _, name) in reads(&html) {
        assert!(grid(&read).is_none(), "{name}");
        assert!(!format!("{read:?}").contains("SECRET"), "{name}");
    }
}

/// The look of each token is compared, not where its block ends: a row ended at a row group's
/// tag in the grid and further on in the pane's read keeps its grid.
#[test]
fn a_grid_whose_blocks_end_elsewhere_keeps_it() {
    for (read, _, name) in reads("<table><tr><td>a</tbody>b</td></tr><tr><td>c</td></tr></table>") {
        assert!(grid(&read).is_some(), "{name}: {read:?}");
    }
}

/// A newsletter's spacer cell (a no-break space too small to read) hides nothing.
#[test]
fn a_spacer_cell_keeps_the_grid() {
    let html = "<table width=600><tr><td>Hello there</td></tr><tr><td height=10 style=\"font-size:1px;line-height:1px\">&nbsp;</td></tr><tr><td>Second line</td></tr></table>";
    for (read, _, name) in reads(html) {
        assert!(grid(&read).is_some_and(|t| t.rows.len() == 3), "{name}: {read:?}");
    }
}

#[test]
fn a_spreadsheets_hidden_spacer_row_keeps_its_grid() {
    let html = "<table border=0 cellpadding=0 cellspacing=0 width=128 style='border-collapse:collapse;width:96pt'>\r\n <tr height=20 style='height:15.0pt'>\r\n  <td height=20 width=64 style='height:15.0pt;width:48pt'>a</td>\r\n  <td width=64 style='width:48pt'>1</td>\r\n </tr>\r\n <tr height=20 style='height:15.0pt'>\r\n  <td height=20 style='height:15.0pt'>b</td>\r\n  <td bgcolor=\"#FFFF00\">2</td>\r\n </tr>\r\n <![if supportMisalignedColumns]>\r\n <tr height=0 style='display:none'>\r\n  <td width=64 style='width:48pt'></td>\r\n  <td width=64 style='width:48pt'></td>\r\n </tr>\r\n <![endif]>\r\n</table>";
    for (read, _, name) in reads(html) {
        let kept = grid(&read);
        assert!(kept.is_some_and(|t| t.rows.len() >= 2 && t.rows.iter().take(2).all(|r| r.cells.len() == 2)), "{name}: {read:?}");
    }
}

#[test]
fn a_hidden_row_leaves_the_grid_with_the_rows_that_show() {
    let html = "<table><tr><td>A</td></tr><tr style='display:none'><td>B</td></tr><tr><td>C</td></tr></table>";
    for (read, _, name) in reads(html) {
        assert_eq!(grid(&read).map(|t| t.rows.len()), Some(2), "{name}: {read:?}");
    }
}

/// Every id (`zt1z` a text, `za1z` a picture's description, `zl1z` a link's address) in `blocks`.
fn ids(blocks: &[Block]) -> std::collections::BTreeSet<String> {
    let all = format!("{blocks:?}");
    let mut out = std::collections::BTreeSet::new();
    for (at, _) in all.match_indices('z') {
        let rest = all.get(at.saturating_add(1)..).unwrap_or_default();
        let digits = rest.get(1..).unwrap_or_default().chars().take_while(char::is_ascii_digit).count();
        let id = rest.get(..1 + digits).unwrap_or_default();
        if digits > 0 && id.starts_with(['t', 'a', 'l']) && rest.get(1 + digits..).is_some_and(|r| r.starts_with('z')) {
            out.insert(format!("z{id}z"));
        }
    }
    out
}

// (Row groups, rows and hidden elements more often: the grid ends rows at them.)
const NAMES: &[&str] = &[
    "tbody", "thead", "tfoot", "tbody", "table", "tr", "tr", "td", "th", "tbody", "thead", "tfoot", "caption", "div", "span", "p", "ul", "ol", "li",
    "font", "b", "a",
];
const ATTRS: &[&str] = &[
    "",
    " hidden",
    " hidden",
    " style=\"font-size:0\"",
    " style=\"display:none\"",
    " style=\"font-size:0\"",
    " style=\"font-size:10px\"",
    " style=\"font-size:20%\"",
    " style=\"display:table-row\"",
    " style=\"display:table-cell\"",
    " style=\"mso-list:l0 level1 lfo1\"",
    " style=\"mso-list:Ignore\"",
    " style=\"list-style-type:'zt#z'\"",
    " style=\"visibility:hidden\"",
    " bgcolor=\"#123456\"",
    " rowspan=\"3\"",
    " colspan=\"2\"",
];

/// HTML from `pieces`, each text, description and link with an id of its own.
fn render(pieces: &[(u8, u8, u8)]) -> String {
    let mut out = String::new();
    for (n, &(name, attr, how)) in pieces.iter().enumerate() {
        let name = NAMES.get(usize::from(name) % NAMES.len()).copied().unwrap_or("div");
        let attr = ATTRS.get(usize::from(attr) % ATTRS.len()).copied().unwrap_or("").replace('#', &n.to_string());
        match how % 6 {
            0 | 1 => out.push_str(&format!("<{name}{attr}>")),
            2 => out.push_str(&format!("</{name}>")),
            3 => out.push_str(&format!("zt{n}z ")),
            4 => out.push_str(&format!("<img alt=\"za{n}z\"{attr}>")),
            _ => out.push_str(&format!("<a href=\"https://example.org/zl{n}z\"{attr}>")),
        }
    }
    out
}

proptest::proptest! {
    /// Nothing the pane's read leaves out (a text, a picture's description, a link's address)
    /// reaches what the composer's table read gives, for a paste and for a draft.
    #[test]
    fn the_composers_table_read_shows_no_id_the_pane_leaves_out(
        pieces in proptest::collection::vec((0u8..=255, 0u8..=255, 0u8..=255), 8..64)
    ) {
        let html = format!("<table><tr><td>{}", render(&pieces));
        for (read, pane, name) in reads(&html) {
            let (read, pane) = (ids(&read), ids(&pane));
            proptest::prop_assert!(read.is_subset(&pane), "{} of {} shows {:?}", name, html, read.difference(&pane).collect::<Vec<_>>());
        }
    }
}

#[test]
fn ids_are_read_back() {
    let blocks = parse_text("<p>zt1z <a href=\"https://example.org/zl22z\">x</a> <img alt=\"za3z\"> z9z ztz</p>");
    assert_eq!(ids(&blocks).into_iter().collect::<Vec<_>>(), ["za3z", "zl22z", "zt1z"]);
}

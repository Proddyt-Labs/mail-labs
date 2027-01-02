// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #3249: one cell copied in a spreadsheet is pasted as text in the line, not as a table.

use super::{ImgRef, from_html_for_compose, from_html_with_pasted_pictures, to_html};
use mailcraft_model::rich::{Align, ListKind, RichText};

/// What Excel puts on the clipboard around `cells`, whole, as macOS and Linux hand it over.
fn excel(cells: &str) -> String {
    format!(
        "<html xmlns:o=\"urn:schemas-microsoft-com:office:office\"\r\nxmlns=\"http://www.w3.org/TR/REC-html40\">\r\n<head>\r\n\
         <meta name=ProgId content=Excel.Sheet>\r\n<style>\r\n<!--table\r\n\t{{mso-displayed-decimal-separator:\"\\.\";}}\r\n\
         br\r\n\t{{mso-data-placement:same-cell;}}\r\n.xl65\r\n\t{{color:red;font-weight:700;font-style:italic;mso-number-format:\"0\\.00\";text-align:right;}}\r\n\
         -->\r\n</style>\r\n</head>\r\n<body>\r\n<table border=0 cellpadding=0 cellspacing=0 width=64 style='border-collapse:collapse;width:48pt'>\r\n\
         <!--StartFragment-->\r\n <col width=64 style='width:48pt'>\r\n <tr height=20 style='height:15.0pt'>\r\n  {cells}\r\n </tr>\r\n<!--EndFragment-->\r\n</table>\r\n</body>\r\n</html>"
    )
}

/// Calc's table around `cells`, with the head it writes.
fn calc(cells: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head>\n <meta name=\"generator\" content=\"LibreOffice 7.6.0.3 (Linux)\"/>\n <style type=\"text/css\">\n  \
         body,div,table,thead,tbody,tfoot,tr,th,td,p {{ font-family:\"Liberation Sans\"; font-size:x-small }}\n </style>\n</head><body>\n\
         <table cellspacing=\"0\" border=\"0\">\n <colgroup width=\"85\"></colgroup>\n <tr>\n  {cells}\n </tr>\n</table>\n</body></html>"
    )
}

/// Each way the one cell `cell` comes: on Windows with and without its row, whole from Excel, from
/// Calc, and from Google Sheets.
fn ways(cell: &str) -> [String; 5] {
    [
        format!("\r\n  {cell}\r\n"),
        format!("\r\n <col width=64>\r\n <tr height=20>\r\n  {cell}\r\n </tr>\r\n"),
        excel(cell),
        calc(cell),
        format!("<google-sheets-html-origin><table data-sheets-root=\"1\"><tbody><tr>{cell}</tr></tbody></table></google-sheets-html-origin>"),
    ]
}

fn tables(text: &RichText) -> usize {
    text.paragraphs().iter().flat_map(|p| &p.runs).filter(|run| run.table.is_some()).count()
}

#[test]
fn one_cell_is_text_with_its_look() {
    let cell = r##"<td height=20 align=right style='height:15.0pt'><b>PC55</b> <i>HP</i> <font color="#ff0000">red</font> <a href="https://example.org/pc55">page</a></td>"##;
    for html in ways(cell) {
        let pasted = from_html_for_compose(&html);
        assert_eq!((tables(&pasted), pasted.text().as_str(), pasted.paragraphs().len()), (0, "PC55 HP red page", 1), "{html}");
        assert!(pasted.all(0, 4, |s| s.bold).unwrap() && pasted.all(5, 7, |s| s.italic).unwrap(), "{html}");
        assert!(pasted.all(8, 11, |s| s.color.as_deref() == Some("#ff0000")).unwrap(), "{html}");
        assert!(pasted.all(12, 16, |s| s.link.as_deref() == Some("https://example.org/pc55")).unwrap(), "{html}");
        // How it sat in its cell (a number at the right) is the cell's, not the sentence's.
        assert_eq!(pasted.paragraphs()[0].align, Align::Left, "{html}");
    }
}

#[test]
fn the_look_a_style_sheet_gives_the_cell_comes_with_its_text() {
    let pasted = from_html_for_compose(&excel("<td class=xl65 height=20 width=64>12.30</td>"));
    assert_eq!((tables(&pasted), pasted.text().as_str()), (0, "12.30"));
    assert!(pasted.all(0, 5, |s| s.bold && s.italic && s.color.as_deref() == Some("#ff0000")).unwrap());
    assert_eq!(pasted.paragraphs()[0].align, Align::Left);
}

#[test]
fn one_cell_of_several_lines_keeps_its_line_breaks() {
    for html in ways("<td height=40 width=64 align=center>12 Mill Lane<br>\r\n    Exampleton</td>") {
        let pasted = from_html_for_compose(&html);
        assert_eq!((tables(&pasted), pasted.text().as_str()), (0, "12 Mill Lane\nExampleton"), "{html}");
        assert!(pasted.paragraphs().iter().all(|p| p.align == Align::Left && p.list == ListKind::None), "{html}");
    }
}

#[test]
fn a_merged_cell_is_one_cell() {
    for html in ways("<td colspan=2 rowspan=2 height=40 width=128>Total</td></tr><tr height=20>") {
        let pasted = from_html_for_compose(&html);
        assert_eq!((tables(&pasted), pasted.text().as_str()), (0, "Total"), "{html}");
    }
}

#[test]
fn two_cells_are_a_table_in_a_row_a_column_or_with_one_empty() {
    for cells in ["<td>a</td><td>b</td>", "<td>a</td></tr><tr><td>b</td>", "<td>a</td><td></td>", "<td></td></tr><tr><td>b</td>"] {
        for html in ways(cells) {
            let pasted = from_html_for_compose(&html);
            assert_eq!(tables(&pasted), 1, "{html}");
        }
    }
}

/// The fill behind a cell is the cell's: it is not made into a highlight of the text.
#[test]
fn a_cells_background_stays_behind() {
    for html in ways("<td style='background:#FFFF00;mso-pattern:black none' bgcolor=\"#FFFF00\">Due</td>") {
        let pasted = from_html_for_compose(&html);
        assert_eq!((tables(&pasted), pasted.text().as_str()), (0, "Due"), "{html}");
        assert!(!to_html(&pasted).to_ascii_lowercase().contains("ffff00"), "{html}");
    }
}

/// Nothing is made of an empty cell, whatever its number format: the text beside it is pasted then.
#[test]
fn an_empty_cell_is_nothing() {
    for cell in ["<td></td>", "<td height=20 class=xl65 width=64></td>", "<td sdnum=\"1033;0;0.00\"><br></td>"] {
        for html in ways(cell) {
            assert!(from_html_for_compose(&html).is_empty(), "{html}");
        }
    }
}

#[test]
fn what_one_cell_holds_goes_in_as_what_it_is() {
    for html in ways("<td align=right><p>One</p><ul><li>two</li></ul><table><tr><td>3</td><td>4</td></tr></table></td>") {
        let pasted = from_html_for_compose(&html);
        assert!(pasted.to_plain().starts_with("One\n"), "{html}: {:?}", pasted.to_plain());
        assert!(pasted.paragraphs().iter().any(|p| p.list == ListKind::Bullet && p.runs.iter().any(|r| r.text == "two")), "{html}");
        assert_eq!(tables(&pasted), 1, "the table in the cell: {html}");
    }
    for html in ways("<td align=right>before <img src=\"cid:pasted-0\"> after</td>") {
        let mut claim = |img: &ImgRef| (img.cid == "pasted-0").then_some(7);
        let pasted = from_html_with_pasted_pictures(&html, true, &mut claim);
        assert_eq!((tables(&pasted), pasted.pictures(), pasted.paragraphs().len()), (0, vec![7], 1), "{html}");
        assert_eq!(pasted.paragraphs()[0].align, Align::Left, "{html}");
    }
}

/// A table of one cell with no spreadsheet's mark stays one: a box someone drew, one copied in
/// MailCraft itself, or one with words around it.
#[test]
fn a_one_cell_table_of_no_spreadsheet_stays_a_table() {
    let own = to_html(&from_html_for_compose("<table><tr><td>Note</td></tr></table>"));
    assert!(own.contains("data-mailcraft-grid"), "{own}");
    let around = excel("<td>Note</td>").replace("</body>", "<p>and words</p></body>");
    let word = "<html><head><meta name=ProgId content=Word.Document></head><body><table class=MsoTableGrid><tr><td><p>Note</p></td></tr></table></body></html>";
    for html in ["<table><tr><td>Note</td></tr></table>", own.as_str(), around.as_str(), word] {
        assert_eq!(tables(&from_html_for_compose(html)), 1, "{html}");
    }
}

proptest::proptest! {
    #[test]
    fn any_cells_are_read_without_a_panic(
        html in "(<(/)?(table|tr|td|th|col|tbody|br|p|ul|li|b|meta|style)( name=ProgId content=Excel.Sheet| sdval=1| align=right| colspan=9| rowspan=0| hidden)*>|word |é|<!--|-->){0,40}"
    ) {
        let _ = from_html_for_compose(&html);
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{COPIED_CELL_MARK, CopiedCells, copied_cells};

#[test]
fn cells_with_no_table_around_them_are_loose() {
    for html in ["<td>a</td>", "\r\n <TR height=20><td>a</td></TR>", "<!-- c --><col width=9><tr><td>a</td></tr>", "<tbody><tr><th>a"] {
        assert_eq!(copied_cells(html), Some(CopiedCells::Loose), "{html}");
    }
    for html in [
        "",
        "words",
        "words <td>a</td>",
        "<p>a</p><td>b</td>",
        "</p><td>b</td>",
        "<track><td>b</td>",
        "&lt;td>a",
        "<table><tr><td>a</td></tr></table>",
    ] {
        assert_eq!(copied_cells(html), None, "{html}");
    }
}

#[test]
fn a_spreadsheets_table_is_told_by_its_marks() {
    let table = "<table><tr><td>a</td></tr></table>";
    for html in [
        format!("<html><head><meta name=ProgId content=Excel.Sheet></head><body>{table}</body></html>"),
        format!("{COPIED_CELL_MARK}{table}"),
        format!("<HTML><META content=\"excel.sheet\" name='progid'>{table}"),
        "<table data-sheets-root=\"1\"><tr><td>a</td></tr></table>".to_string(),
        "<table><tr><td data-sheets-value=\"{}\">a</td></tr></table>".to_string(),
        "<table><tr><td sdval=\"12\" sdnum=\"1033;\">12</td></tr></table>".to_string(),
        format!("<style type=\"text/css\">\n  body,div,table,thead,tbody,tfoot,tr,th,td,p {{ font-size:x-small }}</style>{table}"),
        format!("<STYLE>\n<!-- \nBODY,DIV,TABLE {{}} --></STYLE><meta name=ProgId content=Excel.Sheet>{table}"),
    ] {
        assert_eq!(copied_cells(&html), Some(CopiedCells::Spreadsheet), "{html}");
    }
}

/// A word processor's table, a web page's, one MailCraft wrote, and what only speaks of a
/// spreadsheet, or does so past the first cell.
#[test]
fn no_other_table_is_a_spreadsheets() {
    let table = "<table><tr><td>a</td></tr></table>";
    for html in [
        table.to_string(),
        format!("<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><meta name=ProgId content=Word.Document>{table}"),
        format!(
            "<meta name=\"generator\" content=\"LibreOffice 7.6.0.3 (Linux)\"/><style>\n  @page {{ size: 21cm 29.7cm }}\n  td p {{ }}</style>{table}"
        ),
        table.replace("<table>", "<table data-mailcraft-grid=\"1\" border=\"1\">"),
        format!("<p>&lt;meta name=ProgId content=Excel.Sheet&gt;</p>{table}"),
        format!("<!-- <meta name=ProgId content=Excel.Sheet> -->{table}"),
        "<table><tr><td>a</td><td sdval=\"1\">1</td></tr></table>".to_string(),
    ] {
        assert_eq!(copied_cells(&html), None, "{html}");
    }
}

proptest::proptest! {
    #[test]
    fn any_text_is_read_without_a_panic(html in "(<(/)?(meta|td|tr|table|style)( name=ProgId| content=Excel.Sheet| data-sheets-é| sdval)*>?|<!--|-->|é|\\PC){0,40}") {
        let _ = copied_cells(&html);
    }
}

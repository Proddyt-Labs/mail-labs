// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What pasted HTML says of where its cells came from (#3249). It is a hint and no more: anyone
//! can write the same marks, and all that hangs on it is whether one cell alone is pasted as text
//! in the line or as a table.

use crate::is_blank;
use crate::tokenizer::{Tag, Token, Tokenizer};

/// Cells picked out of a table, as [`copied_cells`] tells them from a table copied whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopiedCells {
    /// Rows or cells with no table around them: the "HTML Format" of the Windows clipboard has its
    /// fragment inside the table then, and the table itself was not copied.
    Loose,
    /// A whole table with a spreadsheet's mark, or [`COPIED_CELL_MARK`].
    Spreadsheet,
}

/// What the clipboard's reader writes before a table it has put back around one copied cell, so
/// that the cell is read with all its table says of it (what is hidden stays out) and only then
/// taken out of it.
pub const COPIED_CELL_MARK: &str = "<meta name=\"mailcraft-copied\" content=\"cell\">";

/// How the style sheet begins that LibreOffice Calc and Apache OpenOffice Calc write with cells
/// (Writer, which names the same generator, begins another way).
const CALC_SHEET: &str = "body,div,table,thead,tbody,tfoot,tr,th,td,p";

/// Whether `html` says that it holds cells picked out of a table: it begins with rows or cells, or
/// carries a spreadsheet's mark no later than its first cell. The marks are Excel's
/// `<meta name=ProgId content=Excel.Sheet>`, Google Sheets' `data-sheets-…` attributes, and
/// Calc's `sdval` and `sdnum` attributes or its style sheet; and [`COPIED_CELL_MARK`].
pub fn copied_cells(html: &str) -> Option<CopiedCells> {
    let mut tokens = Tokenizer::new(html);
    let mut marked = false;
    let mut first = true;
    for token in tokens.by_ref() {
        let tag = match token {
            Token::Open(tag) => tag,
            Token::Text(text) if text.chars().all(is_blank) => continue,
            _ => {
                first = false;
                continue;
            }
        };
        if first && matches!(tag.name.as_str(), "tr" | "td" | "th" | "col" | "colgroup" | "tbody" | "thead" | "tfoot") {
            return Some(CopiedCells::Loose);
        }
        first = false;
        marked |= has_mark(&tag);
        if matches!(tag.name.as_str(), "td" | "th") {
            break;
        }
    }
    let calc = |sheet: &str| sheet.trim_start().get(..CALC_SHEET.len()).is_some_and(|start| start.eq_ignore_ascii_case(CALC_SHEET));
    (marked || tokens.styles.iter().any(|(_, sheet)| calc(sheet))).then_some(CopiedCells::Spreadsheet)
}

/// Whether `tag` is, or has on it, a mark only a spreadsheet writes.
fn has_mark(tag: &Tag<'_>) -> bool {
    let says = |name: &str, value: &str| tag.raw_attr(name).is_some_and(|v| v.trim().eq_ignore_ascii_case(value));
    let sheets = |name: &str| name.get(..12).is_some_and(|start| start.eq_ignore_ascii_case("data-sheets-"));
    (tag.name == "meta" && says("name", "ProgId") && says("content", "Excel.Sheet"))
        || (tag.name == "meta" && says("name", "mailcraft-copied") && says("content", "cell"))
        || (tag.name == "td" && (tag.has("sdval") || tag.has("sdnum")))
        || tag.attributes().any(|(name, _)| sheets(name))
}

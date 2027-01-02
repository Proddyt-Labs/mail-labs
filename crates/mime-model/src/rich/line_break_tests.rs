// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A manual line break stays inside its paragraph and goes out as a line break, never as a mark.

use mailcraft_model::rich::{LINE_BREAK, ListKind, Paragraph, RichText, Run};

use super::{from_html, from_html_with_pictures, to_html};

fn marked(html: &str) -> bool {
    html.chars().any(|c| matches!(c, '\u{00B6}' | '\u{00B7}' | '\u{2192}' | '\u{21B5}' | LINE_BREAK))
}

#[test]
fn a_line_break_is_a_break_inside_the_paragraph() {
    let text = format!("Hello  world\t{LINE_BREAK}next");
    let t = RichText::from_paragraphs(vec![Paragraph::new(vec![Run::plain(&text)], ListKind::None)]);
    assert_eq!(t.paragraphs().len(), 1);
    assert_eq!(t.text(), text);
    let html = to_html(&t);
    assert_eq!(html, "<div>Hello &nbsp;world&nbsp;&nbsp;&nbsp;&nbsp;<br>next</div>\r\n");
    assert!(!marked(&html), "{html}");
    assert_eq!(t.to_plain(), "Hello  world\t\nnext");
    assert!(!marked(&t.to_plain()));
    // A draft of ours keeps the break inside the one paragraph. The tab comes back as spaces.
    let draft = from_html_with_pictures(&html, &mut |_| None);
    assert_eq!(draft.paragraphs().len(), 1);
    assert_eq!(draft.text(), format!("Hello  world    {LINE_BREAK}next"));
    assert!(!marked(&draft.to_plain()));
    // HTML pasted from elsewhere, or a message, still starts a paragraph at the break.
    let pasted = from_html(&html);
    assert_eq!(pasted.paragraphs().len(), 2);
    assert_eq!(pasted.text(), "Hello  world    \nnext");
    assert!(!pasted.text().contains(LINE_BREAK));
}

#[test]
fn a_break_inside_a_list_item_stays_in_that_item() {
    let text = format!("Agenda{LINE_BREAK}see notes");
    let t = RichText::from_paragraphs(vec![Paragraph::new(vec![Run::plain(&text)], ListKind::Numbered)]);
    let html = to_html(&t);
    assert!(html.contains("<br>"), "{html}");
    assert_eq!(html.matches("<li>").count(), 1, "{html}");
    let back = from_html_with_pictures(&html, &mut |_| None);
    assert_eq!(back.paragraphs().len(), 1);
    assert_eq!(back.paragraphs()[0].list, ListKind::Numbered);
    assert_eq!(back.text(), text);
    assert_eq!(to_html(&back), html);
    // What is sent is still one numbered item. Reading the same HTML as pasted mail splits it.
    assert_eq!(back.to_plain(), "1. Agenda\nsee notes");
    let pasted = from_html(&html);
    assert_eq!(pasted.paragraphs().len(), 2);
    assert!(pasted.paragraphs().iter().all(|p| p.list == ListKind::Numbered));
}

#[test]
fn a_line_break_on_its_own_is_an_empty_line() {
    let t = RichText::from_plain(&LINE_BREAK.to_string());
    assert_eq!(to_html(&t), "<div><br></div>\r\n");
    assert!(!marked(&t.to_plain()));
}

/// The HTML reader drops one trailing break when a block ends, before this path sees the text.
/// A draft of `<div>text<br></div>` therefore comes back as the text, not as a trailing line break.
#[test]
fn a_trailing_break_at_the_end_of_a_block_is_not_kept() {
    let draft = from_html_with_pictures("<div>text<br></div>", &mut |_| None);
    assert_eq!(draft.paragraphs().len(), 1);
    assert_eq!(draft.text(), "text");
    assert!(!draft.text().contains(LINE_BREAK));
}

/// A long link followed by a huge run of `<br>` must not be copied once per break.
#[test]
fn a_link_split_by_many_breaks_is_copied_only_within_the_budget() {
    const BREAKS: usize = 100_000;
    let prefix = "https://example.org/";
    let url = format!("{prefix}{}", "a".repeat(mailcraft_model::rich::MAX_LINK - prefix.len()));
    assert_eq!(url.len(), mailcraft_model::rich::MAX_LINK);
    let mut html = String::with_capacity(url.len() + BREAKS * 4 + 32);
    html.push_str("<div><a href=\"");
    html.push_str(&url);
    html.push_str("\">x");
    for _ in 0..BREAKS {
        html.push_str("<br>");
    }
    // A letter after the breaks, so the HTML reader keeps them: it drops breaks only at the end of a block.
    html.push_str("y</a></div>");
    let draft = from_html_with_pictures(&html, &mut |_| None);
    assert_eq!(draft.paragraphs().len(), 1);
    let paragraph = &draft.paragraphs()[0];
    let stored: usize = paragraph.runs.iter().map(|run| run.style.link.as_deref().map_or(0, str::len)).sum();
    assert!(stored > 0 && stored <= url.len(), "{stored}");
    let linked: usize = paragraph.runs.iter().filter(|run| run.style.link.is_some()).map(|run| run.text.chars().count()).sum();
    let all = paragraph.text().chars().count();
    assert!(linked < all, "the link ran on for every break: {linked} of {all}");
    let breaks = paragraph.text().chars().filter(|c| *c == LINE_BREAK).count();
    assert!(breaks > 1_000 && breaks <= mailcraft_model::rich::MAX_PARAGRAPHS, "{breaks}");
}

/// Adjacent styled spans share the paragraph's line cap. Each span on its own would be under it.
#[test]
fn breaks_in_adjacent_spans_share_the_paragraph_cap() {
    const EACH: usize = 30_000;
    let mut html = String::with_capacity(EACH * 8 + 64);
    html.push_str("<div><b>x");
    for _ in 0..EACH {
        html.push_str("<br>");
    }
    html.push_str("</b><i>y");
    for _ in 0..EACH {
        html.push_str("<br>");
    }
    // A letter after the breaks, so the HTML reader keeps them.
    html.push_str("z</i></div>");
    let draft = from_html_with_pictures(&html, &mut |_| None);
    assert_eq!(draft.paragraphs().len(), 1, "{draft:?}");
    let breaks = draft.text().chars().filter(|c| *c == LINE_BREAK).count();
    assert!(breaks > EACH && breaks <= mailcraft_model::rich::MAX_PARAGRAPHS, "{breaks}");
}

/// Breaks spread across paragraphs share one document budget. Each paragraph on its own is under
/// the paragraph cap; together they are not. A draft of a few mebibytes of `<br>` must not become
/// a run per break.
#[test]
fn manual_breaks_across_paragraphs_stay_within_the_document_budget() {
    const EACH: usize = 40_000;
    const PARAGRAPHS: usize = 3;
    let mut html = String::with_capacity(PARAGRAPHS * (EACH * 4 + 16));
    for _ in 0..PARAGRAPHS {
        html.push_str("<div>x");
        for _ in 0..EACH {
            html.push_str("<br>");
        }
        html.push_str("y</div>");
    }
    let draft = from_html_with_pictures(&html, &mut |_| None);
    // Same-style lines join into one run afterwards. What the budget limited is the lines kept:
    // one line per break, plus the first line of each paragraph that was started.
    let breaks: Vec<usize> = draft.paragraphs().iter().map(|p| p.text().chars().filter(|c| *c == LINE_BREAK).count()).collect();
    let total: usize = breaks.iter().sum();
    let lines = total + draft.paragraphs().len();
    assert_eq!(lines, mailcraft_model::rich::MAX_PARAGRAPHS, "{breaks:?}");
    assert_eq!(breaks.first().copied().unwrap_or(0), EACH, "{breaks:?}");
    assert!(total > EACH && total < EACH * 2, "{breaks:?}");
    assert!(draft.paragraphs().len() < PARAGRAPHS, "{breaks:?}");
}

/// A style change on the last line the cap allows is still that line. It must not be counted as another.
#[test]
fn a_style_change_on_the_last_kept_line_keeps_that_line() {
    const BREAKS: usize = mailcraft_model::rich::MAX_PARAGRAPHS - 1;
    let mut html = String::with_capacity(BREAKS * 4 + 64);
    html.push_str("<div><b>x");
    for _ in 0..BREAKS {
        html.push_str("<br>");
    }
    html.push_str("y</b><i>tail</i></div>");
    let draft = from_html_with_pictures(&html, &mut |_| None);
    assert_eq!(draft.paragraphs().len(), 1);
    let text = draft.text();
    assert!(text.contains('y') && text.contains("tail"), "{text}");
    let breaks = text.chars().filter(|c| *c == LINE_BREAK).count();
    assert_eq!(breaks, BREAKS);
}

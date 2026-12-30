// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Superscript and subscript in a message being written: kept with the text, not typed on.

use super::*;

fn ordinal() -> RichText {
    let up = Style { raised: Some(Raised::Super), size: Some(8), ..Style::default() };
    let line = Style { bold: true, size: Some(12), ..Style::default() };
    RichText::from_paragraphs(vec![Paragraph::new(vec![Run::new("the 5", line), Run::new("th", up)], ListKind::None)])
}

#[test]
fn typing_after_a_superscript_goes_on_in_the_line() {
    let text = ordinal();
    assert_eq!(text.style_at(7).raised, Some(Raised::Super));
    let after = text.typing_style_at(7);
    assert_eq!((after.raised, after.size, after.bold), (None, Some(12), true));
    // Inside it, it is still the superscript that is written.
    assert_eq!(text.typing_style_at(6).raised, Some(Raised::Super));
    // At the start of the line, or with nothing on the line before it.
    assert_eq!(text.typing_style_at(0).size, Some(12));
    let alone = RichText::from_paragraphs(vec![Paragraph::new(
        vec![Run::new("1", Style { raised: Some(Raised::Sub), size: Some(8), italic: true, ..Style::default() })],
        ListKind::None,
    )]);
    assert_eq!(alone.typing_style_at(1), Style { italic: true, ..Style::default() });
    assert_eq!(alone.typing_style_at(0), Style { italic: true, ..Style::default() });
}

#[test]
fn a_superscript_is_saved_and_an_older_text_loads() {
    let text = ordinal();
    let saved = serde_json::to_string(&text).unwrap();
    assert!(saved.contains("\"raised\":\"super\""), "{saved}");
    assert_eq!(serde_json::from_str::<RichText>(&saved).unwrap(), text);
    let older: Style = serde_json::from_str("{\"bold\":true}").unwrap();
    assert_eq!(older, Style { bold: true, ..Style::default() });
    assert!(!serde_json::to_string(&older).unwrap().contains("raised"));
}

#[test]
fn a_slight_shift_is_no_superscript() {
    assert_eq!(
        [33, 20, 19, 0, -14, -15, i8::MIN].map(Raised::of),
        [Some(Raised::Super), Some(Raised::Super), None, None, None, Some(Raised::Sub), Some(Raised::Sub)]
    );
}

/// Typing in a cell of a table goes on as it does in a line.
#[test]
fn typing_after_a_subscript_in_a_cell_goes_on_in_the_line() {
    let line = Style { bold: true, size: Some(12), ..Style::default() };
    let low = Style { raised: Some(Raised::Sub), size: Some(8), ..Style::default() };
    let table = |parts: &[(&str, &Style)]| {
        let lines = vec![parts.iter().map(|(text, style)| CellText { text: (*text).into(), style: (*style).clone() }).collect()];
        let cell = TableCell { lines, header: false, colspan: 1, rowspan: 1, background: None, alignment: CellAlignment::Left };
        PastedTable::new(1, vec![vec![cell]]).unwrap()
    };
    let typed = |parts: &[(&str, &Style)], text: &str| -> Vec<(String, Style)> {
        let table = table(parts).with_cell_text(0, 0, text).unwrap();
        table.rows()[0][0].lines[0].iter().map(|run| (run.text.clone(), run.style.clone())).collect()
    };
    let of = |text: &str, style: &Style| (text.to_string(), style.clone());
    assert_eq!(typed(&[("H", &line), ("2", &low)], "H2O"), [of("H", &line), of("2", &low), of("O", &line)]);
    // Inside it, it is still the subscript that is written.
    assert_eq!(typed(&[("C", &line), ("12", &low)], "C102"), [of("C", &line), of("102", &low)]);
    // In place of its end too.
    assert_eq!(typed(&[("C", &line), ("12", &low)], "C13"), [of("C", &line), of("13", &low)]);
    // Before it at the start of the cell, and with nothing on the line.
    let plain = Style::default();
    assert_eq!(typed(&[("2", &low)], "x2"), [of("x", &plain), of("2", &low)]);
    assert_eq!(typed(&[("2", &low)], "2x"), [of("2", &low), of("x", &plain)]);
    assert_eq!(typed(&[("H", &line), ("2", &low)], "xH2"), [of("xH", &line), of("2", &low)]);
    // Words typed after a raised number that is no link are in none, though the text on both sides is.
    let linked = Style { link: Some("https://example.org/".into()), ..Style::default() };
    assert_eq!(typed(&[("a", &linked), ("1", &low), ("b", &linked)], "a1xb"), [of("a", &linked), of("1", &low), of("x", &plain), of("b", &linked)]);
    let low_linked = Style { link: linked.link.clone(), ..low.clone() };
    assert_eq!(typed(&[("a", &linked), ("1", &low_linked), ("b", &linked)], "a1xb"), [of("a", &linked), of("1", &low_linked), of("xb", &linked)]);
}

/// Text put in as a whole (an agent's edit, a dictated word) stands on the line after a raised
/// number, as typed text does, and the number stays raised.
#[test]
fn text_set_after_a_raised_number_is_on_the_line() {
    let raised = Style { raised: Some(Raised::Super), size: Some(8), ..Style::default() };
    let line = Style { bold: true, size: Some(12), ..Style::default() };
    let mut text =
        RichText::from_paragraphs(vec![Paragraph::new(vec![Run::new("the 5", line.clone()), Run::new("th", raised.clone())], ListKind::None)]);
    text.set_text("the 5th of May").unwrap();
    let runs: Vec<(&str, &Style)> = text.paragraphs()[0].runs.iter().map(|r| (r.text.as_str(), &r.style)).collect();
    assert_eq!(runs, [("the 5", &line), ("th", &raised), (" of May", &line)]);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;
use crate::compose::tests::{app, window};

const RANGE: &str = "<table><tr><td>Quantity</td><td>Price</td></tr><tr><td></td><td>12,30</td></tr></table>";

struct SpreadsheetClipboard;

impl crate::RichClipboard for SpreadsheetClipboard {
    fn put(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn html(&self) -> Option<String> {
        Some(RANGE.to_string())
    }
}

#[test]
fn a_pasted_table_fits_the_composer_and_has_one_position() {
    let fragment = mailcraft_mime_model::rich::from_html_for_compose(RANGE);
    let paragraph = fragment.paragraphs().first().unwrap();
    let mut layout = Layout::default();
    let ctx = egui::Context::default();
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        layout.paras.push(Layout::default().lay(
            ui.ctx(),
            paragraph,
            0,
            LayoutKey::at(false, false),
            &[],
            &Tokens::light(),
            96.0,
            &mut crate::fonts::Chooser::none(),
        ));
    });
    frame.textures_delta.clear();
    let p = layout.paras.first().unwrap();
    let object = p.tables.first().unwrap();
    assert_eq!(p.chars, 1);
    assert!(object.rect.min.x >= 0.0 && object.rect.max.x <= 96.5 && object.rect.height() >= 48.0, "{:?}", object.rect);
    assert_eq!(layout.table_hit(object.rect.center().to_vec2()), Some(0));
    assert_eq!(layout.hit(object.rect.left_center().to_vec2()), 0);
    assert_eq!(layout.hit(object.rect.right_center().to_vec2()), 1);
    assert_eq!(layout.caret(0).min.x, object.rect.left());
    assert_eq!(layout.caret(1).min.x, object.rect.right());
}

#[test]
fn a_table_in_a_centred_or_right_paragraph_moves_with_its_row_and_the_caret_and_a_click_follow_it() {
    let fragment = mailcraft_mime_model::rich::from_html_for_compose(RANGE);
    let room = 600.0;
    let lay = |align: Align| {
        let mut paragraph = fragment.paragraphs().first().unwrap().clone();
        paragraph.align = align;
        let mut layout = Layout::default();
        let ctx = egui::Context::default();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            layout.paras.push(Layout::default().lay(
                ui.ctx(),
                &paragraph,
                0,
                LayoutKey::at(false, false),
                &[],
                &Tokens::light(),
                room,
                &mut crate::fonts::Chooser::none(),
            ));
        });
        frame.textures_delta.clear();
        layout
    };
    let left = lay(Align::Left).paras.first().unwrap().tables.first().unwrap().rect;
    assert!(left.width() < room - 100.0, "the table is narrower than its room: {left:?}");
    // (The row reaches as far as the room kept at the table's right for its strip.)
    let reach = left.width() + GROW_GAP + GROW_STRIP;
    for (align, expected) in [(Align::Center, (room - reach) / 2.0), (Align::Right, room - reach)] {
        let layout = lay(align);
        let object = layout.paras.first().unwrap().tables.first().unwrap().rect;
        assert!((object.left() - expected).abs() <= 1.0, "{align:?}: the table stands at {object:?}, its row at {expected}");
        assert!((object.width() - left.width()).abs() < 0.01, "{align:?}: {object:?} {left:?}");
        // The caret before and after it, and a click on it, are where it is drawn.
        assert!((layout.caret(0).min.x - object.left()).abs() <= 1.0, "{align:?}: {:?} {object:?}", layout.caret(0));
        assert!((layout.caret(1).min.x - object.right()).abs() <= 1.0, "{align:?}: {:?} {object:?}", layout.caret(1));
        assert_eq!(layout.table_hit(object.center().to_vec2()), Some(0), "{align:?}");
        let (right, _) = layout.grow_strips(0).unwrap();
        assert!(right.max.x <= room + 0.5, "{align:?}: the strip at {right:?} passes {room}");
    }
}

#[test]
fn centered_and_right_aligned_text_stay_inside_their_cells() {
    let fragment =
        mailcraft_mime_model::rich::from_html_for_compose(r#"<table><tr><td align="center">Centered</td><td align="right">123,45</td></tr></table>"#);
    let source = fragment.paragraphs()[0].runs[0].table.as_deref().unwrap();
    let ctx = egui::Context::default();
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        let tokens = Tokens::light();
        table::TableLayout::new(ui.ctx(), source, &tokens, 240.0, false).paint(ui.painter(), pos2(40.0, 40.0), &tokens, None);
    });
    frame.textures_delta.clear();
    let shapes = frame.shapes.iter().filter_map(|clipped| match &clipped.shape {
        egui::Shape::Text(text) => Some((text.galley.text(), text.galley.rect.translate(text.pos.to_vec2()), clipped.clip_rect)),
        _ => None,
    });
    let mut found = 0;
    for (text, bounds, cell) in shapes {
        match text {
            "Centered" => assert!((bounds.center().x - cell.center().x).abs() < 1.0, "{bounds:?} in {cell:?}"),
            "123,45" => assert!((bounds.right() - (cell.right() - 4.0)).abs() < 1.0, "{bounds:?} in {cell:?}"),
            _ => continue,
        }
        assert!(cell.contains_rect(bounds), "{bounds:?} in {cell:?}");
        found += 1;
    }
    assert_eq!(found, 2);
}

#[test]
fn a_right_aligned_token_stays_whole_when_marks_are_on() {
    let fragment = mailcraft_mime_model::rich::from_html_for_compose(r#"<table><tr><td align="right">1234567890</td></tr></table>"#);
    let source = fragment.paragraphs()[0].runs[0].table.as_deref().unwrap();
    let ctx = egui::Context::default();
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        let tokens = Tokens::light();
        table::TableLayout::new(ui.ctx(), source, &tokens, 240.0, true).paint(ui.painter(), pos2(40.0, 40.0), &tokens, Some(tokens.text));
    });
    frame.textures_delta.clear();
    let (bounds, cell) = frame
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == "1234567890" => {
                Some((text.galley.rect.translate(text.pos.to_vec2()), clipped.clip_rect))
            }
            _ => None,
        })
        .unwrap();
    assert!(cell.contains_rect(bounds), "{bounds:?} in {cell:?}");
    assert!((bounds.right() - (cell.right() - 4.0 - 16.0)).abs() < 1.0, "{bounds:?} in {cell:?}");
}

#[test]
fn paste_save_reopen_copy_remove_and_undo_keep_the_grid() {
    let mut a = app();
    a.services.clipboard = Some(Box::new(SpreadsheetClipboard));
    a.execute("mail.new", json!({"to":"test@example.org", "subject":"Grid"})).unwrap();
    a.want_body_focus();
    let mut h = window(a);
    h.event(Event::Paste("Quantity\tPrice\n\t12,30".into()));
    h.run_steps(2);
    let a = h.state_mut();
    let saved = a.execute("compose.saveDraft", json!({})).unwrap()["draft"].as_u64().unwrap();
    a.execute("compose.close", json!({})).unwrap();
    a.execute("mail.editDraft", json!({"id": saved})).unwrap();
    a.execute("compose.select", json!({"from": 0, "to": 1})).unwrap();
    let copied = a.execute("edit.copy", json!({})).unwrap();
    assert_eq!(copied["text"], "Quantity\tPrice\n\t12,30");
    assert_eq!(copied["html"].as_str().unwrap().matches("<td ").count(), 4);
    a.execute("edit.cut", json!({})).unwrap();
    let (cut, _) = body(a, Which::Message).unwrap();
    assert!(cut.text().paragraphs().iter().all(|p| p.runs.iter().all(|r| r.table.is_none())));
    a.execute("compose.undo", json!({})).unwrap();
    let (body, _) = body(a, Which::Message).unwrap();
    assert!(body.text().paragraphs().iter().flat_map(|p| &p.runs).any(|r| r.table.is_some()));
}

/// The text of the cell `(row, cell)` of the only table of the message.
fn cell_text(a: &MailApp, row: usize, cell: usize) -> String {
    let (body, _) = body(a, Which::Message).unwrap();
    let mut tables = body.text().paragraphs().iter().flat_map(|p| &p.runs).filter_map(|r| r.table.as_deref());
    tables.next().unwrap().cell_text(row, cell).unwrap()
}

#[test]
fn a_click_in_a_cell_types_there_tab_goes_on_and_undo_takes_the_typing_back() {
    let mut a = app();
    a.services.clipboard = Some(Box::new(SpreadsheetClipboard));
    a.execute("mail.new", json!({"to":"test@example.org", "subject":"Grid"})).unwrap();
    a.want_body_focus();
    let mut h = window(a);
    h.event(Event::Paste("Quantity\tPrice\n\t12,30".into()));
    h.run_steps(2);
    let body_at = h.state().hit.rect("composeBody", 0).expect("the body").min;
    // In the first cell (the first column is about 60 points wide, with the fonts of the tests).
    let at = body_at + egui::vec2(20.0, 10.0);
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(Event::PointerMoved(at));
    h.step();
    h.event(button(true));
    h.step();
    h.event(button(false));
    h.run_steps(2);
    h.event(Event::Text("4".into()));
    h.run_steps(2);
    h.event(Event::Text("2".into()));
    h.run_steps(2);
    let typed = cell_text(h.state(), 0, 0);
    assert!(typed.contains("42") && typed.replace("42", "") == "Quantity", "{typed:?}");
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    h.event(Event::Text("!".into()));
    h.run_steps(2);
    let next = cell_text(h.state(), 0, 1);
    assert!(next.replace('!', "") == "Price" && next.contains('!'), "{next:?}");
    assert_eq!(cell_text(h.state(), 1, 1), "12,30");
    let a = h.state_mut();
    a.execute("compose.undo", json!({})).unwrap();
    assert_eq!((cell_text(a, 0, 0), cell_text(a, 0, 1)), (typed, "Price".to_string()), "one step a cell");
    a.execute("compose.undo", json!({})).unwrap();
    assert_eq!(cell_text(a, 0, 0), "Quantity");
}

#[test]
fn plain_mode_draws_the_actual_table_text_in_one_object() {
    let fragment = mailcraft_mime_model::rich::from_html_for_compose(RANGE);
    let paragraph = fragment.paragraphs().first().unwrap();
    let ctx = egui::Context::default();
    let mut chars = 0;
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        let tokens = Tokens::light();
        let para = Layout::default().lay(ui.ctx(), paragraph, 0, LayoutKey::at(true, false), &[], &tokens, 240.0, &mut crate::fonts::Chooser::none());
        chars = para.chars;
        let table = para.tables.first().unwrap();
        table.grid.paint(ui.painter(), pos2(40.0, 40.0), &tokens, None);
    });
    frame.textures_delta.clear();
    assert_eq!(chars, 1);
    assert!(frame.shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == fragment.to_plain())));
}

#[test]
fn the_strips_at_a_table_s_right_and_under_it_add_a_column_and_a_row() {
    let mut a = app();
    a.services.clipboard = Some(Box::new(SpreadsheetClipboard));
    a.execute("mail.new", json!({"to":"test@example.org", "subject":"Grid"})).unwrap();
    a.want_body_focus();
    let mut h = window(a);
    h.event(Event::Paste("Quantity\tPrice\n\t12,30".into()));
    h.run_steps(2);
    let body_at = h.state().hit.rect("composeBody", 0).expect("the body").min;
    let table = |a: &MailApp| {
        let (body, _) = body(a, Which::Message).unwrap();
        let t = body.text().paragraphs().iter().flat_map(|p| &p.runs).find_map(|r| r.table.clone()).unwrap();
        (t.rows().len(), t.columns())
    };
    assert_eq!(table(h.state()), (2, 2));
    let click = |h: &mut crate::compose::tests::Window, at: egui::Pos2| {
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        h.event(Event::PointerMoved(at));
        h.run_steps(2);
        h.event(button(true));
        h.step();
        h.event(button(false));
        h.run_steps(2);
    };
    // The table is about 100 points wide and 48 high: the strip at its right, then the one under it.
    click(&mut h, body_at + egui::vec2(109.0, 10.0));
    assert_eq!(table(h.state()), (2, 3), "a column");
    let wide = h.state().hit.rect("composeBody", 0).unwrap().min;
    click(&mut h, wide + egui::vec2(20.0, 57.0));
    assert_eq!(table(h.state()), (3, 3), "a row");
    h.state_mut().execute("compose.undo", json!({})).unwrap();
    assert_eq!(table(h.state()), (2, 3));
}

/// A message with a pasted table, a click in its first cell, and the window that has it.
fn in_first_cell() -> crate::compose::tests::Window {
    let mut a = app();
    a.services.clipboard = Some(Box::new(SpreadsheetClipboard));
    a.execute("mail.new", json!({"to":"test@example.org", "subject":"Grid"})).unwrap();
    a.want_body_focus();
    let mut h = window(a);
    h.event(Event::Paste("Quantity\tPrice\n\t12,30".into()));
    h.run_steps(2);
    let at = h.state().hit.rect("composeBody", 0).expect("the body").min + egui::vec2(20.0, 10.0);
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(Event::PointerMoved(at));
    h.step();
    h.event(button(true));
    // (Something typed in the very frame of the press: the body must not take it for itself.)
    h.event(Event::Text("Z".into()));
    h.step();
    h.event(button(false));
    h.run_steps(2);
    h
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

#[test]
fn what_is_typed_in_the_frame_of_the_press_never_replaces_the_table() {
    let h = in_first_cell();
    // It went into the cell that was clicked.
    let typed = cell_text(h.state(), 0, 0);
    assert!(typed.contains('Z') && typed.replace('Z', "") == "Quantity", "{typed:?}");
    assert_eq!(cell_text(h.state(), 1, 1), "12,30");
}

#[test]
fn what_is_typed_just_before_tab_stays_in_the_cell_it_was_typed_in() {
    let mut h = in_first_cell();
    h.event(Event::Text("4".into()));
    h.event(key(egui::Key::Tab, egui::Modifiers::NONE));
    h.run_steps(3);
    assert!(cell_text(h.state(), 0, 0).contains('4'), "{:?}", cell_text(h.state(), 0, 0));
    h.event(Event::Text("!".into()));
    h.run_steps(2);
    assert!(cell_text(h.state(), 0, 1).contains('!'), "{:?}", cell_text(h.state(), 0, 1));
}

#[test]
fn undo_in_a_cell_is_the_messages_undo() {
    let mut h = in_first_cell();
    h.event(Event::Text("4".into()));
    h.run_steps(2);
    h.event(Event::Text("2".into()));
    h.run_steps(2);
    assert!(cell_text(h.state(), 0, 0).contains("42"));
    h.event(key(egui::Key::Z, egui::Modifiers::COMMAND));
    h.run_steps(2);
    // The whole typing in the cell is one step of the message, taken back at once.
    assert_eq!(cell_text(h.state(), 0, 0), "Quantity");
    h.event(key(egui::Key::Y, egui::Modifiers::COMMAND));
    h.run_steps(2);
    assert!(cell_text(h.state(), 0, 0).contains("42"));
}

#[test]
fn room_is_kept_under_a_table_for_its_strip() {
    let fragment = mailcraft_mime_model::rich::from_html_for_compose(RANGE);
    let paragraph = fragment.paragraphs().first().unwrap();
    let ctx = egui::Context::default();
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        let tokens = Tokens::light();
        let para =
            Layout::default().lay(ui.ctx(), paragraph, 0, LayoutKey::at(false, false), &[], &tokens, 400.0, &mut crate::fonts::Chooser::none());
        let table = para.tables.first().unwrap();
        // The next paragraph begins under the strip, never beside it.
        assert!(para.galley.rect.bottom() >= table.rect.bottom() + GROW_GAP + GROW_STRIP - 0.5, "{:?} {:?}", para.galley.rect, table.rect);
    });
    frame.textures_delta.clear();
}

#[test]
fn what_is_typed_just_before_undo_in_the_same_frame_is_undone_too() {
    let mut h = in_first_cell();
    h.event(Event::Text("4".into()));
    h.run_steps(2);
    h.event(Event::Text("C".into()));
    h.event(key(egui::Key::Z, egui::Modifiers::COMMAND));
    h.run_steps(2);
    assert_eq!(cell_text(h.state(), 0, 0), "Quantity", "the C came before the undo, and went with it");
}

#[test]
fn an_undo_that_takes_the_table_away_gives_the_keyboard_back_to_the_message() {
    let mut h = in_first_cell();
    h.event(key(egui::Key::Z, egui::Modifiers::COMMAND));
    h.run_steps(2);
    h.event(key(egui::Key::Z, egui::Modifiers::COMMAND));
    h.step();
    assert!(
        h.state().session.compose.as_ref().unwrap().body.text().paragraphs().iter().flat_map(|p| &p.runs).all(|r| r.table.is_none()),
        "the paste is undone"
    );
    // In the very next frame.
    h.event(Event::Text("q".into()));
    h.run_steps(2);
    assert!(h.state().session.compose.as_ref().unwrap().body.plain().contains('q'), "what is typed goes into the message");
}

#[test]
fn what_is_typed_after_tab_in_its_frame_goes_into_the_next_cell() {
    let mut h = in_first_cell();
    h.event(Event::Text("4".into()));
    h.event(key(egui::Key::Tab, egui::Modifiers::NONE));
    h.event(Event::Text("!".into()));
    h.run_steps(3);
    assert!(cell_text(h.state(), 0, 0).contains('4') && !cell_text(h.state(), 0, 0).contains('!'), "{}", cell_text(h.state(), 0, 0));
    assert!(cell_text(h.state(), 0, 1).contains('!'), "{}", cell_text(h.state(), 0, 1));
}

/// A press and a release of the primary button at `at` of the body, the pointer there first.
fn click_in_body(h: &mut crate::compose::tests::Window, at: egui::Vec2) {
    let at = h.state().hit.rect("composeBody", 0).expect("the body").min + at;
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(Event::PointerMoved(at));
    h.step();
    h.event(button(true));
    h.step();
    h.event(button(false));
    h.run_steps(2);
}

#[test]
fn a_wide_table_keeps_its_strip_inside_the_body() {
    let wide = "<table><tr><td>A long heading that does not fit</td><td>Another long heading here</td></tr></table>";
    let fragment = mailcraft_mime_model::rich::from_html_for_compose(wide);
    let paragraph = fragment.paragraphs().first().unwrap();
    let room = 160.0;
    let ctx = egui::Context::default();
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        let tokens = Tokens::light();
        let para = Layout::default().lay(ui.ctx(), paragraph, 0, LayoutKey::at(false, false), &[], &tokens, room, &mut crate::fonts::Chooser::none());
        let table = para.tables.first().unwrap();
        assert!(table.rect.max.x + GROW_GAP + GROW_STRIP <= room + 0.5, "the strip at {:?} passes {room}", table.rect);
    });
    frame.textures_delta.clear();
}

#[test]
fn a_click_in_a_cell_does_not_give_the_whole_table_to_the_primary_selection() {
    let mut a = app();
    a.services.clipboard = Some(Box::new(SpreadsheetClipboard));
    a.execute("mail.new", json!({"to":"test@example.org", "subject":"Grid"})).unwrap();
    a.want_body_focus();
    let mut h = window(a);
    h.event(Event::Paste("Quantity\tPrice\n\t12,30".into()));
    h.run_steps(2);
    let at = h.state().hit.rect("composeBody", 0).expect("the body").min + egui::vec2(20.0, 10.0);
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let told = |h: &crate::compose::tests::Window| {
        h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::TextSelectionSettled(t) if t.contains("Quantity")))
    };
    let mut any = false;
    for event in [Event::PointerMoved(at), button(true), button(false)] {
        h.event(event);
        h.step();
        any |= told(&h);
    }
    for _ in 0..3 {
        h.step();
        any |= told(&h);
    }
    assert!(!any, "the table went to the primary selection");
}

#[test]
fn coming_back_to_a_cell_and_changing_nothing_keeps_the_visits_apart() {
    let mut h = in_first_cell();
    h.event(Event::Text("4".into()));
    h.run_steps(2);
    // Out of the cell and back into it.
    click_in_body(&mut h, egui::vec2(20.0, 120.0));
    click_in_body(&mut h, egui::vec2(20.0, 10.0));
    // Something typed and taken back in one frame, then a digit.
    h.event(Event::Text("x".into()));
    h.event(key(egui::Key::Backspace, egui::Modifiers::NONE));
    h.run_steps(2);
    h.event(Event::Text("7".into()));
    h.run_steps(2);
    assert!(cell_text(h.state(), 0, 0).contains('7'), "{}", cell_text(h.state(), 0, 0));
    h.state_mut().execute("compose.undo", json!({})).unwrap();
    let back = cell_text(h.state(), 0, 0);
    assert!(back.contains('4') && !back.contains('7'), "one undo takes back the second visit only: {back:?}");
}

#[test]
fn two_tabs_in_one_frame_go_two_cells_on() {
    let mut h = in_first_cell();
    h.event(key(egui::Key::Tab, egui::Modifiers::NONE));
    h.event(key(egui::Key::Tab, egui::Modifiers::NONE));
    h.event(Event::Text("x".into()));
    h.run_steps(5);
    assert_eq!(cell_text(h.state(), 0, 1), "Price");
    assert_eq!(cell_text(h.state(), 1, 0), "x");
}

#[test]
fn a_paste_or_a_backspace_after_tab_in_its_frame_is_the_next_cell_s() {
    let mut h = in_first_cell();
    let first = cell_text(h.state(), 0, 0);
    h.event(key(egui::Key::Tab, egui::Modifiers::NONE));
    h.event(key(egui::Key::End, egui::Modifiers::NONE));
    h.event(key(egui::Key::Backspace, egui::Modifiers::NONE));
    h.event(Event::Paste("P".into()));
    h.run_steps(4);
    assert_eq!(cell_text(h.state(), 0, 0), first, "the cell left is as it was");
    let next = cell_text(h.state(), 0, 1);
    assert!(next.starts_with("Pric") && next.contains('P') && !next.contains("Price"), "{next:?}");
}

#[test]
fn what_was_carried_goes_in_before_what_the_next_frame_brings() {
    let mut h = in_first_cell();
    h.event(key(egui::Key::Tab, egui::Modifiers::NONE));
    h.event(Event::Text("a".into()));
    h.step();
    h.event(Event::Text("b".into()));
    h.run_steps(3);
    assert!(cell_text(h.state(), 0, 1).contains("ab"), "{}", cell_text(h.state(), 0, 1));
}

#[test]
fn what_is_typed_after_undo_in_its_frame_stays_after_it() {
    let mut h = in_first_cell();
    h.event(Event::Text("4".into()));
    h.run_steps(2);
    h.event(key(egui::Key::Z, egui::Modifiers::COMMAND));
    h.event(Event::Text("C".into()));
    h.run_steps(3);
    let typed = cell_text(h.state(), 0, 0);
    assert!(typed.contains('C') && typed.replace('C', "") == "Quantity", "{typed:?}");
}

#[test]
fn a_click_elsewhere_drops_what_was_carried_after_tab() {
    let mut h = in_first_cell();
    h.event(key(egui::Key::Tab, egui::Modifiers::NONE));
    h.event(Event::Text("a".into()));
    // The press comes in the very next frame, before the carried letter went anywhere.
    let at = h.state().hit.rect("composeBody", 0).expect("the body").min + egui::vec2(80.0, 40.0);
    h.step();
    h.event(Event::PointerMoved(at));
    h.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    h.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
    assert_eq!(cell_text(h.state(), 1, 1), "12,30", "the clicked cell did not get it");
}

/// Every shape drawn in the last frame, out of the lists that hold some.
fn shapes_of(h: &crate::compose::tests::Window) -> Vec<egui::Shape> {
    fn flat(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|s| flat(s, out)),
            s => out.push(s.clone()),
        }
    }
    let mut out = Vec::new();
    h.output().shapes.iter().for_each(|c| flat(&c.shape, &mut out));
    out
}

#[test]
fn the_strips_show_only_while_the_pointer_is_near_the_table() {
    let mut h = in_first_cell();
    let plus =
        |h: &crate::compose::tests::Window| shapes_of(h).iter().filter(|s| matches!(s, egui::Shape::Text(t) if t.galley.text() == "+")).count();
    let near = plus(&h);
    // The pointer goes away; the caret stays in the cell.
    let away = h.state().hit.rect("composeBody", 0).expect("the body").min + egui::vec2(400.0, 300.0);
    h.event(Event::PointerMoved(away));
    h.run_steps(2);
    assert!(h.state().session.compose.is_some());
    assert_eq!(plus(&h) + 2, near, "the two strips went with the pointer");
}

#[test]
fn a_selected_table_is_outlined_and_tinted_in_the_selection_s_colours() {
    let mut a = app();
    a.services.clipboard = Some(Box::new(SpreadsheetClipboard));
    a.execute("mail.new", json!({"to":"test@example.org", "subject":"Grid"})).unwrap();
    a.want_body_focus();
    let mut h = window(a);
    h.event(Event::Paste("Quantity\tPrice\n\t12,30".into()));
    h.run_steps(2);
    let at = {
        let (body, _) = body(h.state(), Which::Message).unwrap();
        (0..body.text().len()).find(|i| body.text().table_at(*i).is_some()).unwrap()
    };
    h.state_mut().execute("compose.select", json!({"from": at, "to": at + 1})).unwrap();
    h.run_steps(2);
    let t = Tokens::get(&h.ctx);
    let shapes = shapes_of(&h);
    let rects: Vec<&egui::epaint::RectShape> = shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = s { Some(r) } else { None }).collect();
    let tints = [t.text_selection, t.text_selection.gamma_multiply(0.55)];
    let edges = [t.selection_edge, t.selection_edge_unfocused];
    let outline = rects.iter().find(|r| edges.contains(&r.stroke.color) && r.stroke.width >= 2.0 && r.rect.width() >= 90.0).expect("an outline");
    assert!(rects.iter().any(|r| tints.contains(&r.fill) && r.rect == outline.rect), "a tint over the table");
    // Nothing of the selection is painted beside the table, where its strip's room is.
    let beside = Rect::from_min_size(pos2(outline.rect.max.x + 1.0, outline.rect.min.y), vec2(GROW_STRIP, outline.rect.height()));
    assert!(!rects.iter().any(|r| tints.contains(&r.fill) && r.rect.intersects(beside)), "a bar of the selection beside the table");
}

#[test]
fn what_is_typed_after_an_undo_that_takes_the_table_away_goes_into_the_message() {
    let mut h = in_first_cell();
    h.event(key(egui::Key::Z, egui::Modifiers::COMMAND));
    h.run_steps(2);
    // The second undo takes the paste away; the letter after it in its frame is the message's.
    h.event(key(egui::Key::Z, egui::Modifiers::COMMAND));
    h.event(Event::Text("q".into()));
    h.run_steps(3);
    let body = &h.state().session.compose.as_ref().unwrap().body;
    assert!(body.text().paragraphs().iter().flat_map(|p| &p.runs).all(|r| r.table.is_none()), "the paste is undone");
    assert!(body.plain().contains('q'), "what is typed after the undo goes into the message");
}

/// A subscript stays where it is when its cell is opened to type in.
#[test]
fn a_cell_being_typed_in_keeps_its_subscript_lowered() {
    let fragment = mailcraft_mime_model::rich::from_html_for_compose("<table><tr><td>H<sub>2</sub>O and 5<sup>th</sup></td></tr></table>");
    let table = fragment.table_at(0).unwrap();
    let ctx = egui::Context::default();
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        let laid = table::TableLayout::new(ui.ctx(), table, &Tokens::light(), 400.0, false);
        laid.paint(ui.painter(), egui::Pos2::ZERO, &Tokens::light(), None);
        let rect = laid.cell_rect((0, 0)).unwrap();
        table::edit_cell(ui, egui::Id::unique("cell"), table, (0, 0), rect, None, &Tokens::light()).unwrap();
    });
    frame.textures_delta.clear();
    let drawn: Vec<Vec<f32>> = frame
        .shapes
        .iter()
        .filter_map(|shape| if let egui::Shape::Text(text) = &shape.shape { Some(&text.galley) } else { None })
        .filter(|galley| galley.text().starts_with("H2O"))
        .map(|galley| galley.rows[0].glyphs.iter().map(|g| g.pos.y).collect())
        .collect();
    assert_eq!(drawn.len(), 2, "the cell, and the box over it");
    assert!(drawn[0][1] != drawn[0][0], "lowered in the table");
    assert_eq!(drawn[0], drawn[1]);
}

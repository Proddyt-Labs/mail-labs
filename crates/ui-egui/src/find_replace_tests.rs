// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Find and Replace in the window: the Message tab's buttons open the dialog, which runs
//! `edit.find` and `edit.replace` on the message being written.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mailcraft_engine::Session;
use serde_json::json;

use super::{FindReplace, WIDTH, off};
use crate::dialogs::Dialog;
use crate::spelling_dialog::place;
use crate::{MailApp, Services};
use egui::Rect;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn writing(text: &str) -> MailApp {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.execute("mail.new", json!({})).unwrap();
    let len = app.session.compose.as_ref().unwrap().body.text().len();
    app.execute("compose.select", json!({"from": 0, "to": len})).unwrap();
    app.execute("compose.type", json!({"text": text})).unwrap();
    app.execute("compose.select", json!({"from": 0})).unwrap();
    app
}

fn window(app: MailApp) -> Harness<'static, MailApp> {
    let mut harness = crate::testing::TestWindow::new(1280.0, 900.0).show(app);
    harness.run_steps(4);
    harness
}

fn body(app: &MailApp) -> String {
    app.session.compose.as_ref().unwrap().body.plain()
}

#[test]
fn the_message_tab_has_find_and_replace() {
    let mut app = writing("x");
    app.ui.tab = "Message".into();
    let tab = crate::ribbon::describe(&app);
    let commands: Vec<&str> = tab.items().filter_map(|i| i.command.as_ref().map(|c| c.0)).collect();
    assert!(commands.contains(&"edit.find") && commands.contains(&"edit.replace"));
    assert!(tab.items().all(|i| i.pending || crate::icons::NAMES.contains(&i.icon)));
}

#[test]
fn find_opens_with_the_selection_and_selects_each_place() {
    let mut app = writing("one two two");
    app.execute("compose.select", json!({"from": 4, "to": 7})).unwrap();
    let mut h = window(app);
    h.state_mut().run("edit.find", json!({})).unwrap();
    h.run_steps(3);
    match h.state().dialog.as_ref() {
        Some(Dialog::FindReplace(d)) => assert_eq!((d.text.as_str(), d.replace), ("two", false)),
        _ => panic!("Find isn't open"),
    }
    h.get_by_label("Find Next").click();
    h.run_steps(3);
    let sel = h.state().session.compose.as_ref().unwrap().body.selection();
    assert_eq!((sel.start(), sel.end()), (8, 11));
    let at = h.state().hit.rect("findClose", 0).unwrap().center();
    crate::people_view::testing::click(&mut h, at, egui::PointerButton::Primary, 1);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
}

#[test]
fn replace_all_from_the_dialog_is_one_undo_step() {
    let mut h = window(writing("cat and cat"));
    h.state_mut().run("edit.replace", json!({})).unwrap();
    h.run_steps(3);
    if let Some(Dialog::FindReplace(d)) = h.state_mut().dialog.as_mut() {
        d.text = "cat".into();
        d.with = "dog".into();
    } else {
        panic!("Replace isn't open");
    }
    h.run_steps(2);
    h.get_by_label("Replace All").click();
    h.run_steps(3);
    assert_eq!(body(h.state()), "dog and dog");
    match h.state().dialog.as_ref() {
        Some(Dialog::FindReplace(d)) => assert_eq!(d.note, "2 replacements were made."),
        _ => panic!("Replace closed"),
    }
    h.state_mut().execute("compose.undo", json!({})).unwrap();
    assert_eq!(body(h.state()), "cat and cat");
}

/// `lines` lines, the ones in `at` (from 0) with "needle" in them.
fn long(lines: usize, at: &[usize]) -> String {
    let line = |n: usize| if at.contains(&n) { format!("line {n} has the needle in it") } else { format!("line {n} of the message") };
    (0..lines).map(line).collect::<Vec<_>>().join("\n")
}

/// Find open with "needle" to look for.
fn finding(text: &str) -> Harness<'static, MailApp> {
    let mut h = window(writing(text));
    h.state_mut().run("edit.find", json!({})).unwrap();
    h.run_steps(3);
    dialog(&mut h).text = "needle".into();
    h.run_steps(2);
    h
}

fn dialog<'a>(h: &'a mut Harness<'static, MailApp>) -> &'a mut FindReplace {
    match h.state_mut().dialog.as_mut() {
        Some(Dialog::FindReplace(d)) => d,
        _ => panic!("Find isn't open"),
    }
}

/// Press Find Next where it is now, and let the text scroll.
fn find_next(h: &mut Harness<'static, MailApp>) {
    let at = h.state().hit.rect("findNext", 0).unwrap().center();
    crate::people_view::testing::click(h, at, egui::PointerButton::Primary, 1);
    h.run_steps(60);
}

/// Where the selected text and the Find box are.
fn text_and_box(h: &Harness<'static, MailApp>) -> (Rect, Rect) {
    let sel = h.state().session.compose.as_ref().unwrap().body.selection();
    let text = crate::compose::editor::spelling_selection_rect(h.state(), &h.ctx, sel.start(), sel.end());
    let area = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog")));
    (text.expect("the text found is on screen"), area.expect("the Find box"))
}

/// Find Next far down a long message, at its end and round to its start: the text scrolls to each
/// place, the box is off it, and says which one it is (#3376).
#[test]
fn find_next_shows_what_it_found() {
    let mut h = finding(&long(160, &[2, 90, 159]));
    for said in ["1 of 3", "2 of 3", "3 of 3", "1 of 3"] {
        find_next(&mut h);
        let (text, area) = text_and_box(&h);
        assert!(!area.intersects(text), "{said}: the box {area:?} is over the text {text:?}");
        assert!(h.ctx.content_rect().contains_rect(area), "{said}: the box {area:?} is off the screen");
        assert_eq!(dialog(&mut h).note, said);
    }
    dialog(&mut h).text = "nowhere".into();
    find_next(&mut h);
    assert_eq!(dialog(&mut h).note, "The text wasn't found.");
}

/// It opens along the bottom of the text on screen, whatever its height comes to be.
#[test]
fn the_find_box_is_along_the_bottom() {
    for lines in [3, 160] {
        let mut h = finding(&long(lines, &[1]));
        for _ in 0..2 {
            let area = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog"))).unwrap();
            let text = crate::compose::editor::shown_body(h.state(), &h.ctx).unwrap();
            assert!((text.max.y - area.max.y - 8.0).abs() < 1.5, "{lines} lines: the box {area:?}, the text {text:?}");
            find_next(&mut h);
        }
    }
}

/// The box doesn't move from one place to the next when it covers neither, so that Find Next is
/// under the pointer for the next click.
#[test]
fn the_find_box_stays_put_when_it_covers_nothing() {
    let mut h = finding(&long(12, &[1, 3, 5]));
    find_next(&mut h);
    let first = h.state().hit.rect("findNext", 0).unwrap();
    for _ in 0..3 {
        find_next(&mut h);
        assert_eq!(h.state().hit.rect("findNext", 0).unwrap(), first);
    }
}

#[test]
fn the_box_goes_only_as_far_as_it_has_to() {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 800.0));
    let pane = Some(Rect::from_min_max(egui::pos2(300.0, 200.0), egui::pos2(1000.0, 780.0)));
    let size = egui::vec2(WIDTH, 180.0);
    let bottom = place(screen, None, pane, size);
    let word = |y: f32| Rect::from_min_size(egui::pos2(600.0, y), egui::vec2(40.0, 18.0));
    // At the bottom, and off the text: it stays.
    assert_eq!(off(screen, word(250.0), pane, size, None), None);
    // Over it: it goes above the text, and stays there while it covers nothing.
    let above = off(screen, word(700.0), pane, size, None).expect("it moves");
    assert!(above.y + size.y < 700.0 && above != bottom);
    assert_eq!(off(screen, word(250.0), pane, size, Some(above)), Some(above));
    // Over the next one: back to the bottom, which is off that.
    assert_eq!(off(screen, word(above.y + 20.0), pane, size, Some(above)), None);
    // The window is made smaller: the box is drawn inside it, and that is where it may be over the
    // text, not where it was.
    let smaller = Rect::from_min_size(screen.min, egui::vec2(1000.0, 400.0));
    let far = egui::pos2(300.0, 600.0);
    assert_ne!(off(smaller, word(300.0), None, size, Some(far)), Some(far));
    let kept = off(smaller, word(100.0), None, size, Some(far)).expect("it covers nothing");
    assert!(smaller.contains_rect(Rect::from_min_size(kept, size)));
    // A screen too small for both, or rectangles that aren't: somewhere, and no panic.
    let tiny = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 60.0));
    assert!(off(tiny, word(10.0), None, size, None).is_none_or(|p| p.x.is_finite() && p.y.is_finite()));
    for odd in [Rect::NOTHING, Rect::EVERYTHING, Rect::NAN] {
        assert!(off(screen, odd, pane, size, None).is_none_or(|p| p.x.is_finite() && p.y.is_finite()), "{odd:?}");
    }
}

fn ctrl_f(h: &mut Harness<'static, MailApp>) {
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
    h.run_steps(4);
}

/// Ctrl+F is Find while a message is being written, from its body and from its other fields, and
/// Forward while reading (#3376). It took the reply away for a Forward before.
#[test]
fn ctrl_f_finds_while_writing_and_forwards_while_reading() {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    let id = app.session.rows().first().map(|r| r.id).unwrap();
    app.execute("mail.select", json!({"id": id})).unwrap();
    let mut h = window(app);
    ctrl_f(&mut h);
    let forward = h.state().session.compose_id().expect("a Forward");
    assert!(h.state().session.compose.as_ref().unwrap().subject.starts_with("FW:"));
    assert!(h.state().dialog.is_none());

    // Writing now: the same key is Find's, whatever field has the keyboard.
    for (field, id) in [("the body", crate::compose::editor::id_of(forward)), ("Subject", crate::compose::header_id(forward, "subject"))] {
        h.ctx.memory_mut(|m| m.request_focus(id));
        h.run_steps(3);
        assert_eq!(h.ctx.memory(|m| m.focused()), Some(id), "{field}");
        ctrl_f(&mut h);
        assert!(!dialog(&mut h).replace, "{field}");
        assert_eq!(h.state().session.compose_id(), Some(forward), "{field}");
        assert_eq!(h.state().session.all_composing().count(), 1, "{field}");
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert!(h.state().dialog.is_none(), "{field}");
    }

    // In Calendar the message isn't on screen: the key is nobody's.
    h.state_mut().run("view.calendar", json!({})).unwrap();
    h.run_steps(4);
    ctrl_f(&mut h);
    assert!(h.state().dialog.is_none());
    assert_eq!(h.state().session.all_composing().count(), 1);
}

/// A message written in a window of its own has the key too.
#[test]
fn ctrl_f_finds_in_a_message_window() {
    let mut app = writing("one two");
    let compose = app.session.compose_id().unwrap();
    app.execute("ui.openWindow", json!({"compose": compose})).unwrap();
    let mut h = window(app);
    h.run_steps(4);
    ctrl_f(&mut h);
    assert!(!dialog(&mut h).replace);
    assert_eq!(h.state().session.compose_id(), Some(compose));
    assert_eq!(h.state().session.all_composing().count(), 1);
}

/// One message in the reading pane and another in a window of its own: Find in the second goes by
/// where that one's text is.
#[test]
fn find_in_a_message_window_goes_by_that_windows_text() {
    let mut app = writing("the other message");
    app.execute("mail.new", json!({"body": long(60, &[1, 50])})).unwrap();
    let compose = app.session.compose_id().unwrap();
    app.execute("compose.select", json!({"from": 0})).unwrap();
    app.execute("ui.openWindow", json!({"compose": compose})).unwrap();
    let mut h = window(app);
    h.run_steps(6);
    assert!(crate::windows::compose_window::pane_compose(h.state()).is_some_and(|c| c != compose), "the first is in the reading pane");
    ctrl_f(&mut h);
    assert_eq!(h.state().session.compose_id(), Some(compose));
    dialog(&mut h).text = "needle".into();
    h.run_steps(2);
    let own = h.state().windows.of_compose(compose).unwrap();
    for said in ["1 of 2", "2 of 2"] {
        find_next(&mut h);
        let body = h.state().hit.rect_in(own, "composeBody", 0).unwrap();
        let (text, area) = text_and_box(&h);
        assert_eq!(dialog(&mut h).note, said);
        assert!(body.contains_rect(text), "{said}: the text {text:?} is not in its window's {body:?}");
        assert!(!area.intersects(text), "{said}: the box {area:?} is over the text {text:?}");
    }
}

/// A match that goes on over the end of a line takes the lines whole: the box is off all of it.
#[test]
fn the_box_is_off_every_line_of_a_wrapped_match() {
    let phrase = "a phrase of a good many words ".repeat(8);
    let phrase = phrase.trim_end();
    let mut h = finding(&format!("{}\nbefore {phrase} after\n{}", long(24, &[]), long(9, &[])));
    dialog(&mut h).text = phrase.into();
    h.run_steps(2);
    find_next(&mut h);
    assert_eq!(dialog(&mut h).note, "1 of 1");
    let (text, area) = text_and_box(&h);
    let body = crate::compose::editor::shown_body(h.state(), &h.ctx).unwrap();
    assert!(text.height() > 30.0 && text.width() > body.width() * 0.95, "the lines whole: {text:?} of {body:?}");
    assert!(!area.intersects(text), "the box {area:?} is over the text {text:?}");
}

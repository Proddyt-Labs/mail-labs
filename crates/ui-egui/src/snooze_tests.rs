// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Snooze in the window (#949): the ribbon's and the right-click menu's choices, the date and time
//! dialog, Return Now, the mark in the list and the Snoozed folder's Returns column.
use egui::{Key, PointerButton};
use egui_kittest::kittest::Queryable;
use mailcraft_engine::columns::Column;
use mailcraft_model::{Id, Snooze};
use serde_json::json;

use crate::people_view::testing::{self, Window};

/// The mail window on the sample mailbox, with its first Inbox message selected.
fn window() -> (Window, Id) {
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    w.state_mut().execute("view.readingPane", json!({"value": "off"})).unwrap();
    w.run_steps(3);
    let id = w.state_mut().session.rows().first().unwrap().id;
    w.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    w.run_steps(3);
    (w, id)
}

fn snooze_of(w: &Window, id: Id) -> Option<Snooze> {
    w.state().session.mailbox.message(id).and_then(|m| m.snooze)
}

fn snoozed_folder(w: &Window, id: Id) -> Id {
    let mb = &w.state().session.mailbox;
    mb.snoozed_folder(mb.message(id).unwrap().account).unwrap()
}

#[test]
fn the_ribbon_menu_snoozes_until_the_time_it_shows() {
    let (mut w, id) = window();
    let want = mailcraft_engine::cmd::snooze::choices(&w.state().session)[1].1;
    w.get_by_label("Snooze").click();
    w.run_steps(3);
    let time = super::when(w.state(), want);
    w.get_by_label(&format!("Tomorrow, {time}")).click();
    w.run_steps(3);
    assert_eq!(snooze_of(&w, id).map(|z| z.until), Some(want));
}

#[test]
fn the_right_click_menu_has_snooze_and_return_now() {
    let (mut w, id) = window();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 3600})).unwrap();
    let folder = snoozed_folder(&w, id);
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.run_steps(3);
    let row = w.state().hit.rect("message", id).unwrap().center();
    testing::click(&mut w, row, PointerButton::Secondary, 1);
    w.run_steps(2);
    // (A menu item's name has its shortcut after it, here none.)
    w.get_by_label_contains("Return Now").click();
    w.run_steps(3);
    assert!(snooze_of(&w, id).is_some_and(|z| !z.waiting()));
}

#[test]
fn a_command_without_a_time_asks_for_one() {
    let (mut w, id) = window();
    w.state_mut().run("mail.snooze", json!({})).unwrap();
    w.run_steps(3);
    assert_eq!(w.state().dialog.as_ref().map(|d| d.name()), Some("snooze"));
    testing::key(&mut w, Key::Enter);
    w.run_steps(3);
    assert!(w.state().dialog.is_none());
    let until = snooze_of(&w, id).unwrap().until;
    assert!(until > testing::now(), "tomorrow, at the start of working hours");
}

#[test]
fn a_time_from_now_is_counted_from_now() {
    let (mut w, id) = window();
    w.state_mut().run("ui.dialog", json!({"name": "snooze"})).unwrap();
    w.run_steps(3);
    w.get_by_label("After a time from now").click();
    w.run_steps(3);
    testing::key(&mut w, Key::Enter);
    w.run_steps(3);
    assert_eq!(snooze_of(&w, id).map(|z| z.until), Some(testing::now() + 86_400));
}

#[test]
fn a_snoozed_message_says_when_it_returns_and_the_folder_has_a_returns_column() {
    let (mut w, id) = window();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 3600})).unwrap();
    let folder = snoozed_folder(&w, id);
    // (Few columns, so that they fit with Returns added: where they don't, the rows say it.)
    let few = json!([{"column": "from", "width": 120}, {"column": "subject", "width": 200}, {"column": "date", "width": 120}]);
    w.state_mut().run("view.columns", json!({"enabled": true, "items": few})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("columnHeader", Column::Returns as u64).is_none(), "not in the Inbox");
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("columnHeader", Column::Returns as u64).is_some());
    assert!(w.state().hit.rect("messageColumn", id * 16 + Column::Returns as u64).is_some());
    assert!(!w.state().session.prefs.columns.items.iter().any(|c| c.column == Column::Returns), "not saved");
    // Without columns, the row's preview line says it.
    w.state_mut().run("view.columns", json!({"enabled": false})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("messageSnoozed", id).is_some());
}

/// The mail window 800 by 600, the smallest there is, with its first Inbox message selected.
fn small() -> (Window, Id) {
    let session = mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(testing::now(), 0), testing::now(), 0);
    let mut w = crate::testing::TestWindow::new(800.0, 600.0).frame_time(1.0 / 60.0).open(session, crate::Services::default(), |app| {
        app.execute("view.mail", json!({})).unwrap();
    });
    w.run_steps(5);
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    let id = w.state_mut().session.rows().first().unwrap().id;
    w.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    w.run_steps(3);
    (w, id)
}

fn item(w: &Window, name: &str) -> egui::Rect {
    w.query_all_by_label_contains(name).last().unwrap_or_else(|| panic!("no {name}")).rect()
}

#[test]
fn the_mark_says_both_times_of_a_message_that_came_back_early_or_late() {
    let (mut w, id) = window();
    let until = testing::now() + 3 * 3600;
    let due = super::when(w.state(), until);
    for (came, both) in [(until - 7200, true), (until - 1, true), (until, false), (until + 60, false), (until + super::LATE, true)] {
        let m = w.state_mut().session.mailbox.message_mut(id).unwrap();
        (m.read, m.snooze) = (false, Some(Snooze { until, returned: Some(came), ..Default::default() }));
        let m = w.state().session.mailbox.message(id).unwrap().clone();
        let back = super::when(w.state(), came);
        let want = if both { format!("Came back {back}, due {due}") } else { format!("Snoozed until {due}") };
        assert_eq!(super::mark(w.state(), &m, &[]), Some(want));
    }
}

#[test]
fn the_dialog_refuses_a_time_past_or_too_far_in_words_and_promises_none() {
    let (mut w, id) = window();
    w.state_mut().run("ui.dialog", json!({"name": "snooze"})).unwrap();
    w.run_steps(3);
    let set = |w: &mut Window, f: &dyn Fn(&mut super::Ask)| {
        let Some(crate::dialogs::Dialog::Snooze(ask)) = w.state_mut().dialog.as_mut() else { panic!("no dialog") };
        f(ask);
        w.run_steps(3);
    };
    const PAST: &str = "that time has passed: choose a time in the future";
    const FAR: &str = "choose a time within five years";
    for (date, said) in [("2026-10-13", PAST), ("2035-01-05", FAR)] {
        set(&mut w, &|ask| ask.date = date.into());
        assert!(w.query_by_label(said).is_some(), "{date}");
        assert!(w.query_by_label_contains("Returns ").is_none(), "{date}: no time is promised");
        testing::key(&mut w, Key::Enter);
        w.run_steps(3);
        assert_eq!((testing::dialog(&w), snooze_of(&w, id)), (Some("snooze"), None), "{date}");
        assert!(w.query_by_label(said).is_some(), "{date}");
    }
    set(&mut w, &|ask| (ask.from_now, ask.days) = (true, "9999".into()));
    assert!(w.query_by_label(FAR).is_some());
    set(&mut w, &|ask| ask.days = "0".into());
    testing::key(&mut w, Key::Enter);
    w.run_steps(3);
    assert!(w.query_by_label("Enter a time from now.").is_some());
    // Put right, nothing is said, and it is the time the dialog shows.
    set(&mut w, &|ask| ask.days = "2".into());
    assert!(w.query_by_label("Enter a time from now.").is_none() && w.query_by_label(FAR).is_none());
    testing::key(&mut w, Key::Enter);
    w.run_steps(3);
    assert_eq!(snooze_of(&w, id).map(|z| z.until), Some(testing::now() + 2 * 86_400));
}

#[test]
fn the_menu_says_why_a_message_cant_be_snoozed() {
    let (mut w, _) = window();
    let mb = &mut w.state_mut().session.mailbox;
    let account = mb.accounts[0].id;
    let drafts = mb.folder_of_kind(account, mailcraft_model::FolderKind::Drafts).unwrap();
    let draft = mailcraft_model::Message { account, folder: drafts, draft: true, subject: "Plan".into(), ..Default::default() };
    let draft = mb.add_message(draft).unwrap();
    w.state_mut().session.mailbox_changed();
    w.state_mut().run("folder.select", json!({"id": drafts})).unwrap();
    w.run_steps(3);
    let row = w.state().hit.rect("message", draft).unwrap().center();
    testing::click(&mut w, row, PointerButton::Secondary, 1);
    w.run_steps(2);
    let at = item(&w, "Snooze").center();
    testing::click(&mut w, at, PointerButton::Primary, 1);
    w.run_steps(5);
    assert!(w.query_by_label("a message being written or waiting to be sent can't be snoozed").is_some());
    assert!(w.query_by_label_contains("Tomorrow, ").is_none());
}

#[test]
fn the_returns_heading_has_no_handle_to_drag() {
    let (mut w, id) = window();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 3600})).unwrap();
    let few = json!([{"column": "from", "width": 120}, {"column": "subject", "width": 200}, {"column": "date", "width": 120}]);
    w.state_mut().run("view.columns", json!({"enabled": true, "items": few})).unwrap();
    let folder = snoozed_folder(&w, id);
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("columnHeader", Column::Returns as u64).is_some());
    assert!(w.state().hit.rect("columnResize", Column::Returns as u64).is_none());
    assert!(w.state().hit.rect("columnResize", Column::Date as u64).is_some());
}

#[test]
fn a_mark_cut_short_is_whole_under_the_pointer() {
    let (mut w, id) = small();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 86_400})).unwrap();
    w.state_mut().run("mail.unsnooze", json!({"ids": [id]})).unwrap();
    w.run_steps(3);
    let m = w.state().session.mailbox.message(id).unwrap().clone();
    let whole = super::mark(w.state(), &m, &[]).unwrap();
    assert!(w.query_by_label(&whole).is_none());
    let at = w.state().hit.rect("messageSnoozed", id).unwrap().center();
    w.hover_at(at);
    w.run_steps(60);
    assert!(w.query_by_label(&whole).is_some(), "{whole}");
}

#[test]
fn a_message_listed_twice_in_columns_has_its_whole_mark_under_the_pointer_in_both_rows() {
    let (mut w, id) = window();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 86_400})).unwrap();
    let m = w.state_mut().session.mailbox.message_mut(id).unwrap();
    (m.categories, m.subject, m.pinned) = (vec!["Aa".into(), "Ab".into()], "Zeppelin".into(), false);
    w.state_mut().session.mailbox_changed();
    w.state_mut().execute("view.readingPane", json!({"value": "off"})).unwrap();
    let few = json!([{"column": "from", "width": 120}, {"column": "subject", "width": 120}]);
    w.state_mut().run("view.columns", json!({"enabled": true, "items": few})).unwrap();
    w.state_mut().execute("view.search", json!({"query": "zeppelin", "scope": "everywhere"})).unwrap();
    w.state_mut().run("view.sort", json!({"by": "categories"})).unwrap();
    w.run_steps(5);
    let m = w.state().session.mailbox.message(id).unwrap().clone();
    let whole = super::mark(w.state(), &m, &[]).unwrap();
    let cell = w.state().hit.rect("messageColumn", id * 16 + Column::Subject as u64).unwrap();
    // (Down from the first row's mark, over the next category's heading, to the second's.)
    assert_eq!(w.state_mut().session.rows().iter().map(|r| (r.id, r.copy)).collect::<Vec<_>>(), [(id, 0), (id, 1)]);
    let (mut rows, mut over) = (0, false);
    for step in 0..30 {
        w.hover_at(cell.center() + egui::vec2(0.0, 4.0 * step as f32));
        w.run_steps(40);
        let shown = w.query_by_label(&whole).is_some();
        rows += usize::from(shown && !over);
        over = shown;
    }
    assert_eq!(rows, 2);
}

#[test]
fn the_right_click_menu_scrolls_to_its_last_item_in_a_small_window() {
    let (mut w, id) = small();
    let row = w.state().hit.rect("message", id).unwrap().center();
    testing::click(&mut w, row, PointerButton::Secondary, 1);
    w.run_steps(5);
    let screen = w.ctx.content_rect();
    assert!(!screen.contains_rect(item(&w, "Details")), "out of sight to begin with");
    // By the keyboard: up from the first item is the last, and down from the last the first. (The
    // pointer is off the menu: resting on it, it would open the submenus that pass under it.)
    w.event(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
    w.query_all_by_label_contains("Open in a Window").last().unwrap().focus();
    w.run_steps(5);
    for (press, name) in [(Key::ArrowUp, "Details"), (Key::ArrowUp, "View Source"), (Key::ArrowDown, "Details"), (Key::ArrowDown, "Open in a Window")]
    {
        testing::key(&mut w, press);
        w.run_steps(30);
        assert!(w.query_all_by_label_contains(name).last().unwrap().is_focused(), "{name}");
        assert!(screen.contains_rect(item(&w, name)), "{name}: {:?}", item(&w, name));
    }
    // And by the wheel.
    assert!(!screen.contains_rect(item(&w, "Details")));
    w.event(egui::Event::PointerMoved(egui::pos2(item(&w, "Details").center().x, 300.0)));
    w.run_steps(2);
    for _ in 0..10 {
        w.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -200.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
            source: egui::MouseWheelSource::Unknown,
        });
        w.run_steps(2);
    }
    w.run_steps(10);
    let menu = (item(&w, "Open in a Window"), item(&w, "Details"));
    assert!(screen.contains_rect(menu.1), "{menu:?}");
}

#[test]
fn return_now_is_there_with_mail_another_computer_snoozed_selected_too() {
    let (mut w, id) = window();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 3600})).unwrap();
    let folder = snoozed_folder(&w, id);
    let account = w.state().session.mailbox.message(id).unwrap().account;
    let theirs = mailcraft_model::Message { account, folder, subject: "Theirs".into(), ..Default::default() };
    let theirs = w.state_mut().session.mailbox.add_message(theirs).unwrap();
    w.state_mut().session.mailbox_changed();
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.state_mut().session.sel.messages = vec![id, theirs];
    w.run_steps(3);
    w.get_by_label("Snooze").click();
    w.run_steps(3);
    w.get_by_label_contains("Return Now").click();
    w.run_steps(3);
    assert!(snooze_of(&w, id).is_some_and(|z| !z.waiting()));
    assert_eq!(w.state().session.mailbox.message(theirs).unwrap().folder, folder);
}

#[test]
fn another_mailbox_in_place_closes_the_dialog() {
    let (mut w, _) = window();
    w.state_mut().run("ui.dialog", json!({"name": "snooze"})).unwrap();
    assert!(matches!(w.state().dialog, Some(crate::dialogs::Dialog::Snooze(_))));
    w.state_mut().execute("file.new", json!({})).ok();
    assert!(w.state().dialog.is_none());
}

/// What the pointer over a cell of the list's columns says.
fn hovered(w: &mut Window, id: Id, column: Column, says: &str) -> bool {
    let cell = w.state().hit.rect("messageColumn", id * 16 + column as u64).unwrap();
    w.hover_at(cell.center());
    w.run_steps(60);
    w.query_by_label(says).is_some()
}

#[test]
fn a_search_from_the_snoozed_folder_marks_mail_that_came_back() {
    let (mut w, id) = window();
    let mb = &mut w.state_mut().session.mailbox;
    mb.message_mut(id).unwrap().subject = "Zeppelin".into();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 86_400})).unwrap();
    let folder = snoozed_folder(&w, id);
    let few = json!([{"column": "from", "width": 120}, {"column": "subject", "width": 120}]);
    w.state_mut().run("view.columns", json!({"enabled": true, "items": few})).unwrap();
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.state_mut().execute("view.search", json!({"query": "zeppelin", "scope": "everywhere"})).unwrap();
    w.run_steps(5);
    // Waiting, its Returns column says it, and the subject doesn't again.
    let m = w.state().session.mailbox.message(id).unwrap().clone();
    let waits = super::mark(w.state(), &m, &[]).unwrap();
    assert!(!hovered(&mut w, id, Column::Subject, &waits));
    w.state_mut().run("mail.unsnooze", json!({"ids": [id]})).unwrap();
    w.run_steps(5);
    let m = w.state().session.mailbox.message(id).unwrap().clone();
    let back = super::mark(w.state(), &m, &[]).unwrap();
    assert!(hovered(&mut w, id, Column::Subject, &back), "{back}");
}

#[test]
fn a_return_time_too_long_for_its_column_is_whole_under_the_pointer() {
    // (The longest there is: Portuguese, which writes "17 de nov. de 2027", on a 12-hour clock.)
    let _language = crate::i18n::RestoreLanguage::hold();
    let (mut w, id) = window();
    let until = testing::now() + 400 * 86_400;
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": until})).unwrap();
    w.state_mut().execute("ui.language", json!({"language": "pt-BR"})).unwrap();
    w.state_mut().execute("file.options", json!({"clock": "12"})).unwrap();
    w.state_mut().session.mailbox.message_mut(id).unwrap().read = false;
    w.state_mut().session.mailbox_changed();
    let folder = snoozed_folder(&w, id);
    let few = json!([{"column": "from", "width": 120}, {"column": "subject", "width": 120}]);
    w.state_mut().run("view.columns", json!({"enabled": true, "items": few})).unwrap();
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.run_steps(5);
    let says = super::when(w.state(), until);
    let cell = w.state().hit.rect("messageColumn", id * 16 + Column::Returns as u64).unwrap();
    let painter = w.ctx.debug_painter();
    let room = painter.layout_no_wrap(says.clone(), crate::theme::semibold(12.0), egui::Color32::BLACK).size().x;
    // (By far: 161 points in 126, for the letters aren't as wide on every system.)
    assert!(room > cell.width() - 14.0, "{says}: {room} in {}", cell.width());
    assert!(hovered(&mut w, id, Column::Returns, &says));
}

#[test]
fn the_dialog_says_a_refusal_in_the_interface_language() {
    let _language = crate::i18n::RestoreLanguage::hold();
    let (mut w, id) = window();
    w.state_mut().execute("ui.language", json!({"language": "de"})).unwrap();
    w.state_mut().run("ui.dialog", json!({"name": "snooze"})).unwrap();
    w.run_steps(3);
    // (It became a draft while the dialog was open.)
    w.state_mut().session.mailbox.message_mut(id).unwrap().draft = true;
    testing::key(&mut w, Key::Enter);
    w.run_steps(3);
    assert_eq!((testing::dialog(&w), snooze_of(&w, id)), (Some("snooze"), None));
    let said = crate::i18n::Lang::German.t("a message being written or waiting to be sent can't be snoozed");
    let Some(crate::dialogs::Dialog::Snooze(ask)) = w.state().dialog.as_ref() else { panic!("no dialog") };
    assert!(said.starts_with("eine ") && ask.error.contains(said), "{:?}", ask.error);
}

#[test]
fn in_the_snoozed_folder_a_date_of_the_owners_format_and_the_return_time_each_say_themselves() {
    let (mut w, id) = window();
    let until = testing::now() + 86_400;
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": until})).unwrap();
    let folder = snoozed_folder(&w, id);
    w.state_mut().execute("file.options", json!({"listDates": "custom", "listDateFormat": "dddd, d MMMM yyyy HH:mm"})).unwrap();
    let few = json!([{"column": "subject", "width": 120}, {"column": "date", "width": 60}]);
    w.state_mut().run("view.columns", json!({"enabled": true, "items": few})).unwrap();
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.run_steps(5);
    let m = w.state().session.mailbox.message(id).unwrap().clone();
    let date = crate::dates::list_date(&w.state().session, m.account, mailcraft_engine::list::when(&m));
    let returns = super::returns(w.state(), &m);
    // (The Return time keeps the mark's and the menu's form: a format may leave the hour out.)
    assert_eq!(returns, super::when(w.state(), until));
    assert!(date.len() > 20 && date != returns, "{date}, {returns}");
    assert!(hovered(&mut w, id, Column::Date, &date), "{date}");
    assert!(!hovered(&mut w, id, Column::Subject, &date));
}

#[test]
fn a_conversation_with_mail_that_cant_be_snoozed_says_why() {
    let (mut w, id) = window();
    let m = w.state().session.mailbox.message(id).unwrap().clone();
    // (An answer to it, which another computer snoozed: there is no time for that one here.)
    let answer = mailcraft_model::Message {
        id: 0,
        message_id: "older@example.org".into(),
        subject: m.subject.clone(),
        date: m.date - 60,
        received: m.received - 60,
        ..m.clone()
    };
    let older = w.state_mut().session.mailbox.add_message(answer).unwrap();
    let newest = w.state_mut().session.mailbox.message_mut(id).unwrap();
    (newest.in_reply_to, newest.pinned) = ("older@example.org".into(), false);
    w.state_mut().session.mailbox_changed();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 3600})).unwrap();
    let folder = snoozed_folder(&w, id);
    w.state_mut().session.run("mail.move", &json!({"ids": [older], "folder": folder})).unwrap();
    w.state_mut().execute("view.conversations", json!({"value": true})).unwrap();
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    w.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    w.run_steps(3);
    assert_eq!(w.state_mut().session.rows().len(), 1);
    assert_eq!(w.state_mut().session.acting_on().len(), 2);
    let why = w.state_mut().run("mail.snooze", json!({})).unwrap_err();
    assert!(why.contains("this message is in the Snoozed folder already"), "{why}");
    assert!(w.state().dialog.is_none());
    assert_eq!(w.state().status_msg.as_ref().map(|(said, _)| said.contains("Snoozed folder already")), Some(true));
}

#[test]
fn a_mark_in_a_narrow_subject_column_leaves_room_for_the_subject() {
    let (mut w, id) = window();
    let until = testing::now() + 86_400;
    let m = w.state_mut().session.mailbox.message_mut(id).unwrap();
    (m.read, m.snooze) = (false, Some(Snooze { until, returned: Some(until - 7200), ..Default::default() }));
    w.state_mut().session.mailbox_changed();
    let few = json!([{"column": "from", "width": 120}, {"column": "subject", "width": 120}]);
    w.state_mut().run("view.columns", json!({"enabled": true, "items": few})).unwrap();
    w.run_steps(5);
    let cell = w.state().hit.rect("messageColumn", id * 16 + Column::Subject as u64).unwrap();
    let mark = w.state().hit.rect("messageSnoozed", id).unwrap();
    assert!(mark.width() > 20.0 && cell.max.x - mark.max.x > 40.0, "{mark:?} in {cell:?}");
}

#[test]
fn with_a_date_of_the_owners_format_a_row_is_read_out_with_its_mark() {
    let (mut w, id) = window();
    w.state_mut().execute("file.options", json!({"listDates": "custom", "listDateFormat": "d MMM yyyy"})).unwrap();
    w.state_mut().run("mail.snooze", json!({"ids": [id], "until": testing::now() + 86_400})).unwrap();
    let folder = snoozed_folder(&w, id);
    w.state_mut().run("folder.select", json!({"id": folder})).unwrap();
    let few = json!([{"column": "from", "width": 120}, {"column": "subject", "width": 120}]);
    // (In columns too, where the Returns column is drawn and not read out.)
    for columns in [false, true] {
        w.state_mut().run("view.columns", json!({"enabled": columns, "items": few})).unwrap();
        w.run_steps(5);
        let m = w.state().session.mailbox.message(id).unwrap().clone();
        let mark = super::mark(w.state(), &m, &[]).unwrap();
        assert!(w.query_by_label_contains(&format!(", {mark}")).is_some(), "columns {columns}: {mark}");
    }
}

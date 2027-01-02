// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! View › Compact Rows (#2313): the time is on the sender's line, and the subject and the preview
//! run to the row's end, short of the marks the row has. Off from the start, so that the measured
//! layout is what the list has until the owner turns it on.

use serde_json::json;

use super::overlay_scroll_tests::{Window, app, drawn, window, with_server_results};
use super::*;

/// Words enough to fill any row, so that a line of them ends where the row makes it end.
const LONG: &str = "Quarterly figures for every region with the notes from the meeting and what was agreed there about the next one ";

/// The list with a long unmarked message on top, then one with a category; both with a preview.
/// Answers their ids.
fn with_long_messages(overlay: bool) -> (MailApp, Id, Id) {
    let mut app = app(overlay);
    let inbox = app.session.view.folder;
    let mut add = |minutes: i64, categories: Vec<String>| {
        let date = app.session.now() - 60 * minutes;
        let m = Message {
            folder: inbox,
            subject: LONG.repeat(3),
            from: mailcraft_model::Address::new("Ann Example".to_string(), "ann@example.org".to_string()),
            body: mailcraft_model::Body { text: LONG.repeat(12), html: None },
            date,
            received: date,
            read: true,
            categories,
            ..Default::default()
        };
        app.session.mailbox.add_message(m).unwrap()
    };
    let (plain, marked) = (add(1, Vec::new()), add(2, vec!["Red category".to_string()]));
    app.session.mailbox_changed();
    (app, plain, marked)
}

fn set(harness: &mut Window, command: &str, value: serde_json::Value) {
    harness.state_mut().execute(command, json!({"value": value})).unwrap();
    harness.run_steps(3);
}

fn at(harness: &Window, kind: &str, id: Id) -> Rect {
    harness.state().hit.rect(kind, id).unwrap_or_else(|| panic!("no {kind} {id} on screen"))
}

/// Where the texts painted on a row that start with [`LONG`]'s words are, the higher first.
fn long_texts(harness: &Window, rect: Rect) -> Vec<Rect> {
    let mut lines: Vec<Rect> = harness
        .output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with("Quarterly") => Some(t.galley.rect.translate(t.pos.to_vec2())),
            _ => None,
        })
        .filter(|r| rect.contains(r.left_center()))
        .collect();
    lines.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
    lines
}

/// Where the subject and the preview of a row of [`LONG`] end.
fn long_text_ends(harness: &Window, rect: Rect) -> (f32, f32) {
    let lines = long_texts(harness, rect);
    assert_eq!(lines.len(), 2, "a subject and a preview in {rect:?}: {lines:?}");
    (lines[0].max.x, lines[1].max.x)
}

/// A line of whole words ends at most a long word short of where it may.
const WORD: f32 = 60.0;

#[test]
fn off_the_rows_are_the_measured_ones() {
    let (app, plain, _) = with_long_messages(false);
    let mut harness = window(app);
    harness.run_steps(3);
    let (rect, time) = (at(&harness, "message", plain), at(&harness, "messageTime", plain));
    assert!((time.center().y - (rect.min.y + SUBJECT_Y)).abs() < 2.0, "the time is on the subject's line: {time:?} {rect:?}");
    let (subject, preview) = long_text_ends(&harness, rect);
    assert!(subject <= rect.max.x - TEXT_RIGHT + 0.5 && preview <= rect.max.x - TEXT_RIGHT + 0.5, "{subject} {preview} {rect:?}");
}

/// The time moves up beside the sender and ends where it did; the text gets the row's width; the
/// row is as tall, and its flag's column is where it was.
#[test]
fn on_the_time_is_beside_the_sender_and_the_text_runs_to_the_rows_end() {
    for overlay in [false, true] {
        let (app, plain, _) = with_long_messages(overlay);
        let mut harness = window(app);
        let (was, time_was) = (at(&harness, "message", plain), at(&harness, "messageTime", plain));
        set(&mut harness, "view.compactRows", json!(true));
        let (rect, time, sender) = (at(&harness, "message", plain), at(&harness, "messageTime", plain), at(&harness, "messageSender", plain));
        assert_eq!(rect, was, "overlay {overlay}: the row is where it was, as tall");
        assert!((time.center().y - (rect.min.y + SENDER_Y)).abs() < 2.0, "overlay {overlay}: {time:?} {rect:?}");
        assert!((time.max.x - time_was.max.x).abs() < 0.01, "overlay {overlay}: {time:?} {time_was:?}");
        assert!(sender.max.x < time.min.x, "overlay {overlay}: {sender:?} {time:?}");

        let end = rect.max.x - if overlay { OVERLAY_SCROLL_INSET.max(COMPACT_TEXT_RIGHT) } else { COMPACT_TEXT_RIGHT };
        let (subject, preview) = long_text_ends(&harness, rect);
        for (what, x, end) in [("subject", subject, time.max.x), ("preview", preview, end)] {
            assert!(x <= end + 0.5, "overlay {overlay}: the {what} ends at {x}, past {end}");
            assert!(x > end - WORD, "overlay {overlay}: the {what} ends at {x}, well short of {end}");
        }
    }
}

/// A row with marks keeps them where they were, and only its own text stops short of them.
#[test]
fn a_rows_marks_keep_their_place_and_only_shorten_their_own_line() {
    let (app, plain, marked) = with_long_messages(false);
    let mut harness = window(app);
    set(&mut harness, "view.compactRows", json!(true));
    let rect = at(&harness, "message", marked);
    let mark = rect.max.x - TIME_RIGHT - 10.0;
    // With a preview, the category is on the preview's line: the subject is as long as without it.
    let (subject, preview) = long_text_ends(&harness, rect);
    assert!(preview < mark, "the preview ends at {preview}, the mark starts at {mark}");
    let unmarked = long_text_ends(&harness, at(&harness, "message", plain)).0;
    assert!((subject - unmarked).abs() < 0.01, "the subject ends at {subject}, without a mark at {unmarked}");
}

/// Delete comes up clear of the words the row shows without the pointer, so that a click on the
/// end of a long subject or preview opens the message; the text and the time stay as they were.
/// So too in closer rows, whose lines are further up: Tighter Spacing, and Classic Light's.
#[test]
fn delete_never_comes_up_over_the_rows_text() {
    // (Tighter Spacing and Classic Light move the lines and the preview up.)
    for (tight, theme) in [(false, "light"), (true, "light"), (false, "classicLight"), (true, "classicLight")] {
        let (app, plain, _) = with_long_messages(false);
        let mut harness = window(app);
        set(&mut harness, "view.compactRows", json!(true));
        set(&mut harness, "view.density", json!(tight));
        set(&mut harness, "ui.theme", json!(theme));
        let (rect, time) = (at(&harness, "message", plain), at(&harness, "messageTime", plain));
        let texts = long_texts(&harness, rect);
        harness.event(egui::Event::PointerMoved(rect.center()));
        harness.run_steps(3);
        let (delete, flag) = (at(&harness, "messageDelete", plain), at(&harness, "messageFlag", plain));
        assert_eq!(long_texts(&harness, rect), texts);
        let (subject, preview) = (texts[0], texts[1]);
        assert!(subject.max.x <= delete.min.x + 0.5, "the subject {subject:?} is under {delete:?}, {tight} {theme}");
        assert!(delete.max.y <= preview.min.y + 0.5, "the preview {preview:?} is under {delete:?}, {tight} {theme}");
        assert!(delete.height() >= 15.0, "still tall enough to hit: {delete:?}");
        assert_eq!(at(&harness, "messageTime", plain), time);
        assert!(time.max.x <= flag.min.x, "{time:?} {flag:?}");
    }
}

/// The same with the whole date and time (#2868), whose time is under the date, on the subject's
/// line: the subject stops before the time, and Delete is clear of all three.
#[test]
fn delete_never_comes_up_over_the_text_with_the_time_under_the_date() {
    // (Tighter Spacing and Classic Light move the lines and the preview up.)
    for (tight, theme) in [(false, "light"), (true, "light"), (false, "classicLight"), (true, "classicLight")] {
        let (app, plain, _) = with_long_messages(false);
        let mut harness = window(app);
        set(&mut harness, "view.compactRows", json!(true));
        set(&mut harness, "view.density", json!(tight));
        set(&mut harness, "ui.theme", json!(theme));
        harness.state_mut().execute("file.options", json!({"listDates": "dateTime"})).unwrap();
        harness.run_steps(3);
        let (rect, time) = (at(&harness, "message", plain), at(&harness, "messageTime", plain));
        assert!(time.height() > 20.0, "the time is under the date: {time:?}");
        let texts = long_texts(&harness, rect);
        let (subject, preview) = (texts[0], texts[1]);
        harness.event(egui::Event::PointerMoved(rect.center()));
        harness.run_steps(3);
        let delete = at(&harness, "messageDelete", plain);
        assert_eq!(long_texts(&harness, rect), texts);
        assert!(subject.max.x < time.max.x - 30.0, "the subject {subject:?} runs into the time {time:?}");
        assert!(time.max.x <= delete.min.x + 0.5 && subject.max.x <= delete.min.x + 0.5, "{time:?} {subject:?} {delete:?}");
        assert!(delete.max.y <= preview.min.y + 0.5, "the preview {preview:?} is under {delete:?}, {tight} {theme}");
    }
}

/// A row of one line has its time on the sender's line already: nothing of it changes, and its
/// subject runs up to the time, or to Delete under the pointer, and never over either.
#[test]
fn a_single_line_row_stays_as_it_is() {
    let (app, plain, _) = with_long_messages(false);
    let mut harness = window(app);
    set(&mut harness, "view.oneLine", json!(true));
    let parts = |h: &Window| ["message", "messageTime", "messageSender"].map(|kind| at(h, kind, plain));
    let subject = |h: &Window| long_texts(h, at(h, "message", plain))[0].max.x;
    let before = (parts(&harness), subject(&harness));
    for compact in [false, true] {
        set(&mut harness, "view.compactRows", json!(compact));
        assert_eq!((parts(&harness), subject(&harness)), before, "compact {compact}");
        // The clear space before the time (16), and at most a letter more.
        let gap = at(&harness, "messageTime", plain).min.x - subject(&harness);
        assert!((15.5..26.0).contains(&gap), "compact {compact}: the subject ends {gap} before the time");
    }
    let rect = at(&harness, "message", plain);
    harness.event(egui::Event::PointerMoved(rect.center()));
    harness.run_steps(3);
    let delete = at(&harness, "messageDelete", plain);
    assert!(subject(&harness) <= delete.min.x + 0.5, "the subject ends at {}, under {delete:?}", subject(&harness));
}

/// What a search finds on the server is laid out as the list's own rows are.
#[test]
fn the_servers_results_follow() {
    for overlay in [false, true] {
        let mut harness = with_server_results(overlay);
        set(&mut harness, "view.compactRows", json!(true));
        let (row, rect) = drawn(&mut harness)[0].clone();
        let (local, server) = (at(&harness, "messageTime", row.id), at(&harness, "serverResultTime", 0));
        let result = at(&harness, "serverResult", 0);
        assert!((local.max.x - server.max.x).abs() < 0.01, "overlay {overlay}: {local:?} {server:?}");
        assert!((server.center().y - (result.min.y + SENDER_Y)).abs() < 2.0, "overlay {overlay}: {server:?} {result:?}");
        assert!((local.center().y - rect.min.y - (server.center().y - result.min.y)).abs() < 1.0, "overlay {overlay}");
    }
}

/// The pictures for the pull request, when `MAILCRAFT_SHOTS_DIR` names a folder: the list as it
/// comes and with View › Compact Rows on, in both themes.
#[test]
fn shots() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let dir = std::path::Path::new(&dir);
    let app = MailApp::new(
        mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0),
        crate::Services::default(),
    );
    let mut harness = window(app);
    harness.state_mut().execute("ui.tab", json!({"tab": "View"})).unwrap();
    for (name, on) in [("measured", false), ("compact", true)] {
        set(&mut harness, "view.compactRows", json!(on));
        for theme in ["light", "dark"] {
            set(&mut harness, "ui.theme", json!(theme));
            harness.render().unwrap().save(dir.join(format!("{name}-{theme}.png"))).unwrap();
        }
    }
}

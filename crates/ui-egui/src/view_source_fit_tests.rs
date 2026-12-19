// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Details and View Source in the smallest window MailCraft opens, in both palettes: however tall
//! the message's lines make what is shown, Close and Copy stay inside the window and inside the
//! dialog, the whole dialog with its title fits in the window, and Close closes it (#2685: a
//! message that passed many servers with long names drew the Details window taller than the
//! screen, its buttons below the bottom edge). What Details can't show at once scrolls, down to
//! the end of its box of header lines, and opens at the top again.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;

use crate::dialogs::Dialog;
use crate::people_view::testing::{self, Window};
use crate::window_geometry::MIN_SIZE;

/// A long server name, as a `Received` line gives one.
fn relay(n: usize) -> String {
    format!("relay-{n:02}.outbound-filtering-and-archiving.a-rather-long-region-name.example.net")
}

/// The sample window, `theme`, at the smallest size, on its first message, which is made to have
/// passed sixteen servers with long names and to carry a long return path: the route and the
/// sender's lines are as tall as the Details window draws them.
fn window_with_a_long_route(theme: &str) -> (Window, u64) {
    let mut w = testing::window("view.mail");
    let app = w.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    app.execute("ui.theme", json!({"value": theme})).unwrap();
    let id = app.session.rows()[0].id;
    let m = app.session.mailbox.message_mut(id).unwrap();
    // Newest first, as a server writes them: each on top of the one before.
    for n in (0..16).rev() {
        let line = format!("from {} ([2001:db8::{n:x}]) by {} with ESMTPS; Tue, 1 Dec 2026 10:{n:02}:00 +0000", relay(n), relay(n + 1));
        m.headers.push(("Received".into(), line));
    }
    let bounce = format!("<bounces+{}@mailer.a-very-long-subdomain-of-the-sender.example.org>", "0123456789abcdef".repeat(8));
    m.headers.push(("Return-Path".into(), bounce));
    m.headers.push(("X-Originating-IP".into(), "[2001:db8:ffff:ffff:ffff:ffff:ffff:ffff]".into()));
    w.set_size(MIN_SIZE);
    w.run_steps(3);
    (w, id)
}

/// Where the dialog's window is drawn.
fn dialog_rect(w: &Window) -> egui::Rect {
    w.ctx.memory(|memory| memory.area_rect(crate::keys::dialog_layer().id)).expect("the dialog's window is laid out")
}

/// Where the lowest label named `label` is drawn. (The dialog is drawn over the window, which may
/// have one of that name too.)
fn lowest(w: &Window, label: &str) -> egui::Rect {
    let rect = w.query_all_by_label(label).map(|node| node.rect()).max_by(|a, b| a.min.y.total_cmp(&b.min.y));
    rect.unwrap_or_else(|| panic!("{label} is drawn"))
}

/// The wheel turned well down over the right edge of the Details area, beside its box of header
/// lines rather than over it: the area scrolls to its end, not the box.
fn wheel_details_down(w: &mut Window) {
    let dialog = dialog_rect(w);
    let button = lowest(w, "Close");
    w.hover_at(egui::pos2(button.max.x - 3.0, (dialog.min.y + button.min.y) / 2.0));
    w.step();
    for _ in 0..40 {
        w.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -200.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        });
        w.step();
    }
    w.run_steps(10);
}

/// Close and Copy are drawn whole inside the window and inside the dialog, the dialog itself is
/// drawn whole inside the window, title and all, and Close closes it.
fn buttons_in_reach_and_close(w: &mut Window, what: &str) {
    let screen = w.ctx.content_rect();
    let dialog = dialog_rect(w);
    for label in ["Close", "Copy"] {
        let rect = lowest(w, label);
        assert!(screen.contains_rect(rect), "{what}: {label} is drawn whole inside the window ({rect:?} in {screen:?}, the dialog at {dialog:?})");
        assert!(dialog.contains_rect(rect), "{what}: {label} is drawn whole inside the dialog ({rect:?} in {dialog:?})");
    }
    assert!(screen.contains_rect(dialog), "{what}: the dialog, its title too, is drawn whole inside the window ({dialog:?} in {screen:?})");
    close(w, what);
}

/// A click on the dialog's Close closes it.
fn close(w: &mut Window, what: &str) {
    w.query_all_by_label("Close").max_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y)).unwrap().click();
    w.run_steps(3);
    assert!(w.state().dialog.is_none(), "{what}: Close closes it");
}

#[test]
fn details_of_a_long_route_keep_their_buttons_in_the_smallest_window() {
    for theme in ["light", "dark"] {
        let (mut w, id) = window_with_a_long_route(theme);
        w.state_mut().run("mail.details", json!({"id": id})).unwrap();
        w.run_steps(4);
        let Some(Dialog::ViewSource(source)) = w.state().dialog.as_ref() else { panic!("{theme}: Details isn't open") };
        assert!(source.details && source.route.len() >= 16, "{theme}: fixture: the route has every server ({:?})", source.route);
        // The summary is still the Details' own, above the header lines.
        assert!(w.query_by_label("Return path").is_some(), "{theme}: the sender's lines are shown");
        assert!(w.query_by_label("All header lines").is_some(), "{theme}: the header lines are shown");
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            w.render().unwrap().save(std::path::Path::new(&dir).join(format!("details-long-route-{theme}.png"))).unwrap();
        }
        buttons_in_reach_and_close(&mut w, &format!("{theme} Details"));
    }
}

/// Wheeled down, Details show the word of care over the header lines and the whole box of them
/// above the buttons; closed and opened again, they are at the top again, the server checks in
/// view, not where they were left.
#[test]
fn details_scroll_to_their_header_lines_and_open_at_the_top_again() {
    let care = "Shown as text: nothing in it runs, opens or is downloaded.";
    for theme in ["light", "dark"] {
        let (mut w, id) = window_with_a_long_route(theme);
        w.state_mut().run("mail.details", json!({"id": id})).unwrap();
        w.run_steps(4);
        // The area's top: its first heading has 4 points of room over it.
        let top = lowest(&w, "Server checks").min.y - 4.0;
        let button = lowest(&w, "Close");
        assert!(w.ctx.content_rect().contains_rect(button), "{theme}: Close is drawn inside the window ({button:?})");
        let close_at = button.min.y;
        let below = lowest(&w, care);
        assert!(below.min.y >= close_at, "{theme}: fixture: the header lines start out of view ({below:?}, Close at {close_at})");
        wheel_details_down(&mut w);
        let care_at = lowest(&w, care);
        // At the area's end, what is under the word of care is in view down to the end.
        assert!(
            care_at.min.y >= top - 0.5 && care_at.max.y <= close_at,
            "{theme}: wheeled down, the word of care over the header lines is in view ({care_at:?}, the area from {top} to Close at {close_at})"
        );
        close(&mut w, &format!("{theme} Details"));
        w.state_mut().run("mail.details", json!({"id": id})).unwrap();
        w.run_steps(4);
        let again = lowest(&w, "Server checks").min.y - 4.0;
        assert!((again - top).abs() < 0.5, "{theme}: opened again, Details are at the top (the server checks at {again}, first at {top})");
        buttons_in_reach_and_close(&mut w, &format!("{theme} Details opened again"));
    }
}

/// View Source has no summary: its box of lines is as tall as the smallest window has room for,
/// less the title and the buttons, with one word of care over it or, for a source cut short, two.
#[test]
fn view_source_keeps_its_buttons_in_the_smallest_window() {
    for theme in ["light", "dark"] {
        for truncated in [false, true] {
            let (mut w, id) = window_with_a_long_route(theme);
            w.state_mut().run("mail.viewSource", json!({"id": id})).unwrap();
            w.run_steps(4);
            let Some(Dialog::ViewSource(source)) = w.state_mut().dialog.as_mut() else { panic!("{theme}: View Source isn't open") };
            assert!(!source.details, "{theme}: fixture: View Source, not Details");
            // As for a source past its first megabyte: shown cut short, and said so.
            source.truncated = truncated;
            w.run_steps(4);
            let cut = w.query_by_label("The source is long: only its first megabyte is shown.").is_some();
            assert_eq!(cut, truncated, "{theme}: the second word of care is shown for a source cut short only");
            if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
                let name = if truncated { format!("view-source-small-cut-{theme}.png") } else { format!("view-source-small-{theme}.png") };
                w.render().unwrap().save(std::path::Path::new(&dir).join(name)).unwrap();
            }
            let what = if truncated { format!("{theme} View Source, cut short") } else { format!("{theme} View Source") };
            buttons_in_reach_and_close(&mut w, &what);
        }
    }
}

/// One frame of a finger on a touch screen at `pos`: the touch, and the pointer event the system
/// sends with it (`pressed` for a finger put down or lifted, none for one that moves).
fn finger(w: &mut Window, pos: egui::Pos2, phase: egui::TouchPhase) {
    let events = &mut w.input_mut().events;
    events.push(egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: None });
    match phase {
        egui::TouchPhase::Start | egui::TouchPhase::End => {
            let pressed = phase == egui::TouchPhase::Start;
            events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
        _ => events.push(egui::Event::PointerMoved(pos)),
    }
    w.step();
}

/// Details flicked down on a touch screen and closed with Escape while they still coast, then
/// opened again: they open at the top, the server checks in view, and stay there, not carried
/// down by what was left of the flick.
#[test]
fn details_flicked_and_closed_open_at_the_top_again_and_stay() {
    for theme in ["light", "dark"] {
        let (mut w, id) = window_with_a_long_route(theme);
        w.state_mut().run("mail.details", json!({"id": id})).unwrap();
        w.run_steps(4);
        let top = lowest(&w, "Server checks").min.y - 4.0;
        // A finger put down on the area beside the heading, off any of its widgets, and thrown
        // upwards: the content coasts down. (egui lets a finger drag a scroll area only on a
        // screen it has seen touched before: a touch that came to nothing comes first.)
        let heading = lowest(&w, "Server checks");
        let mut at = egui::pos2(dialog_rect(&w).center().x.max(heading.max.x + 40.0), heading.center().y);
        for phase in [egui::TouchPhase::Start, egui::TouchPhase::Cancel] {
            w.input_mut().events.push(egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(0), phase, pos: at, force: None });
        }
        w.run_steps(2);
        finger(&mut w, at, egui::TouchPhase::Start);
        for _ in 0..4 {
            at.y -= 25.0;
            finger(&mut w, at, egui::TouchPhase::Move);
        }
        finger(&mut w, at, egui::TouchPhase::End);
        w.step();
        let coasting = lowest(&w, "Server checks").min.y - 4.0;
        assert!(coasting < top - 0.5, "{theme}: fixture: the flick scrolls Details down (the server checks at {coasting}, first at {top})");
        w.step();
        let still = lowest(&w, "Server checks").min.y - 4.0;
        assert!(
            still < coasting - 0.5,
            "{theme}: fixture: Details still coast when Escape is pressed (the server checks at {coasting}, then at {still})"
        );
        testing::key(&mut w, egui::Key::Escape);
        assert!(w.state().dialog.is_none(), "{theme}: Escape closes Details");
        w.state_mut().run("mail.details", json!({"id": id})).unwrap();
        w.run_steps(30);
        let again = lowest(&w, "Server checks").min.y - 4.0;
        assert!((again - top).abs() < 0.5, "{theme}: opened again, Details stay at the top (the server checks at {again}, first at {top})");
        close(&mut w, &format!("{theme} Details opened again"));
    }
}

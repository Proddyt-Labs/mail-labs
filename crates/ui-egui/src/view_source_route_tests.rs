// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The servers a message passed, side by side in Details (#2685): a server that doesn't fit in
//! what is left of its row starts the next row, its arrow with it, rather than being squeezed into
//! the end of the row. Squeezed, a long name was drawn a few letters or a single letter wide, as
//! tall as many screens; its frame, wider than the end of the row it was given, ran past the row,
//! and the Details window grew wider than the smallest window, Close past its edge. Which names
//! were squeezed depends on how wide the font draws them (Segoe UI on Windows, Inter elsewhere),
//! so names of many lengths are tried, in whatever font this system draws the window in.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;

use crate::dialogs::Dialog;
use crate::people_view::testing;
use crate::view_source::Hop;
use crate::window_geometry::MIN_SIZE;

/// The start of a server's name, `n` its place on the route.
fn server(n: usize, length: usize) -> String {
    let rest = "outbound-filtering-and-archiving.a-rather-long-region-name.example.net.relays.example.org";
    format!("relay-{n:02}.{}", &rest[..length])
}

#[test]
fn a_server_too_long_for_the_rest_of_its_row_starts_the_next_one_whatever_the_names_length() {
    let mut w = testing::window("view.mail");
    let app = w.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    let id = app.session.rows()[0].id;
    let m = app.session.mailbox.message_mut(id).unwrap();
    m.headers.push(("Return-Path".into(), "<sender@example.org>".into()));
    w.set_size(MIN_SIZE);
    w.run_steps(3);
    w.state_mut().run("mail.details", json!({"id": id})).unwrap();
    w.run_steps(4);
    // How tall one line of the window's text is: the return path's name is one.
    let line = w.get_by_label("Return path").rect().height();
    let screen = w.ctx.content_rect();
    // Names from about a tenth of a row long to well over half of one, none as long as a row:
    // however many of them fit in a row, the next is never left the end of it.
    for length in (2..=80).step_by(2) {
        let Some(Dialog::ViewSource(source)) = w.state_mut().dialog.as_mut() else { panic!("Details aren't open") };
        source.route = (0..6)
            .map(|n| Hop { name: server(n, length), ip: Some(format!("2001:db8::{n:x}")), date: Some(format!("Tue, 1 Dec 2026 10:{n:02}:00 +0000")) })
            .collect();
        w.run_steps(4);
        let dialog = w.ctx.memory(|memory| memory.area_rect(crate::keys::dialog_layer().id)).expect("the dialog's window is laid out");
        assert!(screen.contains_rect(dialog), "names of {length}: the dialog is drawn whole inside the window ({dialog:?} in {screen:?})");
        for n in 0..6 {
            let name = server(n, length);
            let rect = w.get_by_label(&name).rect();
            assert!(rect.height() < line * 1.5, "names of {length}: server {n} is drawn on one line ({rect:?}, a line is {line} tall)");
            assert!(
                rect.min.x >= dialog.min.x && rect.max.x <= dialog.max.x,
                "names of {length}: server {n} is inside the dialog ({rect:?} in {dialog:?})"
            );
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! View Source: what `mail.viewSource` answered, shown as plain text in a fixed-width font to
//! read, select and copy. Nothing of it is rendered, followed or fetched: a link in it is text
//! like the rest, and what can't be seen was made visible by the engine.

use egui::{Ui, vec2};
use serde_json::Value;

use crate::MailApp;
use crate::theme::Tokens;

/// The source of one message, as the dialog shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// The message's subject, for the title.
    pub subject: String,
    pub text: String,
    /// Only the first part of it is shown.
    pub truncated: bool,
    /// Details: the header lines alone, with what they say of where the message came from
    /// (key, value) above them.
    pub details: bool,
    pub summary: Vec<(String, String)>,
    /// The servers it passed, the sender's first: name, address, date.
    pub route: Vec<Hop>,
}

/// One server on the route of a message.
#[derive(Clone, Debug, PartialEq)]
pub struct Hop {
    pub name: String,
    pub ip: Option<String>,
    pub date: Option<String>,
}

impl Source {
    /// The dialog for what `mail.viewSource` answered.
    pub fn from_answer(v: &Value) -> Option<Source> {
        let text_of = |e: &Value, key: &str| e.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Source {
            route: v
                .get("route")
                .and_then(Value::as_array)
                .map(|all| {
                    all.iter().filter_map(|e| Some(Hop { name: text_of(e, "name")?, ip: text_of(e, "ip"), date: text_of(e, "date") })).collect()
                })
                .unwrap_or_default(),
            subject: mailcraft_names::shown(v.get("subject").and_then(Value::as_str).unwrap_or_default(), 80),
            text: v.get("source")?.as_str()?.to_string(),
            truncated: v.get("truncated").and_then(Value::as_bool) == Some(true),
            details: v.get("details").and_then(Value::as_bool) == Some(true),
            summary: v
                .get("summary")
                .and_then(Value::as_array)
                .map(|all| all.iter().filter_map(|e| Some((text_of(e, "key")?, text_of(e, "value")?))).collect())
                .unwrap_or_default(),
        })
    }
}

/// How a check's answer is shown: its colour.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Good,
    Warn,
    Bad,
    Quiet,
}

/// The tone of a check's result word (`pass`, `fail`, `neutral` …); a word not known is quiet.
fn tone_of(word: &str) -> Tone {
    match word.to_ascii_lowercase().as_str() {
        "pass" => Tone::Good,
        "fail" | "hardfail" | "permerror" => Tone::Bad,
        "softfail" | "neutral" | "temperror" => Tone::Warn,
        _ => Tone::Quiet,
    }
}

impl Source {
    /// What the message says under `key` in its summary.
    fn said(&self, key: &str) -> Option<&str> {
        self.summary.iter().find(|(have, _)| have == key).map(|(_, value)| value.as_str())
    }
}

/// A small box with a check's name over its answer, tinted by how good the answer is.
fn chip(ui: &mut Ui, t: &Tokens, name: &str, answer: &str, tone: Tone) {
    let (fill, edge) = match tone {
        Tone::Good => (t.green.gamma_multiply(0.16), t.green.gamma_multiply(0.7)),
        Tone::Warn => (t.orange.gamma_multiply(0.16), t.orange.gamma_multiply(0.7)),
        Tone::Bad => (t.red.gamma_multiply(0.16), t.red.gamma_multiply(0.7)),
        Tone::Quiet => (t.surface_sunken, t.border),
    };
    egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, edge)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 6)).show(
        ui,
        |ui| {
            ui.set_min_width(84.0);
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(name).strong().color(t.text));
                ui.label(egui::RichText::new(answer).size(11.5).color(t.text_dim));
            });
        },
    );
}

/// A section's small heading.
fn heading(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(text).size(12.0).strong().color(t.text_dim));
}

impl MailApp {
    /// After the owner ran View Source: its window, with what it answered.
    pub(crate) fn show_source(&mut self, answer: &Value) {
        if let Some(source) = Source::from_answer(answer) {
            self.set_dialog(Some(crate::dialogs::Dialog::ViewSource(Box::new(source))));
        }
    }
}

/// What the header lines say of where the message came from, one line each, and a word of care:
/// the lines of a server further back are the sender's to write.
fn details_summary(ui: &mut Ui, source: &Source, t: &Tokens) {
    if source.summary.is_empty() && source.route.is_empty() {
        ui.label(egui::RichText::new(tl!("The message says nothing of where it came from.")).color(t.text_dim).size(12.0));
        ui.separator();
        return;
    }
    // What its server checked of the sender: always the three, "not stated" when it wrote nothing.
    heading(ui, t, tl!("Server checks"));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (key, name) in [("spf", tl!("SPF")), ("dkim", tl!("DKIM")), ("dmarc", tl!("DMARC"))] {
            match source.said(key).and_then(|value| value.split_whitespace().next()) {
                Some(word) => chip(ui, t, name, word, tone_of(word)),
                None => chip(ui, t, name, tl!("not stated"), Tone::Quiet),
            }
        }
        if let Some(who) = source.said("authAs") {
            chip(ui, t, tl!("Signed in as"), who, Tone::Quiet);
        }
        if let Some(level) = source.said("scl") {
            // 0 and 1 are not spam to Exchange, 5 and up are; -1 is mail it trusts.
            let tone = match level.parse::<i32>() {
                Ok(n) if n <= 1 => Tone::Good,
                Ok(n) if n <= 4 => Tone::Warn,
                Ok(_) => Tone::Bad,
                Err(_) => Tone::Quiet,
            };
            chip(ui, t, tl!("Spam level (SCL)"), &crate::i18n::fmt(tl!("{n} of 9"), &[("n", level)]), tone);
        }
    });
    let sender: Vec<(&str, &str)> = [
        ("returnPath", tl!("Return path")),
        ("origin", tl!("Sender's IP address")),
        // The sender's own software wrote this one, not the server that took the message in.
        ("originClaimed", tl!("Sender's IP address (as the sender wrote it)")),
    ]
    .into_iter()
    .filter_map(|(key, name)| Some((name, source.said(key)?)))
    .collect();
    if !sender.is_empty() || !source.route.is_empty() {
        heading(ui, t, tl!("Where it came from"));
    }
    if !sender.is_empty() {
        egui::Grid::new("details_sender").num_columns(2).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
            for (name, value) in sender {
                ui.label(egui::RichText::new(name).color(t.text_dim));
                ui.add(egui::Label::new(egui::RichText::new(value).monospace()).wrap());
                ui.end_row();
            }
        });
    }
    if !source.route.is_empty() {
        ui.add_space(4.0);
        route(ui, source, t);
        ui.label(
            egui::RichText::new(tl!("Only the topmost lines come from your own server: the sender can write the others."))
                .color(t.text_dim)
                .size(11.5),
        );
    }
    ui.separator();
    heading(ui, t, tl!("All header lines"));
}

/// How wide `text` is on one line, in `ui`'s font.
fn one_line_width(ui: &Ui, text: &egui::RichText) -> f32 {
    egui::WidgetText::from(text.clone()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::FontSelection::Default).size().x
}

/// The servers it passed, side by side: each with its address and, after the first, when it took
/// the message in; the account's own, the last, marked. A server that doesn't fit in what is left
/// of its row starts the next row, its arrow with it (#2685): egui gives a frame in a wrapping row
/// whatever is left of the row, and a long name there was wrapped down to a letter a line, as
/// tall as many screens, and its frame, wider than that end of the row, ran past it and made the
/// dialog wider than the window. A name longer than a whole row still wraps, in a row of its own.
fn route(ui: &mut Ui, source: &Source, t: &Tokens) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        // The whole of a row: nothing is on it yet.
        let row = ui.available_size_before_wrap().x;
        let gap = ui.spacing().item_spacing.x;
        let last = source.route.len().saturating_sub(1);
        for (n, hop) in source.route.iter().enumerate() {
            let own = n == last && source.route.len() > 1;
            let (fill, edge) = if own { (t.accent_soft, t.accent) } else { (t.surface_sunken, t.border) };
            let frame =
                egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, edge)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 6));
            let mut lines = Vec::new();
            if own {
                lines.push(egui::RichText::new(tl!("your server")).size(11.0).color(t.accent_soft_text));
            }
            lines.push(egui::RichText::new(hop.name.as_str()).color(t.text));
            for line in [hop.ip.as_deref(), hop.date.as_deref()].into_iter().flatten() {
                lines.push(egui::RichText::new(line).size(11.0).color(t.text_dim));
            }
            if n > 0 {
                let arrow = egui::RichText::new("→").color(t.text_dim);
                let width = lines.iter().map(|line| one_line_width(ui, line)).fold(0.0, f32::max) + frame.total_margin().sum().x;
                // The arrow and the whole of the server after it, or a whole row.
                let wanted = (one_line_width(ui, &arrow) + gap + width).min(row);
                if ui.available_size_before_wrap().x < wanted {
                    ui.end_row();
                }
                ui.label(arrow);
            }
            frame.show(ui, |ui| {
                ui.vertical(|ui| {
                    for line in lines {
                        ui.label(line);
                    }
                });
            });
        }
    });
}

/// The word of care over the message's text, and the text in a box of its own that scrolls: as
/// tall as `room` leaves under the word of care, its frame and the gaps round them, from 120
/// points up to `tallest`. The word of care is measured as it is drawn: on however many lines it
/// wraps to at the width it has, with the line that says a source was cut short (#2685).
fn text_box(ui: &mut Ui, source: &Source, t: &Tokens, room: f32, tallest: f32) {
    let top = ui.cursor().min.y;
    crate::rtl::body(ui, |ui| {
        ui.label(egui::RichText::new(tl!("Shown as text: nothing in it runs, opens or is downloaded.")).color(t.text_dim).size(11.5));
        if source.truncated {
            ui.label(egui::RichText::new(tl!("The source is long: only its first megabyte is shown.")).color(t.text_dim).size(11.5));
        }
    });
    let frame = egui::Frame::new().stroke(egui::Stroke::new(1.0, t.border)).fill(t.panel).inner_margin(6.0);
    // Less what the word of care took as it was drawn, with the gap under it, the box's frame,
    // and the gap under the box with the room over the buttons.
    let over = ui.cursor().min.y - top;
    let height = (room - over - frame.total_margin().sum().y - ui.spacing().item_spacing.y - OVER_BUTTONS).clamp(120.0, tallest);
    frame.show(ui, |ui| {
        // As tall as worked out above, whatever room is left: under a long summary, in Details,
        // there is none.
        egui::ScrollArea::both().max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
            // Read only, selectable, and never a link.
            let mut text = source.text.as_str();
            ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY).frame(egui::Frame::NONE));
        });
    });
}

/// How much of the main window's height the dialog leaves for its title, its buttons, its frame
/// and the room round it.
const AROUND: f32 = 160.0;

/// The room over the dialog's buttons.
const OVER_BUTTONS: f32 = 4.0;

/// The dialog's content; whether Close was pressed. No taller than the main window has room for,
/// so that its title and its buttons stay on screen however many servers the message passed and
/// however long its addresses are (#2685): Details' summary, its word of care and its box of
/// header lines scroll together, from the top each time the dialog opens; the box of lines is as
/// tall as the room left under its word of care (as it is drawn, on one line or more, with the
/// line that says a source was cut short), its frame and the gaps round them, from 120 points up
/// to 260 in Details and 420 in View Source. `opening` tells one opening of the dialog from the
/// next ([`crate::windows::Windows::dialog_gen`]).
pub(crate) fn show(ui: &mut Ui, source: &Source, t: &Tokens, opening: u64) -> bool {
    let mut close = false;
    let room = (ui.ctx().content_rect().height() - AROUND).max(160.0);
    if source.details {
        // One scroll state for Details, at the top again for another opening: the server checks
        // first, not where the last message's Details were left. Another opening drops what egui
        // kept of the last one, so the area starts as it did the first time. (The offset set back
        // to 0 alone would keep the speed of a flick still coasting when Details were closed, and
        // that would carry the new opening down with nobody touching it.)
        let area = egui::ScrollArea::vertical().id_salt("details_body").max_height(room).auto_shrink([false, true]);
        // The opening drawn last, and the area's id then.
        let shown = egui::Id::unique("mailcraft-details-shown");
        if let Some((last, id)) = ui.ctx().data(|d| d.get_temp::<(u64, egui::Id)>(shown))
            && last != opening
        {
            ui.ctx().data_mut(|d| d.remove::<egui::scroll_area::State>(id));
        }
        let drawn = area.show(ui, |ui| {
            // Room for the scroll bar beside the box of header lines and its own.
            egui::Frame::NONE.inner_margin(egui::Margin { right: 12, ..egui::Margin::ZERO }).show(ui, |ui| {
                details_summary(ui, source, t);
                // No taller than the area, so that the box's top and its own scroll bar can be
                // in view together.
                text_box(ui, source, t, room, 260.0);
            });
        });
        ui.ctx().data_mut(|d| d.insert_temp(shown, (opening, drawn.id)));
    } else {
        text_box(ui, source, t, room, 420.0);
    }
    ui.add_space(OVER_BUTTONS);
    crate::dialogs::button_row(ui, |ui| {
        if ui.add(egui::Button::new(tl!("Close")).min_size(vec2(72.0, 26.0))).clicked() {
            close = true;
        }
        if ui.add(egui::Button::new(tl!("Copy")).min_size(vec2(72.0, 26.0))).on_hover_text(tl!("Copy all of it")).clicked() {
            ui.ctx().copy_text(source.text.clone());
        }
    });
    close
}

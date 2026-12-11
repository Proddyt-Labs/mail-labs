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

/// The servers it passed, side by side: each with its address and, after the first, when it took
/// the message in; the account's own, the last, marked.
fn route(ui: &mut Ui, source: &Source, t: &Tokens) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        let last = source.route.len().saturating_sub(1);
        for (n, hop) in source.route.iter().enumerate() {
            if n > 0 {
                ui.label(egui::RichText::new("→").color(t.text_dim));
            }
            let own = n == last && source.route.len() > 1;
            let (fill, edge) = if own { (t.accent_soft, t.accent) } else { (t.surface_sunken, t.border) };
            egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, edge)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 6)).show(
                ui,
                |ui| {
                    ui.vertical(|ui| {
                        if own {
                            ui.label(egui::RichText::new(tl!("your server")).size(11.0).color(t.accent_soft_text));
                        }
                        ui.label(egui::RichText::new(hop.name.as_str()).color(t.text));
                        for line in [hop.ip.as_deref(), hop.date.as_deref()].into_iter().flatten() {
                            ui.label(egui::RichText::new(line).size(11.0).color(t.text_dim));
                        }
                    });
                },
            );
        }
    });
}

/// The dialog's content; whether Close was pressed.
pub(crate) fn show(ui: &mut Ui, source: &Source, t: &Tokens) -> bool {
    let mut close = false;
    if source.details {
        details_summary(ui, source, t);
    }
    crate::rtl::body(ui, |ui| {
        ui.label(egui::RichText::new(tl!("Shown as text: nothing in it runs, opens or is downloaded.")).color(t.text_dim).size(11.5));
        if source.truncated {
            ui.label(egui::RichText::new(tl!("The source is long: only its first megabyte is shown.")).color(t.text_dim).size(11.5));
        }
    });
    egui::Frame::new().stroke(egui::Stroke::new(1.0, t.border)).fill(t.panel).inner_margin(6.0).show(ui, |ui| {
        egui::ScrollArea::both().max_height(if source.details { 260.0 } else { 420.0 }).auto_shrink([false, false]).show(ui, |ui| {
            // Read only, selectable, and never a link.
            let mut text = source.text.as_str();
            ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY).frame(egui::Frame::NONE));
        });
    });
    ui.add_space(4.0);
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

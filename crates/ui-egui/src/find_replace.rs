// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Find and Replace in the message being written (Format Text › Editing): what to look for, what
//! to put in its place and whether letter case counts. The dialog only collects them: Find Next
//! runs `edit.find`, Replace and Replace All `edit.replace`, and the text scrolls to what they
//! select, with the dialog off it (#3376). Replace All is one step of the message's undo.

use egui::{Context, Pos2, Rect, RichText, Ui, Vec2, vec2};
use mailcraft_model::rich::MAX_FIND;
use serde_json::{Value, json};

use crate::MailApp;
use crate::dialogs::button_row;
use crate::spelling_dialog::place;
use crate::theme::Tokens;
use crate::widgets::primary_button;

pub const WIDTH: f32 = 420.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FindReplace {
    pub text: String,
    pub with: String,
    pub match_case: bool,
    /// Opened for Replace: the field and the buttons for it are shown.
    pub replace: bool,
    /// What the last search or replacement came to.
    pub note: String,
    /// The place in the text it found, `[from, to)`: what the dialog stays off.
    found: Option<(usize, usize)>,
    /// Where that was on screen in the last frame, to tell when the text has stopped scrolling.
    seen: Option<Rect>,
    /// Where the dialog went to be off it; `None`: along the bottom of the text.
    moved: Option<Pos2>,
}

impl FindReplace {
    /// Opened from the message being written (or the signature open), the text looked for to
    /// begin with being what is selected, when that is one short line.
    pub fn open(app: &MailApp, replace: bool) -> Option<FindReplace> {
        let (body, _) = app.session.doc()?;
        let sel = body.selection();
        let selected: String =
            if sel.is_empty() { String::new() } else { body.plain().chars().skip(sel.start()).take(sel.end() - sel.start()).collect() };
        let text = if selected.contains('\n') || selected.chars().count() > MAX_FIND { String::new() } else { selected };
        let found = (!text.is_empty()).then(|| (sel.start(), sel.end()));
        Some(FindReplace { text, replace, found, ..FindReplace::default() })
    }

    /// Where the text it found is on screen, when it is.
    pub(crate) fn found_rect(&self, app: &MailApp, ctx: &Context) -> Option<Rect> {
        let (from, to) = self.found?;
        crate::compose::editor::spelling_selection_rect(app, ctx, from, to)
    }

    /// Where the dialog goes, for [`crate::dialogs::window_at`]. It stays put from one
    /// Find Next to the next, so that the button is under the pointer for another click, and moves
    /// only off a text it would cover, once the text has stopped scrolling.
    pub(crate) fn stand(&mut self, ctx: &Context, found: Option<Rect>, pane: Option<Rect>) -> impl FnOnce(Vec2) -> Pos2 + use<> {
        let still = found == self.seen;
        self.seen = found;
        if !still {
            ctx.request_repaint();
        }
        let size = ctx.memory(|m| m.area_rect(egui::Id::unique("dialog"))).map(|r| r.size());
        if let (true, Some(found), Some(size)) = (still, found, size) {
            self.moved = off(ctx.content_rect(), found, pane, size, self.moved);
        }
        let (moved, screen) = (self.moved, ctx.content_rect());
        move |size| moved.unwrap_or_else(|| place(screen, None, pane, size))
    }

    /// The dialog's contents; whether it is done.
    pub fn show(&mut self, app: &mut MailApp, ui: &mut Ui, enter: bool) -> bool {
        // Captions start at the right edge in Hebrew.
        crate::rtl::body(ui, |ui| self.contents(app, ui, enter))
    }

    fn contents(&mut self, app: &mut MailApp, ui: &mut Ui, enter: bool) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut done = false;
        ui.label(tl!("Find what"));
        let resp = ui.add(egui::TextEdit::singleline(&mut self.text).char_limit(MAX_FIND).desired_width(f32::INFINITY));
        let resp = crate::text_menu::field(resp);
        app.hit.add("findText", 0, resp.rect);
        if !resp.has_focus() && ui.memory(|m| m.focused().is_none()) {
            resp.request_focus();
        }
        if self.replace {
            ui.label(tl!("Replace with"));
            let resp = ui.add(egui::TextEdit::singleline(&mut self.with).char_limit(MAX_FIND).desired_width(f32::INFINITY));
            app.hit.add("replaceText", 0, crate::text_menu::field(resp).rect);
        }
        let case = ui.checkbox(&mut self.match_case, tl!("Match case"));
        app.hit.add("findMatchCase", 0, case.rect);
        if !self.note.is_empty() {
            ui.label(RichText::new(self.note.as_str()).color(t.text_dim));
        }
        let can = !self.text.is_empty() && !self.text.contains(['\n', '\r']);
        let (mut next, mut one, mut all) = (enter && can, false, false);
        ui.add_space(4.0);
        button_row(ui, |ui| {
            let b = ui.add(egui::Button::new(tl!("Close")).min_size(vec2(72.0, 26.0)));
            app.hit.add("findClose", 0, b.rect);
            done |= b.clicked();
            if self.replace {
                let b = ui.add_enabled(can, egui::Button::new(tl!("Replace All")).min_size(vec2(72.0, 26.0)));
                app.hit.add("replaceAll", 0, b.rect);
                all = b.clicked();
                let b = ui.add_enabled(can, egui::Button::new(tl!("Replace")).min_size(vec2(72.0, 26.0)));
                app.hit.add("replaceOne", 0, b.rect);
                one = b.clicked();
            }
            let b = primary_button(ui, tl!("Find Next"), can);
            app.hit.add("findNext", 0, b.rect);
            next |= b.clicked();
        });
        let base = json!({"text": self.text, "matchCase": self.match_case});
        let with = |mut v: Value, extra: Value| {
            if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
                o.extend(e.clone());
            }
            v
        };
        let asked = if all {
            Some(("edit.replace", with(base, json!({"with": self.with, "all": true}))))
        } else if one {
            Some(("edit.replace", with(base, json!({"with": self.with}))))
        } else if next {
            Some(("edit.find", base))
        } else {
            None
        };
        if let Some((command, params)) = asked {
            self.note = match app.execute(command, params) {
                Ok(v) => {
                    self.found = place_found(&v);
                    if self.found.is_some() {
                        crate::compose::editor::reveal_spelling(app, ui.ctx());
                        ui.ctx().request_repaint();
                    }
                    said(&v, all)
                }
                Err(e) => tl!(&e).to_string(),
            };
        }
        done
    }
}

/// Where a dialog `size` large, now at `at` (`None`: along the bottom of `pane`), goes to be off
/// `found`: nowhere when it is off it, back to the bottom when that is off it, or else under or
/// over it.
fn off(screen: Rect, found: Rect, pane: Option<Rect>, size: Vec2, at: Option<Pos2>) -> Option<Pos2> {
    // (On the screen as it is now, where the dialog is drawn: the window may be smaller than it was.)
    let at = at.map(|at| at.min(screen.max - size).max(screen.min));
    let bottom = place(screen, None, pane, size);
    let covers = |at: Pos2| Rect::from_min_size(at, size).expand(2.0).intersects(found);
    if !covers(at.unwrap_or(bottom)) {
        at
    } else if covers(bottom) {
        Some(place(screen, Some(found), pane, size))
    } else {
        None
    }
}

/// The place a search or a replacement selected.
fn place_found(v: &Value) -> Option<(usize, usize)> {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok());
    Some((n("from")?, n("to")?))
}

/// What a search or a replacement came to, in a line.
fn said(v: &Value, all: bool) -> String {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    if all {
        return tln!(n("replaced"), "{n} replacement was made.", "{n} replacements were made.");
    }
    if v.get("found").and_then(Value::as_bool) != Some(true) {
        return tl!("The text wasn't found.").to_string();
    }
    crate::i18n::fmt(tl!("{n} of {total}"), &[("n", &n("place").to_string()), ("total", &n("count").to_string())])
}

#[cfg(test)]
#[path = "find_replace_tests.rs"]
mod find_replace_tests;

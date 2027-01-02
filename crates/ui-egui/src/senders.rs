// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Folder › Clean Up › Senders (#1207, part 3): the senders of the folder in view, most messages
//! first, as the engine counts them (`mail.senders`): how many messages, how many unread, the
//! newest one's date, how each can be unsubscribed from, and whether it has a sender warning. The
//! owner ticks several, then Unsubscribe (`ui.unsubscribeMany` on each one's newest message, its
//! own question first), Delete All (`mail.delete`, to Deleted Items, undoable) or Move All (their
//! messages selected, then Move Items, which moves those and no others). Nothing happens on a tick: only on a button, and each
//! button closes the dialog first, so that the question or dialog it leads to is the one shown.

use std::collections::{BTreeSet, HashSet};

use egui::{RichText, Ui, vec2};
use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::MailApp;
use crate::dialogs::button_row;
use crate::people_view::one_line;
use crate::reading::unsubscribe as unsub;
use crate::theme::Tokens;
use crate::widgets::primary_button;

pub const WIDTH: f32 = 720.0;

/// The sender column's width: a longer name or address is cut short, whole on hover.
const NAME_WIDTH: f32 = 240.0;

/// The most characters of a name or an address a tooltip shows: the whole of any real one, and a
/// hostile one stops there.
const TIP_MOST: usize = 2_000;

/// A name or an address on its row, cut to `most` characters, and whole (cleaned all the same,
/// up to [`TIP_MOST`]) for its tooltip.
fn label_and_tip(text: &str, most: usize) -> (String, String) {
    (one_line(text, most), one_line(text, TIP_MOST))
}

/// A sender, as `mail.senders` answers it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub sender: String,
    pub name: String,
    pub messages: u64,
    pub unread: u64,
    pub last: i64,
    pub newest: Id,
    /// `oneClick`, `mail` or `page`; `None` when its newest message offers nothing.
    pub way: Option<String>,
    /// Why it offers nothing.
    pub why: String,
    pub warning: bool,
}

pub struct Senders {
    pub(crate) folder: Id,
    pub(crate) rows: Vec<Row>,
    /// Senders past those listed.
    pub(crate) more: u64,
    /// The senders ticked, by address.
    pub(crate) ticked: BTreeSet<String>,
    /// Why Delete All or Move All did nothing: said in the dialog, which stays open.
    pub(crate) refused: Option<String>,
    /// Move All's messages, pinned in the Move Items it opens ([`MoveItems::only`](crate::move_items::MoveItems::only)):
    /// in conversation view their selected rows stand for whole conversations, other senders' mail too.
    pub(crate) moving: Option<Vec<Id>>,
}

impl Senders {
    /// The senders of `folder` (else the folder in view); `None` when the engine refuses.
    pub fn open(app: &mut MailApp, params: &Value) -> Option<Senders> {
        let asked = match params.get("folder") {
            Some(folder) if !folder.is_null() => json!({"folder": folder}),
            _ => json!({}),
        };
        let answer = app.session.run("mail.senders", &asked).ok()?;
        Some(Senders::from_answer(&answer))
    }

    pub(crate) fn from_answer(answer: &Value) -> Senders {
        let rows = answer
            .get("senders")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let text = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
                let number = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
                Some(Row {
                    sender: r.get("sender").and_then(Value::as_str)?.to_string(),
                    name: text("name"),
                    messages: number("messages"),
                    unread: number("unread"),
                    last: r.get("last").and_then(Value::as_i64).unwrap_or(0),
                    newest: r.get("newest").and_then(Value::as_u64)?,
                    way: r.get("way").and_then(Value::as_str).map(str::to_string),
                    why: text("why"),
                    warning: r.get("warning").and_then(Value::as_bool) == Some(true),
                })
            })
            .collect();
        Senders {
            folder: answer.get("folder").and_then(Value::as_u64).unwrap_or(0),
            rows,
            more: answer.get("more").and_then(Value::as_u64).unwrap_or(0),
            ticked: BTreeSet::new(),
            refused: None,
            moving: None,
        }
    }

    /// The account the folder is of: whose outcomes its rows say (each account's address has
    /// its own unsubscribe link).
    fn account(&self, app: &MailApp) -> mailcraft_model::Id {
        app.session.mailbox.folder(self.folder).map_or(0, |f| f.account)
    }

    fn ticked_rows(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| self.ticked.contains(&r.sender))
    }

    /// The newest message of each ticked sender that offers a way MailCraft takes itself (one
    /// click, or by mail; a page is opened from a message), and isn't unsubscribed from already
    /// in this folder's account (taken, or a request in the Outbox): what Unsubscribe goes ahead
    /// with. A failed one is tried again, and one whose page was only opened (nothing says it
    /// was done there) is asked again the way its newest message gives. A message gone since the
    /// list was counted (a sync, Delete All) is left out, so that it doesn't fail the others.
    pub(crate) fn to_unsubscribe(&self, app: &MailApp) -> Vec<Id> {
        let account = self.account(app);
        let done = |r: &Row| matches!(unsub::outcome(app, account, &r.sender), Some(unsub::Outcome::Accepted | unsub::Outcome::Queued));
        let here = |r: &Row| app.session.mailbox.message(r.newest).is_some();
        self.ticked_rows().filter(|r| takes_itself(app, r) && !done(r) && here(r)).map(|r| r.newest).collect()
    }

    /// Every message in the folder of the ticked senders: what Delete All and Move All act on.
    /// More than one command takes ([`MAX_IDS`](mailcraft_engine::p::MAX_IDS)) is refused here,
    /// with why, before anything is done: never a part of them, never a command that fails
    /// after the dialog has closed.
    pub(crate) fn their_messages(&self, app: &MailApp) -> Result<Vec<Id>, String> {
        let senders: HashSet<String> = self.ticked.iter().cloned().collect();
        let ids = mailcraft_engine::cmd::unsubscribe::of_senders(&app.session.mailbox, self.folder, &senders);
        whole(ids)
    }

    /// The dialog's contents. Returns what to run once it has closed (`None` while it stays open),
    /// or `Some(vec![])` for Close.
    pub fn show(&mut self, app: &mut MailApp, ui: &mut Ui, enter: bool) -> Option<Vec<(String, Value)>> {
        let t = Tokens::get(ui.ctx());
        let folder = app.session.mailbox.folder(self.folder).map(|f| crate::nav::folder_name(f).to_string()).unwrap_or_default();
        ui.label(RichText::new(crate::i18n::fmt(tl!("Senders in {folder}"), &[("folder", &one_line(&folder, 60))])).strong());
        ui.label(
            RichText::new(tl!("Tick senders to unsubscribe from their lists, or to delete or move all their messages in this folder."))
                .color(t.text_dim),
        );
        // The one-click requests on their way, one at a time, which can be stopped: said in an
        // empty folder too.
        let pending = unsub::pending(app);
        if pending > 0 {
            ui.horizontal(|ui| {
                ui.label(tln!(pending as u64, "Unsubscribing: {n} list left.", "Unsubscribing: {n} lists left."));
                if unsub::waiting(app) > 0
                    && ui.link(tl!("Stop")).on_hover_text(tl!("The lists not yet asked aren't asked; the one being asked still is.")).clicked()
                {
                    unsub::stop(app);
                }
            });
        }
        if self.rows.is_empty() {
            ui.label(tl!("No messages in this folder."));
            let mut ok = enter;
            button_row(ui, |ui| ok |= primary_button(ui, tl!("OK"), true).clicked());
            return ok.then(Vec::new);
        }
        self.table(app, ui, &t);
        if self.more > 0 {
            ui.label(
                RichText::new(tln!(self.more, "and {n} more sender, with fewer messages", "and {n} more senders, with fewer messages"))
                    .color(t.text_dim),
            );
        }
        if let Some(why) = &self.refused {
            ui.label(RichText::new(why).color(t.orange));
        }
        let unsubscribe = self.to_unsubscribe(app);
        let any = !self.ticked.is_empty();
        let mut then = None;
        ui.add_space(4.0);
        button_row(ui, |ui| {
            if ui.add(egui::Button::new(tl!("Close")).min_size(vec2(72.0, 26.0))).clicked() {
                then = Some(Vec::new());
            }
            if ui.add_enabled(any, egui::Button::new(tl!("Move All…")).min_size(vec2(72.0, 26.0))).clicked() {
                match self.their_messages(app) {
                    Ok(ids) => {
                        self.moving = Some(ids.clone());
                        then = Some(vec![("mail.select".to_string(), json!({"ids": ids})), ("ui.dialog".to_string(), json!({"name": "moveItems"}))]);
                    }
                    Err(why) => self.refused = Some(why),
                }
            }
            if ui.add_enabled(any, egui::Button::new(tl!("Delete All")).min_size(vec2(72.0, 26.0))).clicked() {
                match self.their_messages(app) {
                    Ok(ids) => then = Some(vec![("mail.delete".to_string(), json!({"ids": ids}))]),
                    Err(why) => self.refused = Some(why),
                }
            }
            let tip = tl!("Each ticked sender's newest message says how: MailCraft asks first.");
            // One unsubscribe at a time: the button waits for the requests on their way.
            let can = !unsubscribe.is_empty() && pending == 0;
            if primary_button(ui, tl!("Unsubscribe"), can).on_hover_text(tip).clicked() && can {
                then = Some(vec![("ui.unsubscribeMany".to_string(), json!({"ids": unsubscribe}))]);
            }
        });
        then
    }

    fn table(&mut self, app: &MailApp, ui: &mut Ui, t: &Tokens) {
        let (now, twelve) = (app.session.now(), app.session.prefs.twelve_hour);
        let account = self.account(app);
        egui::ScrollArea::vertical().id_salt("senders_rows").max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new("senders_grid").num_columns(6).striped(true).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                let mut all = !self.rows.is_empty() && self.rows.iter().all(|r| self.ticked.contains(&r.sender));
                if ui.add(egui::Checkbox::without_text(&mut all)).on_hover_text(tl!("Tick every sender listed")).changed() {
                    self.refused = None;
                    self.ticked = if all { self.rows.iter().map(|r| r.sender.clone()).collect() } else { BTreeSet::new() };
                }
                for head in [tl!("Sender"), tl!("Messages"), tl!("Unread"), tl!("Last received"), tl!("How to unsubscribe")] {
                    ui.label(RichText::new(head).strong());
                }
                ui.end_row();
                for r in &self.rows {
                    let mut on = self.ticked.contains(&r.sender);
                    if ui.add(egui::Checkbox::without_text(&mut on)).changed() {
                        self.refused = None;
                        if on {
                            self.ticked.insert(r.sender.clone());
                        } else {
                            self.ticked.remove(&r.sender);
                        }
                    }
                    ui.vertical(|ui| {
                        // On one line each, cut short to the column, which is as wide whatever
                        // the name: the columns after it stay in the window. The whole of each on
                        // hover.
                        ui.set_width(NAME_WIDTH);
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        let name = if r.name.trim().is_empty() { r.sender.clone() } else { r.name.clone() };
                        ui.horizontal(|ui| {
                            if r.warning {
                                let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                                crate::icons::paint(ui.painter(), rect, "warning", t.text, t.orange);
                            }
                            let (name, tip) = label_and_tip(&name, 200);
                            ui.label(name).on_hover_text(tip);
                        });
                        let (sender, tip) = label_and_tip(&r.sender, 320);
                        ui.label(RichText::new(sender).color(t.text_dim).small()).on_hover_text(tip);
                    });
                    ui.label(r.messages.to_string());
                    let share = r.unread.saturating_mul(100).checked_div(r.messages).unwrap_or(0);
                    // The count beside the share: 1 of 1 000 is 0 %, and isn't none.
                    ui.label(format!("{} ({share} %)", r.unread));
                    ui.label(crate::dates::list_label(r.last, now, app.session.offset_at(r.last), twelve));
                    let (said, tip) = way_text(app, account, r);
                    let resp = ui.label(RichText::new(said).color(if r.way.is_some() { t.text } else { t.text_dim }));
                    if !tip.is_empty() {
                        resp.on_hover_text(tip);
                    }
                    ui.end_row();
                }
            });
        });
    }
}

/// Every id, or why not: more than one command takes ([`MAX_IDS`](mailcraft_engine::p::MAX_IDS)).
pub(crate) fn whole(ids: Vec<Id>) -> Result<Vec<Id>, String> {
    let max = mailcraft_engine::p::MAX_IDS;
    if ids.len() <= max {
        return Ok(ids);
    }
    Err(crate::i18n::fmt(
        tl!(
            "Nothing was done: these senders have {n} messages in this folder, and Delete All and Move All take at most {max} at once. Tick fewer senders, or delete or move some of their messages from the message list first."
        ),
        &[("n", &ids.len().to_string()), ("max", &max.to_string())],
    ))
}

/// How a sender's row says it can be unsubscribed from, or what came of it, and why not.
fn way_text(app: &MailApp, account: Id, r: &Row) -> (String, String) {
    match unsub::outcome(app, account, &r.sender) {
        Some(unsub::Outcome::Accepted) => return (tl!("Unsubscribed").to_string(), String::new()),
        Some(unsub::Outcome::Queued) => return (tl!("Request in your Outbox").to_string(), String::new()),
        Some(unsub::Outcome::Opened) => return (tl!("Page opened").to_string(), String::new()),
        Some(unsub::Outcome::Failed(why)) => return (tl!("Not unsubscribed").to_string(), why),
        None => {}
    }
    match r.way.as_deref() {
        Some("oneClick") if app.services.unsubscribe.is_some() => (tl!("In one click").to_string(), String::new()),
        Some("oneClick" | "page") => (tl!("On its own page").to_string(), tl!("Open one of its messages to unsubscribe there.").to_string()),
        Some("mail") => (tl!("By mail").to_string(), String::new()),
        _ => ("—".to_string(), r.why.clone()),
    }
}

/// Whether MailCraft unsubscribes from `r` itself: in one click (with a host that can post), or by
/// mail. A sender with only a page of its own is unsubscribed from one of its messages.
fn takes_itself(app: &MailApp, r: &Row) -> bool {
    match r.way.as_deref() {
        Some("oneClick") => app.services.unsubscribe.is_some(),
        Some("mail") => true,
        _ => false,
    }
}

#[cfg(test)]
#[path = "senders_tests.rs"]
mod tests;

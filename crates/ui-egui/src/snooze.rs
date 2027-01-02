// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Snooze in the window (#949): the choices of Home › Tags › Snooze and of a message's right-click
//! menu, the "Choose a date and time…" dialog, Return Now, and the mark a snoozed message wears in
//! the list. The window only collects a time and runs `mail.snooze` and `mail.unsnooze`; what
//! waits, and when it comes back, is the engine's.

use egui::Ui;
use mailcraft_engine::cmd::snooze::{Choice, choices, time_from_now};
use mailcraft_model::{Id, MAX_SNOOZE_AHEAD, Message};
use mailcraft_time::DateTime;
use serde_json::json;

use crate::MailApp;
use crate::forms::kit;
use crate::theme::Tokens;

/// A message that came back this much after its Return time (MailCraft was closed, say) is marked
/// with both times, as is one that came back before it (a reply arrived, or Return Now).
const LATE: i64 = 5 * 60;

/// A time as the marks and the menu write it, in the zone the calendar is shown in: `Oct 12 9:00
/// AM`, with the year when it isn't this one. (Short, so that a narrow list shows all of it.)
pub(crate) fn when(app: &MailApp, at: i64) -> String {
    let t = app.session.wall_at(at);
    let twelve = app.session.prefs.twelve_hour;
    if t.date.year != app.session.today().year {
        return crate::dates::medium_time(t, twelve);
    }
    format!("{} {}", crate::dates::month_day(t.date), crate::dates::clock(t, twelve))
}

/// Whether the folder in view is its account's Snoozed folder.
pub(crate) fn in_snoozed_folder(app: &MailApp) -> bool {
    let mb = &app.session.mailbox;
    mb.folder(app.session.view.folder).is_some_and(|f| mb.snoozed_folder(f.account) == Some(f.id))
}

/// Whether `m` waits in its account's Snoozed folder for its Return time.
fn waiting(app: &MailApp, m: &Message) -> Option<i64> {
    let z = m.snooze.filter(|z| z.waiting())?;
    (app.session.mailbox.snoozed_folder(m.account) == Some(m.folder)).then_some(z.until)
}

/// Whether the Returns column says when `m` comes back: the row needs no mark for it then.
pub(crate) fn in_returns_column(app: &MailApp, m: &Message) -> bool {
    in_snoozed_folder(app) && waiting(app, m).is_some()
}

/// The Return time of `m` as the Snoozed folder's Returns column writes it; empty for a message
/// this computer has no time for (another device snoozed it).
pub(crate) fn returns(app: &MailApp, m: &Message) -> String {
    waiting(app, m).map(|at| when(app, at)).unwrap_or_default()
}

/// What the list says of a row's snooze: of `head`, the message the row shows, or of any of
/// `members` that came back and hasn't been read.
pub(crate) fn mark(app: &MailApp, head: &Message, members: &[Id]) -> Option<String> {
    let back = std::iter::once(head).chain(members.iter().filter_map(|id| app.session.mailbox.message(*id))).find(|m| m.came_back());
    if let Some(z) = back.and_then(|m| m.snooze) {
        let came = z.returned.unwrap_or(z.until);
        return Some(if came < z.until || came.saturating_sub(z.until) >= LATE {
            crate::i18n::fmt(tl!("Came back {back}, due {due}"), &[("back", &when(app, came)), ("due", &when(app, z.until))])
        } else {
            crate::i18n::fmt(tl!("Snoozed until {when}"), &[("when", &when(app, z.until))])
        });
    }
    let at = when(app, waiting(app, head)?);
    let words = if in_snoozed_folder(app) { tl!("Returns {when}") } else { tl!("Snoozed until {when}") };
    Some(crate::i18n::fmt(words, &[("when", &at)]))
}

fn label(choice: Choice) -> &'static str {
    match choice {
        Choice::LaterToday => tl!("Later today"),
        Choice::Tomorrow => tl!("Tomorrow"),
        Choice::Weekend => tl!("This weekend"),
        Choice::NextWeek => tl!("Next week"),
    }
}

/// Whether a selected message waits in Snoozed, so that Return Now has something to do.
pub(crate) fn any_waiting(app: &mut MailApp) -> bool {
    let ids = app.session.acting_on();
    ids.iter().any(|id| app.session.mailbox.message(*id).is_some_and(|m| waiting(app, m).is_some()))
}

/// [`any_waiting`] of the messages selected themselves, for a menu's button, which can't have the
/// list built.
pub(crate) fn selected_waits(app: &MailApp) -> bool {
    let s = &app.session;
    s.sel.messages.iter().any(|id| s.mailbox.message(*id).is_some_and(|m| waiting(app, m).is_some())) && app.enabled("mail.unsnooze")
}

/// The items of the Snooze menu (ribbon and right-click), acting on the selection.
pub(crate) fn items(ui: &mut Ui, app: &mut MailApp) {
    // (Mail that can't be snoozed: why, instead.)
    if let Some(why) = app.session.registry.get("mail.snooze").and_then(|c| (c.enabled)(&app.session)) {
        ui.label(tl!(why));
        return;
    }
    for (choice, at) in choices(&app.session) {
        let (label, time) = (label(choice), when(app, at));
        let said = format!("{label}, {time}");
        let item = ui.add(egui::Button::new(label).shortcut_text(time).min_size(egui::vec2(250.0, 0.0)));
        item.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &said));
        if item.clicked() {
            let _ = app.run("mail.snooze", json!({"until": at}));
            ui.close();
        }
    }
    ui.separator();
    if ui.add(egui::Button::new(tl!("Choose a date and time…")).min_size(egui::vec2(250.0, 0.0))).clicked() {
        let _ = app.run("mail.snooze", json!({}));
        ui.close();
    }
}

/// The whole mark, for the pointer over one that a narrow row cut short.
pub(crate) fn whole(ui: &Ui, at: egui::Rect, key: impl egui::AsIdSalt, mark: &str) {
    crate::widgets::tip(ui.interact(at, ui.scope_id().with(("snooze_mark", key)), egui::Sense::hover()), mark);
}

/// What the dialog did in a frame.
pub enum Outcome {
    Open,
    Close,
}

/// "Choose a date and time…": the messages it was opened for, and a date and time or a time from
/// now.
pub struct Ask {
    ids: Vec<Id>,
    /// Days, hours and minutes from now, instead of the date and time.
    from_now: bool,
    date: String,
    time: String,
    days: String,
    hours: String,
    minutes: String,
    error: String,
    /// Whether the time was one when `error` was last looked at: it goes once that changes.
    said_of: Result<(), No>,
    focus: bool,
}

/// Why what is typed is no Return time: a field isn't filled in, or the time is none that
/// `mail.snooze` takes as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum No {
    Typed,
    Past,
    /// Past what a snooze takes ([`MAX_SNOOZE_AHEAD`]).
    Far,
}

/// A number typed into a days, hours or minutes box: empty is none.
fn number(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() { Some(0) } else { text.parse().ok() }
}

impl Ask {
    /// For the messages selected (`None` when none may be snoozed). It starts at tomorrow's start
    /// of working hours.
    pub fn open(app: &mut MailApp) -> Option<Ask> {
        let ids = app.session.acting_on();
        let s = &app.session;
        if ids.is_empty() || s.mailbox.snooze_refusal(&ids).is_some() {
            return None;
        }
        let tomorrow = DateTime { date: s.today().add_days(1), hour: s.prefs.work_start.min(23), minute: 0, second: 0 };
        Some(Ask {
            ids,
            from_now: false,
            date: tomorrow.date.iso(),
            time: kit::clock_text(u32::from(tomorrow.hour) * 60, s.prefs.twelve_hour),
            days: "1".into(),
            hours: "0".into(),
            minutes: "0".into(),
            error: String::new(),
            said_of: Err(No::Typed),
            focus: true,
        })
    }

    /// The name `ui.dialog` opens it by.
    pub fn name(&self) -> &'static str {
        "snooze"
    }

    /// The Return time typed, or why it isn't one.
    fn at(&self, app: &MailApp) -> Result<i64, No> {
        if self.from_now {
            let typed = (number(&self.days), number(&self.hours), number(&self.minutes));
            let (Some(days), Some(hours), Some(minutes)) = typed else { return Err(No::Typed) };
            if (days, hours, minutes) == (0, 0, 0) {
                return Err(No::Typed);
            }
            return time_from_now(&app.session, days, hours, minutes).ok_or(No::Far);
        }
        let date = mailcraft_time::Date::parse_iso(self.date.trim()).ok_or(No::Typed)?;
        let (hour, minute) = kit::parse_clock(&self.time).ok_or(No::Typed)?;
        let at = app.session.instant_of(DateTime::new(date, hour, minute, 0).ok_or(No::Typed)?);
        let now = app.session.now();
        match at {
            _ if at <= now => Err(No::Past),
            _ if at > now.saturating_add(MAX_SNOOZE_AHEAD) => Err(No::Far),
            _ => Ok(at),
        }
    }

    fn why(&self, no: No) -> &'static str {
        match no {
            No::Typed if self.from_now => tl!("Enter a time from now."),
            No::Typed => tl!("Enter a date and a time."),
            No::Past => tl!("that time has passed: choose a time in the future"),
            No::Far => tl!("choose a time within five years"),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, app: &mut MailApp, t: &Tokens, enter: bool) -> Outcome {
        let mut pass = kit::Pass::new(ui, &app.session, &mut self.focus);
        pass.submit |= enter;
        ui.label(tl!("Bring it back:"));
        ui.radio_value(&mut self.from_now, false, tl!("On a date and time"));
        ui.radio_value(&mut self.from_now, true, tl!("After a time from now"));
        if self.from_now {
            for (name, text) in [(tl!("Days"), &mut self.days), (tl!("Hours"), &mut self.hours), (tl!("Minutes"), &mut self.minutes)] {
                kit::row(ui, name, |ui| {
                    let field = ui.add(egui::TextEdit::singleline(text).desired_width(64.0).char_limit(5));
                    field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, name));
                    crate::text_menu::field(field);
                });
            }
        } else {
            kit::row(ui, tl!("Date"), |ui| {
                pass.date(ui, "snooze_date", &mut self.date, true);
                kit::date_note(ui, &self.date, true);
            });
            kit::row(ui, tl!("Time"), |ui| {
                pass.time(ui, "snooze_time", &mut self.time, true, None);
            });
        }
        let at = self.at(app);
        // A time that can't be is said at once; a field half typed only when it is sent off.
        match at {
            Ok(at) => {
                ui.label(egui::RichText::new(crate::i18n::fmt(tl!("Returns {when}"), &[("when", &when(app, at))])).color(t.text_dim));
            }
            Err(no @ (No::Past | No::Far)) => self.error = self.why(no).to_string(),
            Err(No::Typed) => {}
        }
        let is = at.map(|_| ());
        if std::mem::replace(&mut self.said_of, is) != is && !matches!(at, Err(No::Past | No::Far)) {
            self.error.clear();
        }
        if !self.error.is_empty() {
            ui.label(egui::RichText::new(self.error.as_str()).color(t.red));
        }
        let (ok, cancel) = crate::dialogs::buttons(ui, tl!("Snooze"), true);
        if cancel {
            return Outcome::Close;
        }
        if !(ok || pass.submit) {
            return Outcome::Open;
        }
        let at = match at {
            Ok(at) => at,
            Err(no) => {
                self.error = self.why(no).to_string();
                return Outcome::Open;
            }
        };
        match app.run("mail.snooze", json!({"ids": self.ids, "until": at})) {
            Ok(_) => Outcome::Close,
            Err(e) => {
                self.error = app.refusal_said(&e);
                Outcome::Open
            }
        }
    }
}

impl Ask {
    /// What OK hands `mail.snooze`, but for the time.
    pub(crate) fn params(&self) -> serde_json::Value {
        json!({"ids": self.ids})
    }
}

/// The dialog's frame, for [`crate::dialogs`].
pub fn show(ctx: &egui::Context, d: &mut Ask, app: &mut MailApp, t: &Tokens, enter: bool) -> Outcome {
    let mut outcome = Outcome::Open;
    let open = crate::dialogs::window(ctx, tl!("Snooze"), 400.0, |ui| outcome = d.ui(ui, app, t, enter));
    if open { outcome } else { Outcome::Close }
}

#[cfg(test)]
#[path = "snooze_tests.rs"]
mod tests;

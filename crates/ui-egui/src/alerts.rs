// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Desktop Alerts (R7.1): a notification MailCraft asks the operating system to show while it
//! runs, for a reminder falling due, for new mail in an Inbox of the owner's own accounts, and
//! for a message held in an Outbox.
//!
//! - A reminder's alert comes as it falls due, whether the window is in front or not, beside the
//!   reminders window ([`crate::reminders`]); a reminder put off comes again when it is due again.
//! - New mail is told of only while the window is not in front, once a Send/Receive is over (new
//!   mail here whole whose rules wait to read its text, once they have run, possibly during a
//!   later Send/Receive, or after two minutes though they haven't, #2144): what
//!   arrived is the engine's answer ([`mailcraft_engine::arrivals`]: never an account's first
//!   download, mail a rule moved away, Junk E-mail or other folders, a shared mailbox, mail
//!   already read). A rule that shows a desktop alert has one for the mail it acted on, in
//!   whichever folder of its account it put it, even with the switch for new mail off (#566);
//!   and for mail it could tell of only once it was fetched whole, once that download is over
//!   (the next frame with no Send/Receive under way), unless the run that brought it told of it
//!   already (since the window opened: what was told isn't kept).
//! - A message newly held in an Outbox (#3140: MailCraft can't tell whether it went, or it was
//!   refused, and it waits for the owner) is told of while the window is not in front, once, also
//!   across restarts ([`crate::UiState::held_told`]); one seen held with the window in front, or
//!   with the alerts off, isn't told of later. It goes with the switch for new mail and the
//!   account's own, and says how many, nothing of the message. Not one that was only moved into
//!   the Outbox. One whose alert the host refused isn't counted as told: it is tried again
//!   [`HELD_RETRY`] later.
//! - Up to [`AT_ONCE`] at a time get an alert each; more get one that counts them.
//! - What an alert says is the message's own text, and so hostile: the sender's name and the
//!   subject only (never the body), as plain text, as a name is shown (#454): without control
//!   characters or characters that show nothing (bidirectional overrides, zero-width marks,
//!   tags), cut to [`NAME_CHARS`] and [`SUBJECT_CHARS`].
//! - The window asks the host to show them ([`AlertHost`], [`crate::Services::alert`]); there is
//!   none in the browser, the command line or the tests, and then nothing is shown. MailCraft
//!   plays no sound of its own: sound and Do Not Disturb are the system's.
//! - A click on one, where the system says so, brings the window in front and opens the message
//!   (a reminder's: the reminders window). The host hands back only the window's own number for
//!   the alert, which the window looks up in what it showed.
//! - Nothing can ask for an alert of its own making: no command and no control method shows one.
//!   The window keeps a list of what it showed, for scripts and tests to read (`ui.alerts`).
//! - Alerts are not taken back when the message is read or the reminder dismissed.

use std::collections::{HashSet, VecDeque};

use mailcraft_engine::arrivals::{self, Arrival, InboxMark};
use mailcraft_engine::cmd::view::Reminder;
use mailcraft_model::Id;
use serde::Serialize;
use serde_json::{Value, json};

use crate::MailApp;

/// How many get an alert each; beyond that, one alert counts them.
pub const AT_ONCE: usize = 3;
/// How much of a sender's name is shown, in characters.
pub const NAME_CHARS: usize = 64;
/// How much of a subject, a title or a place is shown, in characters.
pub const SUBJECT_CHARS: usize = 120;
/// How many alerts shown are remembered for `ui.alerts`.
const KEPT: usize = 200;
/// How long new mail whose rules wait to run is held back from its alert. The rules run oldest
/// first across the whole mailbox, a period's work at a time, so mail can wait behind a backlog;
/// past this it is told of though its rules haven't run, as it was before #2144, and none goes
/// without (#2144).
const HELD_FOR: std::time::Duration = std::time::Duration::from_secs(120);

/// How many held messages are remembered as told of, at most; one more is told of once there is
/// room.
const HELD_KEPT: usize = 1000;
/// How long after the host refused the alert for a held message it is asked again.
const HELD_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

/// What an alert is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AlertKind {
    Mail,
    Reminder,
    /// A message held in an Outbox.
    Outbox,
}

/// What a click on an alert opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "opens")]
pub enum Opens {
    /// The message, in its folder.
    Message { message: Id, folder: Id },
    /// A folder (more new mail than gets an alert each: the Inbox it came to).
    Folder { folder: Id },
    /// The reminders window.
    Reminders,
}

/// An alert the window asks the host to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAlert {
    /// The window's own number for it: a click comes back with this, and with nothing else.
    pub key: u64,
    pub kind: AlertKind,
    /// The first line (the sender, the appointment), plain text, cleaned ([`clean`]).
    pub title: String,
    /// The second line (the subject, the time and place), plain text, cleaned.
    pub body: String,
    #[serde(flatten)]
    pub opens: Opens,
}

/// Why the system won't show MailCraft's alerts, as far as the host can tell
/// ([`AlertHost::trouble`]). Said beside the switches in File › Options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertTrouble {
    /// Windows: this copy wasn't installed by the `.msi`, so Windows doesn't know it as a program
    /// that may show notifications.
    NotInstalled,
    /// macOS: this copy doesn't run from the MailCraft app.
    OutsideApp,
    /// The owner (or an organisation's policy) turned MailCraft's notifications off in the
    /// system's settings.
    TurnedOff,
    /// Linux and the BSDs: no notification service answers on the desktop.
    NoService,
}

impl AlertTrouble {
    /// What the owner is told, under the switches: "Desktop alerts can't be shown" and then why,
    /// each translated once ([`crate::i18n::with_reason`]).
    pub fn notice(self) -> String {
        let reason = match self {
            AlertTrouble::NotInstalled => tlc!(
                "why desktop alerts can't be shown",
                "this copy of MailCraft wasn't installed with its installer (.msi), so Windows doesn't know it."
            ),
            AlertTrouble::OutsideApp => tlc!("why desktop alerts can't be shown", "this copy doesn't run from the MailCraft app."),
            AlertTrouble::TurnedOff => return tl!("Desktop alerts are turned off for MailCraft in System Settings.").to_string(),
            AlertTrouble::NoService => tlc!("why desktop alerts can't be shown", "no notification service answers on this desktop."),
        };
        crate::i18n::with_reason(tl!("Desktop alerts can't be shown"), reason)
    }

    pub fn code(self) -> &'static str {
        match self {
            AlertTrouble::NotInstalled => "notInstalled",
            AlertTrouble::OutsideApp => "outsideApp",
            AlertTrouble::TurnedOff => "turnedOff",
            AlertTrouble::NoService => "noService",
        }
    }
}

/// The system's notifications ([`crate::Services::alert`]).
pub trait AlertHost {
    /// Ask the system to show `alert`. An error says why it couldn't (for the log).
    fn show(&self, alert: &DesktopAlert) -> Result<(), String>;
    /// Why the system won't show them, when that is known; `None` when it will (or may). Only
    /// reads: `ui.alerts` asks it too.
    fn trouble(&self) -> Option<AlertTrouble> {
        None
    }
    /// File › Options is showing whether alerts can be shown: a system that keeps a refusal may
    /// ask now whether it still stands, since the owner may have changed it in the system's
    /// settings (macOS, #2859). Returns at once; the answer comes later. Never called by what only
    /// reads (`ui.alerts`).
    fn refresh(&self) {}
    /// The alerts clicked since the last call. Returns at once.
    fn clicked(&self) -> Vec<Click> {
        Vec::new()
    }
    /// The alerts [`AlertHost::show`] said yes to and the system then dropped without showing,
    /// since the last call, by their [`DesktopAlert::key`]: on macOS, those that waited for leave
    /// to show alerts when the answer was no (#2859). The window takes them off what it says was
    /// shown (`ui.alerts`). Returns at once.
    fn dropped(&self) -> Vec<u64> {
        Vec::new()
    }
    /// Ask the system now for leave to show alerts and put a number on the app's icon, when it
    /// hasn't been asked yet; nothing is shown. On macOS the Dock draws the unread count (#2859)
    /// only for an app the notification centre knows and lets badge it, and the centre learns of
    /// the app only when it is asked. A system that asks nothing does nothing.
    fn ask(&self) {}
}

/// A click on an alert, as the system hands it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Click {
    /// The alert's [`DesktopAlert::key`].
    pub key: u64,
    /// What the desktop gave with the click for the window to come in front with (an
    /// xdg-activation token on Wayland), when it gave one: without it a window there may not
    /// raise itself (#959).
    pub token: Option<String>,
}

/// The window's part.
#[derive(Default)]
pub struct State {
    /// What was shown, oldest first, at most [`KEPT`].
    shown: VecDeque<DesktopAlert>,
    next_key: u64,
    /// The mailbox as the last frame without a Send/Receive found it, and the file it was.
    idle: Option<(InboxMark, Option<std::path::PathBuf>)>,
    idle_rev: u64,
    /// The mark a Send/Receive under way started from.
    run: Option<(InboxMark, Option<std::path::PathBuf>)>,
    /// The token of the last click that came with one, for the host to bring the window in front
    /// with ([`take_activation`]).
    activation: Option<String>,
    /// Messages fetched whole after the run that brought them, which a rule showing a desktop
    /// alert acted on then (#566), with the opening of the mailbox they are of
    /// ([`mailcraft_engine::Session::openings`]); at most [`arrivals::MOST`].
    later: Option<(u64, Vec<Id>)>,
    /// Of the messages a run's end told of, those whose rules still waited for them to be fetched
    /// whole, with the opening of their mailbox: a rule's alert once they are isn't a second one.
    /// Not kept: after a restart, such a message may have both.
    /// At most [`arrivals::MOST`], the latest.
    told: Option<(u64, VecDeque<Id>)>,
    /// New mail a run's end held back because its rules still wait to run on mail that is here
    /// whole, with the opening of its mailbox and when each was first held (#2144): told of once
    /// its rules have run, or after [`HELD_FOR`]. At most [`arrivals::MOST`].
    held: Option<(u64, Vec<(Id, mailcraft_time::Stopwatch)>)>,
    /// Snoozed mail that came back, and was told of (then, or the first time), while a Send/Receive is under way (#949), with
    /// the opening of its mailbox: what the run brought of it isn't told of again. With each the key
    /// of its alert, should the system drop that ([`dropped`]); 0 for one told of before.
    back: Option<(u64, Vec<(Id, u64)>)>,
    /// How long mail is held instead of [`HELD_FOR`].
    #[cfg(test)]
    held_for: Option<std::time::Duration>,
    /// The mailbox opening and revision whose Outboxes were last looked at for held messages.
    outbox_seen: Option<(u64, u64)>,
    /// When the host last refused the alert for a held message: tried again [`HELD_RETRY`] on.
    outbox_refused: Option<mailcraft_time::Stopwatch>,
    /// How many held messages are looked after instead of [`HELD_KEPT`], and how long a refused
    /// alert waits instead of [`HELD_RETRY`].
    #[cfg(test)]
    held_kept: Option<usize>,
    #[cfg(test)]
    retry_after: Option<std::time::Duration>,
    /// The system was asked for leave ([`AlertHost::ask`]) in this run.
    asked: bool,
}

/// Text from a message (or an appointment) made fit for an alert, as a name is shown (#454): one
/// line of plain text, without control characters (a line break or a tab becomes a space) or
/// characters that show nothing (bidirectional overrides and isolates, zero-width marks, tags),
/// spaces run together, at most `max` characters with an ellipsis where it was cut.
pub use mailcraft_names::shown as clean;

/// An alert to be shown, before it has its number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub kind: AlertKind,
    pub title: String,
    pub body: String,
    pub opens: Opens,
}

/// The alerts for new mail that arrived in a run: none while the window is in front, and with
/// the switch off only those a rule asked for (#566); one each for up to [`AT_ONCE`] messages,
/// else one that counts them.
pub fn plan_mail(found: &[Arrival], on: bool, focused: bool) -> Vec<Planned> {
    let found: Vec<&Arrival> = found.iter().filter(|a| on || a.rule).collect();
    if focused || found.is_empty() {
        return Vec::new();
    }
    if found.len() > AT_ONCE {
        let first = found.first().map_or(0, |a| a.folder);
        return vec![Planned {
            kind: AlertKind::Mail,
            title: tl!("New mail").to_string(),
            body: tln!(found.len(), "{n} new message", "{n} new messages"),
            opens: Opens::Folder { folder: first },
        }];
    }
    found
        .iter()
        .map(|a| {
            let sender = clean(&a.sender, NAME_CHARS);
            let subject = clean(&a.subject, SUBJECT_CHARS);
            Planned {
                kind: AlertKind::Mail,
                title: if sender.is_empty() { tl!("New message").to_string() } else { sender },
                body: if subject.is_empty() { tl!("(no subject)").to_string() } else { subject },
                opens: Opens::Message { message: a.message, folder: a.folder },
            }
        })
        .collect()
}

/// The alerts for reminders that have just fallen due: one each for up to [`AT_ONCE`], else one
/// that counts them; none when the switch is off.
pub fn plan_reminders(due: &[Reminder], on: bool, twelve_hour: bool) -> Vec<Planned> {
    if !on || due.is_empty() {
        return Vec::new();
    }
    if due.len() > AT_ONCE {
        return vec![Planned {
            kind: AlertKind::Reminder,
            title: tl!("Reminders").to_string(),
            body: tln!(due.len(), "{n} reminder is due", "{n} reminders are due"),
            opens: Opens::Reminders,
        }];
    }
    due.iter()
        .map(|r| {
            let title = clean(&r.title, SUBJECT_CHARS);
            let time = if r.all_day { crate::dates::medium(r.start.date) } else { crate::dates::medium_time(r.start, twelve_hour) };
            let place = clean(&r.location, SUBJECT_CHARS);
            Planned {
                kind: AlertKind::Reminder,
                title: if title.is_empty() { tl!("(no title)").to_string() } else { title },
                body: if place.is_empty() { time } else { format!("{time} · {place}") },
                opens: Opens::Reminders,
            }
        })
        .collect()
}

/// The alerts for follow-up reminders that have just been raised (#948), as [`plan_reminders`]'s:
/// the subject is message text, cleaned and clipped like a new-mail alert's.
pub(crate) fn plan_follow_ups(due: &[crate::reminders::MailRow], on: bool) -> Vec<Planned> {
    if !on || due.is_empty() {
        return Vec::new();
    }
    if due.len() > AT_ONCE {
        return vec![Planned {
            kind: AlertKind::Reminder,
            title: tl!("Reminders").to_string(),
            body: tln!(due.len(), "{n} reminder is due", "{n} reminders are due"),
            opens: Opens::Reminders,
        }];
    }
    due.iter()
        .map(|r| {
            let subject = clean(&r.subject, SUBJECT_CHARS);
            Planned {
                kind: AlertKind::Reminder,
                title: if subject.is_empty() { tl!("(no subject)").to_string() } else { subject },
                body: if r.no_reply { tl!("No reply yet").to_string() } else { tl!("Follow up").to_string() },
                opens: Opens::Reminders,
            }
        })
        .collect()
}

/// `planned` with nothing in it of the message or the appointment: that there is one, and no more
/// ([`crate::UiState::private_titles`]). What a click opens is the same.
pub fn without_names(planned: Planned) -> Planned {
    let (title, body) = match planned.kind {
        AlertKind::Mail => (tl!("New mail"), tln!(1u64, "{n} new message", "{n} new messages")),
        AlertKind::Reminder => (tl!("Reminders"), tln!(1u64, "{n} reminder is due", "{n} reminders are due")),
        // (Says nothing of a message as it is.)
        AlertKind::Outbox => return planned,
    };
    // (One that counts several says nothing else as it is.)
    let counts = match planned.opens {
        Opens::Message { .. } => false,
        Opens::Folder { .. } => true,
        Opens::Reminders => planned.title == title,
    };
    if counts { planned } else { Planned { title: title.to_string(), body, ..planned } }
}

/// Once the mailbox has changed, or a refused alert is due again: tell of the messages held in an
/// Outbox that weren't told of.
fn held(app: &mut MailApp, ctx: &egui::Context) {
    let now = (app.session.openings(), app.session.rev());
    let changed = app.alerts.outbox_seen.replace(now) != Some(now);
    let focused = crate::out_of_sight::window_in_front(ctx);
    let retry = app.alerts.retry_after();
    let left = app.alerts.outbox_refused.map(|at| retry.saturating_sub(at.so_far()));
    // (In front, nothing is asked of the host: what is held now is seen at once.)
    let wait = left.filter(|left| !focused && !left.is_zero());
    if let Some(wait) = wait {
        ctx.request_repaint_after(wait);
    }
    if !changed && (left.is_none() || wait.is_some()) {
        return;
    }
    let ids = app.session.held_in_outbox();
    let mb = &app.session.mailbox;
    // (With its date: another mailbox's message of the same number is another message.)
    let waiting: Vec<_> = ids.iter().rev().filter_map(|&id| mb.message(id)).filter(|m| !mailcraft_model::held_for_moving_in(&m.held)).collect();
    let still: HashSet<(Id, i64)> = waiting.iter().map(|m| (m.id, m.date)).collect();
    app.ui.held_told.retain(|one| still.contains(one));
    let told: HashSet<(Id, i64)> = app.ui.held_told.iter().copied().collect();
    let room = app.alerts.held_kept().saturating_sub(told.len());
    let quiet = focused || !app.ui.alert_new_mail;
    let mut fresh = Vec::new();
    for m in waiting.into_iter().filter(|m| !told.contains(&(m.id, m.date))).take(room) {
        if quiet || mb.account(m.account).is_none_or(|a| a.mute_desktop_mail) {
            app.ui.held_told.push((m.id, m.date));
        } else {
            fresh.push((m.id, m.folder, m.date));
        }
    }
    if wait.is_some() {
        return;
    }
    // One alert for what was found now, the oldest first. Nothing of a message is in it (DASA
    // 1.10.2): how many, and what a click opens.
    let shown = match fresh.last() {
        Some(&(message, folder, _)) => {
            let opens = if fresh.len() == 1 { Opens::Message { message, folder } } else { Opens::Folder { folder } };
            let title = crate::chrome::held_outbox_label(u64::try_from(fresh.len()).unwrap_or(u64::MAX));
            show(app, vec![Planned { kind: AlertKind::Outbox, title, body: tl!("Outbox").to_string(), opens }]).iter().all(Option::is_some)
        }
        None => true,
    };
    if shown {
        app.alerts.outbox_refused = None;
        app.ui.held_told.extend(fresh.into_iter().map(|(id, _, date)| (id, date)));
    } else {
        app.alerts.outbox_refused = Some(mailcraft_time::Stopwatch::start());
        ctx.request_repaint_after(retry);
    }
}

/// Show what was planned, through the host when there is one; what was shown is remembered.
/// The key of each, none for one that was refused (0 where there is no host).
fn show(app: &mut MailApp, planned: Vec<Planned>) -> Vec<Option<u64>> {
    let private = app.ui.private_titles;
    let planned: Vec<Planned> = planned.into_iter().map(|p| if private { without_names(p) } else { p }).collect();
    let Some(host) = &app.services.alert else { return vec![Some(0); planned.len()] };
    let mut keys = Vec::with_capacity(planned.len());
    for p in planned {
        app.alerts.next_key = app.alerts.next_key.wrapping_add(1);
        let alert = DesktopAlert { key: app.alerts.next_key, kind: p.kind, title: p.title, body: p.body, opens: p.opens };
        match host.show(&alert) {
            Ok(()) => {
                keys.push(Some(alert.key));
                if app.alerts.shown.len() >= KEPT {
                    app.alerts.shown.pop_front();
                }
                app.alerts.shown.push_back(alert);
            }
            // (Nothing of the message in the log: only that it failed, and why.)
            Err(e) => {
                log::debug!("a desktop alert wasn't shown: {e}");
                keys.push(None);
            }
        }
    }
    keys
}

/// Messages fetched whole ([`crate::graph_fetch`]): those the engine's answer names, which a rule
/// that shows a desktop alert acted on now (#566), are told of at the next frame with no
/// Send/Receive under way ([`tick`]).
pub(crate) fn downloaded(app: &mut MailApp, said: &Value) {
    let Some(ids) = said.get("alerts").and_then(Value::as_array) else { return };
    let opening = app.session.openings();
    let later = slot_for(&mut app.alerts.later, opening);
    let room = arrivals::MOST.saturating_sub(later.len());
    later.extend(ids.iter().filter_map(Value::as_u64).take(room));
}

/// Reminders that have just fallen due ([`crate::reminders::tick`]).
pub fn reminders_due(app: &mut MailApp, due: &[Reminder]) {
    let planned = plan_reminders(due, app.ui.alert_reminders, app.session.prefs.twelve_hour);
    show(app, planned);
}

/// Snoozed mail that came back at its time (#949, [`crate::snooze_tick`]): told of as new mail is.
pub(crate) fn snoozed_back(app: &mut MailApp, ctx: &egui::Context, ids: &[Id]) {
    let found = arrivals::returned(&app.session.mailbox, ids);
    let opening = app.session.openings();
    // (Only what the owner really was told of: the run's own alert is still to come for the rest. A
    // return made once more, which `returned` leaves out, was told of the first time.)
    let mut told = tell(app, ctx, found, opening);
    let again = |id: &Id| app.session.mailbox.message(*id).is_some_and(|m| m.snooze.is_some_and(|z| z.refusals > 0));
    told.extend(ids.iter().copied().filter(again).map(|id| (id, 0)));
    let was_told = |id: &Id| told.iter().any(|(of, _)| of == id);
    if let Some((_, held)) = app.alerts.held.as_mut() {
        held.retain(|(id, _)| !was_told(id));
    }
    let in_run = busy(app) || app.alerts.run.is_some();
    // (A rule that acted just now asked for an alert at the next frame: this was it. In a run `back` sees to that.)
    if let Some((_, later)) = app.alerts.later.as_mut().filter(|_| !in_run) {
        later.retain(|id| !was_told(id));
    }
    if in_run {
        slot_for(&mut app.alerts.back, opening).extend(told);
    }
}

/// Follow-up reminders that have just been raised ([`crate::reminders::tick`]).
pub(crate) fn follow_ups_due(app: &mut MailApp, due: &[crate::reminders::MailRow]) {
    let planned = plan_follow_ups(due, app.ui.alert_reminders);
    show(app, planned);
}

/// Whether a Send/Receive is under way, or waiting its turn.
fn busy(app: &MailApp) -> bool {
    app.syncing() || app.graph_rx.is_some() || !app.session.driver.round.queue.is_empty()
}

/// Every frame, before anything else: ask once for the leave the Dock's count needs; mark the
/// mailbox while no Send/Receive is under way; once one is over, tell of the new mail it brought;
/// take in the clicks on alerts, and the alerts the system dropped.
pub fn tick(app: &mut MailApp, ctx: &egui::Context) {
    clicks(app, ctx);
    dropped(app);
    // The Dock's unread count needs the system's leave (#2859): asked for once it is on, not at
    // the first alert, which may come days later, or never while the window stays in front.
    if app.ui.dock_badge
        && !app.alerts.asked
        && let Some(host) = &app.services.alert
    {
        host.ask();
        app.alerts.asked = true;
    }
    held(app, ctx);
    let path = app.session.path.clone();
    let opening = app.session.openings();
    if busy(app) {
        if app.alerts.run.is_none() {
            app.alerts.run = app.alerts.idle.take();
        }
        // Mail held for its rules is told of as soon as they have run, a run under way or not.
        let ready = release_held(app, ctx, opening);
        tell(app, ctx, ready, opening);
        return;
    }
    let mut found = Vec::new();
    let back = app
        .alerts
        .back
        .take()
        .filter(|(of, _)| *of == opening)
        .map(|(_, told)| told.into_iter().map(|(id, _)| id).collect::<Vec<_>>())
        .unwrap_or_default();
    if let Some((before, was)) = app.alerts.run.take()
        && was == path
    {
        let (now, mut held) = arrivals::arrivals_holding(&app.session.mailbox, &before);
        held.retain(|id| !back.contains(id));
        found = now;
        let over = hold(app, opening, held);
        found.extend(arrivals::released(&app.session.mailbox, &over, |_| true).0);
    }
    found.extend(release_held(app, ctx, opening));
    // A rule's alert for mail fetched whole after the run that brought it (#566): not for a
    // message told of already, at the run's end or now.
    if let Some((of, ids)) = app.alerts.later.take()
        && of == opening
    {
        let mut told = app.alerts.told.as_mut().filter(|(of, _)| *of == opening).map(|(_, told)| told);
        let mut fresh = Vec::new();
        for id in ids {
            if let Some(told) = told.as_mut()
                && let Some(at) = told.iter().position(|t| *t == id)
            {
                told.remove(at);
            } else if !found.iter().any(|a| a.message == id) {
                fresh.push(id);
            }
        }
        found.extend(arrivals::alerted(&app.session.mailbox, &fresh));
    }
    found.retain(|a| !back.contains(&a.message));
    tell(app, ctx, found, opening);
    let rev = app.session.rev();
    if app.alerts.idle.is_none() || app.alerts.idle_rev != rev || app.alerts.idle.as_ref().is_some_and(|(_, p)| *p != path) {
        app.alerts.idle = Some((arrivals::mark(&app.session.mailbox), path));
        app.alerts.idle_rev = rev;
    }
}

impl State {
    fn held_for(&self) -> std::time::Duration {
        #[cfg(test)]
        if let Some(limit) = self.held_for {
            return limit;
        }
        HELD_FOR
    }

    fn held_kept(&self) -> usize {
        #[cfg(test)]
        if let Some(most) = self.held_kept {
            return most;
        }
        HELD_KEPT
    }

    fn retry_after(&self) -> std::time::Duration {
        #[cfg(test)]
        if let Some(wait) = self.retry_after {
            return wait;
        }
        HELD_RETRY
    }
}

/// What `slot` keeps for the mailbox opening `opening`: emptied first when it kept another's.
fn slot_for<T: Default>(slot: &mut Option<(u64, T)>, opening: u64) -> &mut T {
    let kept = slot.get_or_insert_with(|| (opening, T::default()));
    if kept.0 != opening {
        *kept = (opening, T::default());
    }
    &mut kept.1
}

/// Hold `held` ([`arrivals::arrivals_holding`]) back from its alert, at most [`arrivals::MOST`]
/// in all; those that don't fit are returned, to be told of at once rather than not at all.
fn hold(app: &mut MailApp, opening: u64, mut held: Vec<Id>) -> Vec<Id> {
    let stored = slot_for(&mut app.alerts.held, opening);
    let over = held.split_off(arrivals::MOST.saturating_sub(stored.len()).min(held.len()));
    let since = mailcraft_time::Stopwatch::start();
    stored.extend(held.into_iter().map(|id| (id, since)));
    over
}

/// The held mail whose turn has come, to be told of: its rules have run, or it has been held
/// [`HELD_FOR`]. Mail still waiting stays held, with frames asked for until it is let go of. A rule's
/// alert among it is taken out of [`State::later`] too, so that it is told of once.
fn release_held(app: &mut MailApp, ctx: &egui::Context, opening: u64) -> Vec<Arrival> {
    let Some((of, held)) = app.alerts.held.take().filter(|(of, _)| *of == opening) else { return Vec::new() };
    let limit = app.alerts.held_for();
    let ids: Vec<Id> = held.iter().map(|(id, _)| *id).collect();
    let late: HashSet<Id> = held.iter().filter(|(_, at)| at.so_far() >= limit).map(|(id, _)| *id).collect();
    let (ready, waiting) = arrivals::released(&app.session.mailbox, &ids, |id| late.contains(&id));
    let waiting: HashSet<Id> = waiting.into_iter().collect();
    let still: Vec<_> = held.into_iter().filter(|(id, _)| waiting.contains(id)).collect();
    if !still.is_empty() {
        app.alerts.held = Some((of, still));
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }
    if let Some((later_of, later)) = app.alerts.later.as_mut()
        && *later_of == opening
    {
        let told: HashSet<Id> = ready.iter().map(|a| a.message).collect();
        later.retain(|id| !told.contains(id));
    }
    ready
}

/// Show the alerts for `found`: not for an account that mutes them; mail whose rules still wait
/// is remembered, so that a rule's alert for it later isn't a second one. Answers
/// the messages an alert was shown for, with its key (one that counts them is for each).
fn tell(app: &mut MailApp, ctx: &egui::Context, mut found: Vec<Arrival>, opening: u64) -> Vec<(Id, u64)> {
    found.retain(|arrival| app.session.mailbox.account(arrival.account).is_some_and(|a| !a.mute_desktop_mail));
    if found.is_empty() {
        return Vec::new();
    }
    let focused = crate::out_of_sight::window_in_front(ctx);
    let on = app.ui.alert_new_mail;
    if !focused {
        let waiting = |a: &&Arrival| (on || a.rule) && app.session.mailbox.message(a.message).is_some_and(|m| m.rules_waiting.is_some());
        let still: Vec<Id> = found.iter().filter(waiting).map(|a| a.message).collect();
        if !still.is_empty() {
            let told = slot_for(&mut app.alerts.told, opening);
            for id in still {
                if told.len() >= arrivals::MOST {
                    told.pop_front();
                }
                told.push_back(id);
            }
        }
    }
    let planned = plan_mail(&found, on, focused);
    let keys = show(app, planned);
    // One each, in their order, or one for all; none while the window is in front.
    let asked = found.iter().filter(|a| on || a.rule);
    let key = |at: usize| if keys.len() == 1 { keys.first() } else { keys.get(at) }.copied().flatten();
    asked.enumerate().filter_map(|(at, a)| Some((a.message, key(at)?))).collect()
}

/// Clicks on alerts: the window comes in front, and what the alert was about is opened.
fn clicks(app: &mut MailApp, ctx: &egui::Context) {
    let Some(host) = &app.services.alert else { return };
    let clicks = host.clicked();
    for click in clicks.into_iter().take(20) {
        let Some(opens) = app.alerts.shown.iter().find(|a| a.key == click.key).map(|a| a.opens) else { continue };
        if click.token.is_some() {
            app.alerts.activation = click.token;
        }
        open(app, ctx, opens);
    }
}

/// The token the last click on an alert came with, once: the host brings the window in front with
/// it, where asking for the focus alone isn't enough (Wayland, #959).
pub fn take_activation(app: &mut MailApp) -> Option<String> {
    app.alerts.activation.take()
}

impl State {
    /// Another mailbox took the place of the open one: a click on an alert about a message of that
    /// one, which may still be on the desktop, opens none of this one's.
    pub(crate) fn forget_shown(&mut self) {
        self.shown.retain(|alert| alert.opens == Opens::Reminders);
    }
}

/// Alerts the system dropped after the host said yes to them come off what `ui.alerts` says was
/// shown.
fn dropped(app: &mut MailApp) {
    let Some(host) = &app.services.alert else { return };
    let keys = host.dropped();
    if keys.is_empty() {
        return;
    }
    // Nor was the owner told of the returns they were for: the run's own alert is still to come (#949).
    if let Some((_, back)) = app.alerts.back.as_mut() {
        back.retain(|(_, key)| !keys.contains(key));
    }
    // Only the newest can still be on the list, which holds at most KEPT.
    let keys = keys.get(keys.len().saturating_sub(KEPT)..).unwrap_or_default();
    app.alerts.shown.retain(|alert| !keys.contains(&alert.key));
}

/// Bring the window in front and open what an alert was about.
pub fn open(app: &mut MailApp, ctx: &egui::Context, opens: Opens) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    match opens {
        Opens::Message { message, folder } => {
            app.ui.backstage = false;
            if app.session.mailbox.message(message).is_some_and(|m| m.folder == folder) {
                // As the owner's click: the message being written in the reading pane goes to
                // Drafts, and the message is shown in its folder (#727). Selected before anything
                // else changes, so that a draft that can't be saved leaves the folder and the
                // selection as they were; then the mail, from wherever the window was.
                if app.run("mail.select", json!({"id": message, "elsewhere": true})).is_ok() {
                    let _ = app.execute("view.mail", json!({}));
                    // (The owner's click on the notification, not a script's.)
                    if !app.driven && !app.control_recent() {
                        app.owner_picks(message);
                    }
                    app.reveal_selection = true;
                }
            } else if app.session.mailbox.folder(folder).is_some() {
                // Moved or gone since: its folder, at least.
                let _ = app.execute("folder.select", json!({"id": folder}));
            }
        }
        Opens::Folder { folder } => {
            app.ui.backstage = false;
            if app.session.mailbox.folder(folder).is_some() {
                let _ = app.execute("folder.select", json!({"id": folder}));
            }
        }
        Opens::Reminders => app.reminders.asked_for = true,
    }
}

/// `ui.alerts`: the switches, whether alerts can be shown here, and the alerts shown, newest last.
pub fn inspect(app: &MailApp, p: &Value) -> Value {
    let most = p.get("limit").and_then(Value::as_u64).map_or(KEPT, |n| usize::try_from(n).unwrap_or(KEPT).min(KEPT));
    let skip = app.alerts.shown.len().saturating_sub(most);
    let shown: Vec<&DesktopAlert> = app.alerts.shown.iter().skip(skip).collect();
    let trouble = app.services.alert.as_ref().and_then(|h| h.trouble());
    json!({
        "newMail": app.ui.alert_new_mail,
        "reminders": app.ui.alert_reminders,
        "available": app.services.alert.is_some() && trouble.is_none(),
        "trouble": trouble.map(AlertTrouble::code),
        "shown": shown,
    })
}

/// File › Options: the two switches, and why alerts can't be shown when they can't.
pub(crate) fn options(app: &mut MailApp, ui: &mut egui::Ui, t: &crate::theme::Tokens) {
    let mut mail = app.ui.alert_new_mail;
    if ui
        .checkbox(&mut mail, tl!("Show a desktop alert when new mail arrives"))
        .on_hover_text(tl!("Only while MailCraft isn't the window in front, and only for the Inboxes of your own accounts."))
        .changed()
    {
        let _ = app.run("ui.desktopAlerts", json!({"newMail": mail}));
    }
    let mut reminders = app.ui.alert_reminders;
    if ui.checkbox(&mut reminders, tl!("Show a desktop alert for reminders")).changed() {
        let _ = app.run("ui.desktopAlerts", json!({"reminders": reminders}));
    }
    let mut private = app.ui.private_titles;
    if ui
        .checkbox(&mut private, tl!("Hide names and subjects in desktop alerts and window titles"))
        .on_hover_text(tl!(
            "Alerts say only that mail arrived or a reminder is due. For a shared screen, or alerts shown while the computer is locked."
        ))
        .changed()
    {
        let _ = app.run("ui.privateTitles", json!({"value": private}));
    }
    if let Some(host) = app.services.alert.as_ref() {
        host.refresh();
    }
    if let Some(trouble) = app.services.alert.as_ref().and_then(|h| h.trouble()) {
        ui.label(egui::RichText::new(trouble.notice()).color(t.text_dim));
    }
}

#[cfg(test)]
#[path = "alerts_tests.rs"]
mod tests;

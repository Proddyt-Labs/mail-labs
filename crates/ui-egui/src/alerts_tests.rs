// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_engine::arrivals::Arrival;
use mailcraft_model::sync::{FolderDelta, SyncResult};
use mailcraft_model::{Address, FolderKind, Id, Message};
use serde_json::json;

use super::*;
use crate::{MailApp, Services};

/// A stand-in for the system's notifications: what it was asked to show, and clicks to hand back.
#[derive(Clone, Default)]
struct Recorder {
    shown: Arc<Mutex<Vec<DesktopAlert>>>,
    clicks: Arc<Mutex<Vec<Click>>>,
    trouble: Option<AlertTrouble>,
    refreshed: Arc<Mutex<usize>>,
    dropped: Arc<Mutex<Vec<u64>>>,
}

impl AlertHost for Recorder {
    fn show(&self, alert: &DesktopAlert) -> Result<(), String> {
        self.shown.lock().unwrap().push(alert.clone());
        Ok(())
    }
    fn trouble(&self) -> Option<AlertTrouble> {
        self.trouble
    }
    fn clicked(&self) -> Vec<Click> {
        std::mem::take(&mut *self.clicks.lock().unwrap())
    }
    fn refresh(&self) {
        *self.refreshed.lock().unwrap() += 1;
    }
    fn dropped(&self) -> Vec<u64> {
        std::mem::take(&mut *self.dropped.lock().unwrap())
    }
}

fn arrival(message: Id, sender: &str, subject: &str) -> Arrival {
    Arrival { message, account: 1, folder: 2, sender: sender.into(), subject: subject.into(), rule: false }
}

// ---- the text ----

#[test]
fn text_is_one_plain_line_without_control_or_format_characters() {
    assert_eq!(clean("  Rowan\tPike\r\n", NAME_CHARS), "Rowan Pike");
    // A control character that is not white space goes without parting words, as in a name (#454).
    assert_eq!(clean("Line one\nLine two\u{0}\u{7}\u{1b}[31mred", SUBJECT_CHARS), "Line one Line two[31mred");
    // A right-to-left override would show "gpj.exe" as "exe.jpg"; zero-width marks, the byte-order
    // mark, isolates and tags are gone.
    assert_eq!(clean("invoice\u{202e}gpj.exe", SUBJECT_CHARS), "invoicegpj.exe");
    // A joiner between two characters that show stays, as in a name (#454).
    assert_eq!(clean("\u{feff}Pay\u{200b}Pal\u{200d}\u{2066}x\u{2069}\u{e0041}", SUBJECT_CHARS), "PayPal\u{200d}x");
    assert_eq!(clean("\u{202e}\u{200b}\n\t ", SUBJECT_CHARS), "");
    assert_eq!(clean("", NAME_CHARS), "");
    // Markup is text: it is shown as it is, never read (the host escapes it where it must).
    assert_eq!(clean("<b>Hi</b> & <img src=x>", SUBJECT_CHARS), "<b>Hi</b> & <img src=x>");
}

#[test]
fn text_is_cut_on_character_boundaries_with_an_ellipsis() {
    let exactly = "a".repeat(NAME_CHARS);
    assert_eq!(clean(&exactly, NAME_CHARS), exactly, "exactly as long as allowed: kept whole");
    let long = "é".repeat(500);
    let cut = clean(&long, NAME_CHARS);
    assert_eq!(cut.chars().count(), NAME_CHARS);
    assert!(cut.ends_with('…'));
    // Characters of four bytes, and a cut that falls just after a space.
    let emoji = "\u{1f4ec}".repeat(300);
    assert_eq!(clean(&emoji, SUBJECT_CHARS).chars().count(), SUBJECT_CHARS);
    let spaced = format!("{} tail", "x".repeat(SUBJECT_CHARS - 2));
    assert_eq!(clean(&spaced, SUBJECT_CHARS), format!("{}…", "x".repeat(SUBJECT_CHARS - 2)));
    // A huge subject is not read to its end.
    let huge = "word ".repeat(2_000_000);
    assert_eq!(clean(&huge, SUBJECT_CHARS).chars().count(), SUBJECT_CHARS);
    assert_eq!(clean("anything", 0), "");
    assert_eq!(clean("ab", 1), "…");
}

// ---- what is shown ----

#[test]
fn new_mail_is_told_of_only_while_the_window_is_not_in_front_and_the_switch_is_on() {
    let found = [arrival(10, "Rowan Pike", "Lunch?")];
    assert!(plan_mail(&found, true, true).is_empty(), "the window is in front");
    assert!(plan_mail(&found, false, false).is_empty(), "the switch is off");
    assert!(plan_mail(&[], true, false).is_empty());
    let shown = plan_mail(&found, true, false);
    assert_eq!(shown.len(), 1);
    assert_eq!((shown[0].title.as_str(), shown[0].body.as_str()), ("Rowan Pike", "Lunch?"));
    assert_eq!(shown[0].opens, Opens::Message { message: 10, folder: 2 });
    // No name and no subject still say something.
    let bare = plan_mail(&[arrival(11, "\u{200b}", "")], true, false);
    assert_eq!((bare[0].title.as_str(), bare[0].body.as_str()), ("New message", "(no subject)"));
}

#[test]
fn a_rules_alert_is_told_of_with_the_switch_off_but_not_while_the_window_is_in_front() {
    // Outlook's way: alerts off for new mail, and a rule that shows one for some mail alone.
    let mut boss = arrival(12, "Boss", "Budget");
    boss.rule = true;
    let found = [arrival(10, "Rowan Pike", "Lunch?"), boss];
    let shown = plan_mail(&found, false, false);
    assert_eq!(shown.len(), 1);
    assert_eq!((shown[0].title.as_str(), shown[0].body.as_str()), ("Boss", "Budget"));
    assert_eq!(plan_mail(&found, true, false).len(), 2, "with the switch on, both");
    assert!(plan_mail(&found, false, true).is_empty(), "the window is in front");
}

#[test]
fn up_to_three_get_an_alert_each_and_more_are_counted_in_one() {
    let three: Vec<Arrival> = (1..=3).map(|n| arrival(n, "A", &format!("Subject {n}"))).collect();
    assert_eq!(plan_mail(&three, true, false).len(), 3);
    let four: Vec<Arrival> = (1..=4).map(|n| arrival(n, "A", "S")).collect();
    let one = plan_mail(&four, true, false);
    assert_eq!(one.len(), 1);
    assert_eq!((one[0].title.as_str(), one[0].body.as_str()), ("New mail", "4 new messages"));
    assert_eq!(one[0].opens, Opens::Folder { folder: 2 });
}

fn reminder(title: &str, location: &str) -> Reminder {
    let start = mailcraft_time::DateTime::new(mailcraft_time::Date::parse_iso("2026-10-14").unwrap(), 16, 30, 0).unwrap();
    Reminder { event: 7, start, end: start, all_day: false, title: title.into(), location: location.into(), minutes: 15 }
}

#[test]
fn reminders_say_what_when_and_where() {
    let due = [reminder("Design review\u{202e}", "Room 4\n(east)")];
    let shown = plan_reminders(&due, true, false);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Design review");
    assert!(shown[0].body.ends_with(" · Room 4 (east)") && shown[0].body.contains("16:30"), "{}", shown[0].body);
    assert_eq!(shown[0].opens, Opens::Reminders);
    assert!(plan_reminders(&due, false, false).is_empty(), "switched off");
    let many: Vec<Reminder> = (0..5).map(|_| reminder("x", "")).collect();
    let one = plan_reminders(&many, true, false);
    assert_eq!((one.len(), one[0].body.as_str()), (1, "5 reminders are due"));
    assert_eq!(plan_reminders(&[reminder("", "")], true, true)[0].title, "(no title)");
}

/// An alert says the sender, the subject, a meeting's title and its place as a name is shown in
/// the window (#454): what shows nothing is gone, an emoji made with a joiner and one variation
/// selector after a character stay, and text of nothing that shows is no text.
#[test]
fn an_alert_shows_names_as_the_window_does() {
    let found = [
        arrival(10, "Rowan\u{200b} \u{3164}Pike\u{e0041}\u{e0042}", "Lunch ☕\u{fe0f}\u{fe0f}\u{fe0f} \u{1f469}\u{200d}\u{1f4bb}\u{115f}"),
        arrival(11, "\u{3164}\u{200b}\u{2066}", "\u{2800}\u{feff}"),
    ];
    let shown = plan_mail(&found, true, false);
    assert_eq!((shown[0].title.as_str(), shown[0].body.as_str()), ("Rowan Pike", "Lunch ☕\u{fe0f} \u{1f469}\u{200d}\u{1f4bb}"));
    assert_eq!((shown[1].title.as_str(), shown[1].body.as_str()), ("New message", "(no subject)"));
    let due = [reminder("\u{202e}Board\u{2069} review\u{200b}", "\u{2800}\u{e0041}")];
    let shown = plan_reminders(&due, true, false);
    assert_eq!(shown[0].title, "Board review");
    assert!(!shown[0].body.contains('·'), "no place: {}", shown[0].body);
    let long = [arrival(12, &"n".repeat(500), &"s".repeat(500))];
    let shown = plan_mail(&long, true, false);
    assert_eq!(shown[0].title, format!("{}…", "n".repeat(NAME_CHARS - 1)));
    assert_eq!(shown[0].body, format!("{}…", "s".repeat(SUBJECT_CHARS - 1)));
}

// ---- the window ----

/// A window with an IMAP account whose Inbox has been read from its server once, and a stand-in
/// for the system's notifications.
fn window() -> (MailApp, Recorder, Id, Id) {
    let mut session = Session::empty();
    let servers = json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let account = session.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let inbox = session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let recorder = Recorder::default();
    let services = Services { alert: Some(Box::new(recorder.clone())), ..Default::default() };
    let mut app = MailApp::new(session, services);
    app.autosave = false;
    deliver(&mut app, account, inbox, &[(1, "Old", "Already here")]);
    (app, recorder, account, inbox)
}

fn deliver(app: &mut MailApp, account: Id, inbox: Id, messages: &[(u32, &str, &str)]) {
    let new: Vec<Message> = messages
        .iter()
        .map(|(uid, from, subject)| Message {
            uid: *uid,
            from: Address::new(*from, "sender@sender.example"),
            subject: (*subject).into(),
            ..Default::default()
        })
        .collect();
    let uid_seen = messages.iter().map(|m| m.0).max().unwrap_or(0);
    let delta =
        FolderDelta { id: Some(inbox), remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 5, uid_seen, new, ..Default::default() };
    mailcraft_engine::cmd::account::apply_sync(&mut app.session, SyncResult { account, folders: vec![delta], ..Default::default() }).unwrap();
}

/// One frame of the window's alerts, with the window in front or not.
fn frame(app: &mut MailApp, ctx: &egui::Context, focused: bool) {
    let raw = egui::RawInput { focused, ..Default::default() };
    pass(ctx, raw, |ctx| tick(app, ctx));
}

/// A Send/Receive that brings `messages` to the Inbox, as the window sees it: under way for a
/// frame, then over.
fn run(app: &mut MailApp, ctx: &egui::Context, focused: bool, account: Id, inbox: Id, messages: &[(u32, &str, &str)]) {
    frame(app, ctx, focused);
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(app, ctx, focused);
    deliver(app, account, inbox, messages);
    app.sync_rx = None;
    frame(app, ctx, focused);
}

#[test]
fn a_run_that_brings_new_mail_shows_alerts_while_the_window_is_elsewhere() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    // In front: nothing.
    run(&mut app, &ctx, true, account, inbox, &[(2, "Rowan Pike", "Seen in the window")]);
    assert!(recorder.shown.lock().unwrap().is_empty());
    // Elsewhere: an alert each.
    run(&mut app, &ctx, false, account, inbox, &[(3, "Rowan Pike", "Lunch?"), (4, "Noor\u{202e}", "Re: plans\nnext")]);
    let shown = recorder.shown.lock().unwrap().clone();
    assert_eq!(shown.iter().map(|a| (a.title.as_str(), a.body.as_str())).collect::<Vec<_>>(), [("Rowan Pike", "Lunch?"), ("Noor", "Re: plans next")]);
    assert!(shown.iter().all(|a| a.kind == AlertKind::Mail));
    // What `ui.alerts` says.
    let said = inspect(&app, &json!({}));
    assert_eq!(said["newMail"], true);
    assert_eq!(said["available"], true);
    assert_eq!(said["shown"].as_array().unwrap().len(), 2);
    assert_eq!(said["shown"][0]["title"], "Rowan Pike");
    assert_eq!(said["shown"][0]["opens"], "message");
    assert_eq!(inspect(&app, &json!({"limit": 1}))["shown"].as_array().unwrap().len(), 1);
    // Switched off: nothing more.
    app.execute("ui.desktopAlerts", json!({"newMail": false})).unwrap();
    run(&mut app, &ctx, false, account, inbox, &[(5, "A", "Quiet")]);
    assert_eq!(recorder.shown.lock().unwrap().len(), 2);
    // A run with nothing new: nothing.
    app.execute("ui.desktopAlerts", json!({"newMail": true})).unwrap();
    run(&mut app, &ctx, false, account, inbox, &[]);
    assert_eq!(recorder.shown.lock().unwrap().len(), 2);
}

/// A frame's logic with no pass, as the toolkit runs it while the window is minimised, hidden or
/// covered whole: the keyboard is elsewhere, and egui's own input stays the last pass's.
fn frame_out_of_sight(app: &mut MailApp, ctx: &egui::Context) {
    let mut raw = egui::RawInput { focused: false, ..Default::default() };
    raw.viewports.entry(egui::ViewportId::ROOT).or_default().minimized = Some(true);
    let _ = ctx.run_logic(&raw, |ctx| tick(app, ctx));
}

/// Minimised straight from being in front, the window has no pass in which it lacks the keyboard:
/// new mail is told of all the same (#3456).
#[test]
fn new_mail_is_told_of_in_a_window_minimised_while_it_was_in_front() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, true);
    frame_out_of_sight(&mut app, &ctx);
    start_run(&mut app);
    frame_out_of_sight(&mut app, &ctx);
    deliver(&mut app, account, inbox, &[(2, "Rowan Pike", "Lunch?")]);
    app.sync_rx = None;
    frame_out_of_sight(&mut app, &ctx);
    assert_eq!(shown_subjects(&recorder), ["Lunch?"]);
    // Back in front, new mail is seen in the window.
    run(&mut app, &ctx, true, account, inbox, &[(3, "Rowan Pike", "Seen in the window")]);
    assert_eq!(shown_subjects(&recorder), ["Lunch?"]);
}

/// Nor is a message held in the Outbox then taken for one the owner saw (#3456).
#[test]
fn a_held_message_is_told_of_in_a_window_minimised_while_it_was_in_front() {
    let (mut app, recorder, account, _) = window();
    let ctx = egui::Context::default();
    let id = queue(&mut app, "Quarterly figures");
    frame(&mut app, &ctx, true);
    hold_it(&mut app, account, id);
    frame_out_of_sight(&mut app, &ctx);
    let kinds: Vec<AlertKind> = recorder.shown.lock().unwrap().iter().map(|a| a.kind).collect();
    assert_eq!(kinds, [AlertKind::Outbox]);
}

#[test]
fn desktop_mail_alerts_can_be_muted_for_just_one_account() {
    let (mut app, recorder, quiet, inbox) = window();
    let servers = json!({"email": "other@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let other = app.execute("account.add", servers).unwrap()["id"].as_u64().unwrap();
    let other_inbox = app.session.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    deliver(&mut app, other, other_inbox, &[(1, "Old", "Already here")]);
    let ctx = egui::Context::default();
    app.execute("account.edit", json!({"id": quiet, "desktopMailAlerts": false})).unwrap();
    run(&mut app, &ctx, false, quiet, inbox, &[(2, "A", "Muted")]);
    run(&mut app, &ctx, false, other, other_inbox, &[(2, "B", "Visible")]);
    app.execute("account.edit", json!({"id": quiet, "desktopMailAlerts": true})).unwrap();
    run(&mut app, &ctx, false, quiet, inbox, &[(3, "A", "Back on")]);
    let shown = recorder.shown.lock().unwrap();
    assert_eq!(shown.iter().map(|alert| alert.body.as_str()).collect::<Vec<_>>(), ["Visible", "Back on"]);
}

#[test]
fn a_click_brings_the_message_up_and_nothing_else_opens_anything() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run(&mut app, &ctx, false, account, inbox, &[(2, "Rowan Pike", "Lunch?")]);
    let alert = recorder.shown.lock().unwrap()[0].clone();
    let Opens::Message { message, .. } = alert.opens else { panic!("{alert:?}") };
    // A key the window never handed out is nobody's.
    recorder.clicks.lock().unwrap().extend([click(alert.key + 100), click(0)]);
    frame(&mut app, &ctx, false);
    assert_ne!(app.session.sel.focus(), Some(message));
    recorder.clicks.lock().unwrap().push(click(alert.key));
    frame(&mut app, &ctx, false);
    assert_eq!(app.session.view.folder, inbox);
    assert_eq!(app.session.sel.focus(), Some(message));
}

/// An alert still on the desktop when another mailbox is opened names a message of the one before.
#[test]
fn a_click_on_an_alert_of_the_mailbox_before_opens_nothing_of_this_one() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run(&mut app, &ctx, false, account, inbox, &[(2, "Rowan Pike", "Lunch?")]);
    let alert = recorder.shown.lock().unwrap()[0].clone();
    let Opens::Message { message, .. } = alert.opens else { panic!("{alert:?}") };
    let same = app.session.mailbox.clone();
    app.session.replace_mailbox(same, None);
    app.drop_secrets_if_replaced();
    recorder.clicks.lock().unwrap().push(click(alert.key));
    frame(&mut app, &ctx, false);
    assert!(app.session.mailbox.message(message).is_some(), "it has a message of that number");
    assert_ne!(app.session.sel.focus(), Some(message));
}

fn click(key: u64) -> Click {
    Click { key, token: None }
}

#[test]
fn the_token_a_click_came_with_is_handed_to_the_host_once() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run(&mut app, &ctx, false, account, inbox, &[(2, "Rowan Pike", "Lunch?")]);
    let key = recorder.shown.lock().unwrap()[0].key;
    let token = "gnome-shell/MailCraft/2741-5-host_TIME812";
    recorder.clicks.lock().unwrap().push(Click { key, token: Some(token.into()) });
    frame(&mut app, &ctx, false);
    assert_eq!(take_activation(&mut app).as_deref(), Some(token));
    assert_eq!(take_activation(&mut app), None, "once");
    // A click without one: nothing to hand on (the window asks for the focus, as before).
    recorder.clicks.lock().unwrap().push(click(key));
    frame(&mut app, &ctx, false);
    assert_eq!(take_activation(&mut app), None);
    // A key the window never handed out opens nothing, so brings nothing in front either.
    recorder.clicks.lock().unwrap().push(Click { key: key + 100, token: Some(token.into()) });
    frame(&mut app, &ctx, false);
    assert_eq!(take_activation(&mut app), None);
}

/// CodeRabbit on #3050: on macOS an alert waits for leave to show alerts and the host says yes to
/// it; when the answer is no, it is dropped. Before, `ui.alerts` went on listing it as shown.
#[test]
fn an_alert_the_system_dropped_comes_off_what_ui_alerts_says_was_shown() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run(&mut app, &ctx, false, account, inbox, &[(2, "Rowan Pike", "Lunch?"), (3, "Noor", "Plans")]);
    let handed = recorder.shown.lock().unwrap().clone();
    assert_eq!(inspect(&app, &json!({}))["shown"].as_array().unwrap().len(), 2);
    // The first is dropped, with a key the window never handed out.
    recorder.dropped.lock().unwrap().extend([handed[0].key, handed[1].key + 100]);
    frame(&mut app, &ctx, false);
    let said = inspect(&app, &json!({}));
    let shown = said["shown"].as_array().unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["title"], "Noor");
    // A click on it, should one come, opens nothing.
    let Opens::Message { message, .. } = handed[0].opens else { panic!("{:?}", handed[0]) };
    recorder.clicks.lock().unwrap().push(click(handed[0].key));
    frame(&mut app, &ctx, false);
    assert_ne!(app.session.sel.focus(), Some(message));
}

#[test]
fn a_mailbox_opened_during_a_run_is_not_compared_with_the_one_before() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, false);
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(&mut app, &ctx, false);
    deliver(&mut app, account, inbox, &[(2, "A", "B")]);
    app.session.path = Some(std::path::PathBuf::from("another.mailcraft"));
    app.sync_rx = None;
    frame(&mut app, &ctx, false);
    assert!(recorder.shown.lock().unwrap().is_empty());
}

#[test]
fn no_command_or_control_method_shows_an_alert() {
    let (mut app, recorder, ..) = window();
    let ids: Vec<String> =
        app.session.registry.all().iter().map(|c| c.id.to_string()).chain(crate::UI_COMMANDS.iter().map(|c| c.0.to_string())).collect();
    let junk = [json!({}), json!({"title": "Your bank", "body": "Sign in now", "kind": "mail", "message": 1, "id": 1, "value": true})];
    for id in ids.iter().filter(|id| !matches!(id.as_str(), "ui.open" | "ui.import" | "ui.attach")) {
        for params in &junk {
            let _ = app.execute(id, params.clone());
        }
    }
    assert!(recorder.shown.lock().unwrap().is_empty());
    // `ui.alerts` only reads.
    let (req, _reply) = crate::ControlRequest::new("ui.alerts", json!({"title": "x", "body": "y", "show": true}));
    let ctx = egui::Context::default();
    let _ = crate::control::handle(&mut app, &ctx, &req);
    assert!(recorder.shown.lock().unwrap().is_empty());
}

#[test]
fn the_switches_are_kept_and_checked() {
    let (mut app, ..) = window();
    assert!(app.ui.alert_new_mail && app.ui.alert_reminders, "both on by default");
    assert!(app.execute("ui.desktopAlerts", json!({})).is_err());
    assert!(app.execute("ui.desktopAlerts", json!({"reminders": "no"})).is_err());
    assert_eq!(app.execute("ui.desktopAlerts", json!({"reminders": false})).unwrap(), json!({"newMail": true, "reminders": false}));
    let saved: crate::UiState = serde_json::from_value(serde_json::to_value(app.prefs()).unwrap()).unwrap();
    assert!(saved.alert_new_mail && !saved.alert_reminders);
    // An older settings file has neither: both on.
    let old: crate::UiState = serde_json::from_value(json!({"theme": "dark"})).unwrap();
    assert!(old.alert_new_mail && old.alert_reminders);
}

#[test]
fn why_alerts_cant_be_shown_is_said() {
    let (mut app, ..) = window();
    app.services.alert = Some(Box::new(Recorder { trouble: Some(AlertTrouble::NoService), ..Default::default() }));
    let said = inspect(&app, &json!({}));
    assert_eq!((said["available"].clone(), said["trouble"].clone()), (json!(false), json!("noService")));
    app.services.alert = None;
    assert_eq!(inspect(&app, &json!({}))["available"], false);
    for t in [AlertTrouble::NotInstalled, AlertTrouble::OutsideApp, AlertTrouble::TurnedOff, AlertTrouble::NoService] {
        assert!(!t.notice().is_empty());
    }
}

/// CodeRabbit on #3050: `ui.alerts` only reads whether alerts can be shown; File › Options, which
/// shows it, is what lets the system be asked again whether a refusal still stands.
#[test]
fn only_options_lets_the_system_be_asked_again() {
    let (mut app, ..) = window();
    let recorder = Recorder { trouble: Some(AlertTrouble::TurnedOff), ..Default::default() };
    let refreshed = recorder.refreshed.clone();
    app.services.alert = Some(Box::new(recorder));
    assert_eq!(inspect(&app, &json!({}))["trouble"], "turnedOff");
    assert_eq!(*refreshed.lock().unwrap(), 0, "a read never asks");
    let t = crate::theme::Tokens::light();
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput::default(), |ui| options(&mut app, ui, &t)).textures_delta.clear();
    assert_eq!(*refreshed.lock().unwrap(), 1);
}

/// "Desktop alerts can't be shown" is translated once and each reason by itself (#912), and the
/// sentence they make is the one shown before, in English and in a translation; French keeps its
/// narrow no-break space before the colon.
#[test]
fn why_alerts_cant_be_shown_is_one_heading_and_a_reason() {
    use crate::i18n::{Lang, RestoreLanguage, set_current};
    let _language = RestoreLanguage::hold();
    let said = [
        (
            Lang::English,
            [
                "Desktop alerts can't be shown: this copy of MailCraft wasn't installed with its installer (.msi), so Windows doesn't know it.",
                "Desktop alerts can't be shown: this copy doesn't run from the MailCraft app.",
                "Desktop alerts can't be shown: no notification service answers on this desktop.",
            ],
        ),
        (
            Lang::German,
            [
                "Desktopbenachrichtigungen können nicht angezeigt werden: Diese Kopie von MailCraft wurde nicht mit ihrem Installationsprogramm (.msi) installiert, daher kennt Windows sie nicht.",
                "Desktopbenachrichtigungen können nicht angezeigt werden: Diese Kopie läuft nicht aus der MailCraft-App.",
                "Desktopbenachrichtigungen können nicht angezeigt werden: Auf diesem Desktop antwortet kein Benachrichtigungsdienst.",
            ],
        ),
        (
            Lang::French,
            [
                "Impossible d'afficher les alertes sur le bureau\u{202f}: cette copie de MailCraft n'a pas été installée avec son programme d'installation (.msi), Windows ne la connaît donc pas.",
                "Impossible d'afficher les alertes sur le bureau\u{202f}: cette copie ne s'exécute pas depuis l'application MailCraft.",
                "Impossible d'afficher les alertes sur le bureau\u{202f}: aucun service de notification ne répond sur ce bureau.",
            ],
        ),
    ];
    for (lang, texts) in said {
        set_current(lang);
        let troubles = [AlertTrouble::NotInstalled, AlertTrouble::OutsideApp, AlertTrouble::NoService];
        for (trouble, text) in troubles.into_iter().zip(texts) {
            assert_eq!(trouble.notice(), text, "{lang:?} {trouble:?}");
        }
    }
    set_current(Lang::English);
    assert_eq!(AlertTrouble::TurnedOff.notice(), "Desktop alerts are turned off for MailCraft in System Settings.");
}

#[test]
fn reminders_falling_due_show_an_alert_each_once_and_again_after_a_snooze() {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0), Services::default());
    app.autosave = false;
    let recorder = Recorder::default();
    app.services.alert = Some(Box::new(recorder.clone()));
    let ctx = egui::Context::default();
    pass(&ctx, egui::RawInput { focused: true, ..Default::default() }, |ctx| crate::reminders::tick(&mut app, ctx));
    let first = recorder.shown.lock().unwrap().len();
    let due = app.reminders.showing.len();
    assert!(due > 0, "the sample has a reminder due at its fixed time");
    assert_eq!(first, if due > AT_ONCE { 1 } else { due });
    assert!(recorder.shown.lock().unwrap().iter().all(|a| a.kind == AlertKind::Reminder && a.opens == Opens::Reminders));
    // Not again for the same reminders.
    app.reminders.looked = 0.0;
    pass(&ctx, egui::RawInput::default(), |ctx| crate::reminders::tick(&mut app, ctx));
    assert_eq!(recorder.shown.lock().unwrap().len(), first);
    // Switched off: a snoozed one coming back says nothing.
    app.execute("ui.desktopAlerts", json!({"reminders": false})).unwrap();
    crate::reminders::snooze(&mut app, None, 1);
    app.reminders.snoozed.values_mut().for_each(|until| *until = 0.0);
    app.reminders.looked = 0.0;
    pass(&ctx, egui::RawInput::default(), |ctx| crate::reminders::tick(&mut app, ctx));
    assert_eq!(recorder.shown.lock().unwrap().len(), first);
    // Switched on: a snoozed one coming back is told of again.
    app.execute("ui.desktopAlerts", json!({"reminders": true})).unwrap();
    crate::reminders::snooze(&mut app, None, 1);
    app.reminders.snoozed.values_mut().for_each(|until| *until = 0.0);
    app.reminders.looked = 0.0;
    pass(&ctx, egui::RawInput::default(), |ctx| crate::reminders::tick(&mut app, ctx));
    assert_eq!(recorder.shown.lock().unwrap().len(), first * 2);
}

/// One pass of a context with this input.
fn pass(ctx: &egui::Context, raw: egui::RawInput, f: impl FnOnce(&egui::Context)) {
    ctx.begin_pass(raw);
    f(ctx);
    ctx.end_pass().textures_delta.clear();
}

// ---- a rule's alert once the message is downloaded (#566) ----

type Jobs = Arc<Mutex<Vec<(crate::graph_fetch::GraphFetchJob, std::sync::mpsc::Sender<mailcraft_model::sync::GraphFetchResult>)>>>;

/// A window with a Microsoft account whose Inbox was read before; a rule of this computer that
/// shows a desktop alert, and does nothing else, for mail whose text says "invoice"; a stand-in
/// for the system's notifications; and a host that keeps each download for the test to answer.
fn microsoft() -> (MailApp, Recorder, Id, Jobs) {
    let mut session = Session::empty();
    let account = session.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let inbox = session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let server = mailcraft_model::ServerFolder { id: "F-in".into(), caught_up: true, ..Default::default() };
    session.mailbox.folder_mut(inbox).unwrap().server = Some(server);
    let rule =
        json!({"name": "Invoices", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [], "alert": true});
    session.run("rules.add", &rule).unwrap();
    let recorder = Recorder::default();
    let jobs: Jobs = Default::default();
    let kept = jobs.clone();
    let fetch = move |job: crate::graph_fetch::GraphFetchJob| {
        let (tx, rx) = std::sync::mpsc::channel();
        kept.lock().unwrap().push((job, tx));
        rx
    };
    let services = Services { alert: Some(Box::new(recorder.clone())), graph_fetch: Some(Box::new(fetch)), ..Default::default() };
    let mut app = MailApp::new(session, services);
    app.autosave = false;
    let tokens = mailcraft_model::sync::Tokens {
        access: "stand-in".into(),
        refresh: "r".into(),
        expires_at: mailcraft_time::now() + 3_600,
        ..Default::default()
    };
    app.seed_graph_token(account, tokens);
    (app, recorder, account, jobs)
}

/// A Send/Receive that brings `id`, its headers and a preview alone, as the window sees it.
fn arrive(app: &mut MailApp, ctx: &egui::Context, account: Id, id: &str, subject: &str) {
    frame(app, ctx, false);
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(app, ctx, false);
    bring(app, account, id, subject);
    app.sync_rx = None;
    frame(app, ctx, false);
}

/// What a Send/Receive brings of `id`: its headers and a preview alone.
fn bring(app: &mut MailApp, account: Id, id: &str, subject: &str) {
    let listed = mailcraft_model::sync::GraphMessage {
        server: mailcraft_model::sync::ServerMessage { id: id.into(), folder: "F-in".into(), size: 1_200, ..Default::default() },
        message_id: format!("{id}@example.org"),
        subject: subject.into(),
        from: Address::new("Zoe Park", "zoe@example.org"),
        received: mailcraft_time::now(),
        ..Default::default()
    };
    let page = mailcraft_model::sync::MessagePage { folder: "F-in".into(), messages: vec![listed], ..Default::default() };
    let result =
        mailcraft_model::sync::GraphMailResult { account, email: "ada@example.org".into(), pages: vec![page], partial: true, ..Default::default() };
    mailcraft_engine::cmd::graph_mail::apply_graph_mail(&mut app.session, result).unwrap();
}

/// The background downloads `id` whole, with `subject` and `text`.
fn download(app: &mut MailApp, jobs: &Jobs, id: &str, subject: &str, text: &str) {
    app.session.driver.fetch.wake();
    app.drive_fetch();
    for (job, tx) in std::mem::take(&mut *jobs.lock().unwrap()) {
        assert!(job.request.ids.contains(&id.to_string()), "{:?}", job.request.ids);
        let mime =
            format!("From: Zoe Park <zoe@example.org>\r\nTo: ada@example.org\r\nSubject: {subject}\r\nContent-Type: text/plain\r\n\r\n{text}\r\n");
        let fetched = vec![mailcraft_model::sync::GraphFetched { id: id.into(), mime: mime.into_bytes() }];
        tx.send(mailcraft_model::sync::GraphFetchResult {
            account: job.request.account,
            email: job.request.email.clone(),
            fetched,
            ..Default::default()
        })
        .unwrap();
    }
    app.drive_fetch();
}

fn told(recorder: &Recorder) -> Vec<(String, String)> {
    recorder.shown.lock().unwrap().iter().map(|a| (a.title.clone(), a.body.clone())).collect()
}

#[test]
fn a_rule_that_reads_the_text_shows_its_alert_once_the_message_is_downloaded_and_only_once() {
    let (mut app, recorder, account, jobs) = microsoft();
    let ctx = egui::Context::default();
    // Outlook's way: alerts off for new mail, and the rule's alone.
    app.execute("ui.desktopAlerts", json!({"newMail": false})).unwrap();
    arrive(&mut app, &ctx, account, "N1", "May");
    assert!(told(&recorder).is_empty(), "the rule can't tell yet");
    download(&mut app, &jobs, "N1", "May", "The invoice for May.");
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder), [("Zoe Park".to_string(), "May".to_string())]);
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder).len(), 1, "once");
    // Not when the text doesn't say it.
    arrive(&mut app, &ctx, account, "N2", "June");
    download(&mut app, &jobs, "N2", "June", "Nothing to pay.");
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder).len(), 1);
    // A download that ends during a Send/Receive: told of once that is over.
    arrive(&mut app, &ctx, account, "N3", "July");
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(&mut app, &ctx, false);
    download(&mut app, &jobs, "N3", "July", "The invoice for July.");
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder).len(), 1, "the run isn't over");
    app.sync_rx = None;
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder)[1], ("Zoe Park".to_string(), "July".to_string()));
    // Brought and downloaded within one Send/Receive: one alert, at its end.
    frame(&mut app, &ctx, false);
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(&mut app, &ctx, false);
    bring(&mut app, account, "N5", "September");
    download(&mut app, &jobs, "N5", "September", "The invoice for September.");
    app.sync_rx = None;
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder).len(), 3);
    assert_eq!(told(&recorder)[2], ("Zoe Park".to_string(), "September".to_string()));
    // With alerts on for new mail, one told of as it arrived isn't told of again by its rule.
    app.execute("ui.desktopAlerts", json!({"newMail": true})).unwrap();
    arrive(&mut app, &ctx, account, "N4", "August");
    assert_eq!(told(&recorder).len(), 4);
    download(&mut app, &jobs, "N4", "August", "The invoice for August.");
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder).len(), 4);
}

/// The message the owner opens is downloaded at once, ahead of the background: its rule's alert
/// comes from that download too, once, and not again when the background brings it as well.
#[test]
fn a_rule_alert_comes_once_from_the_download_of_the_message_the_owner_opened() {
    let (mut app, recorder, account, jobs) = microsoft();
    let ctx = egui::Context::default();
    app.execute("ui.desktopAlerts", json!({"newMail": false})).unwrap();
    arrive(&mut app, &ctx, account, "N1", "May");
    assert!(told(&recorder).is_empty(), "the rule can't tell yet");
    let id = app.session.mailbox.messages.values().find(|m| m.server.as_ref().is_some_and(|s| s.id == "N1")).unwrap().id;
    app.session.sel.messages = vec![id];
    app.drive_fetch();
    // (A frame that took long leaves the background's batch to a later one.)
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !jobs.lock().unwrap().iter().any(|(job, _)| job.request.background) && std::time::Instant::now() < give_up {
        app.drive_fetch();
    }
    let mime = "From: Zoe Park <zoe@example.org>\r\nTo: ada@example.org\r\nSubject: May\r\nContent-Type: text/plain\r\n\r\nThe invoice for May.\r\n";
    let answer = |job: &crate::graph_fetch::GraphFetchJob| mailcraft_model::sync::GraphFetchResult {
        account: job.request.account,
        email: job.request.email.clone(),
        fetched: vec![mailcraft_model::sync::GraphFetched { id: "N1".into(), mime: mime.as_bytes().to_vec() }],
        ..Default::default()
    };
    // Only the owner's download answers first; the background's waits.
    let mut background = Vec::new();
    for (job, tx) in std::mem::take(&mut *jobs.lock().unwrap()) {
        if job.request.background {
            background.push((job, tx));
        } else {
            assert_eq!(job.request.ids, ["N1"]);
            tx.send(answer(&job)).unwrap();
        }
    }
    assert!(background.iter().any(|(job, _)| job.request.ids.contains(&"N1".to_string())), "the background asks for it too");
    app.drive_fetch();
    assert!(app.session.mailbox.message(id).is_some_and(|m| !m.unfetched), "downloaded for the owner");
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder), [("Zoe Park".to_string(), "May".to_string())]);
    // The background's copy of it comes later: nothing more is told.
    for (job, tx) in background {
        tx.send(answer(&job)).unwrap();
    }
    app.drive_fetch();
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder).len(), 1, "once");
}

// ---- mail whose rules still wait ----

/// A Send/Receive that brings a message whose rules wait for a later turn to read its text
/// (`partly`: it isn't here whole), `invoice` in its body; returns its id.
fn run_waiting(app: &mut MailApp, ctx: &egui::Context, account: Id, inbox: Id, partly: bool) -> Id {
    run_waiting_with(app, ctx, account, inbox, partly, |_| {})
}

/// As [`run_waiting`], with `before_end` done just before the run is over.
fn run_waiting_with(app: &mut MailApp, ctx: &egui::Context, account: Id, inbox: Id, partly: bool, before_end: impl FnOnce(&mut MailApp)) -> Id {
    frame(app, ctx, false);
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(app, ctx, false);
    deliver(app, account, inbox, &[(2, "Rowan Pike", "Invoice")]);
    let id = app.session.mailbox.messages.values().find(|m| m.uid == 2).unwrap().id;
    let m = std::sync::Arc::make_mut(app.session.mailbox.messages.get_mut(&id).unwrap());
    m.body.text = "The invoice for May.".into();
    m.unfetched = partly;
    m.rules_waiting = Some(Box::new(mailcraft_model::RulesWaiting { folder: inbox, deferred: true, ..Default::default() }));
    // Changed outside a command: the rules' look for mail that waits doesn't skip it as idle.
    app.session.mailbox_changed();
    before_end(app);
    app.sync_rx = None;
    frame(app, ctx, false);
    id
}

/// What the window does at a frame for rules that waited: they run, and a rule's alert is told of.
fn rules_turn(app: &mut MailApp, ctx: &egui::Context) {
    app.session.rule_period = std::time::Duration::ZERO;
    let alerted = app.session.rules_tick();
    if !alerted.is_empty() {
        downloaded(app, &json!({ "alerts": alerted }));
    }
    frame(app, ctx, false);
}

fn shown_subjects(recorder: &Recorder) -> Vec<String> {
    recorder.shown.lock().unwrap().iter().map(|a| a.body.clone()).collect()
}

#[test]
fn new_mail_whose_rules_wait_is_told_of_once_they_have_run() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    app.session
        .run(
            "rules.add",
            &json!({"name": "Flag", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [{"type": "flag"}]}),
        )
        .unwrap();
    let id = run_waiting(&mut app, &ctx, account, inbox, false);
    assert!(app.session.mailbox.message(id).unwrap().rules_waiting.is_some());
    assert!(shown_subjects(&recorder).is_empty(), "held while its rules wait");
    frame(&mut app, &ctx, false);
    assert!(shown_subjects(&recorder).is_empty());
    rules_turn(&mut app, &ctx);
    assert_eq!(shown_subjects(&recorder), ["Invoice"]);
    rules_turn(&mut app, &ctx);
    assert_eq!(shown_subjects(&recorder).len(), 1, "once");
}

#[test]
fn mail_a_rule_alerts_for_is_told_of_once_after_its_rules_ran() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    app.session
        .run(
            "rules.add",
            &json!({"name": "Invoices", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [], "alert": true}),
        )
        .unwrap();
    run_waiting(&mut app, &ctx, account, inbox, false);
    assert!(shown_subjects(&recorder).is_empty());
    rules_turn(&mut app, &ctx);
    rules_turn(&mut app, &ctx);
    assert_eq!(shown_subjects(&recorder), ["Invoice"], "one alert, not two");
}

#[test]
fn new_mail_a_rule_moves_away_is_not_told_of() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    let archive = app.session.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    app.session.run("rules.add", &json!({"name": "File", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [{"type": "moveTo", "value": archive}]})).unwrap();
    run_waiting(&mut app, &ctx, account, inbox, false);
    rules_turn(&mut app, &ctx);
    rules_turn(&mut app, &ctx);
    assert!(shown_subjects(&recorder).is_empty());
}

#[test]
fn new_mail_that_is_not_here_whole_is_told_of_at_once_and_one_with_no_rules_too() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run_waiting(&mut app, &ctx, account, inbox, true);
    assert_eq!(shown_subjects(&recorder), ["Invoice"], "its rules may wait for good: not held");
    run(&mut app, &ctx, false, account, inbox, &[(3, "Noor", "No rules here")]);
    assert_eq!(shown_subjects(&recorder), ["Invoice", "No rules here"]);
}

/// A Send/Receive under way, as the window sees it.
fn start_run(app: &mut MailApp) {
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
}

#[test]
fn held_mail_is_told_of_as_its_rules_run_even_while_another_run_is_under_way() {
    for alerting in [false, true] {
        let (mut app, recorder, account, inbox) = window();
        let ctx = egui::Context::default();
        let rule = json!({"name": "R", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": if alerting { json!([]) } else { json!([{"type": "flag"}]) }, "alert": alerting});
        app.session.run("rules.add", &rule).unwrap();
        run_waiting(&mut app, &ctx, account, inbox, false);
        start_run(&mut app);
        frame(&mut app, &ctx, false);
        assert!(shown_subjects(&recorder).is_empty());
        rules_turn(&mut app, &ctx);
        assert_eq!(shown_subjects(&recorder), ["Invoice"], "told while the run is under way");
        app.sync_rx = None;
        frame(&mut app, &ctx, false);
        rules_turn(&mut app, &ctx);
        assert_eq!(shown_subjects(&recorder).len(), 1, "once, alerting: {alerting}");
    }
}

#[test]
fn held_mail_is_told_of_when_its_hold_runs_out_though_its_rules_haven_not_run() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run_waiting(&mut app, &ctx, account, inbox, false);
    frame(&mut app, &ctx, false);
    assert!(shown_subjects(&recorder).is_empty(), "held for the time it is");
    app.alerts.held_for = Some(std::time::Duration::ZERO);
    frame(&mut app, &ctx, false);
    assert_eq!(shown_subjects(&recorder), ["Invoice"]);
    frame(&mut app, &ctx, false);
    assert_eq!(shown_subjects(&recorder).len(), 1);
}

#[test]
fn a_rules_alert_for_held_mail_opens_the_folder_the_rule_chose_even_while_a_run_is_under_way() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    let archive = app.session.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    let rule = json!({"name": "R", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [{"type": "moveTo", "value": archive}], "alert": true});
    app.session.run("rules.add", &rule).unwrap();
    let id = run_waiting(&mut app, &ctx, account, inbox, false);
    start_run(&mut app);
    frame(&mut app, &ctx, false);
    rules_turn(&mut app, &ctx);
    let shown = recorder.shown.lock().unwrap().clone();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].opens, Opens::Message { message: id, folder: archive });
    drop(shown);
    app.sync_rx = None;
    frame(&mut app, &ctx, false);
    rules_turn(&mut app, &ctx);
    assert_eq!(recorder.shown.lock().unwrap().len(), 1, "once");
}

#[test]
fn mail_that_does_not_fit_the_hold_is_told_of_at_once() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run_waiting_with(&mut app, &ctx, account, inbox, false, |app| {
        let since = mailcraft_time::Stopwatch::start();
        app.alerts.held = Some((app.session.openings(), (0..arrivals::MOST as u64).map(|n| (1_000_000 + n, since)).collect()));
    });
    assert_eq!(shown_subjects(&recorder), ["Invoice"]);
}

#[test]
fn held_mail_is_let_go_of_when_another_mailbox_is_opened() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    run_waiting(&mut app, &ctx, account, inbox, false);
    assert!(app.alerts.held.is_some());
    if let Some(held) = app.alerts.held.as_mut() {
        held.0 = held.0.wrapping_add(1);
    }
    app.alerts.held_for = Some(std::time::Duration::ZERO);
    frame(&mut app, &ctx, false);
    assert!(app.alerts.held.is_none());
    assert!(shown_subjects(&recorder).is_empty());
}

/// The switch that hides names and subjects (D8): off unless turned on, and then nothing of a
/// message or an appointment reaches the system, in an alert or in a window's title.
#[test]
fn names_and_subjects_can_be_left_out_of_alerts_and_titles() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    assert!(!app.ui.private_titles, "shown unless the owner hides them");
    run(&mut app, &ctx, false, account, inbox, &[(3, "Rowan Pike", "Lunch?")]);
    let title = app.title_stem();
    assert_eq!(app.execute("ui.privateTitles", json!({})).unwrap(), json!({"value": true}));
    run(&mut app, &ctx, false, account, inbox, &[(4, "Rowan Pike", "Secret plans")]);
    reminders_due(&mut app, &[reminder("Visit to the clinic", "Ward 7")]);
    let shown = recorder.shown.lock().unwrap().clone();
    let said: Vec<_> = shown.iter().map(|a| (a.title.as_str(), a.body.as_str())).collect();
    assert_eq!(said, [("Rowan Pike", "Lunch?"), ("New mail", "1 new message"), ("Reminders", "1 reminder is due")]);
    // A click opens the same message all the same.
    assert!(matches!(shown[1].opens, Opens::Message { .. }));
    assert_ne!(app.title_stem(), title);
    assert_eq!(app.title_stem(), "Mail");
    // Several at once are counted as before.
    let many = Planned { kind: AlertKind::Mail, title: "New mail".into(), body: "9 new messages".into(), opens: Opens::Folder { folder: inbox } };
    assert_eq!(without_names(many.clone()), many);
    let many = plan_reminders(&vec![reminder("x", "y"); AT_ONCE + 1], true, false).remove(0);
    assert_eq!(without_names(many.clone()), many);
    assert!(app.execute("ui.privateTitles", json!({"value": "yes"})).is_err());
    assert_eq!(app.execute("ui.privateTitles", json!({"value": false})).unwrap(), json!({"value": false}));
    assert_eq!(app.title_stem(), title);
}

#[test]
fn snoozed_mail_that_comes_back_is_told_of_once() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    let now = app.session.now();
    app.session.clock.now = Some(now);
    let id =
        app.session.mailbox.add_message(Message { account, folder: inbox, subject: "Kickoff".into(), read: true, ..Default::default() }).unwrap();
    app.execute("mail.snooze", json!({"ids": [id], "until": now + 60})).unwrap();
    frame(&mut app, &ctx, false);
    app.session.clock.now = Some(now + 61);
    app.snooze_tick(&ctx);
    app.session.clock.now = Some(now + 200);
    app.snooze_tick(&ctx);
    frame(&mut app, &ctx, false);
    let shown = recorder.shown.lock().unwrap();
    assert_eq!(shown.iter().map(|a| a.body.as_str()).collect::<Vec<_>>(), ["Kickoff"]);
}

#[test]
fn mail_that_came_down_and_came_back_in_one_run_is_told_of_once() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    let now = app.session.now();
    app.session.clock.now = Some(now);
    frame(&mut app, &ctx, false);
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(&mut app, &ctx, false);
    deliver(&mut app, account, inbox, &[(2, "Zoe", "Kickoff"), (3, "Rowan", "Lunch?")]);
    let id = app.session.mailbox.messages.values().find(|m| m.subject == "Kickoff").unwrap().id;
    app.execute("mail.snooze", json!({"ids": [id], "until": now + 60})).unwrap();
    app.session.clock.now = Some(now + 61);
    app.snooze_tick(&ctx);
    frame(&mut app, &ctx, false);
    app.sync_rx = None;
    frame(&mut app, &ctx, false);
    frame(&mut app, &ctx, false);
    let shown = recorder.shown.lock().unwrap();
    assert_eq!(shown.iter().map(|a| a.body.as_str()).collect::<Vec<_>>(), ["Kickoff", "Lunch?"]);
}

// ---- a message held in the Outbox (#3140) ----

/// A message of `subject` queued in `account`'s Outbox, as Send leaves it.
fn queue(app: &mut MailApp, subject: &str) -> Id {
    app.session.run("mail.new", &json!({"to": "rowan@sender.example", "subject": subject})).unwrap();
    app.session.run("compose.set", &json!({"body": "Secret words"})).unwrap();
    app.session.run("compose.send", &json!({})).unwrap();
    app.session.mailbox.messages.values().find(|m| m.subject == subject).unwrap().id
}

/// The next run finds `id` handed over with no answer, and holds it.
fn hold_it(app: &mut MailApp, account: Id, id: Id) {
    app.session.mailbox.message_mut(id).unwrap().sending = true;
    app.session.send_hold_unanswered(account).unwrap();
}

#[test]
fn a_held_message_is_told_of_once_not_again_after_a_restart_and_a_click_opens_it() {
    let (mut app, recorder, account, _) = window();
    let ctx = egui::Context::default();
    let id = queue(&mut app, "Re: plans");
    frame(&mut app, &ctx, false);
    assert!(recorder.shown.lock().unwrap().is_empty(), "waiting to go isn't held");
    hold_it(&mut app, account, id);
    frame(&mut app, &ctx, false);
    frame(&mut app, &ctx, false);
    let shown = recorder.shown.lock().unwrap().clone();
    assert_eq!(told(&recorder), [("1 Outbox message needs attention".to_string(), "Outbox".to_string())]);
    let outbox = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    assert_eq!(shown[0].opens, Opens::Message { message: id, folder: outbox });

    // Another run, and then a restart over the same mailbox and the same settings.
    app.session.send_hold_unanswered(account);
    frame(&mut app, &ctx, false);
    let kept: crate::UiState = serde_json::from_value(serde_json::to_value(app.prefs()).unwrap()).unwrap();
    let session = std::mem::replace(&mut app.session, Session::empty());
    let again = Recorder::default();
    let services = Services { alert: Some(Box::new(again.clone())), ..Default::default() };
    let mut restarted = MailApp::new(session, services);
    restarted.autosave = false;
    restarted.ui = kept;
    frame(&mut restarted, &ctx, false);
    assert_eq!((recorder.shown.lock().unwrap().len(), again.shown.lock().unwrap().len()), (1, 0));

    // A click shows the Outbox with the message selected.
    let mut app = restarted;
    let opens = shown[0].opens;
    open(&mut app, &ctx, opens);
    assert_eq!(app.session.view.folder, outbox);
    assert_eq!(app.session.sel.focus(), Some(id));

    // Sent again and lost again: a new hold.
    app.session.run("mail.sendAgain", &json!({"id": id})).unwrap();
    frame(&mut app, &ctx, false);
    hold_it(&mut app, account, id);
    frame(&mut app, &ctx, false);
    assert_eq!(again.shown.lock().unwrap().len(), 1);
}

#[test]
fn a_hold_follows_the_window_and_the_notification_settings() {
    let (mut app, recorder, account, _) = window();
    let ctx = egui::Context::default();
    // Seen in front: the status bar says it, and no alert follows later.
    let first = queue(&mut app, "In front");
    hold_it(&mut app, account, first);
    frame(&mut app, &ctx, true);
    frame(&mut app, &ctx, false);
    // New mail alerts off, or muted for the account.
    app.execute("ui.desktopAlerts", json!({"newMail": false})).unwrap();
    let second = queue(&mut app, "Switched off");
    hold_it(&mut app, account, second);
    frame(&mut app, &ctx, false);
    app.execute("ui.desktopAlerts", json!({"newMail": true})).unwrap();
    app.execute("account.edit", json!({"id": account, "desktopMailAlerts": false})).unwrap();
    let third = queue(&mut app, "Muted");
    hold_it(&mut app, account, third);
    frame(&mut app, &ctx, false);
    app.execute("account.edit", json!({"id": account, "desktopMailAlerts": true})).unwrap();
    frame(&mut app, &ctx, false);
    assert!(recorder.shown.lock().unwrap().is_empty(), "{:?}", told(&recorder));
    // The same with names and subjects left out: it has none.
    app.execute("ui.privateTitles", json!({"value": true})).unwrap();
    let fourth = queue(&mut app, "Private");
    hold_it(&mut app, account, fourth);
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder), [("1 Outbox message needs attention".to_string(), "Outbox".to_string())]);
}

#[test]
fn many_holds_at_once_are_counted_in_one_and_a_message_only_moved_there_is_not_told() {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    let outbox = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let old = app.session.mailbox.messages_in(inbox).next().unwrap().id;
    app.session.run("mail.move", &json!({"ids": [old], "folder": outbox})).unwrap();
    assert!(!app.session.mailbox.message(old).unwrap().held.is_empty());
    frame(&mut app, &ctx, false);
    assert!(recorder.shown.lock().unwrap().is_empty());
    let ids: Vec<Id> = (0..4).map(|n| queue(&mut app, &format!("Number {n}"))).collect();
    for id in ids {
        app.session.mailbox.message_mut(id).unwrap().sending = true;
    }
    app.session.send_hold_unanswered(account).unwrap();
    frame(&mut app, &ctx, false);
    assert_eq!(told(&recorder), [("4 Outbox messages need attention".to_string(), "Outbox".to_string())]);
    assert_eq!(recorder.shown.lock().unwrap()[0].opens, Opens::Folder { folder: outbox });
}

/// A host with a full queue: it refuses as many alerts as `refuse` says, then accepts.
struct Busy {
    refuse: Arc<Mutex<usize>>,
    calls: Arc<Mutex<usize>>,
    host: Recorder,
}

impl AlertHost for Busy {
    fn show(&self, alert: &DesktopAlert) -> Result<(), String> {
        *self.calls.lock().unwrap() += 1;
        let mut refuse = self.refuse.lock().unwrap();
        if *refuse > 0 {
            *refuse -= 1;
            return Err("too many alerts waiting".into());
        }
        self.host.show(alert)
    }
}

#[test]
fn a_held_alert_the_host_refused_is_tried_again_later_and_shown_once() {
    let (mut app, recorder, account, _) = window();
    let calls = Arc::new(Mutex::new(0));
    app.services.alert = Some(Box::new(Busy { refuse: Arc::new(Mutex::new(1)), calls: calls.clone(), host: recorder.clone() }));
    let ctx = egui::Context::default();
    let id = queue(&mut app, "Lost");
    hold_it(&mut app, account, id);
    frame(&mut app, &ctx, false);
    // Not at every frame, nor at every change of the mailbox.
    frame(&mut app, &ctx, false);
    queue(&mut app, "Another change");
    frame(&mut app, &ctx, false);
    assert_eq!((*calls.lock().unwrap(), recorder.shown.lock().unwrap().len()), (1, 0));
    app.alerts.retry_after = Some(std::time::Duration::ZERO);
    for _ in 0..3 {
        frame(&mut app, &ctx, false);
    }
    assert_eq!((*calls.lock().unwrap(), recorder.shown.lock().unwrap().len()), (2, 1));
}

#[test]
fn a_hold_beyond_those_looked_after_waits_for_room_and_none_is_told_twice() {
    let (mut app, recorder, account, _) = window();
    app.alerts.held_kept = Some(2);
    let ctx = egui::Context::default();
    let ids: Vec<Id> = ["First", "Second", "Third"].into_iter().map(|subject| queue(&mut app, subject)).collect();
    for &id in &ids {
        hold_it(&mut app, account, id);
        frame(&mut app, &ctx, false);
    }
    // Changes that leave all three held: nothing again, and nothing for the third yet.
    for n in 0..3 {
        queue(&mut app, &format!("Change {n}"));
        frame(&mut app, &ctx, false);
    }
    assert_eq!(recorder.shown.lock().unwrap().len(), 2);
    // Room: the third is told of.
    app.session.run("mail.sendAgain", &json!({"id": ids[0]})).unwrap();
    frame(&mut app, &ctx, false);
    frame(&mut app, &ctx, false);
    let shown = recorder.shown.lock().unwrap().clone();
    assert_eq!(shown.len(), 3);
    assert!(matches!(shown[2].opens, Opens::Message { message, .. } if message == ids[2]), "{:?}", shown[2]);
}

#[test]
fn a_return_nobody_was_told_of_leaves_the_runs_own_alert() {
    // (New mail alerts are off and a rule asks for one; the desktop refuses the first; the window
    // was in front.)
    for case in ["rule", "refused", "in front"] {
        let (mut app, recorder, account, inbox) = window();
        let ctx = egui::Context::default();
        let now = app.session.now();
        app.session.clock.now = Some(now);
        match case {
            "rule" => {
                app.execute("ui.desktopAlerts", json!({"newMail": false})).unwrap();
                // (Rules run on what comes to an Inbox that was read whole.)
                app.session.mailbox.folder_mut(inbox).unwrap().whole = Some(true);
                let rule = json!({"name": "K", "account": account, "server": false, "conditions": [{"type": "subjectContains", "value": "Kickoff"}], "actions": [], "alert": true});
                app.session.run("rules.add", &rule).unwrap();
            }
            "refused" => {
                app.services.alert = Some(Box::new(Busy { refuse: Arc::new(Mutex::new(1)), calls: Arc::default(), host: recorder.clone() }));
            }
            _ => {}
        }
        frame(&mut app, &ctx, false);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
        frame(&mut app, &ctx, case == "in front");
        deliver(&mut app, account, inbox, &[(2, "Zoe", "Kickoff")]);
        let id = app.session.mailbox.messages.values().find(|m| m.subject == "Kickoff").unwrap().id;
        assert_eq!(app.session.mailbox.message(id).unwrap().rule_alert, case == "rule");
        app.execute("mail.snooze", json!({"ids": [id], "until": now + 60})).unwrap();
        app.session.clock.now = Some(now + 61);
        app.snooze_tick(&ctx);
        assert!(recorder.shown.lock().unwrap().is_empty(), "{case}");
        app.sync_rx = None;
        for _ in 0..3 {
            frame(&mut app, &ctx, false);
        }
        assert_eq!(told(&recorder).iter().map(|(_, body)| body.as_str()).collect::<Vec<_>>(), ["Kickoff"], "{case}");
    }
}

#[test]
fn a_return_made_again_silently_is_not_told_of_at_the_runs_end() {
    // (The server listed the message under a new id before its move back went up: that copy, which
    // came down in the run, returns once more, and the owner was told the first time.)
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    let now = app.session.now();
    app.session.clock.now = Some(now);
    frame(&mut app, &ctx, false);
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
    frame(&mut app, &ctx, false);
    deliver(&mut app, account, inbox, &[(2, "Zoe", "Kickoff"), (3, "Rowan", "Lunch?")]);
    let id = app.session.mailbox.messages.values().find(|m| m.subject == "Kickoff").unwrap().id;
    app.execute("mail.snooze", json!({"ids": [id], "until": now + 60})).unwrap();
    app.session.mailbox.message_mut(id).unwrap().snooze.as_mut().unwrap().refusals = 1;
    app.session.mailbox_changed();
    app.session.clock.now = Some(now + 61);
    app.snooze_tick(&ctx);
    assert!(app.session.mailbox.message(id).unwrap().came_back());
    app.sync_rx = None;
    for _ in 0..3 {
        frame(&mut app, &ctx, false);
    }
    assert_eq!(told(&recorder).iter().map(|(_, body)| body.as_str()).collect::<Vec<_>>(), ["Lunch?"]);
}

/// "Kickoff" came down in a Send/Receive still under way when `busy`, was snoozed, and has come back.
fn came_back_now(busy: bool, before: impl FnOnce(&mut MailApp, Id)) -> (MailApp, Recorder, egui::Context) {
    let (mut app, recorder, account, inbox) = window();
    let ctx = egui::Context::default();
    let now = app.session.now();
    app.session.clock.now = Some(now);
    frame(&mut app, &ctx, false);
    if busy {
        let (_tx, rx) = std::sync::mpsc::channel();
        app.sync_rx = Some(crate::MailRun::Imap { account: 0, opening: app.session.openings(), rx });
        frame(&mut app, &ctx, false);
    }
    deliver(&mut app, account, inbox, &[(2, "Zoe", "Kickoff")]);
    let id = app.session.mailbox.messages.values().find(|m| m.subject == "Kickoff").unwrap().id;
    app.execute("mail.snooze", json!({"ids": [id], "until": now + 60})).unwrap();
    before(&mut app, id);
    app.session.clock.now = Some(now + 61);
    app.snooze_tick(&ctx);
    (app, recorder, ctx)
}

#[test]
fn a_return_and_a_rules_alert_in_one_frame_are_one_alert() {
    // (Its rules had just run, and asked for an alert at the next frame.)
    let (mut app, recorder, ctx) = came_back_now(false, |app, id| {
        app.session.mailbox.message_mut(id).unwrap().rule_alert = true;
        app.session.mailbox_changed();
        downloaded(app, &json!({"alerts": [id]}));
    });
    for _ in 0..2 {
        frame(&mut app, &ctx, false);
    }
    assert_eq!(shown_subjects(&recorder), ["Kickoff"]);
}

#[test]
fn a_returns_alert_the_system_dropped_leaves_the_runs_own() {
    let (mut app, recorder, ctx) = came_back_now(true, |_, _| {});
    assert_eq!(shown_subjects(&recorder), ["Kickoff"]);
    let key = recorder.shown.lock().unwrap()[0].key;
    recorder.dropped.lock().unwrap().push(key);
    frame(&mut app, &ctx, false);
    app.sync_rx = None;
    for _ in 0..2 {
        frame(&mut app, &ctx, false);
    }
    assert_eq!(shown_subjects(&recorder), ["Kickoff", "Kickoff"]);
}

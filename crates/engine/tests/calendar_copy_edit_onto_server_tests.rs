// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An agent's Copy Event and Edit Event that put an appointment on another account's server ask
//! the owner first, as Paste of the same appointment into the same calendar does: copied, or moved
//! off this computer, into a calendar a server keeps for another account than its own. So does an
//! undo or a redo that puts one on its way there again, and every calendar command is listed as
//! one that can do that, and asks, or as one that can't ([`ROUTES`]).
//!
//! Every case goes through the public [`mailcraft_engine::agent`] gate the window and the MCP
//! server use, and what would go up to a server is read from the request the next Send/Receive
//! would make ([`event_upload`]). Synthetic accounts on `.example` only; no network.

use std::collections::BTreeSet;

use mailcraft_engine::Session;
use mailcraft_engine::agent::{self, Class, Verdict};
use mailcraft_engine::cmd::remote::{apply_calendars, event_upload};
use mailcraft_engine::model::CalendarOwner;
use mailcraft_engine::model::remote::{CalendarsDownload, RemoteCalendar};
use mailcraft_engine::model::{Event, Freq, Id, Origin, Recurrence, Rights};
use mailcraft_engine::time::{Date, DateTime};
use serde_json::{Value, json};

/// Two Microsoft accounts that keep calendars on their servers, and a calendar on this computer.
struct Fixture {
    s: Session,
    home: Id,
    work: Id,
    /// The home account's main calendar, and another of the same account.
    home_cal: Id,
    family_cal: Id,
    work_cal: Id,
    /// A calendar on this computer.
    local_cal: Id,
    /// The owner's private appointment in the home account's calendar, on its server.
    on_server: Id,
    /// The owner's private appointment in the calendar on this computer.
    local: Id,
}

fn at(year: i32, month: u8, day: u8, hour: u8) -> DateTime {
    DateTime::new(Date::new(year, month, day).unwrap(), hour, 0, 0).unwrap()
}

fn calendar_named(s: &Session, name: &str) -> Id {
    s.mailbox.calendars.iter().find(|c| c.name == name).map(|c| c.id).unwrap()
}

fn private_event(calendar: Id, origin: Origin) -> Event {
    Event {
        calendar,
        title: "Clinic visit".into(),
        description: "Results of the tests".into(),
        private: true,
        start: at(2027, 2, 1, 8),
        end: at(2027, 2, 1, 9),
        origin,
        ..Default::default()
    }
}

fn fixture() -> Fixture {
    let mut s = Session::empty();
    let mut accounts = Vec::new();
    for (email, calendars) in
        [("me@home.example", vec![("h-main", "Home", true), ("h-family", "Family", false)]), ("me@employer.example", vec![("w-main", "Work", true)])]
    {
        let account = s.run("account.add", &json!({"email": email, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        let calendars = calendars
            .into_iter()
            .map(|(id, name, main)| RemoteCalendar {
                id: id.into(),
                name: name.into(),
                main,
                rights: Rights::Edit,
                owner: Some(CalendarOwner { address: email.into(), name: String::new() }),
                ..Default::default()
            })
            .collect();
        apply_calendars(&mut s, &CalendarsDownload { account, email: email.into(), complete: true, calendars, refused: vec![] }).unwrap();
        accounts.push(account);
    }
    let (home_cal, family_cal, work_cal) = (calendar_named(&s, "Home"), calendar_named(&s, "Family"), calendar_named(&s, "Work"));
    let local_cal = s.run("calendar.addCalendar", &json!({"name": "Only here"})).unwrap()["id"].as_u64().unwrap();
    let home = accounts[0];
    let on_server = s.mailbox.add_event(private_event(home_cal, Origin { account: home, id: "h-ev-1".into(), ..Default::default() })).unwrap();
    let local = s.mailbox.add_event(private_event(local_cal, Origin::default())).unwrap();
    Fixture { s, home, work: accounts[1], home_cal, family_cal, work_cal, local_cal, on_server, local }
}

/// An agent with nothing allowed calls `id`, as the MCP server's host runs it
/// (`mailcraft_mcp::Headless`): the gate's verdict, then the command, run only when the verdict
/// is `Run` (a question the owner hasn't allowed is refused with its text), with what the agent
/// is allowed, so `Session::run` checks what it did.
fn as_agent(s: &mut Session, id: &str, params: &Value) -> (Verdict, Result<Value, String>) {
    let verdict = agent::check(s, id, params, &[]);
    if verdict != Verdict::Run {
        let refused = format!("not run: {verdict:?}");
        return (verdict, Err(refused));
    }
    s.agent = Some(Vec::new());
    let ran = s.run(id, params).map_err(|e| e.to_string());
    s.agent = None;
    (verdict, ran)
}

/// The titles going up to `account`'s server at the next Send/Receive.
fn uploads(s: &Session, account: Id) -> Vec<String> {
    event_upload(s, account).map(|up| up.ops.iter().filter_map(|op| op.fields.title.clone()).collect()).unwrap_or_default()
}

fn asks_send(verdict: &Verdict) -> bool {
    matches!(verdict, Verdict::Ask(Class::Send, _))
}

#[test]
fn copy_event_onto_another_accounts_server_asks_send_and_names_the_account() {
    let mut f = fixture();
    let params = json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal});
    let paste =
        agent::check(&f.s, "calendar.paste", &json!({"items": [{"id": f.on_server}], "start": "2027-02-02T08:00", "calendar": f.work_cal}), &[]);
    assert!(asks_send(&paste), "{paste:?}");
    let (verdict, ran) = as_agent(&mut f.s, "calendar.copy", &params);
    let Verdict::Ask(Class::Send, question) = &verdict else { panic!("Copy Event onto another account's server ran unasked: {verdict:?}") };
    assert!(question.contains("me@employer.example"), "the question names the account: {question}");
    assert!(question.contains("Clinic visit"), "the question names the appointment: {question}");
    assert!(ran.is_err(), "an agent with nothing allowed is refused: {ran:?}");
    assert!(!uploads(&f.s, f.work).iter().any(|t| t == "Clinic visit"), "nothing goes up to the other account's server");
}

#[test]
fn copy_event_of_the_selected_appointment_asks_too() {
    let mut f = fixture();
    f.s.sel.event = Some(f.on_server);
    let verdict = agent::check(&f.s, "calendar.copy", &json!({"start": "2027-02-02T08:00", "calendar": f.work_cal}), &[]);
    assert!(asks_send(&verdict), "{verdict:?}");
}

#[test]
fn copy_of_an_appointment_on_this_computer_onto_a_server_asks_send() {
    let f = fixture();
    let verdict = agent::check(&f.s, "calendar.copy", &json!({"id": f.local, "start": "2027-02-02T08:00", "calendar": f.home_cal}), &[]);
    assert!(asks_send(&verdict), "{verdict:?}");
}

#[test]
fn edit_moving_an_appointment_off_this_computer_onto_a_server_asks_send() {
    let mut f = fixture();
    let params = json!({"id": f.local, "calendar": f.home_cal});
    let cut = agent::check(
        &f.s,
        "calendar.paste",
        &json!({"items": [{"id": f.local}], "start": "2027-02-01T08:00", "cut": true, "calendar": f.home_cal}),
        &[],
    );
    assert!(asks_send(&cut), "{cut:?}");
    let (verdict, ran) = as_agent(&mut f.s, "calendar.edit", &params);
    let Verdict::Ask(Class::Send, question) = &verdict else { panic!("Edit Event moved an appointment onto a server unasked: {verdict:?}") };
    assert!(question.contains("me@home.example"), "the question names the account: {question}");
    assert!(ran.is_err(), "an agent with nothing allowed is refused: {ran:?}");
    assert_eq!(f.s.mailbox.event(f.local).map(|e| e.calendar), Some(f.local_cal), "the appointment stays on this computer");
    assert!(!uploads(&f.s, f.home).iter().any(|t| t == "Clinic visit"), "nothing goes up to the server");
}

#[test]
fn edit_moving_a_server_appointment_into_another_accounts_calendar_asks_send() {
    let f = fixture();
    let verdict = agent::check(&f.s, "calendar.edit", &json!({"id": f.on_server, "calendar": f.work_cal}), &[]);
    assert!(asks_send(&verdict), "{verdict:?}");
}

#[test]
fn the_owner_still_copies_and_moves_onto_another_accounts_server() {
    let mut f = fixture();
    f.s.run("calendar.copy", &json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal})).unwrap();
    assert!(uploads(&f.s, f.work).iter().any(|t| t == "Clinic visit"));
    f.s.run("calendar.edit", &json!({"id": f.local, "calendar": f.home_cal})).unwrap();
    assert_eq!(f.s.mailbox.event(f.local).map(|e| e.calendar), Some(f.home_cal));
}

#[test]
fn copies_and_edits_that_stay_with_the_account_still_run() {
    let mut f = fixture();
    // Into its own calendar, into another calendar of the same account, onto this computer.
    for calendar in [None, Some(f.family_cal), Some(f.local_cal)] {
        let mut params = json!({"id": f.on_server, "start": "2027-02-03T08:00"});
        if let Some(c) = calendar {
            params["calendar"] = json!(c);
        }
        let (verdict, ran) = as_agent(&mut f.s, "calendar.copy", &params);
        assert_eq!(verdict, Verdict::Run, "{params}");
        assert!(ran.is_ok(), "{params}: {ran:?}");
    }
    // A copy on this computer, kept on this computer.
    let (verdict, ran) = as_agent(&mut f.s, "calendar.copy", &json!({"id": f.local, "start": "2027-02-04T08:00"}));
    assert_eq!(verdict, Verdict::Run);
    assert!(ran.is_ok(), "{ran:?}");
    // An edit that changes the title only, and one into another calendar of the same account.
    let (verdict, ran) = as_agent(&mut f.s, "calendar.edit", &json!({"id": f.local, "title": "Clinic"}));
    assert_eq!(verdict, Verdict::Run);
    assert!(ran.is_ok(), "{ran:?}");
    let verdict = agent::check(&f.s, "calendar.edit", &json!({"id": f.on_server, "calendar": f.family_cal}), &[]);
    assert_eq!(verdict, Verdict::Run);
}

/// Copy Event asks exactly when a paste of the same appointment into the same calendar asks,
/// and Edit Event exactly when a cut paste does, for every appointment and destination.
#[test]
fn copy_and_edit_ask_whenever_paste_does() {
    let f = fixture();
    for event in [f.on_server, f.local] {
        for calendar in [f.home_cal, f.family_cal, f.work_cal, f.local_cal] {
            for cut in [false, true] {
                let paste = json!({"items": [{"id": event}], "start": "2027-02-05T08:00", "calendar": calendar, "cut": cut});
                let paste = asks_send(&agent::check(&f.s, "calendar.paste", &paste, &[]));
                let (id, params) = if cut {
                    ("calendar.edit", json!({"id": event, "calendar": calendar}))
                } else {
                    ("calendar.copy", json!({"id": event, "start": "2027-02-05T08:00", "calendar": calendar}))
                };
                let verdict = agent::check(&f.s, id, &params, &[]);
                assert_eq!(asks_send(&verdict), paste, "{id} {params}: {verdict:?}");
            }
        }
    }
}

/// One day of a series stays in the series' calendar whatever `calendar` says, so changing it is
/// asked about only when the whole series would go to a server.
#[test]
fn one_occurrence_edited_with_a_calendar_stays_in_the_series_calendar_and_runs() {
    let mut f = fixture();
    f.s.mailbox.event_mut(f.local).unwrap().recurrence = Some(Recurrence { freq: Freq::Daily, ..Default::default() });
    let whole = json!({"id": f.local, "calendar": f.home_cal});
    assert!(asks_send(&agent::check(&f.s, "calendar.edit", &whole, &[])));
    let one = json!({"id": f.local, "calendar": f.home_cal, "scope": "occurrence", "occurrence": "2027-02-02", "title": "Clinic, later"});
    let (verdict, ran) = as_agent(&mut f.s, "calendar.edit", &one);
    assert_eq!(verdict, Verdict::Run);
    ran.unwrap();
    let day = f.s.mailbox.events.values().find(|e| e.title == "Clinic, later").unwrap();
    assert_eq!(day.calendar, f.local_cal, "the day stays on this computer");
    assert!(uploads(&f.s, f.home).is_empty() && uploads(&f.s, f.work).is_empty());
}

#[test]
fn the_questions_say_that_the_appointment_is_private() {
    let mut f = fixture();
    let copy = json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal});
    let paste = json!({"items": [{"id": f.on_server}], "start": "2027-02-02T08:00", "calendar": f.work_cal});
    let edit = json!({"id": f.local, "calendar": f.home_cal});
    let asked = [("calendar.copy", copy), ("calendar.paste", paste), ("calendar.edit", edit)];
    for (id, params) in &asked {
        let question = question(&f.s, id, params);
        assert!(question.contains("Clinic visit") && question.contains("(marked Private)"), "{id}: {question}");
    }
    for event in [f.on_server, f.local] {
        f.s.mailbox.event_mut(event).unwrap().private = false;
    }
    for (id, params) in &asked {
        assert!(!question(&f.s, id, params).contains("Private"), "{id}");
    }
}

/// The question `id` is asked about as a send with.
fn question(s: &Session, id: &str, params: &Value) -> String {
    match agent::check(s, id, params, &[]) {
        Verdict::Ask(Class::Send, question) => question,
        other => panic!("{id} {params} isn't asked about as a send: {other:?}"),
    }
}

/// The owner puts an appointment on another account's server and takes that back before
/// Send/Receive: an agent's redo of it is asked about, and does nothing unasked.
fn redo_of(id: &str, params: impl Fn(&Fixture) -> Value, account: impl Fn(&Fixture) -> Id, address: &str) {
    let mut f = fixture();
    let account = account(&f);
    f.s.run(id, &params(&f)).unwrap();
    assert!(uploads(&f.s, account).iter().any(|t| t == "Clinic visit"), "{id}: the owner's own goes up");
    f.s.run("edit.undo", &json!({})).unwrap();
    assert!(uploads(&f.s, account).is_empty(), "{id}: taken back");
    let before = f.s.mailbox.clone();
    let (verdict, ran) = as_agent(&mut f.s, "edit.redo", &json!({}));
    let Verdict::Ask(Class::Send, question) = &verdict else { panic!("redo of {id} ran unasked: {verdict:?}") };
    assert!(question.contains(address) && question.contains("Clinic visit") && question.contains("(marked Private)"), "{id}: {question}");
    assert!(ran.is_err());
    assert!(f.s.mailbox == before, "{id}: nothing changed");
    // Allowed to send, it does what the owner did; so does the owner's own redo.
    assert_eq!(agent::check(&f.s, "edit.redo", &json!({}), &[Class::Send]), Verdict::Run, "{id}");
    f.s.run("edit.redo", &json!({})).unwrap();
    assert!(uploads(&f.s, account).iter().any(|t| t == "Clinic visit"), "{id}: the owner's redo");
}

#[test]
fn redo_of_a_copy_onto_another_accounts_server_asks_send() {
    let copy = |f: &Fixture| json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal});
    redo_of("calendar.copy", copy, |f| f.work, "me@employer.example");
}

#[test]
fn redo_of_a_paste_onto_another_accounts_server_asks_send() {
    let paste = |f: &Fixture| json!({"items": [{"id": f.on_server}], "start": "2027-02-02T08:00", "calendar": f.work_cal});
    redo_of("calendar.paste", paste, |f| f.work, "me@employer.example");
    let cut = |f: &Fixture| json!({"items": [{"id": f.local}], "start": "2027-02-02T08:00", "calendar": f.home_cal, "cut": true});
    redo_of("calendar.paste", cut, |f| f.home, "me@home.example");
}

#[test]
fn redo_of_an_edit_that_moves_onto_a_server_asks_send() {
    redo_of("calendar.edit", |f| json!({"id": f.local, "calendar": f.home_cal}), |f| f.home, "me@home.example");
}

/// The other way round: the owner takes an appointment off a server's calendar before it went
/// there, and an agent's undo would put it on its way again.
#[test]
fn undo_that_puts_an_appointment_back_on_its_way_to_a_server_asks_send() {
    let mut f = fixture();
    let copy = f.s.run("calendar.copy", &json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal})).unwrap();
    f.s.run("calendar.delete", &json!({"id": copy["id"]})).unwrap();
    assert!(uploads(&f.s, f.work).is_empty());
    let (verdict, ran) = as_agent(&mut f.s, "edit.undo", &json!({}));
    assert!(asks_send(&verdict), "{verdict:?}");
    assert!(ran.is_err() && uploads(&f.s, f.work).is_empty());
}

/// An undo or a redo that puts the accounts back too is asked about as that, and says and needs
/// the send besides.
#[test]
fn a_redo_asked_about_for_the_accounts_says_the_appointment_and_needs_send_too() {
    let mut f = fixture();
    f.s.run("calendar.copy", &json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal})).unwrap();
    f.s.run("edit.undo", &json!({})).unwrap();
    f.s.mailbox.accounts[0].name.push_str(" (renamed)");
    let Verdict::Ask(Class::Accounts, question) = agent::check(&f.s, "edit.redo", &json!({}), &[]) else { panic!("asked for the accounts") };
    assert!(question.contains("Clinic visit") && question.contains("me@employer.example"), "{question}");
    assert_ne!(agent::check(&f.s, "edit.redo", &json!({}), &[Class::Accounts]), Verdict::Run, "Accounts alone isn't enough");
    assert_eq!(agent::check(&f.s, "edit.redo", &json!({}), &[Class::Accounts, Class::Send]), Verdict::Run);
}

/// What puts nothing on another server is redone unasked: a change of the title, and a move into
/// another calendar of the account that has the appointment already.
#[test]
fn redo_that_stays_with_the_account_still_runs() {
    let edits: [fn(&Fixture) -> Value; 3] = [
        |f| json!({"id": f.on_server, "title": "Clinic"}),
        |f| json!({"id": f.on_server, "calendar": f.family_cal}),
        |f| json!({"id": f.local, "title": "Clinic"}),
    ];
    for edit in edits {
        let mut f = fixture();
        let params = edit(&f);
        f.s.run("calendar.edit", &params).unwrap();
        f.s.run("edit.undo", &json!({})).unwrap();
        let (verdict, ran) = as_agent(&mut f.s, "edit.redo", &json!({}));
        assert_eq!(verdict, Verdict::Run, "{params}");
        ran.unwrap();
    }
}

/// What a command can do with an appointment that is in the mailbox already.
enum Route {
    /// It can put it in another calendar: with these params, in the mailbox this makes, it would
    /// put it on another account's server, and it is asked about as this class.
    Asks(Class, fn(&mut Fixture) -> Value),
    /// It can't, for this reason.
    Cannot(&'static str),
}

use Route::{Asks, Cannot};

const READS: &str = "reads";
const VIEW: &str = "changes what is shown or selected";
const IN_PLACE: &str = "changes an event in the calendar it is in";
const NEW: &str = "makes an event of what the params or a message say, not of one in the calendar";
const CALENDARS: &str = "is about a calendar, whose events stay in it";
const MAIL: &str = "writes a message, or answers one";
const REMOVES: &str = "takes away events, a calendar or messages, and puts nothing anywhere";

/// Every `calendar.*` command, and undo and redo. A command that isn't here fails the test below:
/// say which it is, and when it can put an appointment in another calendar, have
/// `agent::classify` ask about it.
const ROUTES: &[(&str, Route)] = &[
    ("calendar.copy", Asks(Class::Send, |f| json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal}))),
    ("calendar.edit", Asks(Class::Send, |f| json!({"id": f.local, "calendar": f.home_cal}))),
    ("calendar.paste", Asks(Class::Send, |f| json!({"items": [{"id": f.on_server}], "start": "2027-02-02T08:00", "calendar": f.work_cal}))),
    (
        "calendar.moveToAccount",
        Asks(Class::Accounts, |f| {
            // (One the account has already, at the same time and with the same title, isn't moved.)
            f.s.mailbox.event_mut(f.on_server).unwrap().title = "Another".into();
            json!({"calendar": f.local_cal})
        }),
    ),
    (
        "edit.redo",
        Asks(Class::Send, |f| {
            f.s.run("calendar.edit", &json!({"id": f.local, "calendar": f.home_cal})).unwrap();
            f.s.run("edit.undo", &json!({})).unwrap();
            json!({})
        }),
    ),
    (
        "edit.undo",
        Asks(Class::Send, |f| {
            let copy = f.s.run("calendar.copy", &json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal})).unwrap();
            f.s.run("calendar.delete", &json!({"id": copy["id"]})).unwrap();
            json!({})
        }),
    ),
    ("calendar.addCalendar", Cannot(CALENDARS)),
    ("calendar.calendars", Cannot(READS)),
    ("calendar.categorize", Cannot(IN_PLACE)),
    ("calendar.color", Cannot(VIEW)),
    ("calendar.contactAttendees", Cannot(READS)),
    ("calendar.delete", Cannot(REMOVES)),
    ("calendar.deleteAnsweredRequests", Cannot(REMOVES)),
    ("calendar.dismissReminder", Cannot(IN_PLACE)),
    ("calendar.email", Cannot(MAIL)),
    ("calendar.forward", Cannot(MAIL)),
    ("calendar.freeBusy", Cannot(READS)),
    ("calendar.fromMessage", Cannot(NEW)),
    ("calendar.get", Cannot(READS)),
    ("calendar.hideListedCopy", Cannot(CALENDARS)),
    ("calendar.importance", Cannot(IN_PLACE)),
    ("calendar.invitation", Cannot(READS)),
    ("calendar.join", Cannot(READS)),
    ("calendar.list", Cannot(READS)),
    ("calendar.move", Cannot(IN_PLACE)),
    ("calendar.new", Cannot(NEW)),
    ("calendar.newMeeting", Cannot(NEW)),
    ("calendar.openShared", Cannot(CALENDARS)),
    ("calendar.private", Cannot(IN_PLACE)),
    ("calendar.proposals", Cannot(READS)),
    ("calendar.propose", Cannot(IN_PLACE)),
    ("calendar.refreshSubscribed", Cannot(CALENDARS)),
    ("calendar.reminder", Cannot(IN_PLACE)),
    ("calendar.removeCalendar", Cannot(REMOVES)),
    ("calendar.removeCancelled", Cannot(REMOVES)),
    ("calendar.removeShared", Cannot(REMOVES)),
    ("calendar.respond", Cannot(IN_PLACE)),
    ("calendar.respondEmail", Cannot(MAIL)),
    ("calendar.responseOptions", Cannot(IN_PLACE)),
    ("calendar.search", Cannot(READS)),
    ("calendar.select", Cannot(VIEW)),
    ("calendar.selectAll", Cannot(VIEW)),
    ("calendar.setCurrent", Cannot(VIEW)),
    ("calendar.showAs", Cannot(IN_PLACE)),
    ("calendar.showCalendar", Cannot(VIEW)),
    ("calendar.showInvitation", Cannot(VIEW)),
    ("calendar.showOnly", Cannot(VIEW)),
    ("calendar.snoozeReminder", Cannot(IN_PLACE)),
    ("calendar.subscribe", Cannot(CALENDARS)),
    ("calendar.subscriptionSettings", Cannot(CALENDARS)),
    ("calendar.teamsMeeting", Cannot(IN_PLACE)),
    ("calendar.timeZones", Cannot(READS)),
    ("calendar.tracking", Cannot(READS)),
    ("calendar.unsubscribe", Cannot(CALENDARS)),
];

#[test]
fn every_calendar_command_is_asked_about_or_cant_put_an_appointment_on_another_server() {
    let s = Session::empty();
    let there: BTreeSet<&str> =
        s.registry.all().iter().map(|c| c.id).filter(|id| id.starts_with("calendar.") || matches!(*id, "edit.undo" | "edit.redo")).collect();
    let listed: BTreeSet<&str> = ROUTES.iter().map(|(id, _)| *id).collect();
    let missing: Vec<&&str> = there.difference(&listed).collect();
    assert!(missing.is_empty(), "say in ROUTES whether these can put an appointment in another calendar: {missing:?}");
    let gone: Vec<&&str> = listed.difference(&there).collect();
    assert!(gone.is_empty(), "no such commands: {gone:?}");
    assert_eq!(ROUTES.len(), listed.len(), "each once");
    for (id, route) in ROUTES {
        let (class, set_up) = match route {
            Asks(class, set_up) => (class, set_up),
            Cannot(reason) => {
                assert!(!reason.is_empty(), "{id}");
                continue;
            }
        };
        let mut f = fixture();
        let params = set_up(&mut f);
        let verdict = agent::check(&f.s, id, &params, &[]);
        assert!(matches!(&verdict, Verdict::Ask(asked, _) if asked == class), "{id}: {verdict:?}");
        // It is a route: run by the owner, it does put the appointment on a server it wasn't on.
        f.s.run(id, &params).unwrap();
        assert!(goes_up(&f, f.home) || goes_up(&f, f.work), "{id} is said to put an appointment on another account's server");
    }
}

/// Whether one of the two appointments, or a copy of it, is on its way to `account`'s server.
fn goes_up(f: &Fixture, account: Id) -> bool {
    uploads(&f.s, account).iter().any(|t| t == "Clinic visit")
}

/// The list above is right about the commands it says can't, and no other command there is does
/// it either: whatever an agent allowed nothing runs, with params that name both appointments and
/// every calendar, neither appointment goes to a server that hasn't got it.
#[test]
fn no_command_an_agent_runs_unasked_puts_an_appointment_on_another_server() {
    let states: [fn(&mut Fixture); 3] = [
        |_| {},
        |f| {
            f.s.run("calendar.copy", &json!({"id": f.on_server, "start": "2027-02-02T08:00", "calendar": f.work_cal})).unwrap();
            f.s.run("edit.undo", &json!({})).unwrap();
        },
        |f| {
            f.s.run("calendar.edit", &json!({"id": f.local, "calendar": f.home_cal})).unwrap();
            f.s.run("edit.undo", &json!({})).unwrap();
        },
    ];
    let ids: Vec<&str> = Session::empty().registry.all().iter().map(|c| c.id).collect();
    let mut ran_ids = BTreeSet::new();
    for state in states {
        for id in &ids {
            for (event, server) in [(true, true), (true, false), (false, true), (false, false)] {
                let mut f = fixture();
                state(&mut f);
                let event = if event { f.on_server } else { f.local };
                let (calendar, account) = if server { (f.work_cal, f.work) } else { (f.home_cal, f.home) };
                f.s.sel.event = Some(event);
                let params = json!({
                    "id": event, "event": event, "items": [{"id": event}], "calendar": calendar, "account": account, "to": calendar,
                    "start": "2027-02-02T08:00", "end": "2027-02-02T09:00", "scope": "series",
                });
                // (With the selection alone too, and with an `id` that isn't taken beside `items`.)
                let less = |keys: &[&str]| {
                    let mut p = params.clone();
                    keys.iter().for_each(|k| drop(p.as_object_mut().unwrap().remove(*k)));
                    p
                };
                for params in [params.clone(), less(&["items"]), less(&["id"]), less(&["id", "items", "event"])] {
                    let (_, ran) = as_agent(&mut f.s, id, &params);
                    if ran.is_ok() {
                        ran_ids.insert(*id);
                    }
                    // (The home account has the one on its server already: a copy of it there is no news.)
                    let strayed = goes_up(&f, f.work) || (event == f.local && goes_up(&f, f.home));
                    assert!(!strayed, "{id} {params}");
                }
            }
        }
    }
    for id in ["calendar.copy", "calendar.edit", "calendar.move", "calendar.private"] {
        assert!(ran_ids.contains(id), "{id} ran in some of them, so the sweep tries what it should");
    }
}

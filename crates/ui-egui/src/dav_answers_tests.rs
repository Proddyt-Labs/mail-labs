// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The question before an answer to a meeting on a calendar server (#209), which tells the
//! organizer by itself: one way of going ahead, and no to it sends nothing.

use mailcraft_engine::Session;
use mailcraft_model::{DavCalendar, DavChange, DavDownload, DavListing, DavRead, DavReadState, Id, Response};
use serde_json::{Value, json};

use crate::dialogs::{Dialog, Question};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;
const WORK: &str = "https://dav.example.org/cal/ada/work/";

struct Folder(std::path::PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn app(name: &str, schedules: bool, more: &str) -> (MailApp, Id, Folder) {
    let dir = std::env::temp_dir().join(format!("mc-ui-dav-answers-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.session.switch_dav(Some("1"));
    a.session.path = Some(dir.join("mailbox.mailcraft"));
    let id = a.execute("account.add", json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]})).unwrap();
    mailcraft_engine::cmd::dav_account::answer_sending(&mut a.session, id, Some(true), None).unwrap();
    let doc = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:Board\r\n{more}ORGANIZER;CN=Bo:mailto:bo@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let account = a.session.mailbox.account(id).unwrap();
    let work = DavCalendar { href: WORK.into(), name: "Work".into(), schedules: Some(schedules), ..Default::default() };
    let change = DavChange { href: format!("{WORK}m.ics"), etag: "\"1\"".into(), raw: Some(doc), gone: false };
    let download = DavDownload {
        account: id,
        email: account.email.clone(),
        server: account.dav.as_ref().unwrap().identity(&account.email),
        generation: a.session.dav_generation.get(&id).copied().unwrap_or(0),
        listing: Some(DavListing { calendars: vec![work], complete: true, capped: false }),
        collections: vec![DavRead { href: WORK.into(), state: DavReadState::Read, complete: true, changes: vec![change], ..Default::default() }],
        ..Default::default()
    };
    a.execute("sync.applyDav", json!({"result": download})).unwrap();
    let event = a.session.mailbox.events.values().find(|e| e.title == "Board").unwrap().id;
    (a, event, Folder(dir))
}

fn asked(a: &mut MailApp) -> Option<(String, Value, Question)> {
    match a.dialog.take() {
        Some(Dialog::Confirm { command, params, ask }) => Some((command, params, *ask)),
        _ => None,
    }
}

#[test]
fn the_owner_is_told_the_server_tells_the_organizer_and_only_a_yes_sends() {
    let (mut a, event, _folder) = app("yes", true, "");
    assert_eq!(a.run("calendar.respond", json!({"id": event, "response": "accept"})).unwrap()["pending"], "confirm");
    let (command, params, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("the server tells the organizer") && question.text.contains("Bo"), "{}", question.text);
    assert!(question.more.is_empty() && question.note.is_none(), "no answer without telling, and no note");
    assert_eq!((question.action.as_str(), question.with.clone()), ("Accept", json!({"send": true})));
    assert!(a.session.mailbox.event_changes.is_empty(), "nothing goes before the yes");
    let params = crate::dialogs::answered(&params, &question.with, None);
    crate::dialogs::go_ahead(&mut a, &command, params);
    let change = &a.session.mailbox.event_changes[0];
    assert_eq!((change.response, change.send), (Response::Accepted, true));
}

#[test]
fn a_series_is_asked_about_as_a_whole_and_what_cant_be_answered_is_refused_without_a_question() {
    let (mut a, event, _folder) = app("series", true, "RRULE:FREQ=WEEKLY;COUNT=4\r\n");
    a.execute("calendar.select", json!({"id": event, "day": "2026-12-08"})).unwrap();
    a.run("calendar.respond", json!({"id": event, "response": "decline"})).unwrap();
    let (_, _, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("entire series") && question.more.is_empty(), "{}", question.text);
    // With a day changed on its own, the question doesn't speak for it.
    let mut day = a.session.mailbox.event(event).unwrap().clone();
    (day.id, day.recurrence) = (0, None);
    day.origin.id.push_str("#20261215T100000Z");
    a.session.mailbox.add_event(day).unwrap();
    a.run("calendar.respond", json!({"id": event, "response": "decline"})).unwrap();
    let (_, _, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("answered separately") && !question.text.contains("entire series"), "{}", question.text);
    let day = json!({"id": event, "response": "decline", "scope": "occurrence", "occurrence": "2026-12-08"});
    assert!(a.run("calendar.respond", day).is_err() && asked(&mut a).is_none());

    let (mut a, event, _folder) = app("refused", false, "");
    assert!(a.run("calendar.respond", json!({"id": event, "response": "accept"})).is_err());
    assert!(asked(&mut a).is_none() && a.session.mailbox.event_changes.is_empty());
}

/// The question names the answer, and so does the way to give it.
#[test]
fn the_question_names_the_answer() {
    let (mut a, event, _folder) = app("names", true, "");
    for (response, title, action) in [
        ("accept", "Accept this meeting?", "Accept"),
        ("tentative", "Accept this meeting tentatively?", "Tentative"),
        ("decline", "Decline this meeting?", "Decline"),
    ] {
        a.run("calendar.respond", json!({"id": event, "response": response})).unwrap();
        let (_, params, question) = asked(&mut a).unwrap();
        assert_eq!((question.title.as_str(), question.action.as_str(), params["response"].as_str()), (title, action, Some(response)));
    }
}

/// A meeting that lists its days shows as one here: the question says that the series is meant, and one
/// day is refused without a question.
#[test]
fn a_series_that_shows_as_one_day_is_asked_about_as_a_whole() {
    let (mut a, event, _folder) = app("rdate", true, "RDATE:20261208T100000Z\r\n");
    a.run("calendar.respond", json!({"id": event, "response": "decline"})).unwrap();
    let (_, _, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("entire series"), "{}", question.text);
    let day = json!({"id": event, "response": "decline", "scope": "occurrence", "occurrence": "2026-12-01"});
    assert!(a.run("calendar.respond", day).is_err() && asked(&mut a).is_none());
}

/// A yes to the answer the server has already sends nothing, and the window says so.
#[test]
fn a_yes_that_sends_nothing_is_said() {
    let (mut a, event, _folder) = app("already", true, "");
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    // (Back to nothing answered is no answer; the same as what waits is one still.)
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    let ask = a.execute("sync.davRequest", json!({"account": account})).unwrap()["ask"].clone();
    let body = ask["answers"][0]["body"].as_str().unwrap().to_string();
    let have = a.session.mailbox.account(account).unwrap();
    let change = DavChange { href: format!("{WORK}m.ics"), etag: "\"2\"".into(), raw: Some(body), gone: false };
    let download = DavDownload {
        account,
        email: have.email.clone(),
        server: have.dav.as_ref().unwrap().identity(&have.email),
        generation: a.session.dav_generation.get(&account).copied().unwrap_or(0),
        collections: vec![DavRead { href: WORK.into(), state: DavReadState::Read, complete: true, changes: vec![change], ..Default::default() }],
        ..Default::default()
    };
    a.execute("sync.applyDav", json!({"result": download})).unwrap();
    a.status("");
    a.run("calendar.respond", json!({"id": event, "response": "accept"})).unwrap();
    let (command, params, question) = asked(&mut a).unwrap();
    crate::dialogs::go_ahead(&mut a, &command, crate::dialogs::answered(&params, &question.with, None));
    assert!(a.said_text().contains("has this answer already"), "{}", a.said_text());
    assert!(a.session.mailbox.event_changes.is_empty());
}

/// What became of an answer is said with the other changes a server didn't take, saved with the mailbox
/// until the owner clears it.
#[test]
fn an_answer_given_up_is_kept_until_the_owner_clears_it() {
    let (mut a, event, _folder) = app("kept", true, "");
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    // The server's settings are put away while the answer waits: the window says which it was, once.
    a.execute("account.davOff", json!({"id": account})).unwrap();
    let all = |a: &MailApp| a.sync_problem_lines().join("\n");
    assert_eq!(all(&a).matches("Your answer to \"Board\" wasn't sent").count(), 1, "{}", all(&a));
    let said = crate::dav_answers::given_up(&json!({"unanswered": ["One\r\nline", "Two"], "undelivered": ["Three"]}), false);
    assert!(said.len() == 3 && said[0].contains("\"One line\"") && said[2].contains("couldn't tell the organizer"), "{said:?}");
    a.say_dav(account, said);
    // Another word in the status bar, a Send/Receive of the mail that went well, and a restart don't wipe it.
    a.status("Something else");
    a.note_sync_problems(account, &[], true);
    a.forget_dav_said();
    a.dav.said_for = None;
    a.dav_said_tick();
    assert!(["\"Board\"", "\"One line\"", "\"Two\"", "\"Three\""].iter().all(|title| all(&a).contains(title)), "{}", all(&a));
    a.clear_dav_said();
    assert!(!a.has_sync_problems());
}

/// Before a server is put away, or its account, the question names an answer that may not have got there,
/// and doesn't take it for a change that is lost or kept.
#[test]
fn an_answer_under_way_is_named_before_its_server_goes() {
    let (mut a, event, _folder) = app("goes", true, "");
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    let words = |a: &MailApp, id: &str| crate::dialogs::confirmation(a, id, &json!({"id": account})).map(|q| q.text);
    assert!(words(&a, "account.davOff").is_none());
    assert!(!words(&a, "account.remove").unwrap().contains("answer to a meeting"));
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    for id in ["account.davOff", "account.remove"] {
        let text = words(&a, id).unwrap_or_default();
        assert!(text.contains("1 answer to a meeting may not have reached") && !text.contains("change"), "{id}: {text}");
    }
}

/// What the owner is asked about a calendar server's events, with changes sent there and without:
/// the answer to a meeting and to its invitation in the mail are, the first only where it can go;
/// a series is never deleted before it is said whether one day or the whole of it is meant; and
/// nothing is asked about what is refused.
#[test]
fn an_answer_keeps_its_question_and_what_is_refused_has_none() {
    for writes in [true, false] {
        let (mut a, event, _folder) = app(if writes { "asks-on" } else { "asks-off" }, true, "");
        let (calendar, account) = a.session.mailbox.event(event).map(|e| (e.calendar, e.origin.account)).unwrap();
        // A series of the owner's own there, with its document.
        let doc = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:r\r\nDTSTART:20261201T180000Z\r\nDTEND:20261201T190000Z\r\nSUMMARY:Gym\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let have = a.session.mailbox.account(account).unwrap();
        let change = DavChange { href: format!("{WORK}r.ics"), etag: "\"1\"".into(), raw: Some(doc.into()), gone: false };
        let download = DavDownload {
            account,
            email: have.email.clone(),
            server: have.dav.as_ref().unwrap().identity(&have.email),
            generation: a.session.dav_generation.get(&account).copied().unwrap_or(0),
            collections: vec![DavRead { href: WORK.into(), state: DavReadState::Read, complete: true, changes: vec![change], ..Default::default() }],
            ..Default::default()
        };
        a.execute("sync.applyDav", json!({"result": download})).unwrap();
        let gym = a.session.mailbox.events.values().find(|e| e.title == "Gym").unwrap().id;
        let inbox = a.session.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
        let invite = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:Board\r\n\
ORGANIZER;CN=Bo:mailto:bo@example.org\r\nATTENDEE:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let mail = mailcraft_model::Message {
            folder: inbox,
            message_id: "i@example.org".into(),
            from: mailcraft_model::Address::new("Bo", "bo@example.org"),
            attachments: vec![mailcraft_model::Attachment::new("invite.ics", "text/calendar", invite.as_bytes().to_vec())],
            ..Default::default()
        };
        let mail = a.session.mailbox.add_message(mail).unwrap();
        if !writes {
            a.session.switch_dav(Some("read"));
        }
        let mut asks = |id: &str, params: Value| {
            a.session.sel.event = Some(gym);
            a.session.sel.event_day = mailcraft_time::Date::new(2026, 12, 8);
            let said = a.run(id, params);
            let question = asked(&mut a).map(|(_, _, question)| question);
            // (What is always refused is never among the ways on.)
            if writes && let Some(q) = question.as_ref().filter(|_| id != "calendar.respond") {
                let mut offered = vec![&q.with];
                offered.extend(q.more.iter().map(|(_, with)| with));
                let day = json!({"scope": "occurrence", "occurrence": "2026-12-08"});
                let ways = if id == "calendar.delete" { vec![day, json!({"scope": "series"})] } else { vec![json!({"send": false})] };
                assert_eq!(offered, ways.iter().collect::<Vec<_>>(), "{id}");
            }
            (question.map(|q| q.title), said.is_err())
        };
        let refused = (None, true);
        let only_on = |title: &str| if writes { (Some(title.to_string()), false) } else { refused.clone() };
        let start = "2026-12-03T10:00";
        // (The answer that goes by mail keeps its question.)
        let by_mail_or = if writes { "Accept this meeting?" } else { "Send a Response?" };
        assert_eq!(asks("calendar.respond", json!({"id": event, "response": "accept"})), only_on("Accept this meeting?"));
        assert_eq!(asks("calendar.respond", json!({"message": mail, "response": "accept"})), (Some(by_mail_or.into()), false), "{writes}");
        assert_eq!(asks("calendar.delete", json!({"id": gym})), only_on("Delete Recurring Item"));
        assert_eq!(
            asks("calendar.new", json!({"title": "New", "start": start, "attendees": "bo@example.org", "calendar": calendar})),
            (Some("New Meeting".into()), false),
            "kept on this computer, {writes}"
        );
        for (id, params) in [
            ("calendar.delete", json!({"id": event})),
            ("calendar.move", json!({"id": event, "start": start})),
            ("calendar.edit", json!({"id": event, "title": "Other"})),
            ("calendar.paste", json!({"items": [{"id": event}], "start": start, "cut": true})),
        ] {
            assert_eq!(asks(id, params), refused, "{id}, {writes}");
        }
        // (A copy there is an appointment of the owner's own: nobody is told, and nothing asked.)
        let copy = asks("calendar.paste", json!({"items": [{"id": event}], "start": start, "calendar": calendar}));
        assert_eq!(copy, (None, !writes));
        let waiting = &a.session.mailbox.event_changes;
        assert!(waiting.iter().all(|c| c.kind == mailcraft_model::remote::EventChangeKind::Create), "nothing before a yes");
        assert_eq!(waiting.len(), usize::from(writes));
        assert!(a.session.mailbox.events.values().filter(|e| e.title == "Board" && e.id != event).all(|e| e.attendees.is_empty()));
        // Forwarding goes by mail, and another time is never offered.
        a.session.view.module = mailcraft_engine::Module::Calendar;
        a.execute("calendar.select", json!({"id": event})).unwrap();
        let home = crate::ribbon::describe_tab(&a, "Home");
        assert!(!home.groups.iter().flat_map(|g| &g.items).any(|item| item.command.as_ref().is_some_and(|(id, _)| *id == "calendar.propose")));
    }
}

/// While another account's calendars still arrive, run after run, an answer waits for its own
/// account's turn and no longer: the runs in between don't put that turn off.
#[test]
fn an_answer_keeps_its_turn_while_another_account_arrives() {
    let (mut a, event, _folder) = app("turn", true, "");
    let first = a.session.mailbox.event(event).unwrap().origin.account;
    let second =
        a.execute("account.add", json!({"email": "bo@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": second, "calendarHomes": ["https://dav.example.org/cal/bo/"]})).unwrap();
    let asked: std::sync::Arc<std::sync::Mutex<Vec<(Id, usize)>>> = Default::default();
    let seen = asked.clone();
    a.services.dav = Some(Box::new(move |job: crate::DavJob| {
        seen.lock().unwrap().push((job.ask.account, job.ask.answers.len()));
        let mut download = DavDownload {
            account: job.ask.account,
            email: job.ask.email.clone(),
            server: job.ask.server.clone(),
            generation: job.ask.generation,
            ..Default::default()
        };
        if job.ask.account == second {
            let change = DavChange { href: "https://dav.example.org/cal/bo/work/a.ics".into(), gone: true, ..Default::default() };
            let href = "https://dav.example.org/cal/bo/work/".to_string();
            download.problem = mailcraft_model::DavProblem::Limits;
            download.collections = vec![DavRead { href, state: DavReadState::Read, changes: vec![change], ..Default::default() }];
        }
        let (send, receive) = std::sync::mpsc::channel();
        send.send(crate::DavDone { download }).unwrap();
        receive
    }));
    let run = |a: &mut MailApp, next: f64| {
        a.dav.next = next;
        a.dav_tick();
        a.dav_tick();
        asked.lock().unwrap().pop().unwrap()
    };
    assert_eq!([run(&mut a, 0.0).0, run(&mut a, 0.0).0], [first, second]);
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    let turn = a.dav.turn;
    assert!(turn <= crate::now_ms() + 60_000.0);
    for _ in 0..20 {
        assert_eq!(run(&mut a, crate::now_ms() - 1.0), (second, 0));
        assert_eq!(a.dav.turn, turn, "not put off");
        assert!(a.dav.next <= turn);
    }
    // The minute is over.
    a.dav.turn = crate::now_ms() - 1.0;
    assert_eq!(run(&mut a, crate::now_ms() - 1.0), (first, 1));
    a.dav.turn = crate::now_ms() - 1.0;
    assert_eq!(run(&mut a, crate::now_ms() - 1.0), (second, 0));
    a.dav.turn = crate::now_ms() - 1.0;
    assert_eq!(run(&mut a, crate::now_ms() - 1.0), (first, 0), "once");
}

/// The tick taken off while an answer waits: the answer is given up, and that is said.
#[test]
fn an_answer_that_ends_with_the_owners_yes_is_said() {
    let (mut a, event, _folder) = app("tick", true, "");
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    a.answer_dav(account, Some(false), None).unwrap();
    assert!(a.session.mailbox.event_changes.is_empty());
    assert!(a.said_text().contains("Your answer to \"Board\" wasn't sent"), "{}", a.said_text());
}

/// A changed mind where the server couldn't tell the organizer of the answer it has: what waited is taken
/// back, and the owner is told to write.
#[test]
fn taken_back_to_an_answer_nobody_was_told_of_says_to_write() {
    let (mut a, event, _folder) = app("undelivered", true, "");
    let e = a.session.mailbox.event(event).unwrap();
    let (account, have) = (e.origin.account, a.session.mailbox.account(e.origin.account).unwrap());
    let raw = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:Board\r\n\
ORGANIZER;SCHEDULE-STATUS=\"5.1\":mailto:bo@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let change = DavChange { href: format!("{WORK}m.ics"), etag: "\"2\"".into(), raw: Some(raw.into()), gone: false };
    let download = DavDownload {
        account,
        email: have.email.clone(),
        server: have.dav.as_ref().unwrap().identity(&have.email),
        generation: a.session.dav_generation.get(&account).copied().unwrap_or(0),
        collections: vec![DavRead { href: WORK.into(), state: DavReadState::Read, complete: true, changes: vec![change], ..Default::default() }],
        ..Default::default()
    };
    a.execute("sync.applyDav", json!({"result": download})).unwrap();
    a.execute("calendar.respond", json!({"id": event, "response": "decline", "send": true})).unwrap();
    crate::dialogs::go_ahead(&mut a, "calendar.respond", json!({"id": event, "response": "accept", "send": true}));
    assert!(a.said_text().contains("Write to the organizer yourself"), "{}", a.said_text());
    assert!(a.session.mailbox.event_changes.is_empty());
}

/// While an answer is on its way, the meeting can't be answered: that is said at once, not after a yes.
#[test]
fn an_answer_on_its_way_is_said_before_any_question() {
    let (mut a, event, _folder) = app("out", true, "");
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    a.execute("sync.davRequest", json!({"account": account})).unwrap();
    let said = a.run("calendar.respond", json!({"id": event, "response": "decline"})).unwrap_err().to_string();
    assert!(said.contains("still on its way") && asked(&mut a).is_none(), "{said}");
}

/// Board, `more` in it, as its server has it now under `etag`.
fn brings(a: &mut MailApp, account: Id, etag: &str, more: &str) {
    let doc = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:Board\r\n{more}ORGANIZER;CN=Bo:mailto:bo@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let have = a.session.mailbox.account(account).unwrap();
    let change = DavChange { href: format!("{WORK}m.ics"), etag: etag.into(), raw: Some(doc), gone: false };
    let download = DavDownload {
        account,
        email: have.email.clone(),
        server: have.dav.as_ref().unwrap().identity(&have.email),
        generation: a.session.dav_generation.get(&account).copied().unwrap_or(0),
        collections: vec![DavRead { href: WORK.into(), state: DavReadState::Read, complete: true, changes: vec![change], ..Default::default() }],
        ..Default::default()
    };
    a.execute("sync.applyDav", json!({"result": download})).unwrap();
}

/// Bo's invitation to Board in the Inbox, `more` in it.
fn invite(a: &mut MailApp, account: Id, more: &str) -> Id {
    let ics = format!(
        "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:Board\r\n{more}\
ORGANIZER;CN=Bo:mailto:bo@example.org\r\nATTENDEE:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let mail = mailcraft_model::Message {
        folder: a.session.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap(),
        message_id: "i@example.org".into(),
        from: mailcraft_model::Address::new("Bo", "bo@example.org"),
        attachments: vec![mailcraft_model::Attachment::new("invite.ics", "text/calendar", ics.into_bytes())],
        ..Default::default()
    };
    a.session.mailbox.add_message(mail).unwrap()
}

/// The yes is for the meeting as the question had it: not for one that a run brought meanwhile, a series now
/// or in another version, whether it is answered in the calendar or from the mail, and by the owner or for
/// an agent. What is selected meanwhile makes no difference to the owner's own.
#[test]
fn a_yes_is_for_the_meeting_the_question_described() {
    let weekly = "RRULE:FREQ=WEEKLY;COUNT=4\r\n";
    for (n, (etag, more, holds)) in [("\"1\"", "", true), ("\"2\"", "", false), ("\"2\"", weekly, false)].into_iter().enumerate() {
        for by_mail in [false, true] {
            let (mut a, event, _folder) = app(&format!("bound-{n}-{by_mail}"), true, "");
            let account = a.session.mailbox.event(event).unwrap().origin.account;
            let message = invite(&mut a, account, "");
            let what = if by_mail { json!({"message": message, "response": "accept"}) } else { json!({"id": event, "response": "accept"}) };
            a.run("calendar.respond", what.clone()).unwrap();
            let (command, params, question) = asked(&mut a).unwrap();
            assert!(question.text.contains("the server tells the organizer") && !question.text.contains("series"), "{}", question.text);
            brings(&mut a, account, etag, more);
            a.session.sel.event = None;
            let said = question.calendar.as_ref().is_none_or(|shown| shown.check(&a.session, &command, &params).is_ok());
            assert_eq!(said, holds, "{etag} {more} by mail: {by_mail}");

            // An agent's.
            let (mut a, event, _folder) = app(&format!("agent-{n}-{by_mail}"), true, "");
            let account = a.session.mailbox.event(event).unwrap().origin.account;
            let message = invite(&mut a, account, "");
            let mut what = if by_mail { json!({"message": message, "response": "accept"}) } else { json!({"id": event, "response": "accept"}) };
            what["send"] = json!(true);
            let (req, _reply) = crate::ControlRequest::new("engine.execute", json!({"command": "calendar.respond", "params": what}));
            let _ = crate::control::handle(&mut a, &egui::Context::default(), &req.from_agent(Vec::new()));
            assert_eq!(a.asking.len(), 1, "the owner is asked");
            brings(&mut a, account, etag, more);
            crate::agent_gate::answer(&mut a, true);
            assert_eq!(a.session.mailbox.event_changes.len(), usize::from(holds), "{etag} {more} by mail: {by_mail}, an agent's");
        }
    }
}

/// An answer that would have gone by mail when it was asked about doesn't go through the calendar server
/// that has the meeting by then.
#[test]
fn a_yes_to_a_mailed_answer_is_none_to_the_calendar_server() {
    let (mut a, event, _folder) = app("route", true, "");
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    let message = invite(&mut a, account, "SEQUENCE:1\r\n");
    a.run("calendar.respond", json!({"message": message, "response": "accept"})).unwrap();
    let (command, params, question) = asked(&mut a).unwrap();
    assert!(question.note.is_some(), "by mail, with a note: {}", question.text);
    let holds = |a: &MailApp| question.calendar.as_ref().is_none_or(|shown| shown.check(&a.session, &command, &params).is_ok());
    assert!(holds(&a));
    brings(&mut a, account, "\"2\"", "SEQUENCE:1\r\n");
    assert!(!holds(&a));
}

/// The mail still says a series and the server has a single meeting by now: the answer is to that one, and
/// the question says no more.
#[test]
fn the_question_is_about_what_the_server_has_not_what_the_mail_says() {
    let (mut a, event, _folder) = app("scope", true, "");
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    let message = invite(&mut a, account, "RRULE:FREQ=WEEKLY;COUNT=4\r\n");
    a.run("calendar.respond", json!({"message": message, "response": "accept"})).unwrap();
    let (_, _, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("the server tells the organizer") && !question.text.contains("series"), "{}", question.text);
}

/// The same for a meeting on a calendar server: another one selected while the question is open changes
/// nothing of whom the yes is for.
#[test]
fn a_yes_stays_with_its_meeting_when_another_is_selected() {
    let (mut a, event, _folder) = app("selected", true, "");
    a.execute("calendar.select", json!({"id": event})).unwrap();
    a.run("calendar.respond", json!({"response": "accept"})).unwrap();
    let (command, params, question) = asked(&mut a).unwrap();
    let other = a.session.mailbox.events.values().find(|e| e.id != event).unwrap().id;
    a.execute("calendar.select", json!({"id": other})).unwrap();
    assert!(question.calendar.as_ref().is_some_and(|shown| shown.check(&a.session, &command, &params).is_ok()));
    crate::dialogs::go_ahead(&mut a, &command, crate::dialogs::answered(&params, &question.with, None));
    assert_eq!(a.session.mailbox.event_changes.iter().map(|c| c.event).collect::<Vec<_>>(), [event]);
}

/// The question that asks which of a series to open is about that series, whatever is selected by then.
#[test]
fn opening_one_of_a_series_opens_the_one_asked_about() {
    let (mut a, event, _folder) = app("opens", true, "RRULE:FREQ=WEEKLY;COUNT=4\r\n");
    a.execute("calendar.select", json!({"id": event, "day": "2026-12-08"})).unwrap();
    let dialog = crate::dialogs::open_dialog(&mut a, "editEvent", &json!({}));
    let Some(Dialog::Confirm { command, params, ask }) = dialog else { panic!("no question") };
    let params = crate::dialogs::answered(&params, &ask.with, None);
    assert_eq!((params["id"].as_u64(), crate::dialogs::input_dialog(&command, &params)), (Some(event), Some("editEvent")));
    assert_eq!(crate::dialogs::input_dialog("calendar.edit", &json!({"id": event})), None, "a change of nothing, as before");
}

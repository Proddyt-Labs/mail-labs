// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Exchange server account's calendars as the engine works them out and takes them in, with
//! results made by hand.

use mailcraft_model::Rights;
use mailcraft_model::remote::{CalendarsDownload, EventsDownload, RemoteCalendar, RemoteEvent, RemoteEventKind};
use serde_json::json;

use super::*;

const ME: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let added = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    (s, added["id"].as_u64().unwrap())
}

#[test]
fn a_request_names_the_calendar_window_and_what_waits_to_go() {
    let (s, account) = session();
    let request = ews_directory_request(&s, account, Some(1_000), Some(2_000), Part::Whole, false).unwrap();
    assert_eq!((request.from, request.to), (1_000, 2_000));
    assert!(request.calendars);
    assert!(request.changes.is_none());
}

const NOW: i64 = 1_791_993_600;
const DAY: i64 = 86_400;

/// An Exchange server account with an appointment made here (waiting to go), at [`NOW`].
fn busy_session() -> (Session, Id) {
    let mut s = Session::at(mailcraft_model::Mailbox::default(), NOW, 0);
    let added = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    let main = RemoteCalendar { id: "cal-main".into(), main: true, rights: Rights::Edit, ..Default::default() };
    crate::cmd::remote::apply_calendars(
        &mut s,
        &CalendarsDownload { account, email: ME.into(), complete: true, calendars: vec![main], ..Default::default() },
    )
    .unwrap();
    s.run("calendar.new", &json!({"title": "Planning", "start": "2026-10-20T10:00"})).unwrap();
    (s, account)
}

/// The calendar alone, for the days on screen (#1274): nothing goes up with it.
#[test]
fn a_calendar_read_reads_the_calendars_alone_and_sends_nothing() {
    let (mut s, account) = busy_session();
    let whole = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    assert!(whole.changes.is_some(), "the appointment made here waits to go with a Send/Receive");
    let calendar = ews_directory_request(&s, account, None, None, Part::Calendar, true).unwrap();
    assert!(calendar.calendars && calendar.changes.is_none());
    assert!(calendar.background);
    // The days on screen and a margin either side, as a Send/Receive used to read.
    assert_eq!((calendar.from, calendar.to), (whole.from, whole.to));
    assert!(calendar.from < NOW && calendar.to > NOW);
    assert!(calendar.to - calendar.from < 60 * DAY);
    // The command says the same.
    let v = s.run("sync.ewsDirectoryRequest", &json!({"account": account, "calendarOnly": true})).unwrap();
    assert_eq!(v["changes"], json!(null));
    assert_eq!(v["calendars"], json!(true));
}

/// A Send/Receive reads a month back and a year ahead (#1274), with the days on screen when they
/// are not too far off, and never more than two years at once.
#[test]
fn a_send_receive_reads_a_month_back_and_a_year_ahead() {
    let (mut s, account) = busy_session();
    let (from, to) = send_receive_stretch(&s);
    assert!(from <= NOW - 31 * DAY && from > NOW - 60 * DAY, "{}", (NOW - from) / DAY);
    assert!((NOW + 366 * DAY..NOW + 400 * DAY).contains(&to), "{}", (to - NOW) / DAY);
    let request = crate::cmd::ews_mail::ews_mail_request(&s, account, false).unwrap();
    let directory = request.directory.expect("a full run reads the directory");
    assert_eq!((directory.from, directory.to), (from, to));
    // The owner looks at the days a year and a half ahead: they come with it.
    s.run("view.goToDate", &json!({"date": "2028-04-10"})).unwrap();
    let (_, later) = send_receive_stretch(&s);
    assert!(later > NOW + 540 * DAY, "{}", (later - NOW) / DAY);
    // Ten years ahead: the wide stretch alone, and the days on screen are read when they are shown.
    s.run("view.goToDate", &json!({"date": "2036-04-10"})).unwrap();
    assert_eq!(send_receive_stretch(&s), (from, to));
    // A stretch asked for is never longer than two years.
    let far = ews_directory_request(&s, account, Some(NOW), Some(NOW + 3_000 * DAY), Part::Calendar, true).unwrap();
    assert_eq!(far.to - far.from, 730 * DAY);
}

#[test]
fn a_download_is_taken_in_exactly_as_a_microsoft_accounts_is() {
    let (mut s, account) = session();
    let calendars = CalendarsDownload {
        account,
        email: ME.into(),
        complete: true,
        calendars: vec![RemoteCalendar { id: String::new(), name: String::new(), main: true, rights: Rights::Edit, ..Default::default() }],
        ..Default::default()
    };
    let event = RemoteEvent {
        id: "event-1".into(),
        title: "Budget review".into(),
        start: 1_000,
        end: 1_600,
        kind: RemoteEventKind::Single,
        ..Default::default()
    };
    let events = EventsDownload { account, email: ME.into(), from: 0, to: 2_000, complete: true, events: vec![event], ..Default::default() };
    let result = EwsDirectoryResult { account, email: ME.into(), calendars: Some(calendars), events: vec![events], ..Default::default() };
    let applied = apply_ews_directory(&mut s, &result).unwrap();
    assert_eq!(applied["events"], 1);
    assert_eq!(s.mailbox.events.len(), 1);
    assert!(s.mailbox.calendars.iter().any(|calendar| calendar.origin.account == account && calendar.origin.id.is_empty()));
}

#[test]
fn a_second_directory_run_keeps_the_same_event_and_reminder() {
    let (mut s, account) = session();
    let calendars = CalendarsDownload {
        account,
        email: ME.into(),
        complete: true,
        calendars: vec![RemoteCalendar { id: String::new(), name: String::new(), main: true, rights: Rights::Edit, ..Default::default() }],
        ..Default::default()
    };
    let event = RemoteEvent {
        id: "event-1".into(),
        change_key: "ck-1".into(),
        title: "Budget review".into(),
        start: 1_000,
        end: 1_600,
        kind: RemoteEventKind::Single,
        reminder_minutes: Some(15),
        ..Default::default()
    };
    let events = EventsDownload { account, email: ME.into(), from: 0, to: 2_000, complete: true, events: vec![event], ..Default::default() };
    let result = EwsDirectoryResult { account, email: ME.into(), calendars: Some(calendars), events: vec![events], ..Default::default() };
    apply_ews_directory(&mut s, &result).unwrap();
    let first = s.mailbox.events.values().next().map(|event| (event.id, event.start, event.reminder_minutes)).unwrap();
    apply_ews_directory(&mut s, &result).unwrap();
    let second = s.mailbox.events.values().next().map(|event| (event.id, event.start, event.reminder_minutes)).unwrap();
    assert_eq!(first, second, "a second read is the same event, at the same reminder time");
}

#[test]
fn a_result_for_another_account_is_refused_whole() {
    let (mut s, account) = session();
    let result = EwsDirectoryResult { account, email: "eve@example.org".into(), ..Default::default() };
    assert!(apply_ews_directory(&mut s, &result).is_err());
}

/// A change goes up naming the version of the event it was made to (the change key the server
/// gave it), so that a server with a newer one refuses it rather than lose that (#962).
#[test]
fn a_change_goes_up_with_the_version_it_was_made_to() {
    let (mut s, account) = session();
    let calendars = CalendarsDownload {
        account,
        email: ME.into(),
        complete: true,
        calendars: vec![RemoteCalendar { id: "cal-main".into(), main: true, rights: Rights::Edit, ..Default::default() }],
        ..Default::default()
    };
    let event = RemoteEvent {
        id: "event-1".into(),
        change_key: "ck-1".into(),
        title: "Budget review".into(),
        start: 1_000,
        end: 1_600,
        kind: RemoteEventKind::Single,
        ..Default::default()
    };
    let events = EventsDownload {
        account,
        email: ME.into(),
        calendar: "cal-main".into(),
        from: 0,
        to: 2_000,
        complete: true,
        events: vec![event],
        ..Default::default()
    };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), calendars: Some(calendars), events: vec![events], ..Default::default() },
    )
    .unwrap();
    let id = s.mailbox.events.values().next().unwrap().id;
    s.run("calendar.edit", &json!({"id": id, "title": "Budget"})).unwrap();
    let request = ews_directory_request(&s, account, Some(0), Some(2_000), Part::Whole, false).unwrap();
    let ops = request.changes.unwrap().ops;
    assert_eq!((ops[0].remote.as_str(), ops[0].change_key.as_str()), ("event-1", "ck-1"));
}

/// A new meeting goes up with the owner's yes to the invitations, which the server sends; an
/// appointment with nobody invited goes up without one (#962).
#[test]
fn a_meeting_goes_up_with_the_owner_s_yes_to_its_invitations() {
    let (mut s, account) = busy_session();
    s.run("calendar.new", &json!({"title": "Review", "start": "2026-10-21T10:00", "attendees": "bo@example.org", "send": true})).unwrap();
    let request = ews_directory_request(&s, account, Some(NOW - DAY), Some(NOW + 30 * DAY), Part::Whole, false).unwrap();
    let ops = request.changes.unwrap().ops;
    let sends: Vec<(String, bool)> = ops.iter().map(|op| (op.fields.title.clone().unwrap_or_default(), op.send)).collect();
    assert!(sends.contains(&("Review".to_owned(), true)) && sends.contains(&("Planning".to_owned(), false)), "{sends:?}");
}

/// A change, deletion or answer of one occurrence of a series goes up naming the version of the
/// series it was made to: a server whose series is another by then refuses it (#962 review).
#[test]
fn a_change_to_one_occurrence_goes_up_with_the_series_version_it_was_made_to() {
    let (mut s, account) = session();
    let calendars = CalendarsDownload {
        account,
        email: ME.into(),
        complete: true,
        calendars: vec![RemoteCalendar { id: "cal-main".into(), main: true, rights: Rights::Edit, ..Default::default() }],
        ..Default::default()
    };
    // Daily from Monday 2026-10-12 09:00 UTC.
    let start = 1_791_795_600;
    let series = RemoteEvent {
        id: "series-1".into(),
        change_key: "sk-1".into(),
        uid: "uid-1".into(),
        title: "Stand-up".into(),
        start,
        end: start + 900,
        kind: RemoteEventKind::SeriesMaster,
        recurrence: Some(mailcraft_model::Recurrence { freq: mailcraft_model::Freq::Daily, interval: 1, ..Default::default() }),
        ..Default::default()
    };
    let events = EventsDownload {
        account,
        email: ME.into(),
        from: start - DAY,
        to: start + 10 * DAY,
        // (Not whole: the days of the series aren't here, and none is taken for skipped.)
        complete: false,
        events: vec![series],
        ..Default::default()
    };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), calendars: Some(calendars), events: vec![events], ..Default::default() },
    )
    .unwrap();
    let id = s.mailbox.events.values().find(|e| e.recurrence.is_some()).unwrap().id;
    s.run("calendar.edit", &json!({"id": id, "scope": "occurrence", "occurrence": "2026-10-13", "title": "Stand-up, later"})).unwrap();
    s.run("calendar.delete", &json!({"id": id, "scope": "occurrence", "occurrence": "2026-10-14"})).unwrap();
    let request = ews_directory_request(&s, account, Some(start - DAY), Some(start + 10 * DAY), Part::Whole, false).unwrap();
    let ops = request.changes.unwrap().ops;
    let keys: Vec<(&str, &str)> = ops.iter().map(|op| (op.series.as_str(), op.change_key.as_str())).collect();
    assert_eq!(keys, [("series-1", "sk-1"), ("series-1", "sk-1")], "{ops:?}");
    // And the series it expects in the stretch are asked about by name, so that one deleted
    // there goes here too.
    assert!(request.series.iter().any(|ask| ask.series.contains(&"series-1".to_owned())), "{:?}", request.series);
}

fn a_result(account: Id) -> EwsDirectoryResult {
    let calendars = CalendarsDownload {
        account,
        email: ME.into(),
        complete: true,
        calendars: vec![RemoteCalendar { id: "cal-main".into(), main: true, rights: Rights::Edit, ..Default::default() }],
        ..Default::default()
    };
    EwsDirectoryResult { account, email: ME.into(), url: URL.into(), calendars: Some(calendars), ..Default::default() }
}

/// A result is taken in only whole for the account and the server it was asked of: a part for
/// another account, or a result from the server the account had before, changes nothing (#962
/// review).
#[test]
fn a_result_for_another_account_or_server_changes_nothing() {
    let (mut s, account) = session();
    let other = s.run("account.add", &json!({"email": "bo@example.org", "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let other = other["id"].as_u64().unwrap();
    let mut result = a_result(account);
    if let Some(list) = result.calendars.as_mut() {
        list.account = other;
    }
    assert!(apply_ews_directory(&mut s, &result).is_err());
    let mut result = a_result(account);
    result.events.push(EventsDownload { account: other, ..Default::default() });
    assert!(apply_ews_directory(&mut s, &result).is_err());
    let result = EwsDirectoryResult { url: "https://old.example.org/EWS/Exchange.asmx".into(), ..a_result(account) };
    assert!(apply_ews_directory(&mut s, &result).is_err());
    // Nor one signed in as the user name the account had before.
    let result = EwsDirectoryResult { username: "someone-else".into(), ..a_result(account) };
    assert!(apply_ews_directory(&mut s, &result).is_err());
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.account == account), "nothing taken in");
    assert!(apply_ews_directory(&mut s, &a_result(account)).is_ok());
}

/// A calendar the merge refuses is counted apart from what is only said (#962 review).
#[test]
fn a_calendar_the_merge_refuses_is_counted() {
    let (mut s, account) = session();
    let mut result = a_result(account);
    result.events.push(EventsDownload { account, email: ME.into(), calendar: "no such id".into(), from: 0, to: 10, ..Default::default() });
    let said = apply_ews_directory(&mut s, &result).unwrap();
    assert_eq!(said["refused"], 1);
}

/// The organizer's name on an appointment made there is the owner's own name, else the address
/// (#962 review): not what the folder pane calls the account.
#[test]
fn a_request_carries_the_owner_s_own_name() {
    let (mut s, account) = session();
    let request = ews_directory_request(&s, account, Some(0), Some(2_000), Part::Whole, false).unwrap();
    assert_eq!(request.name, ME);
    let a = s.mailbox.account_mut(account).unwrap();
    a.name = "Work".into();
    a.display_name = "Ada Lovelace".into();
    let request = ews_directory_request(&s, account, Some(0), Some(2_000), Part::Whole, false).unwrap();
    assert_eq!(request.name, "Ada Lovelace");
}

/// Two days of a series changed here: once the first went up, the second is made to the version
/// of the series that change left, not refused for it (#962 review). A version the server says
/// without this account's change is never taken so.
#[test]
fn a_change_waiting_for_a_series_follows_this_account_s_own_change_to_it() {
    let (mut s, account, id, start) = a_series();
    s.run("calendar.delete", &json!({"id": id, "scope": "occurrence", "occurrence": "2026-10-13"})).unwrap();
    s.run("calendar.delete", &json!({"id": id, "scope": "occurrence", "occurrence": "2026-10-14"})).unwrap();
    let ops = ews_directory_request(&s, account, Some(start - DAY), Some(start + 10 * DAY), Part::Whole, false).unwrap().changes.unwrap().ops;
    let done = |series_key: &str| mailcraft_model::remote::EventsUploaded {
        account,
        email: ME.into(),
        outcomes: vec![mailcraft_model::remote::EventOutcome {
            op: ops[0].clone(),
            result: mailcraft_model::remote::EventResult::Done,
            series_key: series_key.into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), uploaded: Some(done("sk-2")), ..Default::default() }).unwrap();
    let left = ews_directory_request(&s, account, Some(start - DAY), Some(start + 10 * DAY), Part::Whole, false).unwrap().changes.unwrap().ops;
    assert_eq!(left.iter().map(|op| op.change_key.as_str()).collect::<Vec<_>>(), ["sk-2"]);
}

/// Three days in one run, the third not done: it follows the last version this run left, through
/// the one between (#962 review).
#[test]
fn a_change_waiting_for_a_series_follows_every_change_this_run_made() {
    let (mut s, account, id, start) = a_series();
    for day in ["2026-10-13", "2026-10-14", "2026-10-15"] {
        s.run("calendar.delete", &json!({"id": id, "scope": "occurrence", "occurrence": day})).unwrap();
    }
    let ops = ews_directory_request(&s, account, Some(start - DAY), Some(start + 10 * DAY), Part::Whole, false).unwrap().changes.unwrap().ops;
    assert_eq!(ops.len(), 3);
    let outcome = |at: usize, result, series_key: &str| mailcraft_model::remote::EventOutcome {
        op: ops[at].clone(),
        result,
        series_key: series_key.into(),
        ..Default::default()
    };
    use mailcraft_model::remote::EventResult::{Done, Failed};
    let uploaded = mailcraft_model::remote::EventsUploaded {
        account,
        email: ME.into(),
        outcomes: vec![outcome(0, Done, "sk-2"), outcome(1, Done, "sk-3"), outcome(2, Failed, "")],
        ..Default::default()
    };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), uploaded: Some(uploaded), ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.event_changes.iter().map(|change| change.change_key.as_str()).collect::<Vec<_>>(), ["sk-3"]);
}

/// An Exchange account with a daily series `series-1` at version `sk-1`: the session, the
/// account, the series' id here and its start.
fn a_series() -> (Session, Id, Id, i64) {
    let (mut s, account) = session();
    let calendars = CalendarsDownload {
        account,
        email: ME.into(),
        complete: true,
        calendars: vec![RemoteCalendar { id: "cal-main".into(), main: true, rights: Rights::Edit, ..Default::default() }],
        ..Default::default()
    };
    let start = 1_791_795_600;
    let series = RemoteEvent {
        id: "series-1".into(),
        change_key: "sk-1".into(),
        uid: "uid-1".into(),
        title: "Stand-up".into(),
        start,
        end: start + 900,
        kind: RemoteEventKind::SeriesMaster,
        recurrence: Some(mailcraft_model::Recurrence { freq: mailcraft_model::Freq::Daily, interval: 1, ..Default::default() }),
        ..Default::default()
    };
    let events = EventsDownload { account, email: ME.into(), from: start - DAY, to: start + 10 * DAY, events: vec![series], ..Default::default() };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), calendars: Some(calendars), events: vec![events], ..Default::default() },
    )
    .unwrap();
    let id = s.mailbox.events.values().find(|e| e.recurrence.is_some()).unwrap().id;
    (s, account, id, start)
}

/// A result that doesn't say which user it signed in as is not taken for one signed in as the
/// account's user name (#962 review): an empty one stands for the address.
#[test]
fn a_result_for_no_user_name_is_not_one_for_the_account_s() {
    let (mut s, account) = session();
    let mut result = a_result(account);
    if let Some(server) = s.mailbox.account_mut(account).unwrap().ews.as_mut() {
        server.username = "DOMAIN\\ada".into();
    }
    assert!(apply_ews_directory(&mut s, &result).is_err());
    result.username = " DOMAIN\\ada ".into();
    assert!(apply_ews_directory(&mut s, &result).is_ok());
}

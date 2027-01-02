// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Exchange server account's calendars and address books as the engine works them out and
//! takes them in, with results made by hand.

use mailcraft_model::Labeled;
use mailcraft_model::Rights;
use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactOutcome, ContactResult, ContactsUploaded, RemoteContactFolder};
use mailcraft_model::remote::{CalendarsDownload, ContactsDownload, EventsDownload, RemoteCalendar, RemoteContact, RemoteEvent, RemoteEventKind};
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

/// The address books ride the same run: a Send/Receive reads them and takes what waits in the
/// queue of contact changes along; the days on screen read calendars alone.
#[test]
fn a_send_receive_carries_the_address_books_and_the_contact_changes() {
    let (mut s, account) = session();
    // The account's main contacts folder, as its server's list says it is.
    let seed = ContactsDownload { account, email: ME.into(), complete: true, ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![seed], ..Default::default() })
        .unwrap();
    let made = s.run("people.new", &json!({"displayName": "Grace", "email": "grace@example.org"})).unwrap();
    let id = made["id"].as_u64().unwrap();
    let request = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    assert!(request.contacts, "a Send/Receive reads the address books too");
    let ops = &request.contact_changes.as_ref().expect("the new contact waits to go").ops;
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].kind, ContactChangeKind::Create);
    assert_eq!(ops[0].contact, id);
    // The days on screen read calendars alone: nothing about the contacts rides with them.
    let calendar = ews_directory_request(&s, account, None, None, Part::Calendar, true).unwrap();
    assert!(!calendar.contacts && calendar.contact_changes.is_none());
    assert!(calendar.read_at > 0, "every list the run reads says when it was read");
    let v = s.run("sync.ewsDirectoryRequest", &json!({"account": account, "calendarOnly": true})).unwrap();
    // (A request that reads no address books says so by leaving `contacts` out.)
    assert!(v.get("contacts").is_none_or(|c| c == &json!(false)), "{v}");
    assert_eq!(v["contactChanges"], json!(null));
}

/// Contacts come down through the directory the way a Microsoft account's do; a list that isn't
/// whole removes nothing, and a whole one without a contact says the server hasn't it.
#[test]
fn contacts_come_down_and_a_whole_list_removes_what_the_server_dropped() {
    let (mut s, account) = session();
    let contact = RemoteContact {
        id: "c-1".into(),
        display_name: "Grace H.".into(),
        emails: vec![Labeled::new("Home", "grace@example.org")],
        ..Default::default()
    };
    let list = ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![contact], ..Default::default() };
    let answer =
        apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![list], ..Default::default() })
            .unwrap();
    assert_eq!(answer["contacts"], json!(1));
    let here = s.mailbox.contacts.values().find(|c| c.origin.id == "c-1").expect("the contact is here");
    assert_eq!(here.emails.first().map(|e| e.value.as_str()), Some("grace@example.org"));
    assert!(s.mailbox.contact_folders.iter().any(|f| f.account == account && f.writable), "the main folder is kept as the server has it");
    // A list that isn't whole removes nothing.
    let partial = ContactsDownload { account, email: ME.into(), complete: false, contacts: Vec::new(), ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![partial], ..Default::default() })
        .unwrap();
    assert!(s.mailbox.contacts.values().any(|c| c.origin.id == "c-1"));
    // The whole list without it: the server doesn't have it.
    let empty = ContactsDownload { account, email: ME.into(), complete: true, contacts: Vec::new(), ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![empty], ..Default::default() })
        .unwrap();
    assert!(!s.mailbox.contacts.values().any(|c| c.origin.id == "c-1"));
}

/// A whole listing of the address books says which the server has: one it no longer lists goes
/// with its contacts, and a change that waited inside stays on this computer, told to the owner.
#[test]
fn a_book_the_server_dropped_goes_and_a_pending_change_stays() {
    let (mut s, account) = session();
    let book = RemoteContactFolder { id: "ab-2".into(), name: "Second".into(), writable: true, ..Default::default() };
    let one = RemoteContact { id: "r-1".into(), display_name: "Grace H.".into(), ..Default::default() };
    let two = RemoteContact { id: "r-2".into(), display_name: "Ada L.".into(), ..Default::default() };
    let list = ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![one, two], folder: Some(book), ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![list], ..Default::default() })
        .unwrap();
    let folder = s.mailbox.contact_folders.iter().find(|f| f.remote == "ab-2").expect("the second book is here").id;
    let pending = s.mailbox.contacts.values().find(|c| c.origin.id == "r-1").unwrap().id;
    s.mailbox.contact_changes.push(ContactChange { account, kind: ContactChangeKind::Change, contact: pending, folder, ..Default::default() });
    // The next whole listing has the main book and no second one.
    let place = mailcraft_model::sync::JmapContactPlace {
        owner: mailcraft_model::contact_sync::FolderOwner::Own,
        state: String::new(),
        books: vec![String::new()],
    };
    let answer = apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contact_listed: vec![place], ..Default::default() },
    )
    .unwrap();
    assert!(!s.mailbox.contact_folders.iter().any(|f| f.remote == "ab-2"), "the book the server dropped is gone");
    assert!(!s.mailbox.contacts.values().any(|c| c.origin.id == "r-2"), "its untouched contact went with it");
    let kept = s.mailbox.contact(pending).expect("the changed one is kept on this computer");
    assert_eq!(kept.folder, 0, "unfiled until the owner puts it somewhere");
    assert!(s.mailbox.contact_changes.is_empty(), "the change itself is worked off with the book");
    assert!(answer["errors"].as_array().is_some_and(|e| !e.is_empty()), "the owner is told of the kept one");
}

/// A contact on its way into a book the server dropped goes back where it came from, and the
/// original's deletion, which waited for it, is not sent.
#[test]
fn a_move_into_a_book_the_server_dropped_goes_back() {
    let (mut s, account) = session();
    let one = RemoteContact { id: "r-1".into(), display_name: "Grace H.".into(), ..Default::default() };
    let main = ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![one], ..Default::default() };
    let book = RemoteContactFolder { id: "ab-2".into(), name: "Second".into(), writable: true, ..Default::default() };
    let second = ContactsDownload { account, email: ME.into(), complete: true, folder: Some(book), ..Default::default() };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![main, second], ..Default::default() },
    )
    .unwrap();
    let to = s.mailbox.contact_folders.iter().find(|f| f.remote == "ab-2").expect("the second book is here").id;
    let original = s.mailbox.contacts.values().find(|c| c.origin.id == "r-1").unwrap().id;
    let home = s.mailbox.contact(original).unwrap().folder;
    s.run("people.moveToFolder", &json!({"ids": [original], "folder": to})).unwrap();
    assert!(s.mailbox.contact_changes.iter().any(|c| c.kind == ContactChangeKind::Delete), "the original waits to go");
    let place = mailcraft_model::sync::JmapContactPlace {
        owner: mailcraft_model::contact_sync::FolderOwner::Own,
        state: String::new(),
        books: vec![String::new()],
    };
    let answer = apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contact_listed: vec![place], ..Default::default() },
    )
    .unwrap();
    let back = s.mailbox.contacts.values().find(|c| c.origin.id == "r-1").expect("the server's copy is kept");
    assert_eq!(back.folder, home);
    assert_eq!(back.moved_from, 0);
    assert!(
        !s.mailbox.contact_changes.iter().any(|c| matches!(c.kind, ContactChangeKind::Delete | ContactChangeKind::Create)),
        "neither the original's deletion nor the create waits any longer"
    );
    assert!(answer["errors"].as_array().is_some_and(|e| !e.is_empty()), "the owner is told");
}

/// What the server said of the contact changes comes back through the directory: a new one gets
/// the server's name, and one whose answer said nothing of a name waits for a whole list rather
/// than going up twice.
#[test]
fn contact_answers_come_back_through_the_directory() {
    let (mut s, account) = session();
    let seed = ContactsDownload { account, email: ME.into(), complete: true, ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![seed], ..Default::default() })
        .unwrap();
    let made = s.run("people.new", &json!({"displayName": "Grace", "email": "grace@example.org"})).unwrap();
    let id = made["id"].as_u64().unwrap();
    let op = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap().contact_changes.unwrap().ops.swap_remove(0);
    let outcome = ContactOutcome { op, result: ContactResult::Done, remote: "r-9".into(), change_key: "k-1".into(), ..Default::default() };
    let uploaded = ContactsUploaded { account, email: ME.into(), outcomes: vec![outcome], ..Default::default() };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts_uploaded: Some(uploaded), ..Default::default() },
    )
    .unwrap();
    assert_eq!(s.mailbox.contact(id).unwrap().origin.id, "r-9");
    assert!(s.mailbox.contact_changes.is_empty(), "the note is worked off");
    // A second new contact: the server said it made it without saying what it calls it.
    let made = s.run("people.new", &json!({"displayName": "Ada"})).unwrap();
    let id = made["id"].as_u64().unwrap();
    let op = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap().contact_changes.unwrap().ops.swap_remove(0);
    let outcome = ContactOutcome { op, result: ContactResult::Done, ..Default::default() };
    let uploaded = ContactsUploaded { account, email: ME.into(), outcomes: vec![outcome], ..Default::default() };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts_uploaded: Some(uploaded), ..Default::default() },
    )
    .unwrap();
    assert!(s.mailbox.contact(id).unwrap().origin.id.is_empty());
    let request = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    assert!(request.contact_changes.is_none(), "the unconfirmed create waits for a whole list: {request:?}");
    // A whole list read after the answer that doesn't show it: it goes up again.
    let list = ContactsDownload { account, email: ME.into(), complete: true, read_at: s.now() + 60, ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![list], ..Default::default() })
        .unwrap();
    let request = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    assert!(request.contact_changes.is_some(), "the create goes up again once a whole read rules it out");
}

/// A new contact whose answer was lost goes up again after a day without a whole read of its
/// book, as a JMAP account's does: a book whose listing leaves out more held contacts than one
/// refresh confirms never reads whole, and the create would else wait for good. Within the day,
/// on a run that read no contacts, and on one that stopped before the server answered about any
/// contact (its book's entry empty and not whole), it keeps waiting (CodeRabbit on #3093).
#[test]
fn an_unconfirmed_create_goes_up_again_after_a_day_without_a_whole_read() {
    let (mut s, account) = session();
    s.clock.now = Some(NOW);
    let seed = ContactsDownload { account, email: ME.into(), complete: true, ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![seed], ..Default::default() })
        .unwrap();
    s.run("people.new", &json!({"displayName": "Ada"})).unwrap();
    let op = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap().contact_changes.unwrap().ops.swap_remove(0);
    // (The server said it made it without saying what it calls it.)
    let outcome = ContactOutcome { op, result: ContactResult::Done, ..Default::default() };
    let uploaded = ContactsUploaded { account, email: ME.into(), outcomes: vec![outcome], ..Default::default() };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts_uploaded: Some(uploaded), ..Default::default() },
    )
    .unwrap();
    // (A read the server answered, though not whole: one contact row came back.)
    let row = RemoteContact { id: "c-row".into(), display_name: "Grace H.".into(), ..Default::default() };
    let not_whole = |s: &Session| EwsDirectoryResult {
        account,
        email: ME.into(),
        url: URL.into(),
        contacts: vec![ContactsDownload {
            account,
            email: ME.into(),
            complete: false,
            contacts: vec![row.clone()],
            read_at: s.now(),
            through: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let waits = |s: &Session| ews_directory_request(s, account, None, None, Part::Whole, false).unwrap().contact_changes.is_none();
    s.clock.now = Some(NOW + DAY - 1);
    let read = not_whole(&s);
    apply_ews_directory(&mut s, &read).unwrap();
    assert!(waits(&s), "within the day the create waits for a whole read");
    s.clock.now = Some(NOW + DAY + 1);
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), ..Default::default() }).unwrap();
    assert!(waits(&s), "a run that read no contacts says nothing of it");
    let stopped = EwsDirectoryResult {
        account,
        email: ME.into(),
        url: URL.into(),
        contacts: vec![ContactsDownload { account, email: ME.into(), complete: false, read_at: s.now(), ..Default::default() }],
        ..Default::default()
    };
    apply_ews_directory(&mut s, &stopped).unwrap();
    assert!(waits(&s), "nor does one that stopped before the server answered about any contact");
    let read = not_whole(&s);
    apply_ews_directory(&mut s, &read).unwrap();
    assert!(!waits(&s), "after a day of reads that never stood whole, it goes up again");
}

/// Only its own book's read lets a new contact whose answer was lost go up again after a day: not
/// one that was stopped after some of its contacts, and not another book's, read through or whole.
/// Else it would be made a second time, unseen in the book it is in already (benandez on #3093).
#[test]
fn an_unconfirmed_create_waits_until_its_own_book_was_read_through() {
    for into_main in [true, false] {
        let (mut s, account) = session();
        s.clock.now = Some(NOW);
        let second = || RemoteContactFolder { id: "ab-2".into(), name: "Second".into(), writable: true, ..Default::default() };
        // (Named as a run names it: the main book by no id.)
        let main = || RemoteContactFolder { name: "Contacts".into(), writable: true, ..Default::default() };
        let list = |folder: Option<RemoteContactFolder>, contacts: &[&str], read_at: i64| ContactsDownload {
            account,
            email: ME.into(),
            contacts: contacts.iter().map(|id| RemoteContact { id: (*id).into(), display_name: (*id).into(), ..Default::default() }).collect(),
            folder,
            read_at,
            ..Default::default()
        };
        let take = |s: &mut Session, contacts: Vec<ContactsDownload>| {
            apply_ews_directory(s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts, ..Default::default() }).unwrap();
        };
        let whole = |folder, at| ContactsDownload { complete: true, through: true, ..list(folder, &[], at) };
        take(&mut s, vec![whole(Some(main()), 0), whole(Some(second()), 0)]);
        let remote = if into_main { "" } else { "ab-2" };
        let to = s.mailbox.contact_folders.iter().find(|f| f.account == account && f.remote == remote).unwrap().id;
        s.run("people.new", &json!({"displayName": "Ada", "folder": to})).unwrap();
        let op = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap().contact_changes.unwrap().ops.swap_remove(0);
        assert_eq!(op.folder.is_empty(), into_main, "it goes into the book asked for");
        let outcome = ContactOutcome { op, result: ContactResult::Done, ..Default::default() };
        let uploaded = ContactsUploaded { account, email: ME.into(), outcomes: vec![outcome], ..Default::default() };
        let sent = EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts_uploaded: Some(uploaded), ..Default::default() };
        apply_ews_directory(&mut s, &sent).unwrap();
        let waits = |s: &Session| ews_directory_request(s, account, None, None, Part::Whole, false).unwrap().contact_changes.is_none();
        let now = NOW + DAY + 1;
        s.clock.now = Some(now);
        let (own, other) = if into_main { (Some(main()), Some(second())) } else { (Some(second()), Some(main())) };
        take(&mut s, vec![list(own.clone(), &["c-1"], now)]);
        assert!(waits(&s), "its book's read was stopped after the first of its contacts");
        take(&mut s, vec![ContactsDownload { through: true, ..list(other.clone(), &["c-2"], now) }]);
        assert!(waits(&s), "only the other book answered");
        take(&mut s, vec![whole(other, now), list(own.clone(), &[], now)]);
        assert!(waits(&s), "the other book is whole, and its own was left out");
        take(&mut s, vec![ContactsDownload { through: true, ..list(own.clone(), &["c-1"], NOW) }]);
        assert!(waits(&s), "its own book was read through, but not after the contact was sent");
        take(&mut s, vec![ContactsDownload { through: true, ..list(own, &["c-1"], now) }]);
        assert!(!waits(&s), "its own book was read through, without it");
    }
}

/// A contacts list for another account is refused whole.
#[test]
fn a_contacts_list_for_another_account_is_refused() {
    let (mut s, account) = session();
    let list = ContactsDownload {
        account: 999,
        email: ME.into(),
        complete: true,
        contacts: vec![RemoteContact { id: "c-1".into(), display_name: "Nobody".into(), ..Default::default() }],
        ..Default::default()
    };
    let result = EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![list], ..Default::default() };
    assert!(apply_ews_directory(&mut s, &result).is_err());
    assert!(s.mailbox.contacts.is_empty());
}

/// An address book the merge refuses is no calendar refused: the calendars are still taken in
/// whole, and their days aren't read again for it (#2416).
#[test]
fn an_address_book_refused_is_no_calendar_refused() {
    let (mut s, account) = session();
    let mut result = a_result(account);
    let folder =
        RemoteContactFolder { id: "book-1".into(), owner: mailcraft_model::contact_sync::FolderOwner::Person(String::new()), ..Default::default() };
    result.contacts.push(ContactsDownload { account, email: ME.into(), folder: Some(folder), complete: true, ..Default::default() });
    let said = apply_ews_directory(&mut s, &result).unwrap();
    assert_eq!((said["refused"].as_u64(), said["calendarsRefused"].as_u64()), (Some(1), Some(0)));
    // And a calendar refused is.
    let mut result = a_result(account);
    result.events.push(EventsDownload { account, email: ME.into(), calendar: "no such id".into(), from: 0, to: 10, ..Default::default() });
    assert_eq!(apply_ews_directory(&mut s, &result).unwrap()["calendarsRefused"], 1);
}

/// The calendars count as taken in only when their list was taken in and no calendar was refused:
/// a list that names no main calendar takes nothing in, nor does a run with no list (#2416 review).
#[test]
fn calendars_are_taken_only_when_their_list_was() {
    let (mut s, account) = session();
    assert_eq!(apply_ews_directory(&mut s, &a_result(account)).unwrap()["calendarsTaken"], true);
    let mut result = a_result(account);
    if let Some(list) = result.calendars.as_mut() {
        list.calendars.iter_mut().for_each(|calendar| calendar.main = false);
    }
    assert_eq!(apply_ews_directory(&mut s, &result).unwrap()["calendarsTaken"], false, "no main calendar: nothing taken");
    let result = EwsDirectoryResult { calendars: None, ..a_result(account) };
    assert_eq!(apply_ews_directory(&mut s, &result).unwrap()["calendarsTaken"], false, "no list read");
    let mut result = a_result(account);
    result.events.push(EventsDownload { account, email: ME.into(), calendar: "no such id".into(), from: 0, to: 10, ..Default::default() });
    assert_eq!(apply_ews_directory(&mut s, &result).unwrap()["calendarsTaken"], false, "a calendar refused");
}

/// A stretch of events read only in part — a row the reader couldn't pair leaves a hole and no
/// error — keeps the calendars from counting as taken, so Send/Receive doesn't mark those days
/// read and the days on screen read them again (CodeRabbit on #3093).
#[test]
fn a_stretch_of_events_read_in_part_leaves_the_calendars_untaken() {
    let (mut s, account) = session();
    let stretch = |complete: bool| EventsDownload { account, email: ME.into(), from: 0, to: 10, complete, ..Default::default() };
    let mut result = a_result(account);
    result.events.push(stretch(true));
    let said = apply_ews_directory(&mut s, &result).unwrap();
    assert_eq!((said["calendarsTaken"].as_bool(), said["calendarsRefused"].as_u64()), (Some(true), Some(0)), "a whole stretch: taken");
    let mut result = a_result(account);
    result.events.push(stretch(false));
    let said = apply_ews_directory(&mut s, &result).unwrap();
    assert_eq!(said["calendarsRefused"], 0, "nothing was refused");
    assert_eq!(said["calendarsTaken"], false, "but a stretch read in part leaves the calendars untaken");
}

/// A calendar the list names but the mailbox has no room for is not taken in: the calendars
/// don't count as taken, so their days are read again (#2416 review).
#[test]
fn a_calendar_left_out_at_the_cap_is_not_taken() {
    let (mut s, account) = session();
    // The account's main calendar is here already; the mailbox then holds as many as it may (200).
    assert_eq!(apply_ews_directory(&mut s, &a_result(account)).unwrap()["calendarsTaken"], true);
    while s.mailbox.calendars.len() < 200 {
        let id = s.mailbox.alloc_id();
        s.mailbox.calendars.push(mailcraft_model::Calendar { id, ..Default::default() });
    }
    let mut result = a_result(account);
    if let Some(list) = result.calendars.as_mut() {
        list.calendars.push(RemoteCalendar { id: "cal-new".into(), rights: Rights::Edit, ..Default::default() });
    }
    assert_eq!(apply_ews_directory(&mut s, &result).unwrap()["calendarsTaken"], false);
    // The same list with nothing to add is taken whole.
    assert_eq!(apply_ews_directory(&mut s, &a_result(account)).unwrap()["calendarsTaken"], true);
}

/// The contacts the mailbox holds travel with the request, by the book they stand in: a
/// continuation of several pages asks about a held contact its listings step over before it lets
/// the merge remove the copy (#1270 review).
#[test]
fn a_request_says_what_the_mailbox_holds_in_each_own_book() {
    let (mut s, account) = session();
    let main_contact = RemoteContact { id: "c-1".into(), display_name: "Grace H.".into(), ..Default::default() };
    let second_contact = RemoteContact { id: "c-2".into(), display_name: "Ada L.".into(), ..Default::default() };
    let book = RemoteContactFolder { id: "ab-2".into(), name: "Second".into(), writable: true, ..Default::default() };
    let main = ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![main_contact], ..Default::default() };
    let second =
        ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![second_contact], folder: Some(book), ..Default::default() };
    apply_ews_directory(
        &mut s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![main, second], ..Default::default() },
    )
    .unwrap();
    // (A contact made here, not told to the server yet: the mailbox has it, but no server id
    // names it — it goes in no book's list.)
    s.run("people.new", &json!({"displayName": "Local", "email": "local@example.org"})).unwrap();
    let request = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    let held = request.contact_held.expect("a contacts read says what the mailbox holds");
    let ids_of = |book: &str| held.iter().find(|b| b.book == book).map(|b| b.ids.clone()).unwrap_or_default();
    assert_eq!(ids_of(""), vec!["c-1".to_owned()], "the main book carries its contacts under the empty name the run reads it by");
    assert_eq!(ids_of("ab-2"), vec!["c-2".to_owned()], "the second book by its server id");
    // (A read of the calendar alone reads no books and sends no list of them either.)
    let calendar = ews_directory_request(&s, account, None, None, Part::Calendar, true).unwrap();
    assert!(calendar.contact_held.is_none(), "no books read, nothing held sent");
}

/// Another owner's main contacts folder is named by the empty id too: it is no book of the
/// account's own, and its contacts must not stand among the own main book's held ids, where the
/// run reads the book by that name (#3093 review).
#[test]
fn a_shared_folder_s_contacts_are_not_held_in_the_own_main_book() {
    use mailcraft_model::contact_sync::{ContactFolder, FolderOwner};
    let (mut s, account) = session();
    let main_contact = RemoteContact { id: "c-1".into(), display_name: "Grace H.".into(), ..Default::default() };
    let main = ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![main_contact], ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![main], ..Default::default() })
        .unwrap();
    let own_main = s.mailbox.contact_folders.iter().find(|f| f.account == account && f.owner.is_own()).map(|f| f.id).expect("the own main book");
    // (A person's shared main folder: the same empty server name, listed first, holding a contact.)
    let shared =
        ContactFolder { id: 996, account, remote: String::new(), owner: FolderOwner::Person("friend@example.org".into()), ..Default::default() };
    s.mailbox.contact_folders.insert(0, shared);
    let mut theirs = (**s.mailbox.contacts.values().next().expect("a contact")).clone();
    theirs.id = 99_001;
    theirs.folder = 996;
    theirs.origin.id = "c-theirs".into();
    s.mailbox.contacts.insert(theirs.id, std::sync::Arc::new(theirs));
    assert!(own_main != 996);
    let request = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    let held = request.contact_held.expect("a contacts read says what the mailbox holds");
    assert_eq!(held.iter().filter(|b| b.book.is_empty()).count(), 1, "one main book is held, the account's own: {held:?}");
    let ids = held.iter().find(|b| b.book.is_empty()).map(|b| b.ids.clone()).unwrap_or_default();
    assert_eq!(ids, vec!["c-1".to_owned()], "the shared folder's contact is not among the own main book's: {ids:?}");
}

/// A contact deleted here stays held in its own book until the server says it is gone: the
/// mailbox no longer holds it, but the queue of changes does, and a continuation that steps
/// over the id could call the book complete around it — the merge would then drop the Delete
/// the server was never told about, and the contact would come back (#1270 review round 36).
#[test]
fn a_pending_delete_stays_held_until_the_server_answers() {
    let (mut s, account) = session();
    let main_contact = RemoteContact { id: "c-1".into(), display_name: "Grace H.".into(), ..Default::default() };
    let main = ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![main_contact], ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![main], ..Default::default() })
        .unwrap();
    let local = s.mailbox.contacts.values().find(|c| c.origin.id == "c-1").map(|c| c.id).expect("the server contact stands in the mailbox");
    s.run("people.delete", &json!({"id": local})).unwrap();
    assert!(s.mailbox.contacts.values().all(|c| c.origin.id != "c-1"), "the copy is gone from the mailbox");
    let request = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    let held = request.contact_held.expect("a contacts read says what the mailbox holds");
    let ids_of = |book: &str| held.iter().find(|b| b.book == book).map(|b| b.ids.clone()).unwrap_or_default();
    assert!(ids_of("").contains(&"c-1".to_owned()), "the Delete the queue still holds stays held: {held:?}");
}

/// The account's own books carry their confirmation cursor the same way the picked public
/// books do: their by-id windows rotate over the same cached contacts on every refresh, and a
/// denied prefix would else spend every refresh while a deletion waiting behind it stays
/// unseen (#1270 review round 40).
#[test]
fn the_own_books_confirmation_cursor_walks_with_its_own_reads() {
    use mailcraft_model::contact_sync::{ContactFolder, FolderOwner};
    let (mut s, account) = session();
    s.mailbox.contact_folders.push(ContactFolder { id: 997, account, remote: String::new(), owner: FolderOwner::Own, ..Default::default() });
    let own = RemoteContact { id: "c-w-1".into(), display_name: "Grace H.".into(), ..Default::default() };
    let list = ContactsDownload {
        account,
        email: ME.into(),
        complete: true,
        contacts: vec![own],
        folder: Some(RemoteContactFolder { id: String::new(), name: "Contacts".into(), owner: FolderOwner::Own, ..Default::default() }),
        confirm_walked: 4,
        ..Default::default()
    };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![list], ..Default::default() })
        .unwrap();
    let cursor_of = |s: &Session| -> u64 {
        s.mailbox.contact_folders.iter().find(|f| f.remote.is_empty() && f.owner == FolderOwner::Own).map(|f| f.confirm_cursor).unwrap_or(u64::MAX)
    };
    assert_eq!(cursor_of(&s), 4, "the own book's head stands where its confirmations stopped working");
    let request = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    let cursor = request.contact_held.as_ref().and_then(|held| held.iter().find(|b| b.book.is_empty())).map(|b| b.cursor);
    assert_eq!(cursor, Some(4), "and the next request carries it");
}

/// A book's confirmation cursor steps from where the read began, once: the same result taken in
/// a second time — a host that retries an apply already taken — steps it no further, nor does a
/// read that began before another read of the book moved the head on. A step taken twice would
/// start the next window past ids nobody asked about (CodeRabbit on #3093).
#[test]
fn the_confirmation_cursor_steps_once_from_where_the_read_began() {
    use mailcraft_model::contact_sync::{ContactFolder, FolderOwner};
    let (mut s, account) = session();
    s.mailbox.contact_folders.push(ContactFolder { id: 997, account, remote: String::new(), owner: FolderOwner::Own, ..Default::default() });
    let read = |from: u64, walked: u32| EwsDirectoryResult {
        account,
        email: ME.into(),
        url: URL.into(),
        contacts: vec![ContactsDownload {
            account,
            email: ME.into(),
            complete: false,
            folder: Some(RemoteContactFolder { id: String::new(), name: "Contacts".into(), owner: FolderOwner::Own, ..Default::default() }),
            confirm_walked: walked,
            confirm_from: from,
            ..Default::default()
        }],
        ..Default::default()
    };
    let cursor_of = |s: &Session| -> u64 {
        s.mailbox.contact_folders.iter().find(|f| f.remote.is_empty() && f.owner == FolderOwner::Own).map(|f| f.confirm_cursor).unwrap_or(u64::MAX)
    };
    let first = read(0, 4);
    apply_ews_directory(&mut s, &first).unwrap();
    assert_eq!(cursor_of(&s), 4, "the read steps the head by what it walked");
    apply_ews_directory(&mut s, &first).unwrap();
    assert_eq!(cursor_of(&s), 4, "the same result again steps it no further");
    apply_ews_directory(&mut s, &read(0, 3)).unwrap();
    assert_eq!(cursor_of(&s), 4, "a read that began before the head moved on leaves it where it is");
    apply_ews_directory(&mut s, &read(4, 3)).unwrap();
    assert_eq!(cursor_of(&s), 7, "a read that began where the head stands steps it on");
}

/// An Exchange server account with a new contact, whose create goes up (at [`NOW`]) and is
/// answered with `remote`: the contact, and what was sent.
fn made_there(params: Value, remote: &str) -> (Session, Id, Id, RemoteContact) {
    let mut s = Session::at(mailcraft_model::Mailbox::default(), NOW, 0);
    let added = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    listed(&mut s, account, NOW, Vec::new());
    let id = s.run("people.new", &params).unwrap()["id"].as_u64().unwrap();
    let sent = answered(&mut s, account, remote);
    (s, account, id, sent)
}

/// What waits to go up is answered as made, under the id `remote`: what was sent.
fn answered(s: &mut Session, account: Id, remote: &str) -> RemoteContact {
    let op = ews_directory_request(s, account, None, None, Part::Whole, false).unwrap().contact_changes.expect("it waits to go").ops.remove(0);
    let sent = op.values.clone();
    let outcome = ContactOutcome { op, result: ContactResult::Done, remote: remote.into(), change_key: "k-1".into(), ..Default::default() };
    let uploaded = ContactsUploaded { account, email: ME.into(), outcomes: vec![outcome], ..Default::default() };
    apply_ews_directory(
        s,
        &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts_uploaded: Some(uploaded), ..Default::default() },
    )
    .unwrap();
    sent
}

/// The whole list of the account's main contacts folder, read at `read_at`, is taken in: what is said.
fn listed(s: &mut Session, account: Id, read_at: i64, contacts: Vec<RemoteContact>) -> Vec<Value> {
    let list = ContactsDownload { account, email: ME.into(), complete: true, contacts, read_at, delta: "at-1".into(), ..Default::default() };
    let said = apply_ews_directory(s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![list], ..Default::default() });
    said.unwrap()["errors"].as_array().unwrap().clone()
}

/// The server says it made a new contact, and no list of the folder ever has it (#2747): it was
/// taken for one deleted there, and went from here with nothing said. It is kept on this
/// computer, and the owner told. A list read before the answer says nothing about it, and has the
/// folder read again.
#[test]
fn a_contact_the_server_said_it_made_and_never_lists_is_kept_here_and_said() {
    let (mut s, account, id, _) = made_there(json!({"first": "Grace", "last": "Hopper"}), "c-1");
    assert_eq!(listed(&mut s, account, NOW, Vec::new()), Vec::<Value>::new());
    assert_eq!(s.mailbox.contact(id).map(|c| c.origin.id.as_str()), Some("c-1"), "that list was read before the answer");
    s.clock.now = Some(NOW + 60);
    let next = ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap();
    assert!(next.contact_states.is_empty(), "the folder is read again, though nothing in it changed: {:?}", next.contact_states);

    let said = listed(&mut s, account, NOW + 60, Vec::new());
    let kept = s.mailbox.contact(id).expect("the contact is not lost");
    assert_eq!((kept.folder, kept.origin.id.as_str(), kept.name()), (0, "", "Grace Hopper".to_string()));
    assert!(said.len() == 1 && said[0].as_str().unwrap().contains("Grace Hopper"), "the owner is told: {said:?}");
    // And that is that: neither said nor sent again.
    assert_eq!(listed(&mut s, account, NOW + 120, Vec::new()), Vec::<Value>::new());
    assert!(ews_directory_request(&s, account, None, None, Part::Whole, false).unwrap().contact_changes.is_none());
}

/// Once a list had it, a list without it says it was deleted there: it goes from here too.
#[test]
fn a_contact_the_server_listed_once_goes_when_it_is_deleted_there() {
    let (mut s, account, id, sent) = made_there(json!({"first": "Grace", "last": "Hopper"}), "c-1");
    let theirs = RemoteContact { id: "c-1".into(), change_key: "k-1".into(), ..sent };
    listed(&mut s, account, NOW + 60, vec![theirs]);
    assert_eq!(s.mailbox.contacts.len(), 1, "it is not there twice");
    assert_eq!(listed(&mut s, account, NOW + 120, Vec::new()), Vec::<Value>::new());
    assert!(s.mailbox.contact(id).is_none());
}

/// Undoing a step from before a list had the contact doesn't make it one no list has had: deleted
/// on the server after that, it goes from here.
#[test]
fn an_undo_leaves_a_contact_the_server_has_listed_since_listed() {
    let (mut s, account, id, sent) = made_there(json!({"first": "Grace", "last": "Hopper"}), "c-1");
    s.run("people.favorite", &json!({"id": id})).unwrap();
    let theirs = RemoteContact { id: "c-1".into(), change_key: "k-1".into(), ..sent };
    listed(&mut s, account, NOW + 60, vec![theirs]);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.contact(id).map(|c| (c.favorite, c.unlisted)), Some((false, 0)));
    assert_eq!(listed(&mut s, account, NOW + 120, Vec::new()), Vec::<Value>::new());
    assert!(s.mailbox.contact(id).is_none());
}

/// A contact moved on before a list had it is another folder's to list.
#[test]
fn a_contact_moved_before_it_was_listed_is_not_waited_for_where_it_went() {
    let (mut s, _, id, _) = made_there(json!({"first": "Grace", "last": "Hopper"}), "c-1");
    assert_ne!(s.mailbox.contact(id).unwrap().unlisted, 0);
    s.run("people.moveToFolder", &json!({"ids": [id], "folder": 0})).unwrap();
    assert!(s.mailbox.contacts.values().all(|c| c.unlisted == 0) && s.mailbox.contacts.len() == 1);
}

/// The server's folder with a contact it only just said it made is gone: the contact stays.
#[test]
fn a_contact_made_in_a_folder_that_goes_before_it_was_listed_is_kept_here() {
    let (mut s, account) = session();
    let book = RemoteContactFolder { id: "ab-2".into(), name: "Suppliers".into(), writable: true, ..Default::default() };
    let list = ContactsDownload { account, email: ME.into(), complete: true, folder: Some(book), ..Default::default() };
    apply_ews_directory(&mut s, &EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contacts: vec![list], ..Default::default() })
        .unwrap();
    let folder = s.mailbox.contact_folders.iter().find(|f| f.remote == "ab-2").unwrap().id;
    let id = s.run("people.new", &json!({"displayName": "Grace", "folder": folder})).unwrap()["id"].as_u64().unwrap();
    answered(&mut s, account, "c-1");
    let place = mailcraft_model::sync::JmapContactPlace {
        owner: mailcraft_model::contact_sync::FolderOwner::Own,
        state: String::new(),
        books: vec![String::new()],
    };
    let gone = EwsDirectoryResult { account, email: ME.into(), url: URL.into(), contact_listed: vec![place], ..Default::default() };
    let said = apply_ews_directory(&mut s, &gone).unwrap();
    assert_eq!(s.mailbox.contact(id).map(|c| c.folder), Some(0));
    assert_eq!(said["errors"].as_array().unwrap().len(), 1, "{said}");
}

/// The answer to a create names somebody else's contact: linked to that, the new one went from
/// here, as there twice. It waits to be found in a list instead.
#[test]
fn an_answer_that_names_another_contact_loses_neither() {
    let (mut s, account, ada, sent) = made_there(json!({"displayName": "Ada"}), "c-1");
    let ada_there = RemoteContact { id: "c-1".into(), change_key: "k-1".into(), ..sent };
    listed(&mut s, account, NOW + 60, vec![ada_there.clone()]);
    let grace = s.run("people.new", &json!({"displayName": "Grace"})).unwrap()["id"].as_u64().unwrap();
    let sent = answered(&mut s, account, "c-1");
    assert_eq!(s.run("people.get", &json!({"id": grace})).unwrap()["notSent"], true);
    let grace_there = RemoteContact { id: "c-2".into(), change_key: "k-2".into(), ..sent };
    listed(&mut s, account, NOW + 120, vec![ada_there, grace_there]);
    let ids = |id: Id| s.mailbox.contact(id).map(|c| c.origin.id.clone());
    assert_eq!((ids(ada), ids(grace), s.mailbox.contacts.len()), (Some("c-1".into()), Some("c-2".into()), 2));
}

/// A new contact's name parts make its full name on the server (#2747), and that comes back as a
/// name of its own: it isn't taken for one the owner gave it, or a corrected last name would
/// change nothing that is shown.
#[test]
fn the_full_name_made_of_the_parts_is_not_taken_for_a_name_the_owner_gave() {
    let (mut s, account, id, sent) = made_there(json!({"first": "Grace", "last": "Hoper"}), "c-1");
    let theirs = RemoteContact { id: "c-1".into(), change_key: "k-1".into(), display_name: "Grace Hoper".into(), ..sent };
    listed(&mut s, account, NOW + 60, vec![theirs.clone()]);
    assert_eq!(s.mailbox.contact(id).unwrap().display_name, "");
    s.run("people.edit", &json!({"id": id, "last": "Hopper"})).unwrap();
    assert_eq!(s.mailbox.contact(id).unwrap().name(), "Grace Hopper");
    // One the owner gave there is taken.
    let named = RemoteContact { display_name: "Amazing Grace".into(), ..theirs };
    listed(&mut s, account, NOW + 120, vec![named]);
    assert_eq!(s.mailbox.contact(id).unwrap().display_name, "Amazing Grace");
}

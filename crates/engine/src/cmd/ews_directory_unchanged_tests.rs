// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: where an Exchange server account's calendars and address books were read up to goes
//! with its next request, a calendar or a folder the server found unchanged changes nothing
//! here, and where a calendar is at is kept from a run that went through, for this opening of the
//! mailbox alone.

use mailcraft_model::Rights;
use mailcraft_model::contact_sync::RemoteContactFolder;
use mailcraft_model::remote::{CalendarsDownload, ContactsDownload, EventsDownload, RemoteCalendar, RemoteContact, RemoteEvent, RemoteEventKind};
use mailcraft_model::sync::{EwsCalendarState, EwsFolderState};
use serde_json::json;

use super::*;

const ME: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

/// When everything here is read, unless a test moves the clock.
const NOW: i64 = 1_000_000;

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let added = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    (s, added["id"].as_u64().unwrap())
}

fn state(state: &str, from: i64, to: i64) -> EwsCalendarState {
    EwsCalendarState { calendar: String::new(), state: state.into(), from, to }
}

/// A run's result: the main calendar with one event (or found unchanged), and the main address
/// book with one contact (or found unchanged, asked from `at`), each read up to `at`.
fn result(account: Id, unchanged: bool, at: &str, from: i64, to: i64) -> EwsDirectoryResult {
    let calendars = CalendarsDownload {
        account,
        email: ME.into(),
        complete: true,
        calendars: vec![RemoteCalendar { id: "AAMkCalendar".into(), main: true, rights: Rights::Edit, ..Default::default() }],
        ..Default::default()
    };
    let event = RemoteEvent {
        id: "event-1".into(),
        title: "Budget review".into(),
        start: from + 100,
        end: from + 700,
        kind: RemoteEventKind::Single,
        ..Default::default()
    };
    let events = EventsDownload {
        account,
        email: ME.into(),
        from,
        to,
        complete: true,
        unchanged,
        events: if unchanged { Vec::new() } else { vec![event] },
        ..Default::default()
    };
    let book = RemoteContactFolder { name: "Contacts".into(), writable: true, ..Default::default() };
    let contact = RemoteContact { id: "contact-1".into(), display_name: "Kit Lee".into(), ..Default::default() };
    let contacts = ContactsDownload {
        account,
        email: ME.into(),
        complete: !unchanged,
        contacts: if unchanged { Vec::new() } else { vec![contact] },
        folder: Some(book),
        delta: at.into(),
        read_at: NOW,
        ..Default::default()
    };
    EwsDirectoryResult {
        account,
        email: ME.into(),
        calendars: Some(calendars),
        events: vec![events],
        contacts: vec![contacts],
        calendar_states: vec![state(at, from, to)],
        // (Asked from where it is read up to now, unless a test says otherwise.)
        calendars_unchanged_since: if unchanged { vec![state(at, from, to)] } else { Vec::new() },
        contacts_unchanged_since: if unchanged { vec![EwsFolderState { folder: String::new(), state: at.into() }] } else { Vec::new() },
        ..Default::default()
    }
}

#[test]
fn what_was_found_unchanged_changes_nothing_and_where_it_is_at_goes_with_the_next_request() {
    let (mut s, account) = session();
    let first = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(first.calendar_states.is_empty() && first.contact_states.is_empty(), "nothing read yet");
    let applied = apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    assert_eq!(applied["calendarsTaken"], true);
    let (events, contacts) = (s.mailbox.events.len(), s.mailbox.contacts.len());
    assert_eq!((events, contacts), (1, 1));
    let next = ews_directory_request(&s, account, Some(1_600), Some(9_600), Part::Whole, false).unwrap();
    assert_eq!(next.calendar_states, vec![state("S1", 1_000, 9_000)]);
    assert_eq!(next.contact_states.iter().map(|c| (c.folder.as_str(), c.state.as_str())).collect::<Vec<_>>(), [("", "S1")]);
    // Found unchanged: the event and the contact stay, as they are. (Asked from where it is kept.)
    let before = (s.mailbox.events.clone(), s.mailbox.contacts.clone());
    let mut answer = result(account, true, "S1", 1_600, 9_600);
    answer.calendars_unchanged_since = vec![state("S1", 1_000, 9_000)];
    let applied = apply_ews_directory(&mut s, &answer).unwrap();
    assert_eq!(applied["calendarsTaken"], true, "the stretch counts as read");
    assert_eq!((s.mailbox.events.clone(), s.mailbox.contacts.clone()), before);
}

#[test]
fn a_read_of_less_of_the_calendar_doesnt_take_the_place_of_one_of_more() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    // The days on screen, read later: where it is at then is not kept in place of the wider read.
    apply_ews_directory(&mut s, &result(account, false, "S2", 4_000, 5_000)).unwrap();
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(next.calendar_states, vec![state("S1", 1_000, 9_000)]);
    // Nor one that ends where it does but starts later.
    apply_ews_directory(&mut s, &result(account, false, "S2", 4_000, 9_000)).unwrap();
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(next.calendar_states, vec![state("S1", 1_000, 9_000)]);
    // A whole read again, later: it is.
    apply_ews_directory(&mut s, &result(account, false, "S3", 1_500, 9_500)).unwrap();
    let next = ews_directory_request(&s, account, Some(1_500), Some(9_500), Part::Whole, false).unwrap();
    assert_eq!(next.calendar_states, vec![state("S3", 1_500, 9_500)]);
}

#[test]
fn a_run_that_didnt_go_through_or_another_opening_keeps_nothing() {
    let (mut s, account) = session();
    let mut failed = result(account, false, "S1", 1_000, 9_000);
    failed.errors.push("Couldn't read a calendar from the server".into());
    apply_ews_directory(&mut s, &failed).unwrap();
    assert!(ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap().calendar_states.is_empty());
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    // Another opening of the mailbox: its days may be other days.
    s.ews_calendar_states.get_mut(&account).unwrap().0 = (s.openings().wrapping_add(1), s.restored());
    assert!(ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap().calendar_states.is_empty());
}

/// A change sent that a download hasn't shown yet is looked for in the next downloads: while one
/// waits, the account's calendars are read, not found unchanged (#3027 review).
#[test]
fn a_change_still_looked_for_has_the_calendars_read() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    s.mailbox.event_checks.push(mailcraft_model::remote::EventCheck { account, made: s.now(), ..Default::default() });
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(next.calendar_states.is_empty());
    assert!(!next.contact_states.is_empty(), "the address book isn't the calendar's business");
    // Once it is settled: found unchanged again.
    s.mailbox.event_checks.clear();
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(next.calendar_states, vec![state("S1", 1_000, 9_000)]);
}

/// A new contact the server said it made without naming it is settled only by a whole read of
/// its folder made after that: the folder is read whole, not found unchanged (#3027 review).
#[test]
fn a_new_contact_the_server_didnt_name_has_its_folder_read_whole() {
    use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind};
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    let folder = s.mailbox.contact_folders.iter().find(|f| f.account == account && !f.delta.is_empty()).map(|f| f.id).unwrap();
    s.mailbox.contact_changes.push(ContactChange {
        account,
        folder,
        kind: ContactChangeKind::Create,
        unconfirmed: 5,
        sent: true,
        ..Default::default()
    });
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(next.contact_states.is_empty());
    assert!(!next.calendar_states.is_empty(), "the calendar isn't the address book's business");
    // Sent, and its answer lost: the same.
    s.mailbox.contact_changes[0].unconfirmed = 0;
    assert!(ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap().contact_states.is_empty());
    // Not sent yet: nothing to settle.
    s.mailbox.contact_changes[0].sent = false;
    assert!(!ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap().contact_states.is_empty());
}

/// A Send/Receive's stretch is the same all day, so that a calendar read in it stands for the
/// next run's; it moves on a day at a time (#3027 review).
#[test]
fn a_send_receive_reads_the_same_stretch_all_day() {
    const DAY: i64 = 86_400;
    let (mut s, _) = session();
    // (The days on screen are well inside the stretch: it is the wide one alone.)
    let morning = mailcraft_time::DateTime::at_midnight(s.view.date).to_timestamp(0) + 3_600;
    s.clock.now = Some(morning);
    let stretch = send_receive_stretch(&s);
    assert!(stretch.0 <= morning - 31 * DAY && stretch.1 >= morning + 366 * DAY);
    s.clock.now = Some(morning + 20 * 3_600);
    assert_eq!(send_receive_stretch(&s), stretch);
    s.clock.now = Some(morning + DAY);
    let next = send_receive_stretch(&s);
    assert_eq!(next, (stretch.0 + DAY, stretch.1 + DAY));
}

/// Forgetting what was downloaded of the account forgets where its calendars were read up to as
/// well: the next run reads them again, rather than be told nothing changed and bring nothing
/// back (#3027 review).
#[test]
fn forgetting_the_downloaded_calendars_has_them_read_again() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    assert!(!ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap().calendar_states.is_empty());
    s.run("sync.forgetRemote", &json!({"account": account})).unwrap();
    assert!(s.mailbox.events.is_empty());
    assert!(ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap().calendar_states.is_empty());
}

/// A run asked for before the downloaded calendars and contacts were forgotten, and answered
/// after: what it says is unchanged stood on what was read before, which is gone. It is not taken
/// in, the days don't count as read, and the next run reads the calendar and the address book
/// whole (#3027 review).
#[test]
fn what_was_found_unchanged_before_a_forget_is_not_taken_in_after_it() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    let asked = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(!asked.calendar_states.is_empty() && !asked.contact_states.is_empty());
    s.run("sync.forgetRemote", &json!({"account": account})).unwrap();
    let applied = apply_ews_directory(&mut s, &result(account, true, "S2", 1_000, 9_000)).unwrap();
    assert_eq!(applied["calendarsTaken"], false, "the days don't count as read");
    assert!(s.mailbox.contact_folders.iter().all(|f| f.account != account || f.delta.is_empty()), "no folder keeps where it was at");
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(next.calendar_states.is_empty() && next.contact_states.is_empty());
    // Read whole by that run: all of it is back.
    apply_ews_directory(&mut s, &result(account, false, "S3", 1_000, 9_000)).unwrap();
    assert_eq!((s.mailbox.events.len(), s.mailbox.contacts.len()), (1, 1));
    // And from then on, found unchanged changes nothing again.
    let before = (s.mailbox.events.clone(), s.mailbox.contacts.clone());
    let applied = apply_ews_directory(&mut s, &result(account, true, "S3", 1_000, 9_000)).unwrap();
    assert_eq!(applied["calendarsTaken"], true);
    assert_eq!((s.mailbox.events.clone(), s.mailbox.contacts.clone()), before);
}

/// The calendar `id` (not the main one) with one event, `title`, read whole up to `at`; or found
/// unchanged.
fn other_calendar(account: Id, id: &str, title: &str, unchanged: bool, at: &str) -> EwsDirectoryResult {
    let mut r = result(account, unchanged, at, 1_000, 9_000);
    if let Some(list) = r.calendars.as_mut() {
        list.calendars.push(RemoteCalendar { id: id.into(), name: "Team".into(), rights: Rights::Edit, ..Default::default() });
    }
    let event =
        RemoteEvent { id: format!("{id}-1"), title: title.into(), start: 1_100, end: 1_700, kind: RemoteEventKind::Single, ..Default::default() };
    let events = EventsDownload {
        account,
        email: ME.into(),
        calendar: id.into(),
        from: 1_000,
        to: 9_000,
        complete: true,
        unchanged,
        events: if unchanged { Vec::new() } else { vec![event] },
        ..Default::default()
    };
    r.events.push(events);
    r.calendar_states.push(EwsCalendarState { calendar: id.into(), ..state(at, 1_000, 9_000) });
    if unchanged {
        r.calendars_unchanged_since.push(EwsCalendarState { calendar: id.into(), ..state(at, 1_000, 9_000) });
    }
    r
}

/// An undo or a redo puts back a mailbox as it was: where its calendars were read up to stands for
/// nothing in it (it may lack a calendar, and with it the calendar's events). A run asked for
/// before it and answered after: what it found unchanged in the calendars stood on what was read
/// into the mailbox it replaced, and is not taken in; the next run reads them whole. The contacts
/// folders, and the contacts their servers have, stay as they are now through an undo, so what the
/// run found of those still stands (#3027 review).
#[test]
fn what_was_found_unchanged_before_an_undo_or_a_redo_is_not_taken_in_after_it() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    // Something the owner does: the step back is to a mailbox without the Team calendar.
    s.run("folder.new", &json!({"name": "Projects"})).unwrap();
    let mut read = other_calendar(account, "AAMkTeam", "Sprint review", false, "S2");
    read.contacts[0].contacts.push(RemoteContact { id: "contact-2".into(), display_name: "Ivo Hart".into(), ..Default::default() });
    apply_ews_directory(&mut s, &read).unwrap();
    assert!(s.mailbox.events.values().any(|e| e.title == "Sprint review"));
    let asked = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(asked.calendar_states.iter().any(|c| c.calendar == "AAMkTeam"));
    assert_eq!(asked.contact_states.iter().map(|c| c.state.as_str()).collect::<Vec<_>>(), ["S2"]);

    s.run("edit.undo", &json!({})).unwrap();
    assert!(!s.mailbox.events.values().any(|e| e.title == "Sprint review"), "the Team calendar went with the undo");
    let folder = |s: &Session| s.mailbox.contact_folders.iter().find(|f| f.account == account).map(|f| f.delta.clone());
    assert_eq!(folder(&s).as_deref(), Some("S2"), "the address book stays as it is now");
    assert_eq!(s.mailbox.contacts.len(), 2, "and so do its contacts");
    // The run's answer: nothing changed since.
    let applied = apply_ews_directory(&mut s, &other_calendar(account, "AAMkTeam", "Sprint review", true, "S2")).unwrap();
    assert_eq!(applied["calendarsTaken"], false, "the days don't count as read");
    assert_eq!((folder(&s).as_deref(), s.mailbox.contacts.len()), (Some("S2"), 2), "the address book's answer stands");
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(next.calendar_states.is_empty(), "the calendars are read whole");
    // Read whole by that run: the Team calendar's event is back.
    apply_ews_directory(&mut s, &other_calendar(account, "AAMkTeam", "Sprint review", false, "S3")).unwrap();
    assert!(s.mailbox.events.values().any(|e| e.title == "Sprint review"));

    // A redo the same.
    let asked = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(!asked.calendar_states.is_empty());
    s.run("edit.redo", &json!({})).unwrap();
    let applied = apply_ews_directory(&mut s, &other_calendar(account, "AAMkTeam", "Sprint review", true, "S3")).unwrap();
    assert_eq!(applied["calendarsTaken"], false);
    assert!(ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap().calendar_states.is_empty());
}

/// A contacts folder found unchanged since a position it isn't at any more (another read moved it
/// on, or it was made again since): what the server said stood on another read, and is not taken
/// in. The folder stays where it is, and is asked from there next time (#3027 review).
#[test]
fn a_folder_found_unchanged_since_another_position_than_its_own_is_not_taken_in() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S2", 1_000, 9_000)).unwrap();
    let mut answer = result(account, true, "S3", 1_000, 9_000);
    // (The calendar asked from where it is kept: it is the address book this is about.)
    answer.calendars_unchanged_since = vec![state("S2", 1_000, 9_000)];
    answer.contacts_unchanged_since = vec![EwsFolderState { folder: String::new(), state: "S1".into() }];
    let applied = apply_ews_directory(&mut s, &answer).unwrap();
    assert_eq!(applied["refused"], 1);
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(next.contact_states.iter().map(|c| c.state.as_str()).collect::<Vec<_>>(), ["S2"]);
    // Asked from where it is: taken in. (The calendar, taken in above, is asked from where that
    // left it, as the next run is.)
    answer.contacts_unchanged_since[0].state = "S2".into();
    answer.calendars_unchanged_since = next.calendar_states.clone();
    assert_eq!(apply_ews_directory(&mut s, &answer).unwrap()["refused"], 0);
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(next.contact_states.iter().map(|c| c.state.as_str()).collect::<Vec<_>>(), ["S3"]);
    assert_eq!(s.mailbox.contacts.len(), 1);
}

/// A run asked for before an undo, and answered after a whole read of fewer days made since the
/// undo: what it found unchanged stood on where the calendar was read up to before the undo, not
/// on what is kept now. It is not taken in, and where the calendar is read up to stays the later
/// read's, so the next run reads the days the undo took away (#3027 review).
#[test]
fn a_calendar_found_unchanged_since_a_state_that_isnt_kept_now_is_not_taken_in() {
    let (mut s, account) = session();
    // Something the owner does: the step back is to a mailbox without what the read brought.
    s.run("folder.new", &json!({"name": "Projects"})).unwrap();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    assert_eq!(s.mailbox.events.len(), 1);
    let asked = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(asked.calendar_states, vec![state("S1", 1_000, 9_000)]);
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.events.is_empty(), "the event went with the undo");
    // A whole read of fewer days, since the undo.
    apply_ews_directory(&mut s, &result(account, false, "S2", 4_000, 5_000)).unwrap();
    let kept = ews_directory_request(&s, account, Some(4_000), Some(5_000), Part::Whole, false).unwrap();
    assert_eq!(kept.calendar_states, vec![state("S2", 4_000, 5_000)]);
    // The answer to the run asked for before the undo: nothing changed since S1.
    let applied = apply_ews_directory(&mut s, &result(account, true, "S1", 1_000, 9_000)).unwrap();
    assert_eq!(applied["calendarsTaken"], false, "the days don't count as read");
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(next.calendar_states, vec![state("S2", 4_000, 5_000)], "the later read's stays: the wider stretch is read whole");
}

/// A calendar a whole list no longer has (moved to Deleted Items on the server, say) goes here
/// with its events, and where it was read up to goes with it: listed again later under the same
/// id, it is read whole, and its events come back. Before, the next request still carried where
/// it was read up to, the server said nothing changed since, and it came back empty (#3027
/// review).
#[test]
fn a_calendar_the_list_no_longer_has_is_read_whole_when_it_comes_back() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &other_calendar(account, "AAMkTeam", "Sprint review", false, "S2")).unwrap();
    assert!(s.mailbox.events.values().any(|e| e.title == "Sprint review"));
    // A whole list without it: the calendar and its event go.
    apply_ews_directory(&mut s, &result(account, false, "S3", 1_000, 9_000)).unwrap();
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.id == "AAMkTeam"));
    assert!(!s.mailbox.events.values().any(|e| e.title == "Sprint review"), "its event went with it");
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert_eq!(next.calendar_states.iter().map(|c| c.calendar.as_str()).collect::<Vec<_>>(), [""], "where it was read up to went with it");
    // Listed again, and found unchanged since where it was read up to before it went: not taken in.
    let mut answer = other_calendar(account, "AAMkTeam", "Sprint review", true, "S2");
    answer.calendar_states[0] = state("S3", 1_000, 9_000);
    answer.calendars_unchanged_since[0] = state("S3", 1_000, 9_000);
    let applied = apply_ews_directory(&mut s, &answer).unwrap();
    assert_eq!(applied["calendarsTaken"], false, "its days don't count as read");
    let next = ews_directory_request(&s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap();
    assert!(!next.calendar_states.iter().any(|c| c.calendar == "AAMkTeam"), "it is read whole");
    // Read whole: its event is back.
    apply_ews_directory(&mut s, &other_calendar(account, "AAMkTeam", "Sprint review", false, "S4")).unwrap();
    assert!(s.mailbox.events.values().any(|e| e.title == "Sprint review"));
}

/// The event of [`result`] as another device changed it: a newer version, under another title.
const MOVED: &str = "Budget review, moved";

/// What a server whose folders are at `at` answers `asked` with, `contacts` in the address book:
/// what was asked from there hasn't changed; the rest is read whole, the event as another device
/// changed it.
fn answer(asked: &EwsDirectoryRequest, at: &str, contacts: Vec<RemoteContact>) -> EwsDirectoryResult {
    let (from, to) = (asked.from, asked.to);
    let kept = asked.calendar_states.iter().find(|c| c.calendar.is_empty() && c.state == at);
    let mut r = result(asked.account, kept.is_some(), at, from, to);
    r.calendars_unchanged_since = kept.cloned().into_iter().collect();
    for event in r.events.iter_mut().flat_map(|d| d.events.iter_mut()) {
        (event.title, event.change_key) = (MOVED.into(), "CK2".into());
    }
    let same = asked.contact_states.iter().find(|c| c.state == at);
    r.contacts[0].complete = same.is_none();
    r.contacts[0].contacts = if same.is_some() { Vec::new() } else { contacts };
    r.contacts_unchanged_since = same.cloned().into_iter().collect();
    r
}

/// The next whole request, for the same days each time.
fn asks(s: &Session, account: Id) -> EwsDirectoryRequest {
    ews_directory_request(s, account, Some(1_000), Some(9_000), Part::Whole, false).unwrap()
}

/// `r`, saying the changes `asked` took up came to `outcome`.
fn told(mut r: EwsDirectoryResult, asked: &EwsDirectoryRequest, outcome: mailcraft_model::remote::EventResult) -> EwsDirectoryResult {
    use mailcraft_model::remote::{EventOutcome, EventsUploaded};
    let ops = asked.changes.as_ref().expect("the edit goes up").ops.clone();
    assert_eq!(ops.len(), 1);
    let outcomes = ops.into_iter().map(|op| EventOutcome { op, result: outcome, ..Default::default() }).collect();
    r.uploaded = Some(EventsUploaded { account: r.account, email: ME.into(), outcomes, ..Default::default() });
    r
}

/// A mailbox read up to `S1`, and the event's id.
fn read_once() -> (Session, Id, Id) {
    let (mut s, account) = session();
    s.clock.now = Some(1_000_000);
    let mut first = result(account, false, "S1", 1_000, 9_000);
    first.events[0].events[0].change_key = "CK1".into();
    first.contacts[0].contacts[0].change_key = "CK1".into();
    apply_ews_directory(&mut s, &first).unwrap();
    let event = s.mailbox.events.keys().copied().next().unwrap();
    (s, account, event)
}

fn title(s: &Session, event: Id) -> String {
    s.mailbox.event(event).unwrap().title.clone()
}

/// An appointment changed here and on another device: while the change here waits, a read passes
/// over the newer version. Where the calendar is read up to stays where it was, so that once the
/// server refuses the change, the newer version arrives (#3027 review).
#[test]
fn a_newer_version_passed_over_while_an_edit_waits_arrives_once_the_edit_is_refused() {
    use mailcraft_model::remote::EventResult;
    let (mut s, account, event) = read_once();
    s.run("calendar.edit", &json!({"id": event, "title": "Budget and forecast"})).unwrap();
    // The upload gets a passing error, and the calendar is read all the same.
    let asked = asks(&s, account);
    apply_ews_directory(&mut s, &told(answer(&asked, "S2", Vec::new()), &asked, EventResult::Failed)).unwrap();
    assert_eq!(title(&s, event), "Budget and forecast", "the change here waits");
    // Later it goes up again, and is refused.
    s.clock.now = Some(1_100_000);
    let asked = asks(&s, account);
    apply_ews_directory(&mut s, &told(answer(&asked, "S2", Vec::new()), &asked, EventResult::Refused)).unwrap();
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(title(&s, event), MOVED);
    // Nothing waits: found unchanged from then on.
    assert_eq!(asks(&s, account).calendar_states, vec![state("S2", 1_000, 9_000)]);
}

/// The same with a change made while the calendar was being read: the run was asked for before it.
#[test]
fn a_newer_version_passed_over_for_an_edit_made_during_the_read_arrives_once_the_edit_is_refused() {
    use mailcraft_model::remote::EventResult;
    let (mut s, account, event) = read_once();
    let asked = asks(&s, account);
    assert!(asked.changes.is_none());
    s.run("calendar.edit", &json!({"id": event, "title": "Budget and forecast"})).unwrap();
    apply_ews_directory(&mut s, &answer(&asked, "S2", Vec::new())).unwrap();
    assert_eq!(title(&s, event), "Budget and forecast");
    let asked = asks(&s, account);
    apply_ews_directory(&mut s, &told(answer(&asked, "S2", Vec::new()), &asked, EventResult::Refused)).unwrap();
    assert_eq!(title(&s, event), MOVED);
}

/// Nor is it lost when the run that brings the refusal can't read the calendar: the run after it,
/// with no change waiting any more, still reads it. So too when the owner takes the change back.
#[test]
fn a_newer_version_passed_over_arrives_with_a_later_run_when_no_edit_waits_any_more() {
    use mailcraft_model::remote::EventResult;
    for refused in [true, false] {
        let (mut s, account, event) = read_once();
        s.run("calendar.edit", &json!({"id": event, "title": "Budget and forecast"})).unwrap();
        let asked = asks(&s, account);
        apply_ews_directory(&mut s, &answer(&asked, "S2", Vec::new())).unwrap();
        if refused {
            let mut unread = told(answer(&asked, "S2", Vec::new()), &asked, EventResult::Refused);
            (unread.calendars, unread.events, unread.calendar_states) = (None, Vec::new(), Vec::new());
            unread.calendars_unchanged_since.clear();
            unread.errors.push("Couldn't read the calendar from the server".into());
            apply_ews_directory(&mut s, &unread).unwrap();
        } else {
            s.run("calendar.edit", &json!({"id": event, "title": "Budget review"})).unwrap();
        }
        assert!(s.mailbox.event_changes.is_empty(), "refused: {refused}");
        assert_eq!(title(&s, event), "Budget review", "the old version is back");
        let asked = asks(&s, account);
        apply_ews_directory(&mut s, &answer(&asked, "S2", Vec::new())).unwrap();
        assert_eq!(title(&s, event), MOVED, "refused: {refused}");
    }
}

/// An appointment on its way from this account's calendar to another account's is passed over as a
/// deleted one is: where the calendar is read up to waits for that as well.
#[test]
fn a_move_to_another_accounts_calendar_holds_where_the_calendar_is_read_up_to() {
    let (mut s, account, event) = read_once();
    let base = s.mailbox.event(event).cloned().map(Box::new);
    s.mailbox.event_changes.push(mailcraft_model::remote::EventChange {
        account: account + 1_000,
        replaces: "event-1".into(),
        base,
        ..Default::default()
    });
    let asked = asks(&s, account);
    apply_ews_directory(&mut s, &answer(&asked, "S2", Vec::new())).unwrap();
    assert_eq!(asks(&s, account).calendar_states, vec![state("S1", 1_000, 9_000)]);
}

/// A contact deleted here and changed on another device: the read passes over the newer version,
/// so the folder stays at the position it was at, and the contact comes back as it is on the
/// server when the deletion is refused, or taken back here (#3027 review).
#[test]
fn a_newer_version_of_a_deleted_contact_arrives_once_the_deletion_is_refused_or_undone() {
    use mailcraft_model::contact_sync::{ContactOutcome, ContactResult, ContactsUploaded};
    let there = |change_key: &str, name: &str| {
        vec![RemoteContact { id: "contact-1".into(), display_name: name.into(), change_key: change_key.into(), ..Default::default() }]
    };
    let name = |s: &Session| s.mailbox.contacts.values().map(|c| c.name()).collect::<Vec<_>>();
    let at = |s: &Session| asks(s, s.mailbox.accounts.iter().find(|a| a.email == ME).unwrap().id).contact_states[0].state.clone();
    for refused in [true, false] {
        let (mut s, account, _) = read_once();
        let contact = s.mailbox.contacts.keys().copied().next().unwrap();
        s.run("people.delete", &json!({"id": contact})).unwrap();
        // Something else changed in the folder: nothing newer of the deleted one is passed over.
        let asked = asks(&s, account);
        apply_ews_directory(&mut s, &answer(&asked, "S2", there("CK1", "Kit Lee"))).unwrap();
        assert_eq!((name(&s).len(), at(&s).as_str()), (0, "S2"));
        // Now it is changed there.
        let asked = asks(&s, account);
        apply_ews_directory(&mut s, &answer(&asked, "S3", there("CK3", "Kit Lee-Hart"))).unwrap();
        assert_eq!((name(&s).len(), at(&s).as_str()), (0, "S2"), "deleted here still");
        if refused {
            let ops = asked.contact_changes.as_ref().expect("the deletion goes up").ops.clone();
            let outcomes = ops.into_iter().map(|op| ContactOutcome { op, result: ContactResult::Refused, ..Default::default() }).collect();
            let uploaded = ContactsUploaded { account, email: ME.into(), outcomes, ..Default::default() };
            super::super::contacts_remote::apply_contact_outcomes(&mut s, &uploaded).unwrap();
        } else {
            s.run("edit.undo", &json!({})).unwrap();
        }
        assert_eq!(name(&s), ["Kit Lee"], "refused: {refused}: the old version is back");
        let asked = asks(&s, account);
        apply_ews_directory(&mut s, &answer(&asked, "S3", there("CK3", "Kit Lee-Hart"))).unwrap();
        assert_eq!((name(&s), at(&s).as_str()), (vec!["Kit Lee-Hart".to_owned()], "S3"), "refused: {refused}");
    }
}

/// A calendar read whole that comes with nothing of where it is at, asked with a kept one, is one
/// the server wouldn't answer for (it no longer knows it, say): that one is dropped, even by a run
/// that didn't go through, and not asked with again (#3027 review).
#[test]
fn a_state_the_server_wouldnt_answer_for_is_not_asked_with_again() {
    let (mut s, account, _) = read_once();
    let mut lost = result(account, false, "S2", 1_000, 9_000);
    lost.calendar_states.clear();
    // Not read to its end: where it was read up to before stands.
    lost.events[0].complete = false;
    apply_ews_directory(&mut s, &lost).unwrap();
    assert_eq!(asks(&s, account).calendar_states, vec![state("S1", 1_000, 9_000)]);
    lost.events[0].complete = true;
    lost.errors.push("Couldn't read the contacts from the server".into());
    apply_ews_directory(&mut s, &lost).unwrap();
    assert!(asks(&s, account).calendar_states.is_empty());
}

/// Where the address book of `account` is read up to, as the mailbox keeps it.
fn position(s: &Session, account: Id) -> String {
    s.mailbox.contact_folders.iter().find(|f| f.account == account).unwrap().delta.clone()
}

/// `asked`, answered by a server where nothing changed: a new state for the calendar, as an
/// Exchange server gives with every answer, and the address book's as it was asked from.
fn nothing_new(asked: &EwsDirectoryRequest, at: &str) -> EwsDirectoryResult {
    let mut r = result(asked.account, true, at, asked.from, asked.to);
    r.calendars_unchanged_since = asked.calendar_states.clone();
    r.contacts_unchanged_since = asked.contact_states.clone();
    r.contacts[0].delta = asked.contact_states[0].state.clone();
    r
}

/// A run that found nothing changed leaves the mailbox as it is, with nothing to save: it is not
/// written again after each run (#3027 review).
#[test]
fn a_run_that_found_nothing_changed_leaves_nothing_to_save() {
    let (mut s, account, _) = read_once();
    s.dirty = false;
    let (before, rev) = (s.mailbox.clone(), s.rev());
    for at in ["S1b", "S1c"] {
        let asked = asks(&s, account);
        let applied = apply_ews_directory(&mut s, &nothing_new(&asked, at)).unwrap();
        assert_eq!((applied["calendarsTaken"].as_bool(), applied["refused"].as_u64()), (Some(true), Some(0)));
        assert!(s.mailbox == before, "{at}: the mailbox is as it was");
        assert_eq!((s.dirty, s.rev()), (false, rev), "{at}: nothing to save");
        // (The calendar's is not in the mailbox: it goes on with the server's.)
        assert_eq!(asks(&s, account).calendar_states, vec![state(at, 1_000, 9_000)]);
    }
    // The days on screen alone, found unchanged: the same.
    let asked = ews_directory_request(&s, account, Some(2_000), Some(3_000), Part::Calendar, false).unwrap();
    let mut answer = nothing_new(&asked, "S1d");
    (answer.contacts, answer.contacts_unchanged_since) = (Vec::new(), Vec::new());
    apply_ews_directory(&mut s, &answer).unwrap();
    assert_eq!((s.dirty, s.rev()), (false, rev));
}

/// What did change is taken in and saved, beside a part of the run that found nothing: an
/// appointment beside an unchanged address book, a contact (with the folder's new position)
/// beside an unchanged calendar, and a new name of a folder with the same contacts (#3027 review).
#[test]
fn what_changed_beside_an_unchanged_part_is_taken_in_and_saved() {
    let (mut s, account, event) = read_once();
    let saved = |s: &mut Session| {
        s.dirty = false;
        s.rev()
    };
    // The calendar changed, the address book didn't.
    let rev = saved(&mut s);
    let asked = asks(&s, account);
    let mut r = nothing_new(&asked, "S2");
    let mut read = answer(&asked, "S2", Vec::new());
    r.calendars_unchanged_since.clear();
    r.events = std::mem::take(&mut read.events);
    apply_ews_directory(&mut s, &r).unwrap();
    assert_eq!((title(&s, event).as_str(), position(&s, account).as_str()), (MOVED, "S1"));
    assert!(s.dirty && s.rev() > rev);

    // The address book changed, the calendar didn't.
    let rev = saved(&mut s);
    let asked = asks(&s, account);
    let mut r = nothing_new(&asked, "S3");
    r.contacts_unchanged_since.clear();
    r.contacts = result(account, false, "S3", 1_000, 9_000).contacts;
    r.contacts[0].contacts.push(RemoteContact { id: "contact-2".into(), display_name: "Ivo Hart".into(), ..Default::default() });
    apply_ews_directory(&mut s, &r).unwrap();
    assert_eq!((s.mailbox.contacts.len(), position(&s, account).as_str()), (2, "S3"));
    assert!(s.dirty && s.rev() > rev);

    // Neither did, but the address book has a new name.
    let rev = saved(&mut s);
    let asked = asks(&s, account);
    let mut r = nothing_new(&asked, "S4");
    r.contacts[0].folder.as_mut().unwrap().name = "People".into();
    apply_ews_directory(&mut s, &r).unwrap();
    assert_eq!(position(&s, account), "S3");
    assert!(s.mailbox.contact_folders.iter().any(|f| f.account == account && f.name == "People"));
    assert!(s.dirty && s.rev() > rev);
}

/// The calendars are put right beside the server's by a run that found nothing changed as well (a
/// calendar of the mailbox's own under the server's name goes when it is empty): that is saved.
#[test]
fn a_calendar_put_right_by_a_run_that_found_nothing_changed_is_saved() {
    let (mut s, account, _) = read_once();
    let id = s.mailbox.alloc_id();
    s.mailbox.calendars.push(mailcraft_model::Calendar { id, name: "Calendar".into(), ..Default::default() });
    s.dirty = false;
    let rev = s.rev();
    let asked = asks(&s, account);
    apply_ews_directory(&mut s, &nothing_new(&asked, "S1b")).unwrap();
    assert!(!s.mailbox.calendars.iter().any(|c| c.id == id));
    assert!(s.dirty && s.rev() > rev);
}

/// The one contacts folder of `account`.
fn book(s: &mut Session, account: Id) -> &mut mailcraft_model::contact_sync::ContactFolder {
    s.mailbox.contact_folders.iter_mut().find(|f| f.account == account).unwrap()
}

fn states(states: &[EwsFolderState]) -> Vec<&str> {
    states.iter().map(|kept| kept.state.as_str()).collect()
}

/// What an earlier version read of a contacts folder lacks what this one reads besides: the folder
/// is read again though nothing in it changed, once, and asked from where it was (#3027 review).
#[test]
fn a_folder_another_reader_read_is_read_again_though_nothing_in_it_changed() {
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    assert_eq!(states(&asks(&s, account).contact_states), ["S1"]);
    // (0: a file from before the reader was kept; the next one: a later version's, gone back from.)
    for reader in [0, mailcraft_model::contact_sync::EWS_CONTACT_READER + 1] {
        book(&mut s, account).read_as = reader;
        let asked = asks(&s, account);
        assert!(asked.contact_states.is_empty(), "read by {reader}: read again");
        assert_eq!(states(&asked.contact_places), ["S1"], "and not listed from the start for it");
        // Read again: a field the reader before didn't read is here, and it stands from then on.
        let mut again = result(account, false, "S1", 1_000, 9_000);
        again.contacts[0].contacts[0].title = format!("Planner {reader}");
        apply_ews_directory(&mut s, &again).unwrap();
        assert!(s.mailbox.contacts.values().any(|c| c.title == format!("Planner {reader}")));
        assert_eq!(states(&asks(&s, account).contact_states), ["S1"]);
    }
}

/// And once a day, whoever read it: a read found unchanged doesn't put that off (#3027 review).
#[test]
fn a_folder_last_read_a_day_ago_is_read_again() {
    const DAY: i64 = 86_400;
    let (mut s, account) = session();
    apply_ews_directory(&mut s, &result(account, false, "S1", 1_000, 9_000)).unwrap();
    s.clock.now = Some(NOW + DAY - 1);
    assert_eq!(states(&asks(&s, account).contact_states), ["S1"]);
    let mut unchanged = result(account, true, "S1", 1_000, 9_000);
    unchanged.contacts[0].read_at = NOW + DAY - 1;
    apply_ews_directory(&mut s, &unchanged).unwrap();
    for now in [NOW + DAY, NOW - 1] {
        s.clock.now = Some(now);
        assert!(asks(&s, account).contact_states.is_empty(), "a day on, or a clock put back");
    }
    s.clock.now = Some(NOW + DAY);
    let mut again = result(account, false, "S1", 1_000, 9_000);
    again.contacts[0].read_at = NOW + DAY;
    apply_ews_directory(&mut s, &again).unwrap();
    assert_eq!(states(&asks(&s, account).contact_states), ["S1"], "even at the same position, for another day");
}

/// Calendars and folders read whatever changed in them are still asked where they are at from
/// where they were, not gone through from the start: after an undo, while a change is looked for,
/// and while the read doesn't come whole (#3027 review).
#[test]
fn a_calendar_or_folder_to_read_anyway_is_asked_from_where_it_was() {
    let (mut s, account) = session();
    let at = |place: &str| vec![EwsFolderState { folder: String::new(), state: place.into() }];
    let read = |s: &mut Session, place: &str, whole: bool| {
        let mut r = result(account, false, place, 1_000, 9_000);
        (r.calendar_places, r.contact_places) = (at(place), at(place));
        if !whole {
            r.events[0].complete = false;
            r.calendar_states.clear();
            (r.contacts[0].complete, r.contacts[0].delta) = (false, String::new());
        }
        apply_ews_directory(s, &r).unwrap();
    };
    // Never whole: nothing is kept as read, only where the server was.
    read(&mut s, "S1", false);
    let asked = asks(&s, account);
    assert!(asked.calendar_states.is_empty() && asked.contact_states.is_empty());
    assert_eq!((asked.calendar_places, asked.contact_places), (at("S1"), at("S1")));
    // Something the owner does, and undoes.
    s.run("folder.new", &json!({"name": "Projects"})).unwrap();
    read(&mut s, "S2", true);
    s.run("edit.undo", &json!({})).unwrap();
    let asked = asks(&s, account);
    assert!(asked.calendar_states.is_empty());
    assert_eq!(asked.calendar_places, at("S2"));
    // A change looked for.
    read(&mut s, "S3", true);
    s.mailbox.event_checks.push(mailcraft_model::remote::EventCheck { account, made: s.now(), ..Default::default() });
    let asked = asks(&s, account);
    assert!(asked.calendar_states.is_empty());
    assert_eq!(asked.calendar_places, at("S3"));
    // One the server wouldn't answer from is not asked from again, nor is the mailbox's.
    let mut refused = result(account, false, "S3", 1_000, 9_000);
    (refused.calendar_places, refused.contact_places) = (at(""), at(""));
    apply_ews_directory(&mut s, &refused).unwrap();
    let asked = asks(&s, account);
    assert!(asked.calendar_places.is_empty() && asked.contact_places.is_empty());
}

/// An address kept here for want of a place takes one the server let go, but with no room in the
/// queue the change isn't noted, and the next read is to try again: there is one only while the
/// folder stays at the position it was at (#3027 review).
#[test]
fn an_address_that_waits_for_room_in_the_queue_goes_up_though_nothing_more_changes_there() {
    use mailcraft_model::Labeled;
    use mailcraft_model::contact_sync::{ContactChange, MAX_CONTACT_CHANGES};
    let (mut s, account) = session();
    let addresses: Vec<String> = (1..=4).map(|n| format!("kit{n}@example.org")).collect();
    let there = |held: &[usize], key: &str| {
        let emails = held.iter().map(|at| Labeled::new("", addresses[*at].as_str())).collect();
        vec![RemoteContact { id: "contact-1".into(), display_name: "Kit Lee".into(), change_key: key.into(), emails, ..Default::default() }]
    };
    let mut first = result(account, false, "S1", 1_000, 9_000);
    first.contacts[0].contacts = there(&[0, 1, 2], "CK1");
    apply_ews_directory(&mut s, &first).unwrap();
    // A fourth, which an Exchange server has no place for.
    let id = s.mailbox.contacts.keys().copied().next().unwrap();
    s.mailbox.contact_mut(id).unwrap().emails.push(Labeled::new("", addresses[3].as_str()));
    // The server lets the first go while nothing can be noted.
    let filler = ContactChange { account, contact: 9_999_999, next_try: i64::MAX, ..Default::default() };
    s.mailbox.contact_changes = vec![filler; MAX_CONTACT_CHANGES];
    let asked = asks(&s, account);
    apply_ews_directory(&mut s, &answer(&asked, "S2", there(&[1, 2], "CK2"))).unwrap();
    let waits = |s: &Session| s.mailbox.contact_changes.iter().any(|c| c.contact == id);
    assert!(!waits(&s) && s.mailbox.contact(id).unwrap().emails.iter().any(|e| e.value == addresses[3]));
    // Room again, and nothing more changes on the server.
    s.mailbox.contact_changes.clear();
    let asked = asks(&s, account);
    apply_ews_directory(&mut s, &answer(&asked, "S2", there(&[1, 2], "CK2"))).unwrap();
    assert!(waits(&s), "the address goes up");
    assert_eq!(states(&asks(&s, account).contact_states), ["S2"]);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An invitation somebody passed on as a file (#3465): answered in every kind of account, and in
//! one whose server keeps its calendar only once that server was asked and hasn't got the meeting.

use mailcraft_model::remote::{EventsDownload, RemoteEvent, RemoteEventKind};
use mailcraft_model::sync::{GraphFetchResult, GraphFetched, ServerMessage};
use mailcraft_model::{Account, AccountKind, Address, Attendee, EwsServer, FolderKind, Id, JmapServer, Message, Response};
use mailcraft_time::{Date, DateTime, Timestamp};
use serde_json::{Value, json};

use crate::Session;
use crate::cmd::{ews_mail, graph_down, graph_mail, remote};

const ME: &str = "ada@example.org";
const UID: &str = "uid-1";
/// Exchange's `GlobalObjectId` for `uid-1`.
const EXCHANGE_UID: &str =
    concat!("040000008200E00074C5B7101A82E008", "0000000000000000000000000000000000000000", "12000000", "7643616C2D55696401000000", "7569642D3100");

fn at(day: u8, hour: u8) -> Timestamp {
    DateTime::new(Date::new(2026, 10, day).unwrap(), hour, 0, 0).unwrap().to_timestamp(0)
}

/// Wednesday the 14th, four in the afternoon. The mail came an hour before.
fn now() -> Timestamp {
    at(14, 16)
}

/// Bo's meeting on Thursday, with these people invited and these more lines.
fn meeting(invited: &[&str], more: &str) -> String {
    let people: String = invited.iter().map(|who| format!("ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{who}\r\n")).collect();
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:{UID}\r\nSUMMARY:Design review\r\n\
         DTSTART:20261015T140000Z\r\nDTEND:20261015T150000Z\r\nORGANIZER;CN=Bo:mailto:bo@example.org\r\n{people}{more}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// A message as the report has it: the text in two forms, and beside it the invitation as a file
/// in base64, with nothing outside the file saying that it is a request.
fn passed_on(from: &str, ics: &str) -> Vec<u8> {
    [
        &format!("From: {from}"),
        "To: ada@example.org",
        "Subject: FW: Design review",
        "Date: Wed, 14 Oct 2026 15:00:00 +0000",
        "Message-ID: <passed-on@example.org>",
        "MIME-Version: 1.0",
        "Content-Type: multipart/mixed; boundary=\"outer\"",
        "",
        "--outer",
        "Content-Type: multipart/alternative; boundary=\"inner\"",
        "",
        "--inner",
        "Content-Type: text/plain; charset=utf-8",
        "",
        "Can you go in my place?",
        "--inner",
        "Content-Type: text/html; charset=utf-8",
        "",
        "<p>Can you go in my place?</p>",
        "--inner--",
        "--outer",
        "Content-Type: text/calendar; name=\"invite.ics\"",
        "Content-Disposition: attachment; filename=\"invite.ics\"",
        "Content-Transfer-Encoding: base64",
        "",
        &crate::cmd::base64_encode(ics.as_bytes()),
        "--outer--",
        "",
    ]
    .join("\r\n")
    .into_bytes()
}

fn session(kind: AccountKind) -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    if kind == AccountKind::Imap || kind == AccountKind::Microsoft {
        let microsoft = json!({"email": ME, "name": "Ada", "kind": "microsoft"});
        let plain = json!({"email": ME, "name": "Ada", "incoming": {"host": "imap.example.org"}});
        let added = s.run("account.add", if kind == AccountKind::Imap { &plain } else { &microsoft }).unwrap();
        return (s, added["id"].as_u64().unwrap());
    }
    let account = Account {
        name: "Ada".into(),
        email: ME.into(),
        kind,
        jmap: (kind == AccountKind::Jmap).then(|| JmapServer { session: "https://jmap.example/session".into(), bearer: true }),
        ews: (kind == AccountKind::Exchange).then(|| EwsServer { url: "https://mail.example.org/EWS/Exchange.asmx".into(), ..Default::default() }),
        ..Default::default()
    };
    let id = s.mailbox.add_account(account);
    (s, id)
}

/// The message in the Inbox as its server lists it: its headers, and not yet the rest.
fn listed(s: &mut Session, account: Id, from: &str) -> Id {
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let message = Message {
        folder: inbox,
        message_id: "passed-on@example.org".into(),
        from: Address::new("", from),
        to: vec![Address::new("Ada", ME)],
        subject: "FW: Design review".into(),
        received: now() - 3_600,
        unfetched: true,
        server: Some(ServerMessage { id: "item-1".into(), ..Default::default() }),
        ..Default::default()
    };
    let id = s.mailbox.add_message(message).unwrap();
    s.mailbox_changed();
    id
}

/// The rest of it comes down, each kind of account its own way.
fn fetched(s: &mut Session, account: Id, message: Id, mime: Vec<u8>) {
    let kind = s.mailbox.account(account).unwrap().kind;
    let result =
        GraphFetchResult { account, email: ME.into(), fetched: vec![GraphFetched { id: "item-1".into(), mime: mime.clone() }], ..Default::default() };
    match kind {
        AccountKind::Exchange => drop(ews_mail::apply_ews_fetch(s, result).unwrap()),
        AccountKind::Microsoft | AccountKind::Jmap => drop(graph_mail::apply_graph_fetch(s, result).unwrap()),
        _ => assert_eq!(graph_down::take_mime(&mut s.mailbox, message, account, &mime, true), Some(true)),
    }
    assert!(!s.mailbox.message(message).unwrap().unfetched, "it is here whole");
}

/// The message, here whole.
fn arrived(s: &mut Session, account: Id, from: &str, ics: &str) -> Id {
    let id = listed(s, account, from);
    fetched(s, account, id, passed_on(from, ics));
    id
}

/// What the account's server has in its main calendar from the 1st to the 31st, all of it, asked
/// for just now.
fn whole(account: Id, events: Vec<RemoteEvent>) -> EventsDownload {
    EventsDownload { account, email: ME.into(), from: at(1, 0), to: at(31, 0), complete: true, read_at: now(), events, ..Default::default() }
}

/// The meeting as a server has it, the owner a guest.
fn on_server(uid: &str, start: Timestamp) -> RemoteEvent {
    RemoteEvent {
        id: "g-1".into(),
        change_key: "ck-1".into(),
        uid: uid.into(),
        title: "Design review".into(),
        start,
        end: start + 3_600,
        organizer: Some(Address::new("Bo", "bo@example.org")),
        attendees: vec![Attendee { address: Address::new("Ada", ME), ..Default::default() }],
        is_organizer: Some(false),
        ..Default::default()
    }
}

fn said(s: &mut Session, message: Id) -> Value {
    s.run("calendar.invitation", &json!({"message": message})).unwrap()
}

fn respond(s: &mut Session, message: Id, response: &str) -> Result<Value, String> {
    s.run("calendar.respond", &json!({"message": message, "response": response, "send": true})).map_err(|e| e.to_string())
}

/// What waits in the Outbox: who it is to, and its calendar part.
fn outbox(s: &Session, account: Id) -> Vec<(String, String)> {
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let part = |m: &Message| m.attachments.first().map(|a| String::from_utf8_lossy(&a.data).into_owned()).unwrap_or_default();
    s.mailbox.messages_in(folder).map(|m| (m.to.iter().map(|a| a.email.clone()).collect::<Vec<_>>().join(","), part(m))).collect()
}

fn meetings(s: &Session) -> Vec<mailcraft_model::Event> {
    s.mailbox.events.values().filter(|e| e.title == "Design review").map(|e| e.as_ref().clone()).collect()
}

const SERVED: [AccountKind; 2] = [AccountKind::Microsoft, AccountKind::Exchange];

#[test]
fn an_invitation_passed_on_as_a_file_is_answered_in_every_kind_of_account() {
    for kind in [AccountKind::Imap, AccountKind::Jmap, AccountKind::Microsoft, AccountKind::Exchange] {
        let (mut s, account) = session(kind);
        let message = listed(&mut s, account, "cy@example.org");
        if SERVED.contains(&kind) {
            remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
        }
        // Not downloaded: that is said, and not that there is no invitation.
        let why = s.run("calendar.invitation", &json!({"message": message})).unwrap_err().to_string();
        assert!(why.starts_with("this message isn't downloaded yet"), "{kind:?}: {why}");
        assert!(respond(&mut s, message, "accept").is_err());
        // Downloaded: the answer is there, whom the invitation was for and that it was passed on.
        let rev = s.rev();
        fetched(&mut s, account, message, passed_on("cy@example.org", &meeting(&["cy@example.org"], "")));
        assert!(s.rev() != rev || kind == AccountKind::Imap, "{kind:?}: what was said of it before no longer stands");
        let info = said(&mut s, message);
        assert_eq!((&info["kind"], &info["blocked"], &info["answerable"]), (&json!("request"), &Value::Null, &json!(true)), "{kind:?}: {info}");
        assert_eq!((&info["fromOrganizer"], &info["canSend"]), (&json!(false), &json!(true)), "{kind:?}");
        assert_eq!(info["people"]["required"][0]["email"], "cy@example.org", "{kind:?}");
        // The answer goes to the organizer, from the owner; the meeting is on this computer.
        let answered = respond(&mut s, message, "accept").unwrap();
        assert_eq!(answered["onServer"], false, "{kind:?}");
        let waiting = outbox(&s, account);
        let [(to, part)] = waiting.as_slice() else { panic!("{kind:?}: {waiting:?}") };
        assert_eq!(to, "bo@example.org", "{kind:?}");
        assert!(part.contains("METHOD:REPLY") && part.contains(UID) && part.contains("PARTSTAT=ACCEPTED") && part.contains(ME), "{kind:?}: {part}");
        assert!(!part.contains("cy@example.org"), "{kind:?}: nobody else is answered for: {part}");
        let here = meetings(&s);
        assert!(here.len() == 1 && here[0].origin.is_local(), "{kind:?}: {here:?}");
        assert!(s.mailbox.event_changes.is_empty(), "{kind:?}: nothing goes to the server's calendar");
        // It can be thought better of: the organizer hears it once, so the answer that still waited
        // gives way to this one (#209).
        respond(&mut s, message, "decline").unwrap();
        let waiting = outbox(&s, account);
        let [(to, part)] = waiting.as_slice() else { panic!("{kind:?}: {waiting:?}") };
        assert!(meetings(&s).is_empty() && to == "bo@example.org" && part.contains("PARTSTAT=DECLINED"), "{kind:?}: {part}");
    }
}

#[test]
fn the_server_is_asked_first() {
    for kind in SERVED {
        let (mut s, account) = session(kind);
        // Asked before the message came: what the server did with it since isn't known.
        let earlier = || EventsDownload { read_at: now() - 7_200, ..whole(account, Vec::new()) };
        remote::apply_events(&mut s, &earlier()).unwrap();
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
        let waits = |s: &mut Session, when: &str| {
            assert_eq!(said(s, message)["blocked"], "calendar", "{kind:?}, {when}");
            assert!(respond(s, message, "accept").unwrap_err().contains("calendar here yet"), "{kind:?}, {when}");
            assert!(meetings(s).is_empty() && outbox(s, account).is_empty(), "{kind:?}, {when}");
        };
        waits(&mut s, "asked before it came");
        // Answers that say nothing about it.
        let empty = || whole(account, Vec::new());
        for (when, download) in [
            ("other days", EventsDownload { from: at(16, 0), ..empty() }),
            ("up to its start", EventsDownload { to: at(15, 14), ..empty() }),
            ("asked in the second it came", EventsDownload { read_at: now() - 3_600, ..empty() }),
            ("not all there is", EventsDownload { complete: false, ..empty() }),
            ("busy times only", EventsDownload { free_busy: true, ..empty() }),
            ("asked before it came, and here only now", earlier()),
            ("the same, with nothing changed", EventsDownload { unchanged: true, ..earlier() }),
            ("not saying when it was asked", EventsDownload { read_at: 0, ..empty() }),
            ("asked in the future", EventsDownload { read_at: now() + 60, ..empty() }),
        ] {
            remote::apply_events(&mut s, &download).unwrap();
            waits(&mut s, when);
        }
        remote::apply_events(&mut s, &empty()).unwrap();
        let info = said(&mut s, message);
        assert_eq!((&info["blocked"], &info["answerable"]), (&Value::Null, &json!(true)), "{kind:?}");
        // One asked for earlier, that was longer on its way, takes nothing back.
        remote::apply_events(&mut s, &earlier()).unwrap();
        assert!(said(&mut s, message)["blocked"].is_null(), "{kind:?}");
    }
}

/// Of an answer of more events than are taken in, the rest isn't known to be missing.
#[test]
fn an_answer_too_long_to_take_in_whole_says_nothing_of_what_is_missing() {
    let (mut s, account) = session(AccountKind::Exchange);
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
    let event = |n: usize| RemoteEvent { id: format!("g-{n}"), ..on_server(&format!("uid-other-{n}"), at(20, 9)) };
    let download = whole(account, (0..=mailcraft_model::remote::MAX_EVENTS).map(event).collect());
    remote::apply_events(&mut s, &download).unwrap();
    assert_eq!(said(&mut s, message)["blocked"], "calendar");
}

#[test]
fn an_unchanged_answer_for_another_address_is_refused() {
    let (mut s, account) = session(AccountKind::Exchange);
    remote::apply_events(&mut s, &EventsDownload { read_at: now() - 7_200, ..whole(account, Vec::new()) }).unwrap();
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
    let unchanged = || EventsDownload { complete: false, unchanged: true, ..whole(account, Vec::new()) };
    assert!(remote::apply_events(&mut s, &EventsDownload { email: "earlier@example.org".into(), ..unchanged() }).is_err());
    assert_eq!(said(&mut s, message)["blocked"], "calendar");
    remote::apply_events(&mut s, &unchanged()).unwrap();
    assert!(said(&mut s, message)["blocked"].is_null());
}

/// In London 01:30 comes twice on the 25th: half past midnight UTC, and an hour later.
#[test]
fn a_meeting_in_the_hour_the_clocks_show_twice_is_asked_about_at_its_own_time() {
    let (mut s, account) = session(AccountKind::Exchange);
    (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
    let ics = meeting(&[ME], "").replace("20261015T140000Z", "20261025T013000Z").replace("20261015T150000Z", "20261025T014500Z");
    let message = arrived(&mut s, account, "cy@example.org", &ics);
    remote::apply_events(&mut s, &EventsDownload { to: at(25, 1), ..whole(account, Vec::new()) }).unwrap();
    assert_eq!(said(&mut s, message)["blocked"], "calendar", "only the first 01:30 was asked about");
    remote::apply_events(&mut s, &EventsDownload { from: at(25, 1), ..whole(account, Vec::new()) }).unwrap();
    assert!(said(&mut s, message)["blocked"].is_null());
}

#[test]
fn an_invitation_from_its_organizer_still_waits_for_the_server() {
    for kind in SERVED {
        let (mut s, account) = session(kind);
        for (from, ics) in [
            // From the organizer, whatever the letters: the server brings it.
            ("BO@example.org", meeting(&[ME], "")),
            // One occurrence: its series may be there under another day.
            ("cy@example.org", meeting(&[ME], "RECURRENCE-ID:20261015T140000Z\r\n")),
            // Nobody to answer.
            ("cy@example.org", meeting(&[ME], "").replace("ORGANIZER;CN=Bo:mailto:bo@example.org\r\n", "")),
        ] {
            let message = arrived(&mut s, account, from, &ics);
            remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
            assert_eq!(said(&mut s, message)["blocked"], "calendar", "{kind:?}: {from} {ics}");
            assert!(respond(&mut s, message, "accept").is_err());
            s.mailbox.remove_message(message).unwrap();
        }
        // The owner's own meeting, come back.
        let own =
            arrived(&mut s, account, "cy@example.org", &meeting(&["cy@example.org"], "").replace("mailto:bo@example.org", "mailto:ada@example.org"));
        assert_eq!(said(&mut s, own)["blocked"], "organizer", "{kind:?}");
        assert!(respond(&mut s, own, "accept").is_err());
        assert!(meetings(&s).is_empty() && outbox(&s, account).is_empty(), "{kind:?}");
    }
}

#[test]
fn a_meeting_the_server_has_is_not_changed_by_somebody_passing_it_on() {
    for (kind, uid) in SERVED.into_iter().flat_map(|kind| [(kind, UID), (kind, EXCHANGE_UID)]) {
        let (mut s, account) = session(kind);
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
        remote::apply_events(&mut s, &whole(account, vec![on_server(uid, at(15, 14))])).unwrap();
        assert_eq!(said(&mut s, message)["blocked"], "mismatch", "{kind:?} {uid}");
        assert!(respond(&mut s, message, "decline").is_err());
        assert!(meetings(&s).len() == 1 && outbox(&s, account).is_empty() && s.mailbox.event_changes.is_empty(), "{kind:?} {uid}");
    }
}

#[test]
fn the_copy_here_goes_when_the_server_has_the_meeting_after_all() {
    for (kind, uid) in SERVED.into_iter().flat_map(|kind| [(kind, UID), (kind, EXCHANGE_UID)]) {
        // At the time it was answered for, and at another.
        for start in [at(15, 14), at(20, 9)] {
            let (mut s, account) = session(kind);
            let message = arrived(&mut s, account, "cy@example.org", &meeting(&["cy@example.org"], ""));
            remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
            let copy = respond(&mut s, message, "accept").unwrap()["event"].as_u64().unwrap();
            assert!(s.mailbox.event(copy).is_some_and(|e| e.origin.is_local()));
            // The same calendar without it changes nothing.
            let other = RemoteEvent { id: "g-2".into(), ..on_server("uid-other", at(15, 14)) };
            remote::apply_events(&mut s, &whole(account, vec![other.clone()])).unwrap();
            assert!(s.mailbox.event(copy).is_some(), "{kind:?}: another meeting at that time is no reason");
            remote::apply_events(&mut s, &whole(account, vec![other, on_server(uid, start)])).unwrap();
            let here: Vec<_> = meetings(&s).into_iter().filter(|e| e.origin.id != "g-2").collect();
            let [there] = here.as_slice() else { panic!("{kind:?} {uid}: {here:?}") };
            assert_eq!((there.origin.id.as_str(), there.start.to_timestamp(0)), ("g-1", start), "{kind:?}: the server's, at its time");
            // One answer was given, and one stays sent. It stays said on the message, though the
            // server doesn't know of it, and no second one goes out from there.
            let info = said(&mut s, message);
            assert_eq!((&info["answered"]["response"], &info["blocked"]), (&json!("accepted"), &json!("mismatch")), "{kind:?}: {info}");
            assert!(respond(&mut s, message, "decline").is_err(), "{kind:?}");
            assert_eq!(outbox(&s, account).len(), 1, "{kind:?}");
            assert!(s.mailbox.event_changes.is_empty() && remote::event_upload(&s, account).unwrap().ops.is_empty(), "{kind:?}");
            assert!(s.mailbox.clone().repair().is_empty());
        }
    }
}

/// A whole-day meeting starts at midnight UTC for the server, whatever the time here.
#[test]
fn a_whole_day_meeting_is_asked_about_on_its_day() {
    let (mut s, account) = session(AccountKind::Exchange);
    (s.clock.offset, s.clock.zone) = (Some(120), None);
    let ics = meeting(&[ME], "")
        .replace("DTSTART:20261015T140000Z", "DTSTART;VALUE=DATE:20261015")
        .replace("DTEND:20261015T150000Z", "DTEND;VALUE=DATE:20261016");
    let message = arrived(&mut s, account, "cy@example.org", &ics);
    remote::apply_events(&mut s, &EventsDownload { to: at(14, 23), ..whole(account, Vec::new()) }).unwrap();
    assert_eq!(said(&mut s, message)["blocked"], "calendar", "its day wasn't asked about");
    remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
    assert!(said(&mut s, message)["blocked"].is_null());
}

/// A series the server has and that isn't taken in is no meeting that is missing there: one past
/// the most there can be, or of a rule that can't be said here. Also when nothing changed since.
#[test]
fn a_series_passed_over_is_not_missing_on_the_server() {
    let weekly = mailcraft_model::Recurrence::default();
    let series = |n: usize, uid: &str| RemoteEvent {
        id: format!("s-{n}"),
        kind: RemoteEventKind::SeriesMaster,
        recurrence: Some(weekly.clone()),
        ..on_server(uid, at(1, 9))
    };
    let many: Vec<RemoteEvent> = (0..500).map(|n| series(n, &format!("uid-other-{n}"))).collect();
    let no_rule = |uid: &str| RemoteEvent { recurrence: None, ..series(500, uid) };
    for (passed_over, waits) in [
        (vec![series(500, UID)], true),
        (vec![series(500, EXCHANGE_UID)], true),
        (vec![series(500, "")], true),
        (vec![series(500, "uid-another")], false),
        (vec![no_rule(UID)], true),
        (vec![no_rule("uid-another")], false),
    ] {
        let (mut s, account) = session(AccountKind::Exchange);
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
        remote::apply_events(&mut s, &whole(account, [many.clone(), passed_over.clone()].concat())).unwrap();
        assert_eq!(said(&mut s, message)["blocked"] == "calendar", waits, "{:?}", passed_over[0].uid);
        remote::apply_events(&mut s, &EventsDownload { complete: false, unchanged: true, ..whole(account, Vec::new()) }).unwrap();
        assert_eq!(said(&mut s, message)["blocked"] == "calendar", waits, "{:?}, nothing changed", passed_over[0].uid);
    }
}

/// A later read that is cut short says nothing of what isn't there, but what it has is there: a series
/// of a rule that can't be said here holds the answer back, until a whole read hasn't got it.
#[test]
fn a_series_seen_by_a_read_cut_short_is_on_the_server() {
    let (mut s, account) = session(AccountKind::Exchange);
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
    remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
    assert!(said(&mut s, message)["blocked"].is_null());
    let series = RemoteEvent { kind: RemoteEventKind::SeriesMaster, ..on_server(UID, at(1, 9)) };
    remote::apply_events(&mut s, &EventsDownload { complete: false, ..whole(account, vec![series]) }).unwrap();
    assert_eq!(said(&mut s, message)["blocked"], "calendar");
    // One cut short with nothing in it takes nothing back.
    remote::apply_events(&mut s, &EventsDownload { complete: false, ..whole(account, Vec::new()) }).unwrap();
    assert_eq!(said(&mut s, message)["blocked"], "calendar");
    remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
    assert!(said(&mut s, message)["blocked"].is_null());
}

/// Also one of days that no whole read was about, before it or after it.
#[test]
fn a_series_seen_by_a_read_of_other_days_is_on_the_server() {
    for first in [true, false] {
        let (mut s, account) = session(AccountKind::Exchange);
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
        let days = || EventsDownload { to: at(16, 0), ..whole(account, Vec::new()) };
        let other = |events| EventsDownload { from: at(16, 0), ..whole(account, events) };
        let series = RemoteEvent { kind: RemoteEventKind::SeriesMaster, ..on_server(UID, at(1, 9)) };
        let mut reads = vec![days(), EventsDownload { complete: false, ..other(vec![series]) }];
        if !first {
            reads.reverse();
        }
        for read in reads {
            remote::apply_events(&mut s, &read).unwrap();
        }
        assert_eq!(said(&mut s, message)["blocked"], "calendar", "{first}");
        // Until those days are read whole and it isn't there.
        remote::apply_events(&mut s, &other(Vec::new())).unwrap();
        assert!(said(&mut s, message)["blocked"].is_null(), "{first}");
    }
}

/// Also one of more days than were read whole: those read again without it say nothing of the others.
#[test]
fn a_series_seen_by_a_read_of_more_days_outlasts_a_read_of_some_of_them() {
    let (mut s, account) = session(AccountKind::Exchange);
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
    let days = || EventsDownload { to: at(16, 0), ..whole(account, Vec::new()) };
    let more = |events| EventsDownload { from: at(10, 0), ..whole(account, events) };
    let series = RemoteEvent { kind: RemoteEventKind::SeriesMaster, ..on_server(UID, at(1, 9)) };
    for read in [days(), EventsDownload { complete: false, ..more(vec![series]) }, days()] {
        remote::apply_events(&mut s, &read).unwrap();
    }
    assert_eq!(said(&mut s, message)["blocked"], "calendar");
    // Until all of its days are read whole and it isn't there.
    remote::apply_events(&mut s, &more(Vec::new())).unwrap();
    remote::apply_events(&mut s, &days()).unwrap();
    assert!(said(&mut s, message)["blocked"].is_null());
}

/// What one stretch of days passed over stays that stretch's, and goes with its next read.
#[test]
fn a_series_that_went_from_the_server_holds_nothing_back() {
    let (mut s, account) = session(AccountKind::Exchange);
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
    let first = |events: Vec<RemoteEvent>| EventsDownload { to: at(16, 0), ..whole(account, events) };
    let unknown = RemoteEvent { kind: RemoteEventKind::SeriesMaster, ..on_server("", at(1, 9)) };
    // Other days, and some of the same ones.
    for from in [at(16, 0), at(10, 0)] {
        let later = || EventsDownload { from, ..whole(account, Vec::new()) };
        remote::apply_events(&mut s, &first(vec![unknown.clone()])).unwrap();
        remote::apply_events(&mut s, &later()).unwrap();
        remote::apply_events(&mut s, &EventsDownload { complete: false, unchanged: true, ..later() }).unwrap();
        assert_eq!(said(&mut s, message)["blocked"], "calendar", "{from}");
        remote::apply_events(&mut s, &first(Vec::new())).unwrap();
        assert!(said(&mut s, message)["blocked"].is_null(), "{from}");
    }
}

/// With as many people as a meeting has here, the owner isn't added to them.
#[test]
fn the_copy_of_a_meeting_full_of_other_people_goes_too() {
    let (mut s, account) = session(AccountKind::Exchange);
    let people: Vec<String> = (0..500).map(|n| format!("guest{n}@example.org")).collect();
    let people: Vec<&str> = people.iter().map(String::as_str).collect();
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&people, ""));
    remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
    respond(&mut s, message, "accept").unwrap();
    remote::apply_events(&mut s, &whole(account, vec![on_server(UID, at(15, 14))])).unwrap();
    let here: Vec<_> = meetings(&s).into_iter().map(|e| e.origin.id).collect();
    assert_eq!(here, ["g-1"]);
}

/// Exchange gives one date of a series the `UID` of the series: a server that has only that one,
/// for its organizer added the owner to it, hasn't got the rest.
#[test]
fn one_date_on_the_server_never_takes_the_place_of_the_series_here() {
    for (kind, uid) in SERVED.into_iter().flat_map(|kind| [(kind, UID), (kind, EXCHANGE_UID)]) {
        let (mut s, account) = session(kind);
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&["cy@example.org"], "RRULE:FREQ=WEEKLY;COUNT=6\r\n"));
        remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
        let copy = respond(&mut s, message, "accept").unwrap()["event"].as_u64().unwrap();
        let series = s.mailbox.event(copy).unwrap().clone();
        assert!(series.origin.is_local() && series.recurrence.is_some(), "{kind:?}");
        for _ in 0..2 {
            remote::apply_events(&mut s, &whole(account, vec![on_server(uid, at(22, 14))])).unwrap();
            assert_eq!(s.mailbox.event(copy).map(|e| e.recurrence.clone()), Some(series.recurrence.clone()), "{kind:?} {uid}");
        }
        // The whole series is there after all: that one is it.
        let master = RemoteEvent {
            id: "g-9".into(),
            kind: RemoteEventKind::SeriesMaster,
            recurrence: series.recurrence.clone(),
            ..on_server(uid, at(15, 14))
        };
        remote::apply_events(&mut s, &whole(account, vec![master])).unwrap();
        assert!(s.mailbox.event(copy).is_none(), "{kind:?} {uid}");
        assert!(meetings(&s).iter().any(|e| e.origin.id == "g-9" && e.recurrence.is_some()), "{kind:?} {uid}");
    }
}

#[test]
fn a_copy_that_is_another_meeting_or_another_accounts_stays() {
    let (mut s, account) = session(AccountKind::Exchange);
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
    remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
    let copy = respond(&mut s, message, "tentative").unwrap()["event"].as_u64().unwrap();
    // The same `UID` and another organizer: anybody can write a `UID`.
    let stranger = RemoteEvent { organizer: Some(Address::new("Mallory", "mallory@example.org")), ..on_server(UID, at(15, 14)) };
    remote::apply_events(&mut s, &whole(account, vec![stranger])).unwrap();
    assert!(s.mailbox.event(copy).is_some());

    // Answered in an account of another address, and on this one's server too: both were invited.
    // (The second time the invitation says that this one's owner accepted: not from here.)
    for (listed, accepted) in [("NEEDS-ACTION", 1), ("ACCEPTED", 2)] {
        let (mut s, account) = session(AccountKind::Exchange);
        let added = s.run("account.add", &json!({"email": "ada@example.net", "incoming": {"host": "imap.example.net"}})).unwrap();
        let ics =
            meeting(&["ada@example.net", ME], "").replace(&format!("NEEDS-ACTION;RSVP=TRUE:mailto:{ME}"), &format!("{listed};RSVP=TRUE:mailto:{ME}"));
        let message = arrived(&mut s, added["id"].as_u64().unwrap(), "bo@example.org", &ics);
        let copy = respond(&mut s, message, "accept").unwrap()["event"].as_u64().unwrap();
        assert_eq!(s.mailbox.event(copy).unwrap().attendees.iter().filter(|who| who.response == Response::Accepted).count(), accepted);
        remote::apply_events(&mut s, &whole(account, vec![on_server(UID, at(15, 14))])).unwrap();
        assert!(s.mailbox.event(copy).is_some() && meetings(&s).len() == 2, "{listed}");
    }
}

#[test]
fn the_copy_here_goes_when_the_server_says_the_uid_later() {
    for kind in SERVED {
        let (mut s, account) = session(kind);
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
        remote::apply_events(&mut s, &whole(account, vec![on_server("", at(15, 14))])).unwrap();
        respond(&mut s, message, "accept").unwrap();
        assert_eq!(meetings(&s).len(), 2, "{kind:?}: nothing says that it is the same");
        let known = RemoteEvent { change_key: "ck-2".into(), ..on_server(UID, at(15, 14)) };
        remote::apply_events(&mut s, &whole(account, vec![known])).unwrap();
        let here = meetings(&s);
        assert!(matches!(here.as_slice(), [only] if only.origin.id == "g-1"), "{kind:?}: {here:?}");
    }
}

#[test]
fn a_copy_an_undo_brings_back_goes_at_the_next_read() {
    for (kind, unchanged) in SERVED.into_iter().flat_map(|kind| [(kind, false), (kind, true)]) {
        let (mut s, account) = session(kind);
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
        remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
        let copy = respond(&mut s, message, "accept").unwrap()["event"].as_u64().unwrap();
        s.run("calendar.reminder", &json!({"id": copy, "minutes": 5})).unwrap();
        let there = || whole(account, vec![on_server(UID, at(15, 14))]);
        remote::apply_events(&mut s, &there()).unwrap();
        assert!(s.mailbox.event(copy).is_none() && meetings(&s).len() == 1, "{kind:?}");
        s.run("edit.undo", &json!({})).unwrap();
        assert!(s.mailbox.event(copy).is_some() && meetings(&s).len() == 2, "{kind:?}: the undo brings it back");
        // The next read brings nothing new, or says that nothing changed.
        let next = if unchanged { EventsDownload { unchanged, events: Vec::new(), ..there() } } else { there() };
        remote::apply_events(&mut s, &next).unwrap();
        let here = meetings(&s);
        assert!(matches!(here.as_slice(), [only] if only.origin.id == "g-1"), "{kind:?} {unchanged}: {here:?}");
        assert_eq!(outbox(&s, account).len(), 1, "{kind:?}");
    }
}

#[test]
fn a_read_before_an_undo_says_nothing() {
    let (mut s, account) = session(AccountKind::Exchange);
    let message = arrived(&mut s, account, "cy@example.org", &meeting(&[ME], ""));
    remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
    s.run("calendar.new", &json!({"title": "Dentist", "start": "2026-10-16T09:00"})).unwrap();
    assert!(said(&mut s, message)["blocked"].is_null());
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(said(&mut s, message)["blocked"], "calendar", "an undo can take out what a read brought");
}

/// Declined after it was accepted, the meeting goes from the calendar here, also in an account whose server
/// keeps its own: an agent asks before that, as in any other account.
#[test]
fn an_agent_asks_before_a_decline_takes_a_passed_on_meeting_away() {
    use crate::agent::{Class, Verdict, check};
    for kind in [AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange] {
        let (mut s, account) = session(kind);
        if SERVED.contains(&kind) {
            remote::apply_events(&mut s, &whole(account, Vec::new())).unwrap();
        }
        let message = arrived(&mut s, account, "cy@example.org", &meeting(&["cy@example.org"], ""));
        respond(&mut s, message, "accept").unwrap();
        let decline = json!({"message": message, "response": "decline"});
        let verdict = check(&s, "calendar.respond", &decline, &[]);
        assert!(matches!(&verdict, Verdict::Ask(Class::Delete, text) if text.contains("takes it out of the calendar")), "{kind:?}: {verdict:?}");
        assert_eq!(meetings(&s).len(), 1, "{kind:?}");
        // (What it is asked about is what it does.)
        s.run("calendar.respond", &decline).unwrap();
        assert!(meetings(&s).is_empty(), "{kind:?}");
    }
}

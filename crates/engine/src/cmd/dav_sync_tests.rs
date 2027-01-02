// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars down from a calendar server (#209 D5): what is asked, what is taken in, and what is
//! never believed. And new events up to it (D6, at the end).

use mailcraft_model::{DavChange, DavDownload, DavListing, DavProblem, DavRead, DavReadState, Id, Rights};
use mailcraft_time::Date;
use serde_json::{Value, json};

use crate::Session;

pub(super) const COLLECTION: &str = "https://dav.example.org/cal/ada/work/";

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    let id = s
        .run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]})).unwrap();
    crate::cmd::dav_account::answer_sending(&mut s, id, Some(true), Some(true)).unwrap();
    (s, id)
}

fn event(uid: &str, day: u32, title: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:202611{day:02}T100000Z\r\nDTEND:202611{day:02}T110000Z\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

pub(super) fn change(name: &str, etag: &str, raw: &str) -> DavChange {
    DavChange { href: format!("{COLLECTION}{name}"), etag: etag.into(), raw: Some(raw.into()), gone: false }
}

fn gone(name: &str) -> DavChange {
    DavChange { href: format!("{COLLECTION}{name}"), gone: true, ..Default::default() }
}

pub(super) fn listing() -> DavListing {
    DavListing {
        calendars: vec![mailcraft_model::DavCalendar { href: COLLECTION.into(), name: "Work".into(), read_only: false, ..Default::default() }],
        complete: true,
        capped: false,
    }
}

/// A read: with `listed`, of a whole listing of the collection (what isn't among `changes` is
/// gone), else of changes alone.
pub(super) fn read(changes: Vec<DavChange>, listed: bool, complete: bool, token: &str) -> DavRead {
    let members = listed.then(|| changes.iter().filter(|c| !c.gone).map(|c| c.href.clone()).collect());
    DavRead {
        href: COLLECTION.into(),
        state: DavReadState::Read,
        complete,
        sync_token: token.into(),
        ctag: if complete { "ctag-1".into() } else { String::new() },
        changes,
        members,
    }
}

/// The settings a read of the account is made under now.
fn server_of(s: &Session, id: Id) -> String {
    let a = s.mailbox.account(id).unwrap();
    a.dav.as_ref().unwrap().identity(&a.email)
}

pub(super) fn apply(s: &mut Session, id: Id, listing: Option<DavListing>, reads: Vec<DavRead>) -> Value {
    let server = server_of(s, id);
    let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
    let download =
        DavDownload { account: id, email: "ada@example.org".into(), server, generation, listing, collections: reads, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

fn titles(s: &Session) -> Vec<String> {
    let mut t: Vec<String> = s.mailbox.events.values().filter(|e| e.origin.account != 0).map(|e| e.title.clone()).collect();
    t.sort();
    t
}

#[test]
fn it_asks_what_the_settings_name_and_the_calendars_it_knows() {
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    assert!(s.run("sync.davRequest", &json!({})).is_err(), "no account has a server");
    let (mut s, id) = session();
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["account"], id);
    assert_eq!(ask["ask"]["username"], "ada@example.org", "the account's own name when none is set");
    assert_eq!(ask["ask"]["listHomes"], true, "nothing is known yet");
    assert_eq!(ask["ask"]["homes"], json!(["https://dav.example.org/cal/ada/"]));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["listHomes"], false, "listed a moment ago");
    // Without a token the read is told what is here, so that only what changed is fetched.
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": "\"1\""}]));
    assert_eq!(ask["ask"]["collections"][0]["ctag"], "ctag-1");
    apply(&mut s, id, None, vec![read(vec![], false, true, "tok-1")]);
    let ask = s.run("sync.davRequest", &json!({"relist": true})).unwrap();
    assert_eq!(ask["ask"]["listHomes"], true);
    assert_eq!(ask["ask"]["collections"][0]["syncToken"], "tok-1");
    assert_eq!(ask["ask"]["server"], server_of(&s, id), "the settings the read is made under");
}

#[test]
fn a_first_sync_makes_a_read_only_calendar_and_its_events_under_their_addresses() {
    let (mut s, id) = session();
    let said = apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "tok-1")],
    );
    assert_eq!((said["added"].clone(), said["calendars"].clone(), said["problem"].clone()), (json!(2), json!(1), json!("none")));
    let calendar = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap();
    assert_eq!((calendar.name.as_str(), calendar.rights, calendar.origin.id.as_str()), ("Work", Rights::Read, COLLECTION));
    assert_eq!(titles(&s), vec!["A", "B"]);
    let a = s.mailbox.events.values().find(|e| e.title == "A").unwrap();
    assert_eq!((a.origin.id.as_str(), a.origin.change_key.as_str(), a.calendar), (format!("{COLLECTION}a.ics").as_str(), "\"1\"", calendar.id));
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert_eq!((state.sync_token.as_str(), state.ctag.as_str(), state.read_only), ("tok-1", "ctag-1", false));
    // Taking the same in again changes nothing.
    let again = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], false, true, "tok-1")]);
    assert_eq!((again["added"].clone(), again["updated"].clone()), (json!(0), json!(0)));
    // The calendar is the server's: nothing here can change it yet.
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.account == id && c.rights.can_edit()));
}

#[test]
fn a_delta_changes_adds_and_removes_and_the_token_moves_with_it() {
    let (mut s, id) = session();
    apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "tok-1")],
    );
    let said = apply(
        &mut s,
        id,
        None,
        vec![read(
            vec![change("a.ics", "\"3\"", &event("a", 2, "A renamed")), change("c.ics", "\"4\"", &event("c", 4, "C")), gone("b.ics")],
            false,
            true,
            "tok-2",
        )],
    );
    assert_eq!((said["added"].clone(), said["updated"].clone(), said["removed"].clone()), (json!(1), json!(1), json!(1)));
    assert_eq!(titles(&s), vec!["A renamed", "C"]);
    assert_eq!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token, "tok-2");
}

#[test]
fn a_deletion_is_believed_only_from_a_whole_listing_or_the_servers_own_word() {
    let (mut s, id) = session();
    apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "")],
    );
    // A read without a whole listing leaves what it didn't name alone, however it ended.
    for complete in [false, true] {
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], false, complete, "")]);
        assert_eq!(titles(&s), vec!["A", "B"]);
    }
    // A listing too long to be one is none.
    let mut long = read(vec![], true, false, "");
    long.members = Some((0..=mailcraft_model::dav_down::MAX_RESOURCES).map(|n| format!("{COLLECTION}{n}.ics")).collect());
    apply(&mut s, id, None, vec![long]);
    assert_eq!(titles(&s), vec!["A", "B"]);
    // A whole one removes what isn't in it (even when fetching what changed stopped short).
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, false, "")]);
    assert_eq!(said["removed"], 1);
    assert_eq!(titles(&s), vec!["A"]);
    // And the server's own "gone" does.
    apply(&mut s, id, None, vec![read(vec![gone("a.ics")], false, true, "t")]);
    assert!(titles(&s).is_empty());
}

#[test]
fn a_series_with_changed_and_skipped_occurrences_is_shown_right() {
    let (mut s, id) = session();
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
        BEGIN:VEVENT\r\nUID:s1\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nEXDATE:20261104T100000Z\r\nSUMMARY:Standup\r\nEND:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID:20261103T100000Z\r\nDTSTART:20261103T150000Z\r\nDTEND:20261103T160000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let said = apply(&mut s, id, Some(listing()), vec![read(vec![change("s.ics", "\"1\"", ics)], true, true, "")]);
    assert_eq!(said["added"], 2, "the series and its changed occurrence");
    let master = s.mailbox.events.values().find(|e| e.title == "Standup").unwrap();
    assert_eq!(master.origin.id, format!("{COLLECTION}s.ics"));
    let moved = s.mailbox.events.values().find(|e| e.title == "Moved").unwrap();
    assert_eq!(
        (moved.origin.id.as_str(), moved.origin.series.as_str()),
        (format!("{COLLECTION}s.ics#s1#20261103T100000Z").as_str(), format!("{COLLECTION}s.ics").as_str())
    );
    assert_eq!(moved.start.hour, 15);
    let days: Vec<u8> =
        master.occurrences(Date::new(2026, 11, 1).unwrap(), Date::new(2026, 11, 10).unwrap()).iter().map(|o| o.start.date.day).collect();
    assert_eq!(days, vec![2, 5, 6], "the skipped day and the changed one are not the series'");
    // The same resource again, and then the override gone: the key follows the document.
    let again = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", ics)], false, true, "t")]);
    assert_eq!((again["added"].clone(), again["updated"].clone()), (json!(0), json!(2)), "a new ETag is a new mark on both");
    let plain = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:s1\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let said = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"3\"", plain)], false, true, "t")]);
    assert_eq!(said["removed"], 1);
    assert_eq!(titles(&s), vec!["Standup"]);
}

#[test]
fn a_series_that_repeats_in_a_way_that_cannot_be_kept_is_said_to() {
    let (mut s, id) = session();
    let of = |name: &str, rule: &str| {
        let ics = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:{name}\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:{rule}\r\nSUMMARY:{name}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        change(&format!("{name}.ics"), "\"1\"", &ics)
    };
    let last_working_day = "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1";
    let said = apply(&mut s, id, Some(listing()), vec![read(vec![of("Rent", last_working_day), of("Standup", "FREQ=DAILY")], true, true, "")]);
    assert_eq!(said["messages"], json!(["Rent: shown on the first day only. How it repeats can't be kept."]));
    let days = |title: &str| {
        let event = s.mailbox.events.values().find(|e| e.title == title).unwrap();
        event.occurrences(Date::new(2026, 11, 1).unwrap(), Date::new(2026, 11, 30).unwrap()).len()
    };
    assert_eq!((days("Rent"), days("Standup")), (1, 29));
    // A great many are not all named.
    let (mut s, id) = session();
    let many = ["A", "B", "C", "D", "E"].map(|name| of(name, last_working_day)).to_vec();
    let said = apply(&mut s, id, Some(listing()), vec![read(many, true, true, "")]);
    assert_eq!(said["messages"], json!(["A, B, C, ...: shown on the first day only. How it repeats can't be kept."]));
    // One that is here on some of its days says that instead, each once: not when it comes again as
    // it was (under another ETag), and again when it was changed there.
    let (mut s, id) = session();
    let both = |title: &str| vec![of(title, "FREQ=MONTHLY;BYMONTHDAY=2,16"), of("Work", last_working_day)];
    let said = apply(&mut s, id, Some(listing()), vec![read(both("Club"), true, true, "")]);
    let first = "Work: shown on the first day only. How it repeats can't be kept.";
    assert_eq!(said["messages"], json!([first, "Club: shown on some of its days only. How it repeats can't be kept."]));
    let mut again = both("Club");
    again.iter_mut().for_each(|c| c.etag = "\"2\"".into());
    let said = apply(&mut s, id, None, vec![read(again, false, true, "")]);
    assert_eq!((said["updated"].as_u64(), &said["messages"]), (Some(2), &json!([])));
    // Nor when it is read again though the server has it as it was (its ETag gone from here).
    s.mailbox.events.values_mut().for_each(|e| std::sync::Arc::make_mut(e).origin.change_key.clear());
    let mut again = both("Club");
    again.iter_mut().for_each(|c| c.etag = "\"2\"".into());
    let said = apply(&mut s, id, None, vec![read(again, false, true, "")]);
    assert_eq!((said["updated"].as_u64(), &said["messages"]), (Some(2), &json!([])));
    // One that happened once, and begins to repeat on the server.
    // (Without a zone, which a series would keep, it is otherwise the same event.)
    let hourly = of("Call", "FREQ=HOURLY").raw.unwrap().replace("00Z\r\n", "00\r\n");
    let once = hourly.replace("RRULE:FREQ=HOURLY\r\n", "");
    let said = apply(&mut s, id, None, vec![read(vec![change("Call.ics", "\"1\"", &once)], false, true, "")]);
    assert_eq!(said["messages"], json!([]));
    let said = apply(&mut s, id, None, vec![read(vec![change("Call.ics", "\"2\"", &hourly)], false, true, "")]);
    assert_eq!(said["messages"], json!(["Call: shown on the first day only. How it repeats can't be kept."]));
}

/// A changed title that waits for a series an earlier version read as being on other days goes up all
/// the same: the server changed nothing. When the server has another title by then, it is as on any
/// other event: the change is given up, and said.
#[test]
fn a_change_that_waits_outlasts_another_reading_of_the_same_rule() {
    use mailcraft_model::Event;
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    for theirs in ["Miete", "Miete (neu)"] {
        let (mut s, id, e, dir) = theirs_kept("waits-reader");
        let rent = |title: &str| event("a", 22, title).replace("20261122", "20261031").replace("END:VEVENT", "RRULE:FREQ=MONTHLY\r\nEND:VEVENT");
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &rent("Miete"))], false, true, "t2")]);
        let read_now = s.mailbox.event(e).unwrap().clone();
        assert!(read_now.recurrence.as_ref().unwrap().skip_short_months);
        // As an earlier version had it, and the change made with it.
        let mut before = read_now.clone();
        before.recurrence = Some(mailcraft_model::Recurrence::every(mailcraft_model::Freq::Monthly));
        *s.mailbox.event_mut(e).unwrap() = Event { title: "Meins".into(), ..before.clone() };
        s.mailbox.event_changes.push(EventChange {
            account: id,
            kind: EventChangeKind::Update,
            event: e,
            remote: before.origin.id.clone(),
            base: Some(Box::new(before)),
            ..Default::default()
        });
        s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().reader = 0;
        apply(&mut s, id, None, vec![read(vec![], false, true, "t3")]);
        let etag = if theirs == "Miete" { "\"8\"" } else { "\"9\"" };
        let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", etag, &rent(theirs))], true, true, "t4")]);
        let (up, here) = (updates(&mut s, id), s.mailbox.event(e).unwrap().clone());
        assert_eq!(here.recurrence, read_now.recurrence);
        if theirs == "Miete" {
            assert_eq!((said["kept"].clone(), here.title.as_str()), (json!([]), "Meins"));
            assert!(up.len() == 1 && up[0].etag == etag && up[0].body.contains("SUMMARY:Meins"), "{up:?}");
            assert!(up[0].body.contains("RRULE:FREQ=MONTHLY\r\n"), "{up:?}");
        } else {
            assert_eq!((said["kept"].clone(), here.title.as_str(), up.len()), (json!(["Miete"]), theirs, 0));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// How a series repeats was changed here and there, and nothing says on which version: the server's
/// stays, and the owner is told. What an earlier try made of it is no change of the server's, and
/// taking that back here goes up.
#[test]
fn another_reading_of_a_rule_hides_no_change_of_it() {
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    use mailcraft_model::{Event, Freq, Recurrence};
    let every = |freq| Some(Recurrence::every(freq));
    for tried in [false, true] {
        let (mut s, id, e, dir) = theirs_kept("rule-both");
        let rent = |rule: &str| event("a", 22, "Miete").replace("END:VEVENT", &format!("RRULE:{rule}\r\nEND:VEVENT"));
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &rent("FREQ=MONTHLY"))], false, true, "t2")]);
        let mut base = s.mailbox.event(e).unwrap().clone();
        base.origin.change_key = String::new();
        let here = if tried { base.clone() } else { Event { recurrence: every(Freq::Daily), ..base.clone() } };
        *s.mailbox.event_mut(e).unwrap() = here;
        let sent = Event { recurrence: every(Freq::Yearly), ..base.clone() };
        s.mailbox.event_changes.push(EventChange {
            account: id,
            kind: EventChangeKind::Update,
            event: e,
            remote: base.origin.id.clone(),
            base: Some(Box::new(base)),
            tried: if tried { vec![sent] } else { Vec::new() },
            ..Default::default()
        });
        let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &rent("FREQ=YEARLY"))], false, true, "t3")]);
        let (up, freq) = (updates(&mut s, id), s.mailbox.event(e).unwrap().recurrence.as_ref().unwrap().freq);
        if tried {
            assert_eq!((said["kept"].clone(), freq), (json!([]), Freq::Monthly));
            assert!(up.len() == 1 && up[0].etag == "\"9\"" && up[0].body.contains("RRULE:FREQ=MONTHLY"), "{up:?}");
        } else {
            assert_eq!((said["kept"].clone(), freq, up.len()), (json!(["Miete"]), Freq::Yearly, 0));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A series that an earlier version read as being on other days is put right though nothing changed
/// on the server, once; it stays the same event, and so does what waits to be sent.
#[test]
fn events_read_by_an_earlier_version_are_read_again_once() {
    let (mut s, id, e, dir) = theirs_kept("earlier-reader");
    let doc = crate::dav_raw::read(s.path.as_deref().unwrap(), id, &format!("{COLLECTION}a.ics"), "").unwrap();
    let rent = event("rent", 22, "Miete").replace("END:VEVENT", "RRULE:FREQ=MONTHLY;BYMONTHDAY=8,22\r\nEND:VEVENT");
    apply(&mut s, id, None, vec![read(vec![change("rent.ics", "\"1\"", &rent)], false, true, "t2")]);
    let series = s.mailbox.events.values().find(|e| e.title == "Miete").unwrap().id;
    let right = s.mailbox.event(series).unwrap().clone();
    assert!(right.recurrence.as_ref().unwrap().partly);
    // As it was read before.
    let wrong = s.mailbox.event_mut(series).unwrap();
    wrong.recurrence = Some(mailcraft_model::Recurrence::every(mailcraft_model::Freq::Weekly));
    s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().reader = 0;
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();

    apply(&mut s, id, None, vec![read(vec![], false, true, "t3")]);
    let ask = s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"]["collections"][0].clone();
    assert!(ask["syncToken"].as_str().unwrap_or("").is_empty() && ask["known"].as_array().is_none_or(Vec::is_empty), "read whole: {ask}");
    let whole = || vec![change("a.ics", "\"7\"", &doc), change("rent.ics", "\"1\"", &rent)];
    let said = apply(&mut s, id, None, vec![read(whole(), true, true, "t4")]);
    assert_eq!(s.mailbox.event(series), Some(&right));
    assert_eq!(said["messages"], json!(["Miete: shown on some of its days only. How it repeats can't be kept."]));
    assert_eq!((said["added"].as_u64(), said["removed"].as_u64()), (Some(0), Some(0)));
    assert_eq!(s.mailbox.event(e).unwrap().title, "Meins");
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].etag == "\"7\"" && up[0].body.contains("SUMMARY:Meins"), "{up:?}");
    // Once: the next taking-in leaves the ETags alone, and says nothing.
    let said = apply(&mut s, id, None, vec![read(vec![], false, true, "t5")]);
    assert_eq!((&said["messages"], s.mailbox.event(series)), (&json!([]), Some(&right)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_meeting_is_shown_with_its_people_and_the_owner_as_a_guest() {
    let (mut s, id) = session();
    let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nSUMMARY:Review\r\nORGANIZER:mailto:grace@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("m.ics", "\"1\"", ics)], true, true, "")]);
    let m = s.mailbox.events.values().find(|e| e.title == "Review").unwrap();
    assert!(m.origin.guest && m.is_meeting() && m.organizer.is_some());
}

#[test]
fn an_address_off_the_collection_or_the_origin_is_never_taken_in() {
    let (mut s, id) = session();
    let raw = event("x", 2, "Stolen");
    let bad = |href: &str| DavChange { href: href.into(), etag: "\"1\"".into(), raw: Some(raw.clone()), gone: false };
    let reads = vec![read(
        vec![
            bad("https://dav.example.org/cal/ada/other/x.ics"),
            bad("https://evil.example.net/cal/ada/work/x.ics"),
            bad("https://dav.example.org/cal/ada/work/../other/x.ics"),
            bad("https://dav.example.org/cal/ada/work/%2e%2e/other/x.ics"),
            bad("https://dav.example.org/cal/ada/work/"),
            bad("http://dav.example.org/cal/ada/work/x.ics"),
            bad("https://outlook.office365.com/cal/ada/work/x.ics"),
            change("ok.ics", "\"1\"", &event("ok", 2, "Fine")),
        ],
        false,
        true,
        "t",
    )];
    let said = apply(&mut s, id, Some(listing()), reads);
    assert_eq!(titles(&s), vec!["Fine"]);
    assert!(said["skipped"].as_u64().unwrap() >= 7);
    // A collection that isn't the account's, or is on a server the settings don't name, is not read.
    let mut elsewhere = read(vec![change("y.ics", "\"1\"", &event("y", 2, "Y"))], false, true, "t");
    elsewhere.href = "https://evil.example.net/cal/x/".into();
    apply(&mut s, id, None, vec![elsewhere]);
    assert_eq!(titles(&s), vec!["Fine"]);
    // Nor does a listing make a calendar of one.
    let mut l = listing();
    l.calendars.push(mailcraft_model::DavCalendar { href: "https://evil.example.net/cal/x/".into(), name: "Evil".into(), ..Default::default() });
    l.calendars.push(mailcraft_model::DavCalendar { href: "https://outlook.office365.com/cal/x/".into(), name: "MS".into(), ..Default::default() });
    apply(&mut s, id, Some(l), vec![]);
    assert!(s.mailbox.calendars.iter().all(|c| c.name != "Evil" && c.name != "MS"));
}

#[test]
fn a_calendar_the_server_stops_listing_goes_with_its_events_but_only_from_a_complete_listing() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let mut empty = DavListing { complete: false, ..Default::default() };
    apply(&mut s, id, Some(empty.clone()), vec![]);
    assert_eq!(titles(&s), vec!["A"]);
    empty.complete = true;
    apply(&mut s, id, Some(empty), vec![]);
    assert!(titles(&s).is_empty() && !s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    assert!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.is_empty());
}

#[test]
fn a_calendar_of_the_mailbox_stays_where_new_events_go() {
    let (mut s, id) = session();
    let own = s.mailbox.calendars.len();
    apply(&mut s, id, Some(listing()), vec![]);
    assert_eq!(s.mailbox.calendars.len(), own + 1, "the mailbox's own calendar is not taken for the server's");
}

#[test]
fn putting_the_server_away_or_changing_it_takes_what_it_gave() {
    let dir = std::env::temp_dir().join(format!("mc-dav-away-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    // (With a mailbox file, so that the server's document is kept and its event may be changed.)
    s.path = Some(dir.join("mailbox.mailcraft"));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let calendar = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap().id;
    let a = s.mailbox.events.values().find(|e| e.title == "A").unwrap().id;
    // New, changed and deleted, they go up (D6).
    s.run("calendar.new", &json!({"title": "Mine", "start": "2026-11-05T09:00", "calendar": calendar})).unwrap();
    s.run("calendar.edit", &json!({"id": a, "title": "Mine"})).unwrap();
    s.run("calendar.delete", &json!({"id": a})).unwrap();
    s.run("account.davSet", &json!({"id": id, "username": "grace", "discard": true})).unwrap();
    assert!(!titles(&s).contains(&"A".to_string()));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    s.run("account.davOff", &json!({"id": id})).unwrap();
    assert!(titles(&s).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn documents_are_kept_as_they_came_within_their_caps_and_go_with_their_event() {
    let dir = std::env::temp_dir().join(format!("mc-dav-raw-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let (mut s, id) = session();
    s.path = Some(file.clone());
    let a = format!("{COLLECTION}a.ics");
    let kept = event("a", 2, "A");
    let big = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:big\r\nDTSTART:20261103T100000Z\r\nDTEND:20261103T110000Z\r\nSUMMARY:Big\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        "x".repeat(1_100_000)
    );
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &kept), change("big.ics", "\"2\"", &big)], true, true, "")]);
    assert_eq!(crate::dav_raw::read(&file, id, &a, "").as_deref(), Some(kept.as_str()), "kept whole, as it came");
    assert!(!crate::dav_raw::has(&file, id, &format!("{COLLECTION}big.ics"), ""), "over a megabyte: not kept");
    assert!(titles(&s).contains(&"Big".to_string()), "but shown, read-only, from its parsed fields");
    // A new version replaces it; a deletion takes it away.
    let newer = event("a", 2, "A again");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"3\"", &newer)], false, true, "t")]);
    assert_eq!(crate::dav_raw::read(&file, id, &a, "").as_deref(), Some(newer.as_str()));
    apply(&mut s, id, None, vec![read(vec![gone("a.ics")], false, true, "t")]);
    assert!(!crate::dav_raw::has(&file, id, &a, ""));
    // Another server: all of it goes.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"4\"", &kept)], false, true, "t")]);
    s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
    assert!(!crate::dav_raw::has(&file, id, &a, ""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_account_keeps_at_most_sixty_four_megabytes_and_lets_the_oldest_past_events_go_first() {
    let dir = std::env::temp_dir().join(format!("mc-dav-cap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let doc = "y".repeat(1_000_000);
    let hrefs: Vec<String> = (0..70).map(|i| format!("{COLLECTION}{i}.ics")).collect();
    // Document i is of an event that ended at time i.
    let ends: std::collections::HashMap<String, i64> = hrefs.iter().enumerate().map(|(i, h)| (crate::dav_raw::name_of(h), i as i64)).collect();
    let asked = std::cell::Cell::new(0);
    let mut store = crate::dav_raw::Store::open(&file, 1);
    for href in &hrefs {
        assert!(store.keep(href, "", &doc, ends[&crate::dav_raw::name_of(href)], &|| {
            asked.set(asked.get() + 1);
            ends.clone()
        }));
    }
    assert!(asked.get() < 70, "the events are looked at when there is no room, not at every document");
    let kept: Vec<bool> = hrefs.iter().map(|h| crate::dav_raw::has(&file, 1, h, "")).collect();
    let count = kept.iter().filter(|k| **k).count();
    assert!(count as u64 * 1_000_000 <= crate::dav_raw::MAX_ACCOUNT_RAW && count >= 55, "{count}");
    assert!(!kept[0] && kept[69], "the oldest went, the newest stayed");
    // Another account's budget is its own, and a document over the cap is never kept.
    assert!(!crate::dav_raw::Store::open(&file, 2).keep("x", "", &"z".repeat(crate::dav_raw::MAX_RAW + 1), 0, &|| ends.clone()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn junk_and_a_wrong_account_are_refused_and_change_nothing() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    for junk in [
        json!({}),
        json!({"result": 5}),
        json!({"result": {"problem": "bogus"}}),
        json!({"result": {"account": 999}}),
        json!({"result": {"account": id, "email": "other@example.org"}}),
    ] {
        assert!(s.run("sync.applyDav", &junk).is_err(), "{junk}");
    }
    assert_eq!(titles(&s), vec!["A"]);
    for hostile in [
        "BEGIN:VCALENDAR",
        "\u{0}\u{1}",
        &"BEGIN:VEVENT\r\n".repeat(5_000),
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:99999999T999999\r\nEND:VEVENT\r\nEND:VCALENDAR",
    ] {
        let said = apply(&mut s, id, None, vec![read(vec![change("h.ics", "\"9\"", hostile)], false, true, "t")]);
        assert!(said["problem"] == "none", "{said}");
    }
    let mut bad = read(vec![], false, true, "t".repeat(5_000).as_str());
    bad.ctag = "c".repeat(5_000);
    apply(&mut s, id, None, vec![bad]);
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert!(state.sync_token.is_empty() && state.ctag != "c".repeat(5_000));
}

#[test]
fn the_problem_and_the_wait_are_answered_and_the_wait_is_capped() {
    let (mut s, id) = session();
    let download = DavDownload {
        account: id,
        email: "ada@example.org".into(),
        server: server_of(&s, id),
        problem: DavProblem::Busy,
        wait: 99_999,
        ..Default::default()
    };
    let said = s.run("sync.applyDav", &json!({"result": download})).unwrap();
    assert_eq!((said["problem"].clone(), said["wait"].clone()), (json!("busy"), json!(600)));
}

fn graph_data(s: &mut Session, account: Id) -> (Id, Id) {
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    use mailcraft_model::{Calendar, Event, Origin, Task};
    let calendar = s.mailbox.alloc_id();
    s.mailbox.calendars.push(Calendar {
        id: calendar,
        name: "Graph calendar".into(),
        origin: Origin { account, id: "AAMkGraphCalendar".into(), ..Default::default() },
        ..Default::default()
    });
    let event = s
        .mailbox
        .add_event(Event {
            title: "Graph meeting".into(),
            calendar,
            origin: Origin { account, id: "AAMkGraphEvent".into(), change_key: "ck".into(), ..Default::default() },
            ..Default::default()
        })
        .unwrap();
    s.mailbox.event_changes.push(EventChange {
        account,
        kind: EventChangeKind::Update,
        event,
        remote: "AAMkGraphEvent".into(),
        ..Default::default()
    });
    let task = s.mailbox.add_task(Task {
        title: "Graph task".into(),
        origin: Origin { account, id: "AAMkTask".into(), ..Default::default() },
        ..Default::default()
    });
    (event, task)
}

#[test]
fn putting_the_server_away_or_changing_it_leaves_what_microsoft_gave_the_account() {
    for how in ["off", "server"] {
        let (mut s, id) = session();
        apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
        let (graph_event, graph_task) = graph_data(&mut s, id);
        let calendars = s.mailbox.calendars.len();
        if how == "off" {
            s.run("account.davOff", &json!({"id": id})).unwrap();
        } else {
            s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
        }
        assert!(!titles(&s).contains(&"A".to_string()), "{how}: the server's own goes");
        assert!(!s.mailbox.calendars.iter().any(|c| c.origin.id == COLLECTION), "{how}");
        assert_eq!(s.mailbox.calendars.len(), calendars - 1, "{how}: only its calendar");
        assert!(s.mailbox.calendars.iter().any(|c| c.origin.id == "AAMkGraphCalendar"), "{how}");
        assert!(s.mailbox.event(graph_event).is_some(), "{how}: Graph's event stays");
        assert!(s.mailbox.event_changes.iter().any(|c| c.event == graph_event), "{how}: and what waits to be sent for it");
        assert!(s.mailbox.tasks.contains_key(&graph_task), "{how}: and its to-dos");
    }
}

#[test]
fn each_account_with_a_server_has_its_turn() {
    let (mut s, first) = session();
    let second = s
        .run(
            "account.add",
            &json!({"email": "grace@example.org", "incoming": {"host": "imap2.example.org"}, "outgoing": {"host": "smtp2.example.org"}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": second, "calendarHomes": ["https://dav2.example.org/cal/grace/"]})).unwrap();
    let mut order: Vec<u64> = Vec::new();
    for _ in 0..4 {
        order.push(s.run("sync.davRequest", &json!({})).unwrap()["ask"]["account"].as_u64().unwrap());
    }
    assert_eq!(order[0], first);
    assert_eq!(order[1], second, "the one asked longest ago is next");
    assert_eq!(order[..2], order[2..]);
    // An account can still be named.
    assert_eq!(s.run("sync.davRequest", &json!({"account": second})).unwrap()["ask"]["account"], second);
    s.run("account.davOff", &json!({"id": first})).unwrap();
    assert_eq!(s.run("sync.davRequest", &json!({})).unwrap()["ask"]["account"], second);
}

#[test]
fn five_thousand_changes_look_at_the_documents_folder_once() {
    let dir = std::env::temp_dir().join(format!("mc-dav-five-thousand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("mailbox.mailcraft"));
    apply(&mut s, id, Some(listing()), vec![]);
    let changes: Vec<DavChange> =
        (0..5_000).map(|i| change(&format!("{i}.ics"), "\"1\"", &event(&format!("u{i}"), 2 + (i % 25) as u32, "E"))).collect();
    // (Work is counted, not timed: a disk's speed is not the code's.)
    let before = crate::dav_raw::LISTINGS.with(|n| n.get());
    let out = apply(&mut s, id, None, vec![read(changes, true, true, "t")]);
    assert_eq!(out["added"], 5_000);
    assert_eq!(crate::dav_raw::LISTINGS.with(|n| n.get()) - before, 1, "the folder is listed once for the read, not for each change");
    // (The writing is done on the documents' own thread: what is on disk is looked at once it is.)
    crate::dav_raw::settle();
    assert_eq!(std::fs::read_dir(crate::store::dav_dir(s.path.as_ref().unwrap()).join(id.to_string())).unwrap().count(), 5_000);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_oldest_events_of_this_run_go_first_when_the_documents_do_not_fit() {
    let dir = std::env::temp_dir().join(format!("mc-dav-evict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let (mut s, id) = session();
    s.path = Some(file.clone());
    // 70 documents of almost a megabyte in one read: event i is in the year 2000 + i.
    let doc = |i: usize| {
        format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u{i}\r\nDTSTART:{y}0601T100000Z\r\nDTEND:{y}0601T110000Z\r\nSUMMARY:E{i}\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            "x".repeat(990_000),
            y = 2000 + i
        )
    };
    let changes: Vec<DavChange> = (0..70).map(|i| change(&format!("{i}.ics"), "\"1\"", &doc(i))).collect();
    apply(&mut s, id, Some(listing()), vec![read(changes, true, true, "")]);
    let has = |i: usize| crate::dav_raw::has(&file, id, &format!("{COLLECTION}{i}.ics"), "");
    assert!(!has(0) && !has(1), "the oldest of what this read brought went");
    assert!(has(69) && has(68), "the newest stayed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_an_account_takes_its_kept_documents() {
    let dir = std::env::temp_dir().join(format!("mc-dav-remove-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let (mut s, id) = session();
    s.path = Some(file.clone());
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    assert!(crate::dav_raw::has(&file, id, &format!("{COLLECTION}a.ics"), ""));
    s.run(
        "account.add",
        &json!({"email": "grace@example.org", "incoming": {"host": "imap2.example.org"}, "outgoing": {"host": "smtp2.example.org"}}),
    )
    .unwrap();
    s.run("account.remove", &json!({"id": id})).unwrap();
    assert!(!crate::dav_raw::has(&file, id, &format!("{COLLECTION}a.ics"), ""));
    crate::dav_raw::settle();
    assert!(!crate::store::dav_dir(&file).join(id.to_string()).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_mailbox_keeps_a_calendar_of_its_own_when_the_server_goes() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![]);
    // Only the server's calendar, and a copy of one on the web (which is nobody's to put events in).
    s.mailbox.calendars.retain(|c| c.origin.account == id);
    let copy = s.mailbox.alloc_id();
    s.mailbox.calendars.push(mailcraft_model::Calendar {
        id: copy,
        name: "Holidays".into(),
        subscription: Some(mailcraft_model::subscription::Subscription::default()),
        ..Default::default()
    });
    s.run("account.davOff", &json!({"id": id})).unwrap();
    assert!(
        s.mailbox.calendars.iter().any(|c| c.origin.is_local() && c.subscription.is_none()),
        "a calendar of the mailbox's own is left: {:?}",
        s.mailbox.calendars.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
}

#[test]
fn what_is_here_without_an_etag_is_named_in_what_is_asked_so_that_it_is_not_fetched_again() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "", &event("a", 2, "A"))], true, true, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": ""}]));
}

#[test]
fn accounts_named_to_skip_are_passed_over() {
    let (mut s, first) = session();
    let second = s
        .run(
            "account.add",
            &json!({"email": "grace@example.org", "incoming": {"host": "imap2.example.org"}, "outgoing": {"host": "smtp2.example.org"}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": second, "calendarHomes": ["https://dav2.example.org/cal/grace/"]})).unwrap();
    for _ in 0..3 {
        assert_eq!(s.run("sync.davRequest", &json!({"skip": [first]})).unwrap()["ask"]["account"], second);
    }
    assert!(s.run("sync.davRequest", &json!({"skip": [first, second]})).is_err());
}

#[test]
fn a_document_older_than_everything_held_makes_no_room_and_is_not_kept() {
    let dir = std::env::temp_dir().join(format!("mc-dav-newest-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let doc = "y".repeat(1_000_000);
    let hrefs: Vec<String> = (0..70).map(|i| format!("{COLLECTION}{i}.ics")).collect();
    // Newest first: document 0 is of the event that ends last.
    let ends: std::collections::HashMap<String, i64> =
        hrefs.iter().enumerate().map(|(i, h)| (crate::dav_raw::name_of(h), 1_000 - i as i64)).collect();
    let mut store = crate::dav_raw::Store::open(&file, 1);
    let kept: Vec<bool> = hrefs.iter().map(|h| store.keep(h, "", &doc, ends[&crate::dav_raw::name_of(h)], &|| ends.clone())).collect();
    assert!(kept[0] && kept[10], "the newest are kept");
    assert!(!kept[69] && !crate::dav_raw::has(&file, 1, &hrefs[69], ""), "the oldest has no room made by throwing out newer ones");
    assert!(crate::dav_raw::has(&file, 1, &hrefs[0], ""), "and nothing newer was thrown out for it");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Folders made read-only by a test, made writable again when it ends, whatever happens in it.
#[cfg(unix)]
struct Locked(Vec<std::path::PathBuf>);

#[cfg(unix)]
impl Locked {
    /// Makes `folder` one whose entries the computer won't let go of; false (and nothing locked)
    /// when this user can remove them anyway, as the superuser can.
    fn down(&mut self, folder: &std::path::Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        self.0.push(folder.to_path_buf());
        let refused = std::fs::File::create(folder.join("probe")).is_err();
        if !refused {
            eprintln!("SKIPPED: permissions don't bind this user (the superuser), so nothing is refused");
        }
        refused
    }

    fn up(&mut self, folder: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for Locked {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for folder in &self.0 {
            let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755));
        }
    }
}

/// A mailbox file in a folder of its own, removed with the guard.
#[cfg(unix)]
struct Scratch(std::path::PathBuf);

#[cfg(unix)]
impl Scratch {
    fn new(name: &str) -> Scratch {
        // (Numbered, so that it is no other test's folder, whatever that one is called.)
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mc-dav-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Refusals are kept under the mailbox's resolved folder: the scratch is spelled that way.
        Scratch(std::fs::canonicalize(&dir).unwrap())
    }

    fn file(&self) -> std::path::PathBuf {
        self.0.join("mailbox.mailcraft")
    }
}

#[cfg(unix)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn with_documents(name: &str) -> (Scratch, Session, Id) {
    let scratch = Scratch::new(name);
    let (mut s, id) = session();
    s.path = Some(scratch.file());
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    crate::dav_raw::settle();
    (scratch, s, id)
}

#[cfg(unix)]
fn remove_account(s: &mut Session, id: Id) {
    s.run(
        "account.add",
        &json!({"email": "grace@example.org", "incoming": {"host": "imap2.example.org"}, "outgoing": {"host": "smtp2.example.org"}}),
    )
    .unwrap();
    s.run("account.remove", &json!({"id": id})).unwrap();
    crate::dav_raw::settle();
}

#[cfg(unix)]
fn said_lines(s: &mut Session) -> Vec<String> {
    let said = s.take_refused_documents();
    said.named.into_iter().chain(said.more).map(|d| d.said).collect()
}

#[cfg(unix)]
fn leftovers(file: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(crate::store::dav_dir(file))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

#[cfg(unix)]
#[test]
fn a_removal_the_computer_refuses_is_said_after_other_commands_and_tried_again_by_any_opener() {
    let (scratch, mut s, id) = with_documents("refused");
    let file = scratch.file();
    let kept = crate::store::dav_dir(&file).join(id.to_string());
    let mut locked = Locked(Vec::new());
    if !locked.down(&kept) {
        return;
    }
    remove_account(&mut s, id);
    let names = leftovers(&file);
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].starts_with(&format!("{id}.gone-")), "the folder was put out of every account's way: {names:?}");
    let gone = crate::store::dav_dir(&file).join(&names[0]);
    locked.0.push(gone.clone());
    // Send/Receive of an Exchange or JMAP account runs commands, and the window writes its status
    // bar: nothing of that takes the refusal.
    s.run("account.list", &json!({})).unwrap();
    let said = said_lines(&mut s);
    assert!(said.iter().any(|l| l.contains(&gone.display().to_string())), "with where the documents are: {said:?}");
    assert!(said_lines(&mut s).is_empty(), "said once");
    locked.up(&gone);
    crate::cmd::file::after_opening(&mut s);
    crate::dav_raw::settle();
    assert!(leftovers(&file).is_empty(), "any opener, with nobody asked");
    assert!(said_lines(&mut s).is_empty());
}

#[cfg(unix)]
#[test]
fn a_folder_the_computer_will_not_even_rename_is_emptied_where_it_is_and_said() {
    let (scratch, mut s, id) = with_documents("renamed");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    let mut locked = Locked(Vec::new());
    if !locked.down(&root) {
        return;
    }
    let doc = root.join(id.to_string()).join(crate::dav_raw::name_of(&format!("{COLLECTION}a.ics")));
    remove_account(&mut s, id);
    assert_eq!(leftovers(&file), [id.to_string()]);
    assert!(!doc.exists(), "what could be removed where it is was, though the folder could not be moved");
    let said = said_lines(&mut s);
    assert!(said.iter().any(|l| l.contains(&root.join(id.to_string()).display().to_string())), "{said:?}");
    locked.up(&root);
    crate::cmd::file::after_opening(&mut s);
    crate::dav_raw::settle();
    assert_eq!(leftovers(&file), [id.to_string()], "said, not tried again by an opener: the folder of an account that may be set up again");
}

#[cfg(unix)]
#[test]
fn what_forget_could_not_let_go_of_goes_with_the_next_whole_reading_and_the_account_keeps_its_server() {
    let (scratch, mut s, id) = with_documents("forget");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    let doc = root.join(id.to_string()).join(crate::dav_raw::name_of(&format!("{COLLECTION}a.ics")));
    let mut locked = Locked(Vec::new());
    if !locked.down(&root) || !locked.down(&root.join(id.to_string())) {
        return;
    }
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    crate::dav_raw::settle();
    assert!(doc.exists(), "refused");
    assert!(said_lines(&mut s).iter().any(|l| l.contains(&root.join(id.to_string()).display().to_string())));
    locked.up(&root);
    locked.up(&root.join(id.to_string()));
    crate::cmd::file::after_opening(&mut s);
    crate::dav_raw::settle();
    assert!(doc.exists(), "the account keeps its server: its folder is not an orphan");
    apply(&mut s, id, Some(listing()), vec![read(vec![], true, true, "")]);
    crate::dav_raw::settle();
    assert!(!doc.exists(), "the documents no event names are let go of by the next whole reading");
}

#[cfg(unix)]
#[test]
fn a_folder_that_is_not_there_is_no_error() {
    let (scratch, mut s, id) = with_documents("missing");
    let file = scratch.file();
    std::fs::remove_dir_all(crate::store::dav_dir(&file).join(id.to_string())).unwrap();
    remove_account(&mut s, id);
    assert!(said_lines(&mut s).is_empty());
    crate::dav_raw::drop_all(&file, 99);
    crate::dav_raw::settle();
    assert!(said_lines(&mut s).is_empty());
    std::fs::remove_dir_all(crate::store::dav_dir(&file)).unwrap();
    crate::dav_raw::drop_all(&file, id);
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    assert!(said_lines(&mut s).is_empty(), "nor is a mailbox that has no folder of documents");
}

/// A refusal recorded while the mailbox was opened by one spelling of its path is found by
/// another, and made good by a third (#3059 review): one key for the same place.
#[cfg(unix)]
#[test]
fn a_refusal_is_found_however_the_mailbox_path_is_spelled() {
    let scratch = Scratch::new("spelling");
    let file = scratch.file();
    std::fs::create_dir_all(scratch.0.join("sub")).unwrap();
    std::os::unix::fs::symlink(&scratch.0, scratch.0.join("linked")).unwrap();
    let dotted = scratch.0.join("sub").join("..").join("mailbox.mailcraft");
    let linked = scratch.0.join("linked").join("mailbox.mailcraft");
    let outside = scratch.0.join("outside");
    std::fs::create_dir_all(outside.join("2")).unwrap();
    std::os::unix::fs::symlink(&outside, crate::store::dav_dir(&file)).unwrap();
    let place = crate::dav_raw::place;
    crate::dav_raw::drop_all(&place(&dotted), 2);
    crate::dav_raw::settle();
    assert_eq!(crate::dav_raw::take_refused(&place(&linked)).folders.len(), 1, "recorded by one spelling, found by another");
    crate::dav_raw::drop_all(&place(&linked), 2);
    crate::dav_raw::drop_all(&place(&dotted), 2);
    crate::dav_raw::settle();
    assert_eq!(crate::dav_raw::take_refused(&place(&file)).folders.len(), 1, "the same folder by two spellings is one refusal");
}

/// A mailbox opened through a link, with a folder on its way out that is refused: the refusal is
/// recorded when it opens. (The scratch `linked` leads to `outer/real`.)
#[cfg(unix)]
fn opened_with_a_refusal(scratch: &Scratch, locked: &mut Locked) -> Option<Session> {
    let real = scratch.0.join("outer").join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, scratch.0.join("linked")).unwrap();
    let stuck = crate::store::dav_dir(&real.join("mailbox.mailcraft")).join("5.gone-1-2-3");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("doc"), "d").unwrap();
    if !locked.down(&stuck) {
        return None;
    }
    let mut s = Session::empty();
    s.path = Some(scratch.0.join("linked").join("mailbox.mailcraft"));
    crate::cmd::file::after_opening(&mut s);
    crate::dav_raw::settle();
    Some(s)
}

/// The mailbox's place is worked out once, when it opens: a refusal recorded then is still found
/// when its folder can no longer be resolved, as when the permissions above it change meanwhile
/// (#3059 review).
#[cfg(unix)]
#[test]
fn a_refusal_is_found_when_the_mailbox_folder_can_no_longer_be_resolved() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("place-once");
    let mut locked = Locked(Vec::new());
    let Some(mut s) = opened_with_a_refusal(&scratch, &mut locked) else { return };
    let outer = scratch.0.join("outer");
    std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o000)).unwrap();
    locked.0.insert(0, outer.clone());
    let refused = s.take_refused_documents();
    locked.up(&outer);
    assert_eq!(refused.named.len(), 1, "found under the place it was recorded under");
}

/// Saved elsewhere, the mailbox takes the refusals not yet said along (#3059 review).
#[cfg(unix)]
#[test]
fn a_refusal_not_yet_said_moves_with_the_mailbox_saved_elsewhere() {
    let scratch = Scratch::new("place-moved");
    let mut locked = Locked(Vec::new());
    let Some(mut s) = opened_with_a_refusal(&scratch, &mut locked) else { return };
    std::fs::create_dir_all(scratch.0.join("copy")).unwrap();
    s.run("file.save", &json!({"path": scratch.0.join("copy").join("mailbox.mailcraft").to_string_lossy()})).unwrap();
    assert_eq!(s.take_refused_documents().named.len(), 1, "said where the mailbox is kept now");
}

/// A clean-up queued before a save elsewhere records its refusal under the old place; the save
/// waits for it, so the warning moves with the mailbox (#3059 review).
#[cfg(unix)]
#[test]
fn a_cleanup_queued_before_a_save_elsewhere_has_its_refusal_moved_too() {
    let scratch = Scratch::new("place-moved-late");
    let mut locked = Locked(Vec::new());
    let Some(mut s) = opened_with_a_refusal(&scratch, &mut locked) else { return };
    assert_eq!(s.take_refused_documents().named.len(), 1);
    let path = s.mailbox_place().unwrap();
    let (hold, release) = std::sync::mpsc::channel::<()>();
    crate::dav_raw::queue(Box::new(move || {
        let _ = release.recv();
    }));
    crate::dav_raw::retry_removals(&path);
    let later = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let _ = hold.send(());
    });
    std::fs::create_dir_all(scratch.0.join("copy")).unwrap();
    s.run("file.save", &json!({"path": scratch.0.join("copy").join("mailbox.mailcraft").to_string_lossy()})).unwrap();
    later.join().unwrap();
    assert_eq!(s.take_refused_documents().named.len(), 1, "recorded late, said where the mailbox is kept now");
}

#[cfg(unix)]
#[test]
fn a_documents_folder_that_is_a_link_is_never_followed() {
    let scratch = Scratch::new("link");
    let file = scratch.file();
    let outside = scratch.0.join("outside");
    std::fs::create_dir_all(outside.join("2")).unwrap();
    std::fs::create_dir_all(outside.join("3.gone-1-2-3")).unwrap();
    std::os::unix::fs::symlink(&outside, crate::store::dav_dir(&file)).unwrap();
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    assert!(crate::dav_raw::take_refused(&file).folders.is_empty(), "nothing to do at an opening, and nothing said");
    crate::dav_raw::drop_all(&file, 2);
    crate::dav_raw::settle();
    assert!(outside.join("2").exists() && outside.join("3.gone-1-2-3").exists());
    let refused = crate::dav_raw::take_refused(&file);
    assert_eq!(refused.folders, [crate::dav_raw::Refused { folder: crate::store::dav_dir(&file) }], "letting go of documents is said");
}

#[cfg(unix)]
#[test]
fn the_retry_at_opening_keeps_accounts_with_a_server_links_and_what_is_no_account() {
    let scratch = Scratch::new("orphans");
    let file = scratch.file();
    let outside = scratch.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("precious"), "x").unwrap();
    let root = crate::store::dav_dir(&file);
    for name in ["1", "2", "notes", "007", "5.gone-12-3-4", "6.gone-", "7.gone-x", "notes.gone-1"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("doc"), "d").unwrap();
    }
    std::fs::write(root.join("9.gone-5"), "a file on its way out").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("3")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("8.gone-1")).unwrap();
    std::fs::write(root.join("4"), "a file").unwrap();
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    assert_eq!(
        leftovers(&file),
        ["007", "1", "2", "3", "4", "6.gone-", "7.gone-x", "notes", "notes.gone-1"],
        "an opener removes only a folder on its way out"
    );
    assert!(outside.join("precious").exists(), "never out of the folder");
    assert!(crate::dav_raw::take_refused(&file).folders.is_empty());
}

#[cfg(unix)]
#[test]
fn the_refusals_kept_are_few_and_the_rest_are_counted() {
    let scratch = Scratch::new("many");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    let mut locked = Locked(Vec::new());
    for n in 0..40 {
        let folder = root.join(format!("{n}.gone-1-2-3"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("doc"), "d").unwrap();
    }
    for n in 0..40 {
        if !locked.down(&root.join(format!("{n}.gone-1-2-3"))) {
            return;
        }
    }
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    let refused = crate::dav_raw::take_refused(&file);
    assert_eq!((refused.folders.len(), refused.more.len()), (32, 8), "each folder once, however many openings");
}

#[cfg(unix)]
#[test]
fn a_folder_refused_at_two_openings_is_kept_once() {
    let scratch = Scratch::new("twice");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    let mut locked = Locked(Vec::new());
    for n in 0..3 {
        let folder = root.join(format!("{n}.gone-1-2-3"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("doc"), "d").unwrap();
        if !locked.down(&folder) {
            return;
        }
    }
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    assert_eq!(crate::dav_raw::take_refused(&file).folders.len(), 3);
}

#[test]
fn a_document_is_let_go_of_whether_or_not_it_was_there_when_the_folder_was_listed() {
    let dir = std::env::temp_dir().join(format!("mc-dav-late-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let href = format!("{COLLECTION}a.ics");
    let mut store = crate::dav_raw::Store::open(&file, 1);
    // Written by another store after this one listed the folder.
    assert!(crate::dav_raw::Store::open(&file, 1).keep(&href, "", "doc", 0, &std::collections::HashMap::new));
    assert!(crate::dav_raw::has(&file, 1, &href, ""));
    store.drop_one(&href);
    assert!(!crate::dav_raw::has(&file, 1, &href, ""));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the invariants, held by design (round 5) -------------------------------------------------

#[test]
fn i1_a_series_the_expansion_misjudges_is_never_removed_by_a_read_of_a_stretch() {
    // BYMONTH is not expanded here: it is on the day it starts, in the stretch, and the server (which
    // knows better) may leave it out of the stretch's answer. Nothing but the server's own word may
    // remove it.
    let (mut s, id) = session();
    s.clock.now = Some(1_793_000_000);
    let series = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261101T100000Z\r\nDTEND:20261101T110000Z\r\nRRULE:FREQ=DAILY;BYMONTH=7;COUNT=3\r\nSUMMARY:Summer\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("s.ics", "\"1\"", series)], true, true, "")]);
    // What a time-range read would have been: complete, not naming it. It is no listing of the
    // collection, so it says nothing of what is gone.
    apply(&mut s, id, None, vec![read(vec![], false, true, "")]);
    assert_eq!(titles(&s), vec!["Summer"]);
}

#[test]
fn i1_a_body_that_is_not_a_whole_calendar_leaves_the_events_as_they_were() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "t1")]);
    for junk in ["BEGIN:VCALENDAR\r\n", "", "<html>Service Unavailable</html>", "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\n"] {
        let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", junk)], false, true, "t2")]);
        assert_eq!(said["removed"], 0, "{junk:?}");
        assert_eq!(titles(&s), vec!["A"], "{junk:?}");
    }
}

#[test]
fn i1_a_listing_longer_than_is_taken_in_removes_no_calendar() {
    let (mut s, id) = session();
    let mut first = listing();
    first.calendars[0].href = "https://dav.example.org/cal/ada/zz-last/".into();
    apply(&mut s, id, Some(first), vec![]);
    assert!(s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    // The server lists more than are taken in, the held one last, and says it is complete.
    let mut long = DavListing { complete: true, capped: false, calendars: Vec::new() };
    for n in 0..mailcraft_model::DavServer::MAX_COLLECTIONS {
        long.calendars.push(mailcraft_model::DavCalendar { href: format!("https://dav.example.org/cal/ada/c{n:03}/"), ..Default::default() });
    }
    long.calendars.push(mailcraft_model::DavCalendar { href: "https://dav.example.org/cal/ada/zz-last/".into(), ..Default::default() });
    apply(&mut s, id, Some(long), vec![]);
    assert!(
        s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.iter().any(|c| c.href.ends_with("zz-last/")),
        "a calendar past the cap was listed: it is not gone"
    );
}

#[test]
fn i2_the_token_does_not_move_past_changes_that_were_not_taken_in() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![], true, true, "t1")]);
    let changes: Vec<DavChange> =
        (0..mailcraft_model::dav_down::MAX_CHANGES + 1).map(|n| change(&format!("{n}.ics"), "\"1\"", &event(&format!("u{n}"), 2, "E"))).collect();
    apply(&mut s, id, None, vec![read(changes, false, true, "t2")]);
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert_eq!(state.sync_token, "t1", "the last change was never taken in: the token stays where it was");
}

#[test]
fn i2_a_download_read_for_other_settings_is_not_taken_in() {
    let (mut s, id) = session();
    s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
    // A job that went out under the old user name comes back now.
    let stale = DavDownload { account: id, email: "ada@example.org".into(), listing: Some(listing()), ..Default::default() };
    let _ = s.run("sync.applyDav", &json!({"result": stale}));
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.account == id), "nothing of the old settings' read is taken in");
}

#[test]
fn i2_another_mailbox_starts_with_no_memory_of_when_calendars_were_listed() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![]);
    assert!(!s.dav_listed.is_empty());
    let other = s.mailbox.clone();
    s.replace_mailbox(other, None);
    assert!(s.dav_listed.is_empty() && s.dav_asked.is_empty());
}

#[test]
fn i2_what_is_here_is_named_even_while_a_token_is_kept_so_a_retry_skips_it() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "t1")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["syncToken"], "t1");
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": "\"1\""}]));
}

#[test]
fn i2_what_is_here_without_an_etag_is_read_again_once_a_day() {
    let (mut s, id) = session();
    s.clock.now = Some(1_793_000_000);
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "", &event("a", 2, "A"))], true, true, "")]);
    let known = |s: &mut Session| s.run("sync.davRequest", &json!({})).unwrap()["ask"]["collections"][0]["known"].clone();
    assert_eq!(known(&mut s), json!([{"href": format!("{COLLECTION}a.ics"), "etag": ""}]), "read a moment ago");
    s.clock.now = Some(1_793_000_000 + 86_400 + 1);
    assert_eq!(known(&mut s), json!([]), "a day on: it is not named, so a read fetches it again");
}

#[test]
fn i3_the_events_are_looked_at_once_for_a_whole_store_however_many_documents_are_refused() {
    let dir = std::env::temp_dir().join(format!("mc-dav-once-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let doc = "y".repeat(1_000_000);
    let hrefs: Vec<String> = (0..120).map(|i| format!("{COLLECTION}{i}.ics")).collect();
    // Newest first: from the cap on, every one that comes is older than all that is held.
    let ends: std::collections::HashMap<String, i64> =
        hrefs.iter().enumerate().map(|(i, h)| (crate::dav_raw::name_of(h), 1_000 - i as i64)).collect();
    let asked = std::cell::Cell::new(0);
    let mut store = crate::dav_raw::Store::open(&file, 1);
    for href in &hrefs {
        store.keep(href, "", &doc, ends[&crate::dav_raw::name_of(href)], &|| {
            asked.set(asked.get() + 1);
            ends.clone()
        });
    }
    assert_eq!(asked.get(), 1, "once, not at every document that finds no room");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- found in review ---------------------------------------------------------------------------

#[test]
fn r_a_resource_that_gives_no_event_is_named_in_what_is_asked_so_that_it_is_not_fetched_again() {
    let (mut s, id) = session();
    let todo = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:Task\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("t.ics", "\"7\"", todo), change("x.ics", "\"8\"", "not a calendar")], true, false, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    let known = &ask["ask"]["collections"][0]["known"];
    for name in ["t.ics", "x.ics"] {
        assert!(known.as_array().unwrap().iter().any(|k| k["href"] == format!("{COLLECTION}{name}")), "{name}: {known}");
    }
    // Gone from a whole listing: forgotten.
    apply(&mut s, id, None, vec![read(vec![], true, true, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([]));
}

#[test]
fn r_a_new_version_that_cannot_be_read_whole_removes_nothing_of_the_old() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    // A calendar with an event that doesn't parse: what is here stays.
    let broken = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", broken)], false, true, "t")]);
    assert_eq!(titles(&s), vec!["A"]);
}

#[test]
fn r_a_read_that_stopped_short_with_no_token_leaves_the_token_where_it_was() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![], false, true, "tok-1")]);
    apply(&mut s, id, None, vec![read(vec![], true, false, "")]);
    assert_eq!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token, "tok-1");
}

#[test]
fn r_a_calendar_the_server_no_longer_lists_stays_while_something_in_it_waits_to_be_sent() {
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let event = *s.mailbox.events.keys().next().unwrap();
    s.mailbox.event_changes.push(EventChange { account: id, kind: EventChangeKind::Update, event, ..Default::default() });
    let mut empty = listing();
    empty.calendars.clear();
    apply(&mut s, id, Some(empty), vec![]);
    assert_eq!(titles(&s), vec!["A"]);
}

#[test]
fn r_a_document_with_an_event_the_reader_could_not_make_out_removes_nothing_of_it() {
    let (mut s, id) = session();
    let two = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nSUMMARY:A\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID:20261103T100000Z\r\nDTSTART:20261103T120000Z\r\nDTEND:20261103T130000Z\r\nSUMMARY:A moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", two)], true, true, "")]);
    let before = titles(&s);
    // The second event is cut off before its end.
    let cut = two.replacen("SUMMARY:A moved\r\nEND:VEVENT\r\n", "SUMMARY:A moved\r\n", 1);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", &cut)], false, true, "t")]);
    assert_eq!(titles(&s), before);
}

#[test]
fn r_a_calendar_that_replaces_one_finds_room_when_the_calendars_are_at_their_cap() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![]);
    {
        let d = s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap();
        while d.collections.len() < mailcraft_model::DavServer::MAX_COLLECTIONS {
            let n = d.collections.len();
            d.collections
                .push(mailcraft_model::DavCollectionState { href: format!("https://dav.example.org/cal/ada/old{n}/"), ..Default::default() });
        }
    }
    let mut new = listing();
    new.calendars[0].href = "https://dav.example.org/cal/ada/new/".into();
    apply(&mut s, id, Some(new), vec![]);
    let d = s.mailbox.account(id).unwrap().dav.as_ref().unwrap();
    assert_eq!(d.collections.iter().map(|c| c.href.as_str()).collect::<Vec<_>>(), vec!["https://dav.example.org/cal/ada/new/"]);
}

// ---- found in review, round 6 ------------------------------------------------------------------

/// An event of the server's put straight into the mailbox, in the account's calendar.
fn held(s: &mut Session, id: Id, key: &str, description: String) -> Id {
    let calendar = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap().id;
    let origin = mailcraft_model::Origin { account: id, id: key.into(), change_key: "\"1\"".into(), ..Default::default() };
    s.mailbox.add_event(mailcraft_model::Event { calendar, title: key.into(), description, origin, ..Default::default() }).unwrap()
}

#[test]
fn r6_event_text_past_the_accounts_budget_is_not_taken_in_nothing_held_goes_and_it_is_said() {
    use mailcraft_model::dav_down::MAX_ACCOUNT_TEXT;
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], false, true, "tok-1")]);
    // What is held already comes to all but a few bytes of the budget.
    let filler = held(&mut s, id, &format!("{COLLECTION}big.ics"), String::new());
    let used: usize = s.mailbox.events.values().filter(|e| e.origin.account == id).map(|e| super::dav_sync::text_size(e)).sum();
    s.mailbox.event_mut(filler).unwrap().description = "x".repeat(MAX_ACCOUNT_TEXT - used - 10);
    let said = apply(&mut s, id, None, vec![read(vec![change("b.ics", "\"1\"", &event("b", 3, "B"))], false, true, "tok-2")]);
    assert_eq!((said["added"].clone(), said["problem"].clone()), (json!(0), json!("full")), "{said}");
    assert!(!titles(&s).contains(&"B".to_string()));
    assert_eq!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token, "tok-1", "asked for again");
    // A new version of one held that would go past it: the one held stays as it was.
    let longer = event("a", 2, &"A".repeat(400));
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", &longer)], false, true, "tok-2")]);
    assert_eq!((said["updated"].clone(), said["problem"].clone()), (json!(0), json!("full")));
    assert!(titles(&s).contains(&"A".to_string()), "nothing held is let go of to make room");
    // Room made on the server's own word: then it comes in.
    let said = apply(&mut s, id, None, vec![read(vec![gone("big.ics"), change("b.ics", "\"1\"", &event("b", 3, "B"))], false, true, "tok-3")]);
    assert_eq!((said["added"].clone(), said["problem"].clone()), (json!(1), json!("none")));
}

#[test]
fn r6_a_read_asked_for_before_the_server_was_put_away_and_set_again_is_not_taken_in() {
    let (mut s, id) = session();
    let homes = json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]});
    let stale = |s: &mut Session| {
        let ask: mailcraft_model::DavAsk = serde_json::from_value(s.run("sync.davRequest", &json!({})).unwrap()["ask"].clone()).unwrap();
        DavDownload {
            account: id,
            email: ask.email,
            server: ask.server,
            generation: ask.generation,
            listing: Some(listing()),
            collections: vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")],
            ..Default::default()
        }
    };
    // Off and on again while the job is out.
    let job = stale(&mut s);
    s.run("account.davOff", &json!({"id": id})).unwrap();
    s.run("account.davSet", &homes).unwrap();
    assert!(s.run("sync.applyDav", &json!({"result": job})).is_err());
    assert!(titles(&s).is_empty() && !s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    // To another server and back.
    let job = stale(&mut s);
    s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
    s.run("account.davSet", &json!({"id": id, "username": ""})).unwrap();
    assert_eq!(job.server, server_of(&s, id), "the same settings again");
    assert!(s.run("sync.applyDav", &json!({"result": job})).is_err());
    // One asked for now is taken in.
    let job = stale(&mut s);
    s.run("sync.applyDav", &json!({"result": job})).unwrap();
    assert_eq!(titles(&s), vec!["A"]);
}

#[test]
fn r6_format_characters_are_stripped_and_every_text_is_capped() {
    let (mut s, id) = session();
    let categories: Vec<String> = (0..80).map(|i| format!("c{i}{}", "k".repeat(600))).collect();
    let doc = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{}\u{202e}u\r\nDTSTART:20261102T100000Z\r\nSUMMARY:Pay\u{202e}fdp.exe\r\nLOCATION:Room\u{200b} 1\r\nDESCRIPTION:Note\u{2066}d\r\nCATEGORIES:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        "u".repeat(200),
        categories.join(",")
    );
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &doc)], true, true, "")]);
    let e = s.mailbox.events.values().find(|e| e.origin.account == id).unwrap();
    for text in [&e.title, &e.location, &e.description, &e.uid] {
        assert!(!text.chars().any(mailcraft_names::is_format), "{text:?}");
    }
    assert_eq!(e.title, "Payfdp.exe");
    assert!(e.uid.chars().count() <= mailcraft_model::remote::MAX_KEY);
    assert!(e.categories.len() <= 50 && e.categories.iter().all(|c| c.chars().count() <= 500), "{}", e.categories.len());
}

#[test]
fn r6_a_new_version_that_could_not_be_read_is_named_by_its_new_etag_so_it_is_not_fetched_again() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", "not a calendar")], false, true, "")]);
    assert_eq!(titles(&s), vec!["A"], "what is here stays");
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": "\"2\""}]));
}

#[test]
fn r6_a_calendar_the_mailbox_has_no_room_for_is_never_read_and_that_is_said() {
    let (mut s, id) = session();
    while s.mailbox.calendars.len() < 200 {
        let cid = s.mailbox.alloc_id();
        s.mailbox.calendars.push(mailcraft_model::Calendar { id: cid, name: format!("Mine {cid}"), ..Default::default() });
    }
    let said = apply(&mut s, id, Some(listing()), vec![]);
    assert_eq!(said["problem"], "full");
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!((ask["ask"]["collections"].clone(), ask["ask"]["noRoom"].clone()), (json!([]), json!(true)), "nothing to read, and none to find");
}

#[test]
fn r6_a_calendar_no_longer_listed_and_a_whole_listing_keep_what_is_not_the_servers() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    // Something in the calendar without an address of the server's.
    let own = held(&mut s, id, "", String::new());
    s.mailbox.event_mut(own).unwrap().title = "Mine".into();
    apply(&mut s, id, None, vec![read(vec![], true, true, "")]);
    assert_eq!(titles(&s), vec!["Mine"], "a whole listing of the collection takes only what the server gave");
    let mut empty = listing();
    empty.calendars.clear();
    apply(&mut s, id, Some(empty), vec![]);
    let mine = s.mailbox.event(own).unwrap();
    assert!(mine.title == "Mine" && mine.origin.is_local(), "it stays, as the mailbox's own");
    let calendar = mine.calendar;
    let c = s.mailbox.calendar(calendar).unwrap();
    assert_eq!((c.origin.account, c.origin.id.as_str()), (0, ""), "the calendar stays, as the mailbox's own");
}

#[test]
fn r7_a_calendars_name_loses_its_format_characters() {
    let (mut s, id) = session();
    let mut named = listing();
    named.calendars[0].name = format!("Pay\u{202e}fdp.exe{}", "x".repeat(2_000));
    apply(&mut s, id, Some(named), vec![]);
    let c = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap();
    assert!(c.name.starts_with("Payfdp.exe") && !c.name.chars().any(mailcraft_names::is_format), "{:?}", c.name);
    assert!(c.name.chars().count() <= mailcraft_model::MAX_NAME);
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert!(!state.name.chars().any(mailcraft_names::is_format));
}

#[test]
fn r7_a_whole_listing_that_empties_a_collection_keeps_no_token_so_the_next_run_looks_again() {
    let (mut s, id) = session();
    apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "tok-1")],
    );
    let state = |s: &Session| {
        let c = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
        (c.sync_token.clone(), c.ctag.clone())
    };
    // A whole listing with nothing in it: believed, but the token and change tag stay.
    let mut empty = read(vec![], true, true, "tok-2");
    empty.ctag = "ctag-2".into();
    let said = apply(&mut s, id, None, vec![empty.clone()]);
    assert_eq!(said["removed"], 2);
    assert!(titles(&s).is_empty());
    assert_eq!(state(&s), ("tok-1".to_string(), "ctag-1".to_string()));
    // Said again at the next run: now nothing is held, and they are kept.
    apply(&mut s, id, None, vec![empty]);
    assert_eq!(state(&s), ("tok-2".to_string(), "ctag-2".to_string()));
}

// ----- New events up to the server (#209 D6) -----

/// The session with its calendar listed, writable, and an appointment made in it: the session,
/// the account, the calendar and the event.
fn made() -> (Session, Id, Id, Id) {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![], true, true, "t1")]);
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.id == COLLECTION).unwrap().id;
    let r = s.run("calendar.new", &json!({"title": "Zahnarzt", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00", "calendar": cal})).unwrap();
    let event = r["id"].as_u64().unwrap();
    (s, id, cal, event)
}

fn creates(s: &mut Session, id: Id) -> Vec<mailcraft_model::DavCreate> {
    serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap().creates
}

fn answered(s: &mut Session, id: Id, created: Vec<mailcraft_model::DavCreated>) -> Value {
    let server = server_of(s, id);
    // (Undoing the mailbox's very first event takes its zone with it, which a read under way isn't taken in after.)
    let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
    let download = DavDownload { account: id, email: "ada@example.org".into(), server, generation, created, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

fn answer(event: Id, name: &str, outcome: mailcraft_model::DavPut) -> mailcraft_model::DavCreated {
    mailcraft_model::DavCreated { event, href: format!("{COLLECTION}{name}.ics"), etag: "\"e1\"".into(), outcome }
}

#[test]
fn an_appointment_made_in_a_writable_server_calendar_goes_up_and_becomes_the_servers() {
    let (mut s, id, cal, event) = made();
    assert_eq!(s.mailbox.event(event).unwrap().calendar, cal);
    let up = creates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!((up[0].event, up[0].collection.as_str()), (event, COLLECTION));
    assert!(up[0].body.contains("SUMMARY:Zahnarzt") && up[0].body.contains(&format!("UID:{}", up[0].name)), "{}", up[0].body);
    // Not now: it waits, and is asked again.
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
    assert_eq!(creates(&mut s, id).len(), 1);
    // Made: the server's from now on, under its address, and nothing waits. (Without an ETag:
    // the next read brings the server's document, which a change is written into.)
    let r = answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    assert_eq!(r["sent"], 1);
    let e = s.mailbox.event(event).unwrap();
    assert_eq!((e.origin.id.as_str(), e.origin.change_key.as_str()), (format!("{COLLECTION}{}.ics", up[0].name).as_str(), ""));
    assert!(creates(&mut s, id).is_empty());
    // What the server has can have its title changed from here now (D6, the next step's tests).
    assert!(s.run("calendar.edit", &json!({"id": event, "title": "Anders"})).is_ok());
}

#[test]
fn a_refused_appointment_is_kept_on_this_computer_and_an_answer_for_elsewhere_is_not_taken() {
    let (mut s, id, cal, event) = made();
    let name = creates(&mut s, id)[0].name.clone();
    // An address outside its calendar proves nothing.
    let mut off = answer(event, &name, mailcraft_model::DavPut::Created);
    off.href = "https://dav.example.org/cal/ada/other/x.ics".into();
    answered(&mut s, id, vec![off]);
    assert!(s.mailbox.event(event).unwrap().origin.id.is_empty());
    let r = answered(&mut s, id, vec![answer(event, &name, mailcraft_model::DavPut::Refused)]);
    assert_eq!(r["refused"], json!(["Zahnarzt"]));
    let e = s.mailbox.event(event).unwrap();
    assert_ne!(e.calendar, cal, "kept in a calendar on this computer");
    assert_eq!(e.origin.account, 0);
    assert!(creates(&mut s, id).is_empty());
}

#[test]
fn meetings_and_changes_to_the_servers_events_stay_refused() {
    let (mut s, id, cal, _) = made();
    let meeting = s.run(
        "calendar.new",
        &json!({"title": "Treffen", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": cal, "attendees": "bo@example.org", "send": true}),
    );
    assert!(meeting.is_err());
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 22, "Vom Server"))], false, true, "t2")]);
    let theirs = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    // (How it shows, which isn't written to the server from here, stays refused.)
    assert!(s.run("calendar.showAs", &json!({"id": theirs, "value": "free"})).is_err());
    // A read-only calendar of the server takes nothing new either.
    let mut ro = listing();
    ro.calendars[0].read_only = true;
    apply(&mut s, id, Some(ro), vec![]);
    let said = "The calendar \"Work\" on the calendar server can only be read: the server doesn't let this account change it.";
    let new = s.run("calendar.new", &json!({"title": "Nein", "start": "2026-11-23T10:00", "end": "2026-11-23T11:00", "calendar": cal}));
    assert_eq!(new.unwrap_err().to_string(), said);
    // Nor a change or a deletion of what it has.
    assert_eq!(s.run("calendar.edit", &json!({"id": theirs, "title": "Nein"})).unwrap_err().to_string(), said);
    assert_eq!(s.run("calendar.delete", &json!({"id": theirs})).unwrap_err().to_string(), said);
}

#[test]
fn an_unsent_appointment_stays_the_owners_when_the_server_is_put_away() {
    let (mut s, id, _, event) = made();
    s.run("account.davOff", &json!({"id": id, "discard": true})).unwrap();
    let e = s.mailbox.event(event).expect("still here");
    assert_eq!(e.origin.account, 0);
    assert!(!s.mailbox.event_changes.iter().any(|c| c.event == event));
}

/// A folder of its own for a session's mailbox file, so that the documents its calendar servers
/// send are kept (#209 D6): taken away when the test is done with it.
struct Kept(std::path::PathBuf);
impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn kept(s: &mut Session) -> Kept {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mc-dav-kept-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    s.path = Some(dir.join("mailbox.mailcraft"));
    Kept(dir)
}

/// A server event in a writable calendar, read in with its document kept: the session, the
/// account, the event, and the folder that keeps it.
fn theirs() -> (Session, Id, Id, Kept) {
    let (mut s, id) = session();
    let folder = kept(&mut s);
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    (s, id, e, folder)
}

fn deletes(s: &mut Session, id: Id) -> Vec<mailcraft_model::DavDelete> {
    serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap().deletes
}

fn gone_answer(s: &mut Session, id: Id, outcome: mailcraft_model::DavGone) -> Value {
    let server = server_of(s, id);
    let deleted = vec![mailcraft_model::DavDeleted { href: format!("{COLLECTION}a.ics"), outcome }];
    let download = DavDownload { account: id, email: "ada@example.org".into(), server, deleted, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

#[test]
fn deleting_a_servers_event_goes_up_only_while_it_is_as_read_and_a_read_meanwhile_brings_nothing_back() {
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert!(s.mailbox.event(e).is_none());
    let up = deletes(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!((up[0].href.as_str(), up[0].etag.as_str()), (format!("{COLLECTION}a.ics").as_str(), "\"7\""));
    // A read while it waits brings nothing back.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], false, true, "t2")]);
    assert!(!titles(&s).contains(&"Vom Server".to_string()));
    // Not now: still waits. Deleted: nothing waits any more.
    gone_answer(&mut s, id, mailcraft_model::DavGone::NotNow);
    assert_eq!(deletes(&mut s, id).len(), 1);
    gone_answer(&mut s, id, mailcraft_model::DavGone::Deleted);
    assert!(deletes(&mut s, id).is_empty());
}

#[test]
fn a_deletion_the_server_kept_is_given_up_and_the_calendar_is_read_whole_again() {
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    let r = gone_answer(&mut s, id, mailcraft_model::DavGone::Changed);
    assert_eq!(r["kept"], json!(["Vom Server"]));
    assert!(deletes(&mut s, id).is_empty());
    let ask = serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap();
    let collection = ask.collections.iter().find(|c| c.href == COLLECTION).unwrap();
    assert!(collection.sync_token.is_empty() && collection.ctag.is_empty(), "read whole, so the event comes back");
}

#[test]
fn one_day_of_a_series_without_its_document_kept_is_not_deleted_from_here() {
    let (mut s, id, _, _kept) = theirs();
    let series = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261123T100000Z\r\nDTEND:20261123T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Serie\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"8\"", series)], false, true, "t3")]);
    let serie = s.mailbox.events.values().find(|e| e.title == "Serie").unwrap().id;
    crate::dav_raw::drop_one(&s.path.clone().unwrap(), id, &format!("{COLLECTION}s.ics"));
    assert!(s.run("calendar.delete", &json!({"id": serie, "occurrence": "2026-11-24"})).is_err());
    assert!(deletes(&mut s, id).is_empty());
    // Nor the selected day, without naming it.
    (s.sel.event, s.sel.event_day) = (Some(serie), mailcraft_model::time::Date::parse_iso("2026-11-24"));
    assert!(s.run("calendar.delete", &json!({"id": serie, "scope": "occurrence"})).is_err());
    // Nor among others.
    assert!(s.run("calendar.delete", &json!({"items": [{"id": serie, "day": "2026-11-24"}]})).is_err());
    assert!(s.mailbox.event_changes.is_empty() && s.mailbox.event(serie).unwrap().exceptions.is_empty());
    // Nor is the series changed: there is no document to write it into.
    assert!(s.run("calendar.edit", &json!({"id": serie, "title": "Anders"})).is_err());
}

/// A server event with what MailCraft doesn't read, in a writable calendar, read in with a
/// mailbox file (so its document is kept): the session, the account, the event and the folder.
fn theirs_kept(tag: &str) -> (Session, Id, Id, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mc-dav-edit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("mailbox.mailcraft"));
    let doc = event("a", 22, "Vom Server").replace("END:VEVENT", "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Erinnerung\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    (s, id, e, dir)
}

fn updates(s: &mut Session, id: Id) -> Vec<mailcraft_model::DavUpdate> {
    serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap().updates
}

fn update_answer(s: &mut Session, id: Id, outcome: mailcraft_model::DavPutOver) -> Value {
    let server = server_of(s, id);
    let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
    let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}a.ics"), outcome }];
    let download = DavDownload { account: id, email: "ada@example.org".into(), server, generation, updated, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

#[test]
fn a_changed_title_and_place_go_up_in_the_servers_own_document_and_nothing_else_is_lost() {
    let (mut s, id, e, dir) = theirs_kept("up");
    s.run("calendar.edit", &json!({"id": e, "title": "Geändert", "location": "Raum 2"})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!((up[0].href.as_str(), up[0].etag.as_str()), (format!("{COLLECTION}a.ics").as_str(), "\"7\""));
    let body = &up[0].body;
    for kept in ["X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC", "BEGIN:VALARM", "DESCRIPTION:Erinnerung", "UID:a"] {
        assert!(body.contains(kept), "{kept} kept:\n{body}");
    }
    assert!(body.contains("SUMMARY:Geändert") && body.contains("LOCATION:Raum 2") && !body.contains("SUMMARY:Vom Server"));
    // Taken: nothing waits, and the ETag it was read with is the server's no longer: the next
    // read brings the document with the new one.
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    assert!(updates(&mut s, id).is_empty());
    assert_eq!(s.mailbox.event(e).unwrap().origin.change_key, "");
    // Changed again before that read: it waits for it, and goes with the ETag it brings, since
    // the server has what the change was made on.
    s.run("calendar.edit", &json!({"id": e, "title": "Noch einmal"})).unwrap();
    assert!(updates(&mut s, id).is_empty(), "no ETag to put it over yet");
    let theirs = body.clone();
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &theirs)], false, true, "t2")]);
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!(up[0].etag, "\"8\"");
    assert!(up[0].body.contains("SUMMARY:Noch einmal") && up[0].body.contains("X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC"), "{}", up[0].body);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_appointment_made_here_can_be_changed_once_the_server_has_it() {
    let dir = std::env::temp_dir().join(format!("mc-dav-made-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id, _, event) = made();
    s.path = Some(dir.join("mailbox.mailcraft"));
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    // Changed before the server's document was read: it waits for it.
    s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt, verschoben"})).unwrap();
    assert!(updates(&mut s, id).is_empty());
    // The read brings what was put (the server has what the change was made on): it goes up.
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    let changes = updates(&mut s, id);
    assert_eq!(changes.len(), 1, "the change isn't stuck");
    assert_eq!((changes[0].href.as_str(), changes[0].etag.as_str()), (format!("{COLLECTION}{name}").as_str(), "\"e2\""));
    assert!(changes[0].body.contains("SUMMARY:Zahnarzt\\, verschoben"), "{}", changes[0].body);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_change_the_server_had_changed_meanwhile_is_not_put_over_it() {
    let (mut s, id, e, dir) = theirs_kept("theirs-moved");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    // The server's has changed since (another title): the change isn't written into that version's
    // document, and the owner is told.
    let other = event("a", 22, "Am Telefon geändert");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &other)], false, true, "t2")]);
    assert!(updates(&mut s, id).is_empty());
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!((&said["kept"], s.mailbox.event_changes.len()), (&json!(["Vom Server"]), 0));
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &other)], true, true, "t3")]);
    assert_eq!(titles(&s), ["Am Telefon geändert"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_the_server_kept_of_a_change_or_a_deletion_is_read_whole_again_even_when_the_same_run_read_more() {
    use mailcraft_model::{DavGone, DavPutOver};
    for kept in ["change", "deletion"] {
        let (mut s, id, e, dir) = theirs_kept(&format!("reread-{kept}"));
        if kept == "change" {
            s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        } else {
            s.run("calendar.delete", &json!({"id": e})).unwrap();
        }
        let href = format!("{COLLECTION}a.ics");
        let mut download = DavDownload { account: id, email: "ada@example.org".into(), server: server_of(&s, id), ..Default::default() };
        if kept == "change" {
            download.updated = vec![mailcraft_model::DavUpdated { href, outcome: DavPutOver::Conflict }];
        } else {
            download.deleted = vec![mailcraft_model::DavDeleted { href, outcome: DavGone::Refused }];
        }
        // The same run read another of the calendar's events, and the server gave a new token.
        download.collections = vec![read(vec![change("b.ics", "\"1\"", &event("b", 23, "B"))], false, true, "t2")];
        s.run("sync.applyDav", &json!({"result": download})).unwrap();
        let c = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
        assert!(c.sync_token.is_empty() && c.ctag.is_empty(), "{kept}: read whole at the next run");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_change_the_server_refused_is_put_back_and_one_changed_there_waits_for_the_read() {
    let (mut s, id, e, dir) = theirs_kept("back");
    s.run("calendar.edit", &json!({"id": e, "title": "Geändert"})).unwrap();
    let r = update_answer(&mut s, id, mailcraft_model::DavPutOver::Refused);
    assert_eq!(r["kept"], json!(["Vom Server"]));
    assert_eq!(s.mailbox.event(e).unwrap().title, "Vom Server", "the server kept what it had");
    s.run("calendar.edit", &json!({"id": e, "title": "Nochmal"})).unwrap();
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Conflict);
    assert!(updates(&mut s, id).is_empty());
    // The read that follows brings the server's version over it.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &event("a", 22, "Von dort"))], false, true, "t2")]);
    assert_eq!(s.mailbox.event(e).unwrap().title, "Von dort");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_mailcraft_knows_of_a_servers_event_changes_from_here_and_the_rest_is_refused() {
    let (mut s, id, e, dir) = theirs_kept("only");
    let before = s.mailbox.event(e).unwrap().clone();
    assert!(s.run("calendar.showAs", &json!({"id": e, "value": "free"})).is_err());
    assert_eq!(s.mailbox.event(e).unwrap(), &before, "a refused change leaves it as it was");
    assert!(s.run("calendar.move", &json!({"id": e, "start": "2026-11-22T14:00"})).is_ok(), "its time may move");
    s.run("calendar.reminder", &json!({"id": e, "minutes": 30})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "categories": ["Arbeit"], "private": true})).unwrap();
    let up = updates(&mut s, id);
    let body = &up[0].body;
    for now in ["TRIGGER:-PT30M", "CATEGORIES:Arbeit", "CLASS:PRIVATE", "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC"] {
        assert!(body.contains(now), "{now}:\n{body}");
    }
    assert!(!body.contains("TRIGGER:-PT15M") && body.matches("BEGIN:VALARM").count() == 1, "the new reminder instead of the old:\n{body}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_batch_deletes_a_calendar_servers_events_as_one_delete_does_and_refuses_a_meeting_among_them() {
    use mailcraft_model::remote::EventChangeKind;
    let (mut s, id) = session();
    let _kept = kept(&mut s);
    let docs = vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"1\"", &event("b", 3, "B"))];
    apply(&mut s, id, Some(listing()), vec![read(docs, true, true, "t1")]);
    let of = |s: &Session, title: &str| s.mailbox.events.values().find(|e| e.title == title).unwrap().id;
    let (a, b) = (of(&s, "A"), of(&s, "B"));
    // A meeting among them, even with the yes to tell those invited: nothing is deleted.
    let invited = mailcraft_model::Address::new("Bo", "bo@example.org");
    s.mailbox.event_mut(b).unwrap().attendees.push(mailcraft_model::Attendee { address: invited, ..Default::default() });
    let refused = s.run("calendar.delete", &json!({"items": [{"id": a}, {"id": b}], "send": true})).unwrap_err().to_string();
    // (A batch asks what a change asks: a meeting or a series of a calendar server's stays.)
    assert!(refused.contains("meeting on a calendar server"), "{refused}");
    assert_eq!(titles(&s).len(), 2);
    assert!(s.mailbox.event_changes.is_empty());
    // Without it, each goes up as a deletion.
    s.mailbox.event_mut(b).unwrap().attendees.clear();
    s.run("calendar.delete", &json!({"items": [{"id": a}, {"id": b}]})).unwrap();
    assert!(titles(&s).is_empty());
    let deletes = s.mailbox.event_changes.iter().filter(|c| c.kind == EventChangeKind::Delete && c.account == id).count();
    assert_eq!(deletes, 2);
}

#[test]
fn a_change_made_while_the_appointment_was_on_its_way_up_goes_up_after_it() {
    let dir = std::env::temp_dir().join(format!("mc-dav-while-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id, _, event) = made();
    s.path = Some(dir.join("mailbox.mailcraft"));
    // Made, and on its way; changed meanwhile.
    let up = creates(&mut s, id);
    s.run("calendar.edit", &json!({"id": event, "title": "Unterwegs geändert"})).unwrap();
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    assert_eq!(s.mailbox.event(event).unwrap().title, "Unterwegs geändert", "the change here stays");
    // The server has what was sent: the change goes over it once the read gives its ETag.
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    assert_eq!(s.mailbox.event(event).unwrap().title, "Unterwegs geändert", "not overwritten by the server's older version");
    let changes = updates(&mut s, id);
    assert_eq!(changes.len(), 1);
    assert!(changes[0].body.contains("SUMMARY:Unterwegs geändert") && changes[0].etag == "\"e2\"", "{changes:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_change_made_while_the_last_one_was_on_its_way_goes_up_after_it() {
    let (mut s, id, e, dir) = theirs_kept("while-out");
    s.run("calendar.edit", &json!({"id": e, "title": "Erste"})).unwrap();
    let sent = updates(&mut s, id);
    s.run("calendar.edit", &json!({"id": e, "title": "Zweite"})).unwrap();
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    // The second waits, over what the server took.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], false, true, "t2")]);
    assert_eq!(s.mailbox.event(e).unwrap().title, "Zweite");
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert!(up[0].body.contains("SUMMARY:Zweite") && up[0].etag == "\"8\"", "{up:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_appointment_deleted_before_the_server_document_was_read_is_deleted_there_once_it_is() {
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    s.run("calendar.delete", &json!({"id": event})).unwrap();
    assert!(deletes(&mut s, id).is_empty(), "no ETag to delete it over yet");
    // The read brings what was put: the deletion goes with its ETag, and it doesn't come back.
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    assert!(titles(&s).is_empty());
    let gone = deletes(&mut s, id);
    assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
}

#[test]
fn what_waits_without_an_etag_for_a_document_the_server_changed_is_given_up_and_the_servers_is_shown() {
    for what in ["change", "deletion"] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
        if what == "change" {
            s.run("calendar.edit", &json!({"id": event, "title": "Meins"})).unwrap();
        } else {
            s.run("calendar.delete", &json!({"id": event})).unwrap();
        }
        // The server wrote it otherwise (another title) before the first read.
        let name = format!("{}.ics", up[0].name);
        let theirs = up[0].body.replace("SUMMARY:Zahnarzt", "SUMMARY:Am Telefon");
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &theirs)], false, true, "t2")]);
        assert!(s.mailbox.event_changes.iter().all(|c| c.account != id), "{what}: nothing waits");
        assert_eq!(titles(&s), vec!["Am Telefon"], "{what}: the server's is shown");
        assert!(said.to_string().contains("Zahnarzt") || said.to_string().contains("Meins"), "{what}: the owner is told: {said}");
    }
}

#[test]
fn a_moved_appointment_keeps_the_text_its_server_has() {
    let (mut s, id) = session();
    let dir = std::env::temp_dir().join(format!("mc-dav-text-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    s.path = Some(dir.join("mailbox.mailcraft"));
    // (Read in without the joiner, which a description here doesn't keep.)
    let doc = event("a", 22, "Start").replace("SUMMARY", "DESCRIPTION:می\u{200c}خواهم\r\nSUMMARY");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t1")]);
    let e = s.mailbox.events.values().next().unwrap().id;
    s.run("calendar.move", &json!({"id": e, "start": "2026-11-23T09:00"})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert!(up[0].body.contains("DESCRIPTION:می\u{200c}خواهم") && !up[0].body.contains("20261122T100000Z"), "{}", up[0].body);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_was_settled_with_the_server_is_not_undone_here_alone() {
    use mailcraft_model::{DavGone, DavPut, DavPutOver};
    let (mut s, id, _, event) = made();
    assert!(s.can_undo());
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
    assert!(s.can_undo(), "not settled yet");
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::Created)]);
    assert!(!s.can_undo());
    for outcome in [DavPutOver::Done, DavPutOver::Conflict, DavPutOver::Refused] {
        let (mut s, id, e, dir) = theirs_kept("settled");
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        assert_eq!(updates(&mut s, id).len(), 1);
        update_answer(&mut s, id, outcome);
        if outcome == DavPutOver::Conflict {
            // (What the server has says whether it is the change itself.)
            apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &self::event("a", 22, "Am Telefon"))], true, true, "t2")]);
        }
        assert!(!s.can_undo() && !s.can_redo(), "{outcome:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
    for outcome in [DavGone::Deleted, DavGone::Changed] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        assert_eq!(deletes(&mut s, id).len(), 1);
        gone_answer(&mut s, id, outcome);
        assert!(!s.can_undo(), "{outcome:?}");
    }
}

#[test]
fn an_appointment_taken_back_while_it_was_on_its_way_is_deleted_on_the_server() {
    use mailcraft_model::DavPut;
    for how in ["undo", "delete"] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        if how == "undo" {
            assert!(s.undo());
        } else {
            s.run("calendar.delete", &json!({"id": event})).unwrap();
        }
        // An address elsewhere is not taken for it; the one it went to is, once.
        answered(
            &mut s,
            id,
            vec![mailcraft_model::DavCreated { href: "https://elsewhere.example/x.ics".into(), ..answer(event, "x", DavPut::Created) }],
        );
        // It leaves a deletion for where it would go there: its put may have been made.
        assert_eq!(s.mailbox.event_changes.len(), 1, "{how}");
        for _ in 0..2 {
            answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::Created)]);
            assert_eq!(s.mailbox.event_changes.len(), 1, "{how}");
        }
        assert!(deletes(&mut s, id).is_empty(), "{how}: no ETag yet");
        let name = format!("{}.ics", up[0].name);
        apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
        assert!(titles(&s).is_empty(), "{how}: it doesn't come back");
        let gone = deletes(&mut s, id);
        assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")), "{how}");
    }
}

#[test]
fn a_change_taken_back_while_it_was_on_its_way_is_taken_back_on_the_server() {
    use mailcraft_model::DavPutOver;
    for how in ["undo", "delete"] {
        let (mut s, id, e, dir) = theirs_kept(&format!("taken-back-{how}"));
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        let sent = updates(&mut s, id);
        if how == "undo" {
            assert!(s.undo());
        } else {
            s.run("calendar.delete", &json!({"id": e})).unwrap();
        }
        update_answer(&mut s, id, DavPutOver::Done);
        assert!(deletes(&mut s, id).is_empty() && updates(&mut s, id).is_empty(), "{how}: not with the old ETag");
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], false, true, "t2")]);
        if how == "undo" {
            let up = updates(&mut s, id);
            assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains("SUMMARY:Vom Server"), "{up:?}");
            assert_eq!(titles(&s), ["Vom Server"]);
        } else {
            let gone = deletes(&mut s, id);
            assert!(gone.len() == 1 && gone[0].etag == "\"8\"" && titles(&s).is_empty(), "{gone:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_deletion_undone_while_it_was_on_its_way_loses_nothing() {
    use mailcraft_model::DavGone;
    // An appointment is made anew on the server.
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    gone_answer(&mut s, id, DavGone::Deleted);
    // A read that says the old resource is gone takes nothing away.
    apply(&mut s, id, None, vec![read(vec![gone("a.ics")], false, true, "t2")]);
    assert_eq!(titles(&s), ["Vom Server"]);
    let up = creates(&mut s, id);
    assert!(up.len() == 1 && up[0].body.contains("SUMMARY:Vom Server"), "{up:?}");
    // A series is kept in a calendar on this computer, and that is said.
    let (mut s, id) = session();
    let _kept = kept(&mut s);
    let series = event("a", 22, "Serie").replace("SUMMARY", "RRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &series)], true, true, "t1")]);
    let e = s.mailbox.events.values().next().unwrap().id;
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    let said = gone_answer(&mut s, id, DavGone::Deleted);
    assert_eq!(said["refused"], json!(["Serie"]));
    apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
    let kept = s.mailbox.event(e).unwrap();
    assert!(kept.origin == mailcraft_model::Origin::default() && kept.recurrence.is_some());
    assert!(creates(&mut s, id).is_empty());
}

/// An account edited to a kind that has no calendar server of its own loses its settings: what
/// the server gave stays whole as the mailbox's own, the owner's changes not sent yet in it
/// included, and nothing of it goes to any server, nor points at one nothing reads (#2280 review).
#[test]
fn an_edit_that_drops_the_server_keeps_what_it_gave_as_the_mailboxs_own() {
    for edit in [json!({"incoming": null, "outgoing": null}), json!({"kind": "microsoft"})] {
        let (mut s, id) = session();
        apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
        let event = s.mailbox.events.values().find(|e| e.title == "A").map(|e| e.id).unwrap();
        s.mailbox.event_changes.push(mailcraft_model::remote::EventChange {
            account: id,
            event,
            remote: format!("{COLLECTION}a.ics"),
            ..Default::default()
        });
        s.dav_asked.insert(id, (1, 1));
        s.dav_seen.entry(id).or_default();
        assert!(s.dav_listed.contains_key(&id), "{edit}");
        let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
        let mut params = edit.clone();
        params["id"] = json!(id);
        s.run("account.edit", &params).unwrap();
        assert!(s.mailbox.account(id).unwrap().dav.is_none(), "{edit}");
        // What was known of the server goes as when its settings are turned off (#2419).
        assert_ne!(s.dav_generation.get(&id).copied().unwrap_or(0), generation, "{edit}: a read under way is not taken in");
        assert!(!s.dav_listed.contains_key(&id) && !s.dav_asked.contains_key(&id) && !s.dav_seen.contains_key(&id), "{edit}");
        assert!(s.mailbox.event(event).is_some_and(|e| e.origin.is_local()), "{edit}: kept, as the mailbox's own");
        assert!(!s.mailbox.calendars.iter().any(|c| c.origin.id == COLLECTION), "{edit}");
        assert!(!s.mailbox.event_changes.iter().any(|c| c.event == event), "{edit}: nothing of it goes to a server");
    }
}

#[test]
fn a_change_made_while_a_create_was_out_survives_a_lost_answer_and_a_retry() {
    // made_first: the first put made it and its answer was lost, so the retry finds it there;
    // else the retry made it, and the title was set back meanwhile.
    for made_first in [true, false] {
        let dir = std::env::temp_dir().join(format!("mc-dav-snapshot-{made_first}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut s, id, _, event) = made();
        s.path = Some(dir.join("mailbox.mailcraft"));
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
        s.run("calendar.edit", &json!({"id": event, "title": "Unterwegs geändert"})).unwrap();
        let again = creates(&mut s, id);
        assert_eq!(again[0].name, up[0].name);
        let (outcome, theirs, want) = if made_first {
            (mailcraft_model::DavPut::Exists, &up[0].body, "Unterwegs geändert")
        } else {
            s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt"})).unwrap();
            (mailcraft_model::DavPut::Created, &again[0].body, "Zahnarzt")
        };
        answered(&mut s, id, vec![answer(event, &up[0].name, outcome)]);
        let name = format!("{}.ics", up[0].name);
        apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", theirs)], false, true, "t2")]);
        assert_eq!(s.mailbox.event(event).unwrap().title, want, "made_first={made_first}: the title here stays");
        let changes = updates(&mut s, id);
        assert_eq!(changes.len(), 1, "made_first={made_first}");
        assert!(changes[0].body.contains(&format!("SUMMARY:{want}")), "made_first={made_first}: {changes:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn what_waits_without_an_etag_for_a_resource_the_server_says_is_gone_is_settled() {
    for (what, listed) in [("change", false), ("change", true), ("deletion", false), ("deletion", true)] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
        if what == "change" {
            s.run("calendar.edit", &json!({"id": event, "title": "Meins"})).unwrap();
        } else {
            s.run("calendar.delete", &json!({"id": event})).unwrap();
        }
        // Deleted elsewhere before the first read: the server's own word, or a whole listing without it.
        let name = format!("{}.ics", up[0].name);
        let said = if listed {
            apply(&mut s, id, None, vec![read(vec![], true, true, "t2")])
        } else {
            apply(&mut s, id, None, vec![read(vec![gone(&name)], false, true, "t2")])
        };
        assert!(s.mailbox.event_changes.iter().all(|c| c.account != id), "{what} listed={listed}: nothing waits");
        assert!(titles(&s).is_empty(), "{what} listed={listed}: it is gone here too");
        if what == "change" {
            assert!(
                said["kept"].to_string().contains("Zahnarzt") || said["kept"].to_string().contains("Meins"),
                "{what} listed={listed}: told: {said}"
            );
        }
    }
}

#[test]
fn a_series_or_a_meeting_never_reaches_a_calendar_server_from_here() {
    let (mut s, id, cal, event) = made();
    let series =
        s.run("calendar.new", &json!({"title": "Jede Woche", "start": "2026-11-21T10:00", "calendar": cal, "recurrence": {"freq": "weekly"}}));
    assert!(series.is_err(), "a new series");
    // One not sent yet doesn't become a meeting or a series by a change either.
    for change in [json!({"attendees": "bo@example.org", "send": true}), json!({"recurrence": {"freq": "weekly"}})] {
        let mut v = change.clone();
        v["id"] = json!(event);
        assert!(s.run("calendar.edit", &v).is_err(), "{change}");
        let up = creates(&mut s, id);
        assert!(up.len() == 1 && !up[0].body.contains("ATTENDEE") && !up[0].body.contains("RRULE"), "{change}: {}", up[0].body);
    }
}

/// The mailbox saved and opened again: what the session alone remembers of a run is gone.
fn opened_again(s: &mut Session) {
    s.mailbox = serde_json::from_str(&serde_json::to_string(&s.mailbox).unwrap()).unwrap();
    s.dav_sent.clear();
    s.dav_again.clear();
    s.forget_history();
}

/// The answer to a create was lost, and the mailbox was opened again before the retry: what the
/// first try sent is kept with the change that waits, so a change made in between goes up over it.
#[test]
fn a_create_found_there_after_the_mailbox_was_opened_again_keeps_what_was_changed_since() {
    for edited in [true, false] {
        let dir = std::env::temp_dir().join(format!("mc-dav-reopen-{edited}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut s, id, _, event) = made();
        s.path = Some(dir.join("mailbox.mailcraft"));
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
        if edited {
            s.run("calendar.edit", &json!({"id": event, "title": "Unterwegs geändert"})).unwrap();
        }
        opened_again(&mut s);
        let again = creates(&mut s, id);
        assert_eq!(again[0].name, up[0].name);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Exists)]);
        let name = format!("{}.ics", up[0].name);
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
        assert_eq!(said["kept"], json!([]), "edited={edited}: {said}");
        assert_eq!(titles(&s), [if edited { "Unterwegs geändert" } else { "Zahnarzt" }], "edited={edited}");
        let up = updates(&mut s, id);
        assert_eq!(up.len(), usize::from(edited), "edited={edited}");
        assert!(up.iter().all(|u| u.etag == "\"e2\"" && u.body.contains("SUMMARY:Unterwegs geändert")), "{up:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Switched off, a calendar server's calendar takes nothing from here: nothing would send it.
#[test]
fn switched_off_nothing_is_made_changed_or_deleted_for_a_calendar_server() {
    let (mut s, id, cal, _) = made();
    let (mut t, tid, e, _kept) = theirs();
    s.dav_writes = false;
    t.dav_writes = false;
    let before = s.mailbox.event_changes.len();
    assert!(s.run("calendar.new", &json!({"title": "Neu", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": cal})).is_err());
    assert_eq!(s.mailbox.event_changes.len(), before, "nothing more waits for account {id}");
    assert!(t.run("calendar.edit", &json!({"id": e, "title": "Anders"})).is_err());
    assert!(t.run("calendar.delete", &json!({"id": e})).is_err());
    assert_eq!(titles(&t), ["Vom Server"]);
    assert!(t.mailbox.event_changes.iter().all(|c| c.account != tid));
    // Whatever rights a saved file gives the calendar.
    s.mailbox.calendars.iter_mut().find(|c| c.id == cal).unwrap().rights = mailcraft_model::Rights::Edit;
    assert!(s.run("calendar.new", &json!({"title": "Neu", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": cal})).is_err());
    assert_eq!(s.mailbox.event_changes.len(), before);
}

/// Calendars are read and changes don't go up (#209, the default): what waits from a session that
/// sent them stays where it is, unsent and not taken for tried, and goes once changes go up again.
#[test]
fn what_waits_from_a_session_with_writes_on_stays_in_one_without() {
    let (mut s, id, e, dir) = theirs_kept("writes-off");
    let more = ["b", "c"].map(|n| change(&format!("{n}.ics"), "\"7\"", &event(n, 23, n)));
    apply(&mut s, id, None, vec![read(more.into(), false, true, "t2")]);
    let of = |s: &Session, title: &str| s.mailbox.events.values().find(|e| e.title == title).unwrap().id;
    let (b, c) = (of(&s, "b"), of(&s, "c"));
    let cal = s.mailbox.event(e).unwrap().calendar;
    s.run("calendar.new", &json!({"title": "Neu", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00", "calendar": cal})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    s.run("calendar.delete", &json!({"id": b})).unwrap();
    let going = |s: &mut Session| {
        let ask = s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone();
        let ask = serde_json::from_value::<mailcraft_model::DavAsk>(ask).unwrap();
        assert_eq!(ask.collections.len(), 1, "read all the same");
        (ask.creates.len(), ask.updates.len(), ask.deletes.len())
    };
    s.switch_dav(Some("read"));
    let waiting = s.mailbox.event_changes.clone();
    assert_eq!((waiting.len(), going(&mut s)), (3, (0, 0, 0)));
    assert!(super::remote::held_for_rights(&s.mailbox, id).is_empty(), "not for want of rights");
    apply(&mut s, id, None, vec![read(vec![], false, true, "t3")]);
    assert_eq!(s.mailbox.event_changes, waiting);
    for (command, params) in [("calendar.edit", json!({"id": c, "title": "Anders"})), ("calendar.delete", json!({"id": c}))] {
        let refused = s.run(command, &params).unwrap_err().to_string();
        assert!(refused.contains("can only be read"), "{command}: {refused}");
    }
    assert_eq!(s.mailbox.event_changes, waiting);
    s.switch_dav(Some("1"));
    assert_eq!(going(&mut s), (1, 1, 1));
    let _ = std::fs::remove_dir_all(dir);
    // A deletion the server made as it was undone here: nothing would make the appointment anew
    // there, so it is kept on this computer, and that is said.
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    s.switch_dav(Some("read"));
    let said = gone_answer(&mut s, id, mailcraft_model::DavGone::Deleted);
    assert_eq!((said["refused"].clone(), s.mailbox.event_changes.len()), (json!(["Vom Server"]), 0));
    apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
    assert_eq!(s.mailbox.event(e).unwrap().origin, mailcraft_model::Origin::default());
}

/// A deletion waits from a session that sent changes, in one that doesn't, and the server's copy
/// changes: the calendar isn't read whole again at every run for what nothing settles now.
#[test]
fn a_waiting_deletion_of_what_changed_there_is_not_read_again_for_good_with_writes_off() {
    for writes in [false, true] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        s.dav_writes = writes;
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &event("a", 22, "Anders"))], false, true, "t2")]);
        assert_eq!(from(&s, id).0, if writes { "" } else { "t2" }, "writes={writes}");
        assert!(s.mailbox.event_changes.len() == 1 && titles(&s).is_empty(), "the deletion still waits");
    }
}

/// An event that an undo's mailbox hasn't, because it was read after that step, is not one the owner
/// deleted: whatever became of an edit's answer, nothing asks its server to delete it.
#[test]
fn an_undo_past_the_read_of_an_event_deletes_nothing_on_the_server() {
    let lost = |s: &mut Session, id: Id| {
        let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        assert_eq!(updates(s, id).len(), 1);
        update_answer(s, id, mailcraft_model::DavPutOver::NotNow);
    };
    let brought = |s: &mut Session, id: Id| {
        apply(s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
    };
    let deletion = |s: &Session| s.mailbox.event_changes.iter().any(|c| c.kind == mailcraft_model::remote::EventChangeKind::Delete);
    // Back past the read, with and without the clock moved meanwhile.
    for moved in [false, true] {
        let (mut s, id) = session();
        let _kept = kept(&mut s);
        s.run("calendar.new", &json!({"title": "Hier", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00"})).unwrap();
        brought(&mut s, id);
        lost(&mut s, id);
        if moved {
            s.mailbox.zone = "Europe/Berlin".into();
        }
        assert!(s.undo() && s.undo());
        assert!(!deletion(&s) && deletes(&mut s, id).is_empty(), "moved={moved}: {:?}", s.mailbox.event_changes);
    }
}

/// A new appointment the server made and changed a little (a category), read back in the same run: it
/// went well, and nobody is told that the server kept another.
#[test]
fn an_appointment_made_and_read_back_in_one_run_is_not_said_to_be_kept() {
    let (mut s, id, _, e) = made();
    let up = creates(&mut s, id);
    let doc = up[0].body.replace("END:VEVENT", "CATEGORIES:Praxis\r\nEND:VEVENT");
    let (server, generation) = (server_of(&s, id), s.dav_generation.get(&id).copied().unwrap_or(0));
    let created = vec![answer(e, &up[0].name, mailcraft_model::DavPut::Created)];
    let collections = vec![read(vec![change(&format!("{}.ics", up[0].name), "\"e1\"", &doc)], false, true, "t2")];
    let download = DavDownload { account: id, email: "ada@example.org".into(), server, generation, created, collections, ..Default::default() };
    let said = s.run("sync.applyDav", &json!({"result": download})).unwrap();
    assert_eq!((said["kept"].clone(), titles(&s)), (json!([]), vec!["Zahnarzt".to_string()]));
    assert!(s.mailbox.event_changes.is_empty() && s.mailbox.event(e).unwrap().categories == ["Praxis"]);
}

/// A document asked for again is still wanted after a read that stopped short of it; not after one that
/// brought it, or that read all there is.
#[test]
fn a_wanted_document_stays_wanted_until_a_read_gets_to_it() {
    for (name, complete, wanted) in [("b.ics", false, 1), ("a.ics", false, 0), ("b.ics", true, 0)] {
        let (mut s, id, e, _kept) = theirs();
        let file = s.path.clone().unwrap();
        crate::dav_raw::drop_one(&file, id, &format!("{COLLECTION}a.ics"));
        assert!(s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).is_err());
        let uid = name.trim_end_matches(".ics");
        apply(&mut s, id, None, vec![read(vec![change(name, "\"7\"", &event(uid, 22, "Vom Server"))], false, complete, "t2")]);
        assert_eq!(s.dav_wanted.lock().unwrap().len(), wanted, "{name}, complete={complete}");
    }
}

/// A change set back while it is unknown whether the server took it isn't tidied away by a look at
/// another account's calendars: the server may have it.
#[test]
fn a_change_set_back_after_a_lost_answer_is_not_tidied_away() {
    let (mut s, id, e, dir) = theirs_kept("tidied");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    update_answer(&mut s, id, mailcraft_model::DavPutOver::NotNow);
    s.run("calendar.edit", &json!({"id": e, "title": "Vom Server"})).unwrap();
    assert_eq!(s.mailbox.event_changes.len(), 1);
    super::remote::tidy_changes(&mut s.mailbox);
    assert_eq!(s.mailbox.event_changes.len(), 1, "it is to be taken back there");
    let _ = std::fs::remove_dir_all(dir);
}

/// A server's event whose document isn't kept here can't be changed or deleted from here (#209
/// D6): without a mailbox file, or once the document is let go of. With it, it can.
#[test]
fn a_servers_event_without_its_document_kept_is_not_changed_or_deleted_from_here() {
    let (mut s, id, e, dir) = theirs_kept("no-doc");
    let href = format!("{COLLECTION}a.ics");
    let file = s.path.clone().unwrap();
    s.path = None;
    let refused = s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap_err().to_string();
    assert!(refused.contains("isn't kept on this computer"), "{refused}");
    assert!(s.dav_wanted.lock().unwrap().is_empty(), "no place to keep it");
    s.path = Some(file.clone());
    crate::dav_raw::drop_one(&file, id, &href);
    assert!(s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).is_err());
    assert!(s.mailbox.event_changes.is_empty() && titles(&s) == ["Vom Server"]);
    // Nor deleted: only its document tells whether it holds more than MailCraft shows.
    let refused = s.run("calendar.delete", &json!({"id": e})).unwrap_err().to_string();
    assert!(refused.contains("can't be deleted from here"), "{refused}");
    let refused = s.run("calendar.delete", &json!({"items": [{"id": e}]})).unwrap_err().to_string();
    assert!(refused.contains("can't be deleted from here"), "{refused}");
    assert!(s.mailbox.event_changes.is_empty() && titles(&s) == ["Vom Server"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A change waiting to go up whose document is let go of after it was made is given up at the
/// next taking-in, the owner told, and the calendar read whole again, which brings the server's
/// version and its document (#209 D6): it never waits for good, nor holds back the reads.
#[test]
fn a_change_whose_document_went_since_is_given_up_and_the_servers_version_read_again() {
    let (mut s, id, e, dir) = theirs_kept("doc-went");
    let href = format!("{COLLECTION}a.ics");
    let file = s.path.clone().unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    crate::dav_raw::drop_one(&file, id, &href);
    let said = apply(&mut s, id, None, vec![]);
    assert!(said["kept"].to_string().contains("Vom Server"), "told: {said}");
    assert!(s.mailbox.event_changes.is_empty(), "nothing waits");
    assert_eq!(s.mailbox.event(e).unwrap().origin.change_key, "", "not named by its old ETag");
    let state = s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.iter().find(|c| c.href == COLLECTION).unwrap().clone();
    assert_eq!((state.sync_token.as_str(), state.ctag.as_str()), ("", ""), "read whole next");
    // The read brings the server's version, and its document with it.
    let doc = event("a", 22, "Vom Server");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t2")]);
    assert_eq!(titles(&s), ["Vom Server"]);
    assert!(crate::dav_raw::has(&file, id, &href, ""));
    let _ = std::fs::remove_dir_all(dir);
}

/// An appointment whose put may have reached the server, the answer lost, and that is deleted
/// here afterwards (#209 D6): a deletion waits for where it would be there, the calendar is read
/// whole next, and it never comes back. When the put never got there, the whole read settles it.
#[test]
fn an_appointment_deleted_after_a_lost_answer_does_not_come_back() {
    use mailcraft_model::DavPut;
    for made_there in [true, false] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
        s.run("calendar.delete", &json!({"id": event})).unwrap();
        let name = format!("{}.ics", up[0].name);
        let waits: Vec<_> = s.mailbox.event_changes.iter().map(|c| (c.kind, c.remote.clone())).collect();
        assert_eq!(waits, [(mailcraft_model::remote::EventChangeKind::Delete, format!("{COLLECTION}{name}"))], "made there: {made_there}");
        let state = s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.iter().find(|c| c.href == COLLECTION).unwrap().clone();
        assert_eq!(state.sync_token, "", "read whole next");
        // The next request forgets what was sent; nothing goes without an ETag.
        assert!(creates(&mut s, id).is_empty());
        assert!(deletes(&mut s, id).is_empty());
        if made_there {
            apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2")]);
            assert!(titles(&s).is_empty(), "it doesn't come back");
            let gone = deletes(&mut s, id);
            assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
        } else {
            apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
            assert!(titles(&s).is_empty() && s.mailbox.event_changes.is_empty(), "settled");
        }
    }
}

/// Changed and then deleted while its put was out: the deletion left for where it would go is made
/// against what was sent, so the server's copy of that is deleted, not kept as changed there.
#[test]
fn an_appointment_changed_and_deleted_while_its_put_was_out_is_deleted_as_it_went() {
    use mailcraft_model::DavPut;
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt, verschoben"})).unwrap();
    s.run("calendar.delete", &json!({"id": event})).unwrap();
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::Created)]);
    assert_eq!(s.mailbox.event_changes.len(), 1, "one deletion");
    let name = format!("{}.ics", up[0].name);
    let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2")]);
    assert!(titles(&s).is_empty(), "it doesn't come back: {said}");
    let gone = deletes(&mut s, id);
    assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
}

/// A new description goes up without the HTML version of the old one the server kept beside it;
/// a change that leaves the description keeps it.
#[test]
fn a_new_description_drops_the_old_html_version_and_another_change_keeps_it() {
    let dir = std::env::temp_dir().join(format!("mc-dav-alt-desc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("mailbox.mailcraft"));
    let doc = event("a", 22, "Vom Server").replace("END:VEVENT", "DESCRIPTION:Alt\r\nX-ALT-DESC;FMTTYPE=text/html:<p>Alt</p>\r\nEND:VEVENT");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    s.run("calendar.edit", &json!({"id": e, "title": "Neu"})).unwrap();
    assert!(updates(&mut s, id)[0].body.contains("X-ALT-DESC"), "kept with another change");
    s.run("calendar.edit", &json!({"id": e, "description": "Neu"})).unwrap();
    let body = &updates(&mut s, id)[0].body;
    assert!(!body.contains("X-ALT-DESC") && body.contains("DESCRIPTION:Neu"), "{body}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What was sent and is still to be answered moves with the events when the zone they are shown
/// in changes, so that the answer compares like with like.
#[test]
fn what_was_sent_moves_with_the_events_when_the_zone_changes() {
    let (mut s, id, _, event) = made();
    s.clock.offset = None;
    s.clock.zone = Some(mailcraft_time::Zone::named("Europe/Berlin").unwrap());
    s.settle_zone();
    creates(&mut s, id);
    assert_eq!(s.dav_sent[&event].start, s.mailbox.event(event).unwrap().start);
    s.clock.zone = Some(mailcraft_time::Zone::named("Europe/London").unwrap());
    assert!(s.settle_zone());
    let now = s.mailbox.event(event).unwrap().clone();
    assert_eq!((s.dav_sent[&event].start, s.dav_sent[&event].end), (now.start, now.end));
    let tried = |s: &Session| s.mailbox.event_changes[0].tried.iter().map(|e| (e.start, e.end)).collect::<Vec<_>>();
    assert_eq!(tried(&s), [(now.start, now.end)]);
    // An edit made before the clock moved is undone after it: what went stays at its moment.
    s.run("calendar.edit", &json!({"id": event, "title": "Anders"})).unwrap();
    s.clock.zone = Some(mailcraft_time::Zone::named("Europe/Berlin").unwrap());
    assert!(s.settle_zone() && s.undo());
    s.settle_zone();
    let now = s.mailbox.event(event).unwrap().clone();
    assert_eq!(now.title, "Zahnarzt");
    assert_eq!(tried(&s), [(now.start, now.end)]);
}

/// A calendar the server stops listing stays while an appointment made in it waits to be sent,
/// so that the put is tried, and refused, rather than waiting for good.
#[test]
fn a_calendar_no_longer_listed_stays_while_an_appointment_made_in_it_waits() {
    let (mut s, id, cal, event) = made();
    let mut empty = listing();
    empty.calendars.clear();
    apply(&mut s, id, Some(empty), vec![]);
    assert!(s.mailbox.calendar(cal).is_some_and(|c| c.origin.id == COLLECTION));
    assert_eq!(creates(&mut s, id).iter().map(|c| c.event).collect::<Vec<_>>(), [event]);
}

/// On a calendar server that takes changes from here, Categorize changes the appointment and
/// the change goes up; a category renamed goes up too. The calendar says it may be edited.
#[test]
fn categories_of_a_servers_appointment_go_up_and_its_calendar_says_it_may_be_edited() {
    let (mut s, id, e, dir) = theirs_kept("categories");
    s.run("calendar.categorize", &json!({"id": e, "category": "Rot"})).unwrap();
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].body.contains("CATEGORIES:Rot"), "{up:?}");
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    s.run("category.rename", &json!({"from": "Rot", "to": "Blau"})).unwrap();
    assert!(s.mailbox.event_changes.iter().any(|c| c.event == e), "the rename goes up");
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.id == COLLECTION).unwrap().id;
    let listed = s.run("calendar.calendars", &json!({})).unwrap();
    let rows: Vec<Value> = listed["groups"].as_array().unwrap().iter().flat_map(|g| g["calendars"].as_array().unwrap().clone()).collect();
    let row = rows.iter().find(|c| c["id"] == json!(cal)).unwrap();
    assert_eq!((row["readOnly"].clone(), row["rights"].clone()), (json!(false), json!("edit")));
    let _ = std::fs::remove_dir_all(dir);
}

/// A category renamed or removed while a calendar server's series and meeting carry it: the
/// change is made here; the appointment's and the whole series' go up, the meeting keeps the old
/// name on the server, as on a calendar this account may only read. Switched off, nothing goes up.
#[test]
fn a_category_on_a_servers_series_or_meeting_is_renamed_and_removed_here_only() {
    let (mut s, id, e, dir) = theirs_kept("category-series");
    s.run("calendar.categorize", &json!({"id": e, "category": "Rot"})).unwrap();
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    let series = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Standup\r\nCATEGORIES:Rot\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let meeting = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261103T100000Z\r\nDTEND:20261103T110000Z\r\nSUMMARY:Review\r\nCATEGORIES:Rot\r\nORGANIZER:mailto:grace@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"1\"", series), change("m.ics", "\"1\"", meeting)], false, true, "t2")]);
    let others: Vec<Id> = s.mailbox.events.values().filter(|x| x.title == "Standup" || x.title == "Review").map(|x| x.id).collect();
    assert_eq!(others.len(), 2);
    let categories = |s: &Session, id: Id| s.mailbox.event(id).unwrap().categories.clone();
    let waiting = |s: &Session, id: Id| s.mailbox.event_changes.iter().any(|c| c.event == id);
    s.run("category.rename", &json!({"from": "Rot", "to": "Blau"})).unwrap();
    for &x in &others {
        assert_eq!(categories(&s, x), ["Blau"]);
    }
    let series_id = s.mailbox.events.values().find(|x| x.title == "Standup").unwrap().id;
    let meeting_id = s.mailbox.events.values().find(|x| x.title == "Review").unwrap().id;
    assert!(waiting(&s, series_id), "a whole series is changed on the server");
    assert!(!waiting(&s, meeting_id), "a meeting isn't changed on the server");
    assert!(waiting(&s, e), "the appointment's change goes up");
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    let before = s.mailbox.event_changes.clone();
    s.dav_writes = false;
    s.run("category.remove", &json!({"name": "Blau"})).unwrap();
    for &x in others.iter().chain([&e]) {
        assert!(categories(&s, x).is_empty());
    }
    assert_eq!(s.mailbox.event_changes, before, "switched off, nothing more goes up");
    let _ = std::fs::remove_dir_all(dir);
}

/// Changed after its put's answer was lost, then deleted: the deletion left for where it would be
/// goes against what was sent, so the server's copy of that is deleted, not brought back.
#[test]
fn an_appointment_changed_after_a_lost_answer_and_deleted_is_deleted_as_it_went() {
    use mailcraft_model::DavPut;
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
    s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt, verschoben"})).unwrap();
    s.run("calendar.delete", &json!({"id": event})).unwrap();
    let base = s.mailbox.event_changes.iter().find_map(|c| c.base.as_deref()).map(|b| b.title.clone());
    assert_eq!(base.as_deref(), Some("Zahnarzt"), "what was sent");
    let name = format!("{}.ics", up[0].name);
    let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2")]);
    assert!(titles(&s).is_empty(), "it doesn't come back: {said}");
    let gone = deletes(&mut s, id);
    assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
}

/// A calendar server's document that holds more than MailCraft shows of it (#209 D6): days of its
/// own, a rule MailCraft doesn't read, a day of a series alone, people named only by `urn:uuid:`,
/// or a second appointment. What is read of it may look like one appointment, but changing or
/// deleting it from here would lose the rest on the server: refused, alone or in a batch, and a
/// category renamed is renamed here only. The answer comes from the document, not the event.
#[test]
fn a_document_holding_more_than_mailcraft_shows_is_neither_changed_nor_deleted_from_here() {
    let doc = |extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:x\r\nDTSTART:20261122T100000Z\r\nDTEND:20261122T110000Z\r\nSUMMARY:Mehr\r\nCATEGORIES:Rot\r\n{extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    let second = "BEGIN:VEVENT\r\nUID:y\r\nDTSTART:20261123T100000Z\r\nDTEND:20261123T110000Z\r\nSUMMARY:Zweites\r\nEND:VEVENT\r\nEND:VCALENDAR";
    let cases = [
        ("days of its own", doc("RDATE:20261124T100000Z\r\n")),
        ("a rule not read", doc("RRULE:FREQ=HOURLY;COUNT=3\r\n")),
        ("a day alone", doc("RECURRENCE-ID:20261122T100000Z\r\n")),
        ("people by urn:uuid", doc("ORGANIZER:urn:uuid:77aa0000\r\nATTENDEE:urn:uuid:5f0c0000\r\n")),
        ("two appointments", doc("").replace("END:VCALENDAR", second)),
    ];
    for (what, raw) in cases {
        let (mut s, id) = session();
        let _kept = kept(&mut s);
        apply(&mut s, id, Some(listing()), vec![read(vec![change("x.ics", "\"1\"", &raw)], true, true, "t1")]);
        let e = s.mailbox.events.values().find(|e| e.title == "Mehr").unwrap_or_else(|| panic!("{what}: read")).id;
        let before = s.mailbox.event(e).unwrap().clone();
        let holds_more = |r: Result<Value, crate::CmdError>| r.is_err_and(|e| e.to_string().contains("holds more than MailCraft shows"));
        assert!(holds_more(s.run("calendar.edit", &json!({"id": e, "title": "Meins"}))), "{what}: changed");
        assert!(holds_more(s.run("calendar.delete", &json!({"id": e}))), "{what}: deleted");
        assert!(holds_more(s.run("calendar.delete", &json!({"items": [{"id": e}]}))), "{what}: deleted in a batch");
        s.run("category.set", &json!({"name": "Rot", "color": "#CC3333"})).unwrap();
        s.run("category.rename", &json!({"from": "Rot", "to": "Blau"})).unwrap();
        assert_eq!(s.mailbox.event(e).unwrap().categories, ["Blau"], "{what}");
        assert!(s.mailbox.event_changes.is_empty(), "{what}: nothing goes up");
        assert_eq!(s.mailbox.event(e).unwrap().title, before.title, "{what}");
    }
    // One that is here on some of its days: the others would go from the server with it.
    let (mut s, id) = session();
    let _kept = kept(&mut s);
    let some = doc("RRULE:FREQ=MONTHLY;BYMONTHDAY=8,22\r\n");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("x.ics", "\"1\"", &some)], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Mehr").unwrap().clone();
    assert!(e.recurrence.as_ref().unwrap().partly);
    for (command, params) in [("calendar.edit", json!({"id": e.id, "title": "Meins"})), ("calendar.delete", json!({"id": e.id}))] {
        assert!(s.run(command, &params).is_err(), "{command}");
    }
    assert!(!super::remote::shown_whole(&some, &e));
    assert!(s.mailbox.event_changes.is_empty() && s.mailbox.event(e.id) == Some(&e));
}

// ----- Writes whose answer was lost (#209 D6) -----

/// A change the server took, its answer lost, and a second one made since: the second goes up over
/// the first, whether the read shows the server's version before the next put or the put finds it
/// changed, and whether the program was closed in between. Nothing of it reads as a conflict.
#[test]
fn a_change_made_after_a_lost_answer_goes_up_over_what_the_server_took() {
    use mailcraft_model::DavPutOver;
    for (read_first, reopened) in [(true, false), (true, true), (false, false), (false, true)] {
        let case = format!("lost-{read_first}-{reopened}");
        let (mut s, id, e, dir) = theirs_kept(&case);
        s.run("calendar.edit", &json!({"id": e, "title": "Erste"})).unwrap();
        let sent = updates(&mut s, id);
        update_answer(&mut s, id, DavPutOver::NotNow);
        s.run("calendar.edit", &json!({"id": e, "title": "Zweite"})).unwrap();
        if reopened {
            opened_again(&mut s);
        }
        if !read_first {
            // The put finds another ETag: that may be the first change, so it is not given up.
            assert_eq!(updates(&mut s, id)[0].etag, "\"7\"", "{case}");
            let said = update_answer(&mut s, id, DavPutOver::Conflict);
            assert_eq!(said["kept"], json!([]), "{case}");
            let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
            assert_eq!(state.sync_token, "", "{case}: read whole next");
            assert!(updates(&mut s, id).is_empty(), "{case}: waits for that read");
        }
        let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], true, true, "t2")]);
        assert_eq!(said["kept"], json!([]), "{case}");
        assert_eq!(titles(&s), ["Zweite"], "{case}");
        let up = updates(&mut s, id);
        assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains("SUMMARY:Zweite"), "{case}: {up:?}");
        // Taken this time: nothing is left to go.
        update_answer(&mut s, id, DavPutOver::Done);
        assert!(s.mailbox.event_changes.is_empty(), "{case}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Several tries, each changed since and none answered: the server took one of them, whichever.
#[test]
fn whichever_of_several_unanswered_tries_the_server_took_is_known_again() {
    for taken in 0..3 {
        let (mut s, id, e, dir) = theirs_kept(&format!("tries-{taken}"));
        let mut bodies = Vec::new();
        for title in ["Eins", "Zwei", "Drei"] {
            s.run("calendar.edit", &json!({"id": e, "title": title})).unwrap();
            bodies.push(updates(&mut s, id)[0].body.clone());
            // (The same try again is kept once.)
            updates(&mut s, id);
            update_answer(&mut s, id, mailcraft_model::DavPutOver::NotNow);
        }
        assert_eq!(s.mailbox.event_changes[0].tried.len(), 3);
        let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &bodies[taken])], false, true, "t2")]);
        assert_eq!((said["kept"].clone(), titles(&s)), (json!([]), vec!["Drei".to_string()]), "taken={taken}");
        let up = updates(&mut s, id);
        assert_eq!(up.len(), usize::from(taken < 2), "taken={taken}: {up:?}");
        assert!(up.iter().all(|u| u.etag == "\"8\"" && u.body.contains("SUMMARY:Drei")), "taken={taken}: {up:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What was tried is kept within bounds, however often it is changed and sent without an answer.
#[test]
fn unanswered_tries_are_kept_within_bounds() {
    let (mut s, id, e, dir) = theirs_kept("bounds");
    for n in 0..20 {
        s.run("calendar.edit", &json!({"id": e, "title": format!("Nr. {n}")})).unwrap();
        updates(&mut s, id);
    }
    let tried: Vec<&str> = s.mailbox.event_changes[0].tried.iter().map(|e| e.title.as_str()).collect();
    assert_eq!((tried.len(), tried.last()), (mailcraft_model::remote::MAX_TRIED, Some(&"Nr. 19")));
    let _ = std::fs::remove_dir_all(dir);
}

/// After a lost answer, a change really made elsewhere still wins, and the owner is told; and a
/// server whose ETag never matches is not asked for good.
#[test]
fn after_a_lost_answer_a_change_made_elsewhere_still_wins_and_nothing_is_tried_for_good() {
    use mailcraft_model::DavPutOver;
    let (mut s, id, e, dir) = theirs_kept("elsewhere");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    updates(&mut s, id);
    updates(&mut s, id);
    update_answer(&mut s, id, DavPutOver::Conflict);
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &event("a", 22, "Am Telefon"))], true, true, "t2")]);
    assert_eq!(said["kept"], json!(["Vom Server"]), "told");
    assert!(titles(&s) == ["Am Telefon"] && s.mailbox.event_changes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
    // The read shows what the change was made on, as before: tried once more, then given up.
    let (mut s, id, e, dir) = theirs_kept("never-matches");
    let doc = crate::dav_raw::read(s.path.as_deref().unwrap(), id, &format!("{COLLECTION}a.ics"), "").unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    updates(&mut s, id);
    updates(&mut s, id);
    update_answer(&mut s, id, DavPutOver::Conflict);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t2")]);
    assert_eq!(updates(&mut s, id).len(), 1);
    let said = update_answer(&mut s, id, DavPutOver::Conflict);
    assert!(said["kept"] == json!(["Vom Server"]) && s.mailbox.event_changes.is_empty(), "{said}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A change whose answer was lost and that is taken back here, by Undo or by hand: it is taken
/// back on the server too, never brought back by the next read.
#[test]
fn a_change_taken_back_after_a_lost_answer_is_taken_back_on_the_server() {
    use mailcraft_model::DavPutOver;
    for (how, taken) in [("undo", true), ("undo", false), ("by hand", true), ("by hand", false)] {
        let (mut s, id, e, dir) = theirs_kept(&format!("lost-back-{}-{taken}", how.len()));
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        let sent = updates(&mut s, id);
        update_answer(&mut s, id, DavPutOver::NotNow);
        if how == "undo" {
            assert!(s.undo());
        } else {
            s.run("calendar.edit", &json!({"id": e, "title": "Vom Server"})).unwrap();
        }
        assert_eq!(titles(&s), ["Vom Server"]);
        if taken {
            let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], false, true, "t2")]);
            assert_eq!((said["kept"].clone(), titles(&s)), (json!([]), vec!["Vom Server".to_string()]), "{how}");
            let up = updates(&mut s, id);
            assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains("SUMMARY:Vom Server"), "{how}: {up:?}");
        } else {
            // Never taken: the server has what is here, and the put says so.
            assert_eq!(updates(&mut s, id)[0].etag, "\"7\"", "{how}");
        }
        update_answer(&mut s, id, DavPutOver::Done);
        assert!(s.mailbox.event_changes.is_empty() && titles(&s) == ["Vom Server"], "{how} {taken}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Undone past the read that brought another event at its address, after a lost answer: what is
/// here then is never written into that one.
#[test]
fn what_an_undo_puts_back_is_never_written_into_another_event_at_its_address() {
    let (mut s, id, e, dir) = theirs_kept("undo-another");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Vom Server"})).unwrap();
    assert!(s.mailbox.event_changes.is_empty());
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &event("another", 23, "Fremd"))], false, true, "t2")]);
    s.run("calendar.edit", &json!({"id": e, "title": "Fremd, anders"})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    update_answer(&mut s, id, mailcraft_model::DavPutOver::NotNow);
    assert!(s.undo() && s.undo());
    assert_eq!((titles(&s), s.mailbox.event(e).unwrap().uid.as_str()), (vec!["Meins".to_string()], "a"));
    let up = updates(&mut s, id);
    assert!(up.is_empty(), "{up:?}");
    // It is given up, the owner is told, and the next read brings what is there.
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!((said["kept"].clone(), s.mailbox.event_changes.len()), (json!(["Fremd"]), 0));
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &event("another", 23, "Fremd"))], false, true, "t3")]);
    assert_eq!(titles(&s), ["Fremd"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// An undone change that is done again after its lost answer is known on the server as it went.
#[test]
fn a_change_undone_and_done_again_after_a_lost_answer_is_settled_by_the_read() {
    let (mut s, id, e, dir) = theirs_kept("redo");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    let sent = updates(&mut s, id);
    assert!(s.undo() && s.redo());
    assert_eq!(s.mailbox.event_changes.iter().map(|c| c.tried.len()).collect::<Vec<_>>(), [1]);
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], false, true, "t2")]);
    assert_eq!((said["kept"].clone(), titles(&s)), (json!([]), vec!["Meins".to_string()]));
    assert!(s.mailbox.event_changes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// An appointment whose making is undone after a lost answer is deleted on the server, not brought
/// back by the next read; done again, it is the one the server has.
#[test]
fn an_appointment_undone_after_a_lost_answer_does_not_come_back() {
    use mailcraft_model::DavPut;
    for redone in [false, true] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
        assert!(s.undo());
        assert!(titles(&s).is_empty());
        if redone {
            assert!(s.redo());
        }
        let name = format!("{}.ics", up[0].name);
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2")]);
        assert_eq!(said["kept"], json!([]), "redone={redone}");
        if redone {
            assert_eq!(titles(&s), ["Zahnarzt"], "once");
            assert!(creates(&mut s, id).is_empty() && s.mailbox.event_changes.is_empty());
        } else {
            assert!(titles(&s).is_empty(), "it doesn't come back");
            let gone = deletes(&mut s, id);
            assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
        }
    }
}

/// The read brings an appointment made here before its lost answer is asked for again: it is the
/// same one, and what was changed since goes up over it.
#[test]
fn an_appointment_the_read_brings_before_the_retry_is_not_there_twice_and_keeps_its_change() {
    for reopened in [false, true] {
        let (mut s, id, _, event) = made();
        let _kept = kept(&mut s);
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
        s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt, verschoben"})).unwrap();
        if reopened {
            opened_again(&mut s);
        }
        let name = format!("{}.ics", up[0].name);
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
        assert_eq!((said["kept"].clone(), titles(&s)), (json!([]), vec!["Zahnarzt, verschoben".to_string()]), "reopened={reopened}");
        assert!(creates(&mut s, id).is_empty(), "reopened={reopened}");
        let changes = updates(&mut s, id);
        assert!(changes.len() == 1 && changes[0].etag == "\"e2\"" && changes[0].body.contains("verschoben"), "reopened={reopened}: {changes:?}");
    }
}

/// Deleted after a change whose answer was lost: the deletion goes over what the server took.
#[test]
fn an_appointment_deleted_after_a_changes_lost_answer_is_deleted_on_the_server() {
    use mailcraft_model::{DavGone, DavPutOver};
    let (mut s, id, e, dir) = theirs_kept("lost-deleted");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    let sent = updates(&mut s, id);
    update_answer(&mut s, id, DavPutOver::NotNow);
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id)[0].etag, "\"7\"");
    let said = gone_answer(&mut s, id, DavGone::Changed);
    assert_eq!(said["kept"], json!([]));
    assert!(deletes(&mut s, id).is_empty(), "waits for the read");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], true, true, "t2")]);
    assert!(titles(&s).is_empty(), "it doesn't come back");
    assert_eq!(deletes(&mut s, id)[0].etag, "\"8\"");
    // The server changed it since all the same: given up, the owner told.
    let said = gone_answer(&mut s, id, DavGone::Changed);
    assert_eq!(said["kept"].as_array().map(Vec::len), Some(1), "{said}");
    assert!(s.mailbox.event_changes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// A deletion the server made, its answer lost, and undone here: the appointment is made anew
/// there, never taken away by the read that finds it gone; a deletion it never made leaves it.
#[test]
fn a_deletion_undone_after_a_lost_answer_loses_nothing() {
    use mailcraft_model::{DavGone, DavPutOver};
    for (there, listed) in [("gone", true), ("gone", false), ("kept", false)] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        assert_eq!(deletes(&mut s, id).len(), 1);
        gone_answer(&mut s, id, DavGone::NotNow);
        assert!(s.undo());
        // (As the window does after every change of the mailbox.)
        assert!(super::remote::settle_changes(&mut s).is_empty());
        assert_eq!(titles(&s), ["Vom Server"]);
        assert_eq!(updates(&mut s, id)[0].etag, "\"7\"", "{there}: asked whether it is there still");
        if there == "kept" {
            update_answer(&mut s, id, DavPutOver::Done);
            assert!(s.mailbox.event_changes.is_empty());
        } else {
            update_answer(&mut s, id, DavPutOver::Conflict);
            let word = if listed { read(vec![], true, true, "t2") } else { read(vec![gone("a.ics")], false, true, "t2") };
            let said = apply(&mut s, id, None, vec![word]);
            assert_eq!(said["kept"], json!([]), "listed={listed}");
            let up = creates(&mut s, id);
            assert!(up.len() == 1 && up[0].body.contains("SUMMARY:Vom Server"), "listed={listed}: {up:?}");
        }
        assert_eq!(titles(&s), ["Vom Server"], "{there} listed={listed}");
    }
}

/// A deletion the server made, its answer lost: asked again, a server may say the resource is not
/// as it was (412) rather than gone. The read shows it is gone, and nothing is told as kept.
#[test]
fn a_deletion_asked_again_after_a_lost_answer_is_done_once_the_read_says_it_is_gone() {
    use mailcraft_model::DavGone;
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    deletes(&mut s, id);
    gone_answer(&mut s, id, DavGone::NotNow);
    opened_again(&mut s);
    assert_eq!(deletes(&mut s, id).len(), 1);
    let said = gone_answer(&mut s, id, DavGone::Changed);
    assert_eq!(said["kept"], json!([]));
    apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
    assert!(titles(&s).is_empty() && s.mailbox.event_changes.is_empty());
}

/// What goes is saved with the mailbox before its answer comes, or a program closed meanwhile
/// would not know of it; asked again as it went, there is nothing new to save.
#[test]
fn what_goes_to_the_server_is_to_be_saved() {
    for what in ["change", "deletion"] {
        let (mut s, id, e, dir) = theirs_kept(&format!("saved-{what}"));
        if what == "change" {
            s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        } else {
            s.run("calendar.delete", &json!({"id": e})).unwrap();
        }
        for first in [true, false] {
            s.dirty = false;
            updates(&mut s, id);
            assert_eq!(s.dirty, first, "{what}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Once the read has shown that the server took a change whose answer was lost, undoing it here
/// alone would only be reversed by the next read: the history goes, as it does with an answer.
#[test]
fn a_change_the_read_shows_the_server_took_is_settled_with_it() {
    let (mut s, id, e, dir) = theirs_kept("settled-by-read");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    let sent = updates(&mut s, id);
    update_answer(&mut s, id, mailcraft_model::DavPutOver::NotNow);
    assert!(s.can_undo());
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], false, true, "t2")]);
    assert!(s.mailbox.event_changes.is_empty() && !s.can_undo());
    let _ = std::fs::remove_dir_all(dir);
}

/// An edit of an appointment not known to be on the server, undone after it went up with the
/// edit: the read brings that version, which is the same appointment, and it is taken back there.
#[test]
fn an_edit_undone_after_the_appointment_went_up_with_it_is_taken_back_there() {
    let (mut s, id, _, event) = made();
    let _kept = kept(&mut s);
    s.run("calendar.edit", &json!({"id": event, "title": "Anders"})).unwrap();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
    assert!(s.undo());
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    assert_eq!(titles(&s), ["Zahnarzt"], "once, as it is here");
    let changes = updates(&mut s, id);
    assert!(changes.len() == 1 && changes[0].body.contains("SUMMARY:Zahnarzt"), "{changes:?}");
}

/// A change waiting for the read that settles it, undone meanwhile: the event isn't named by its
/// old ETag again, or a server that still has that one would never bring it.
#[test]
fn an_undo_does_not_bring_back_an_etag_the_server_said_is_not_its_own() {
    let (mut s, id, e, dir) = theirs_kept("undo-etag");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    updates(&mut s, id);
    updates(&mut s, id);
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Conflict);
    assert!(s.undo());
    assert_eq!((titles(&s), s.mailbox.event(e).unwrap().origin.change_key.as_str()), (vec!["Vom Server".to_string()], ""));
    let _ = std::fs::remove_dir_all(dir);
}

/// A deletion done again (Redo) after a change went up without an answer goes over that change.
#[test]
fn a_deletion_done_again_after_a_changes_lost_answer_goes_over_it() {
    use mailcraft_model::{DavGone, DavPutOver};
    let (mut s, id, e, dir) = theirs_kept("redo-delete");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert!(s.undo());
    let sent = updates(&mut s, id);
    update_answer(&mut s, id, DavPutOver::NotNow);
    assert!(s.redo() && titles(&s).is_empty());
    assert_eq!(deletes(&mut s, id).len(), 1);
    let said = gone_answer(&mut s, id, DavGone::Changed);
    assert_eq!(said["kept"], json!([]));
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], true, true, "t2")]);
    assert!(titles(&s).is_empty());
    assert_eq!(deletes(&mut s, id)[0].etag, "\"8\"");
    let _ = std::fs::remove_dir_all(dir);
}

/// Sent twice, changed in between, neither answered, then deleted: whichever the server made, the
/// deletion goes over it.
#[test]
fn an_appointment_deleted_after_two_unanswered_puts_is_deleted_whichever_was_made() {
    for taken in 0..2 {
        let (mut s, id, _, event) = made();
        let mut up = creates(&mut s, id);
        s.run("calendar.edit", &json!({"id": event, "title": "Anders"})).unwrap();
        up.extend(creates(&mut s, id));
        s.run("calendar.delete", &json!({"id": event})).unwrap();
        let name = format!("{}.ics", up[0].name);
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[taken].body)], true, true, "t2")]);
        assert!(titles(&s).is_empty() && said["kept"] == json!([]), "taken={taken}: {said}");
        assert_eq!(deletes(&mut s, id).len(), 1, "taken={taken}");
    }
}

/// Deleted, undone and deleted again while no answer came: the server may have deleted it the
/// first time, so a 412 waits for the read, and nothing is told as kept.
#[test]
fn a_deletion_made_again_after_an_undone_one_is_known_to_have_been_asked() {
    use mailcraft_model::DavGone;
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    deletes(&mut s, id);
    gone_answer(&mut s, id, DavGone::NotNow);
    assert!(s.undo());
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert_eq!(gone_answer(&mut s, id, DavGone::Changed)["kept"], json!([]));
    apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
    assert!(titles(&s).is_empty() && s.mailbox.event_changes.is_empty());
}

/// A deletion the read shows as done is settled with the server as one it answers is: undoing it
/// here alone would only bring the appointment back until the next read takes it away.
#[test]
fn a_deletion_the_read_shows_as_done_is_not_undone_here_alone() {
    for listed in [true, false] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        deletes(&mut s, id);
        gone_answer(&mut s, id, mailcraft_model::DavGone::NotNow);
        assert!(s.can_undo());
        let word = if listed { read(vec![], true, true, "t2") } else { read(vec![gone("a.ics")], false, true, "t2") };
        apply(&mut s, id, None, vec![word]);
        assert!(s.mailbox.event_changes.is_empty() && !s.can_undo(), "listed={listed}");
    }
}

/// The document of an appointment whose deletion waits stays, though no event names it: undone,
/// the appointment is put again into it, not given up as one the server kept.
#[test]
fn the_document_of_a_waiting_deletion_stays_for_its_undo() {
    let (mut s, id, e, dir) = theirs_kept("swept");
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    deletes(&mut s, id);
    gone_answer(&mut s, id, mailcraft_model::DavGone::NotNow);
    apply(&mut s, id, Some(listing()), vec![]);
    assert!(crate::dav_raw::has(s.path.as_deref().unwrap(), id, &format!("{COLLECTION}a.ics"), ""));
    assert!(s.undo());
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!(said["kept"], json!([]));
    assert_eq!(updates(&mut s, id).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// An undo that brings back an appointment yet to be made keeps what it went up as before, also
/// when the deletion undone had been settled against it already.
#[test]
fn an_undo_keeps_what_an_appointment_went_up_as_before_its_deletion() {
    use mailcraft_model::{DavGone, DavPut};
    let (mut s, id, _, event) = made();
    let _kept = kept(&mut s);
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
    s.run("calendar.edit", &json!({"id": event, "title": "Anders"})).unwrap();
    s.run("calendar.delete", &json!({"id": event})).unwrap();
    let name = format!("{}.ics", up[0].name);
    let there = || read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2");
    apply(&mut s, id, None, vec![there()]);
    assert_eq!(deletes(&mut s, id).len(), 1);
    let answer_lost = DavDownload {
        account: id,
        email: "ada@example.org".into(),
        server: server_of(&s, id),
        deleted: vec![mailcraft_model::DavDeleted { href: format!("{COLLECTION}{name}"), outcome: DavGone::NotNow }],
        ..Default::default()
    };
    s.run("sync.applyDav", &json!({"result": answer_lost})).unwrap();
    assert!(s.undo());
    let again = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &again[0].name, DavPut::Exists)]);
    let said = apply(&mut s, id, None, vec![there()]);
    assert_eq!((said["kept"].clone(), titles(&s)), (json!([]), vec!["Anders".to_string()]));
    assert!(updates(&mut s, id)[0].body.contains("SUMMARY:Anders"));
}

/// On a server that gives no ETag, an appointment found there after a lost answer is settled by
/// what the read shows: nothing waits for an ETag that never comes.
#[test]
fn without_etags_an_appointment_found_there_as_it_is_here_is_settled() {
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "", &up[0].body)], true, true, "t2")]);
    assert!(s.mailbox.event_changes.is_empty() && titles(&s) == ["Zahnarzt"]);
    // So what changes there comes down.
    let theirs = up[0].body.replace("SUMMARY:Zahnarzt", "SUMMARY:Am Telefon");
    apply(&mut s, id, None, vec![read(vec![change(&name, "", &theirs)], true, true, "t3")]);
    assert_eq!(titles(&s), ["Am Telefon"]);
}

/// A deletion that takes a new ETag takes the document that came with it: undone, the appointment
/// goes into that one, and what another program wrote there since stays. One that holds more than
/// MailCraft shows by now is not deleted unseen.
#[test]
fn a_deletion_settled_by_a_read_keeps_the_document_that_came() {
    use mailcraft_model::DavGone;
    for (added, deleted) in [("URL:https://example.org/plan", true), ("RDATE:20261129T100000Z", false)] {
        let (mut s, id, e, dir) = theirs_kept(&format!("newer-doc-{deleted}"));
        let doc = crate::dav_raw::read(s.path.as_deref().unwrap(), id, &format!("{COLLECTION}a.ics"), "").unwrap();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        deletes(&mut s, id);
        deletes(&mut s, id);
        gone_answer(&mut s, id, DavGone::Changed);
        let newer = doc.replace("SUMMARY", &format!("{added}\r\nSUMMARY"));
        let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &newer)], true, true, "t2")]);
        assert_eq!(said["kept"] == json!([]), deleted, "{added}: {said}");
        assert_eq!(deletes(&mut s, id).len(), usize::from(deleted), "{added}");
        if deleted {
            gone_answer(&mut s, id, DavGone::NotNow);
            assert!(s.undo());
            let up = updates(&mut s, id);
            assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains(added), "{up:?}");
        } else {
            assert!(titles(&s).contains(&"Vom Server".to_string()), "{added}: it comes back");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Refused when it is asked again, though the server made it at the first try: the read of the
/// same run brings it, so it is that one, not a second one kept on this computer.
#[test]
fn an_appointment_refused_at_the_retry_but_made_before_is_not_there_twice() {
    use mailcraft_model::DavPut;
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
    creates(&mut s, id);
    let name = format!("{}.ics", up[0].name);
    let download = DavDownload {
        account: id,
        email: "ada@example.org".into(),
        server: server_of(&s, id),
        created: vec![answer(event, &up[0].name, DavPut::Refused)],
        collections: vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")],
        ..Default::default()
    };
    let said = s.run("sync.applyDav", &json!({"result": download})).unwrap();
    assert_eq!((said["refused"].clone(), titles(&s)), (json!([]), vec!["Zahnarzt".to_string()]));
    assert!(s.mailbox.event_changes.is_empty());
}

// ----- Changes that can't be written, alarms, and texts as they come back (#209 D6) -----

/// A document that begins with a byte order mark takes a change as any other does; one that
/// becomes a document of two appointments while a change waits can't, so the change is given up
/// and the owner told, not skipped for good.
#[test]
fn a_change_goes_into_a_marked_document_and_is_given_up_for_one_that_can_not_take_it() {
    let (mut s, id, e, dir) = theirs_kept("mark");
    let marked = format!("\u{feff}{}", event("a", 22, "Mit Marke"));
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &marked)], false, true, "t2")]);
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    assert!(updates(&mut s, id)[0].body.contains("SUMMARY:Meins"));
    let two = event("a", 22, "Am Telefon")
        .replace("END:VCALENDAR", "BEGIN:VEVENT\r\nUID:z\r\nDTSTART:20261128T100000Z\r\nSUMMARY:Zweiter\r\nEND:VEVENT\r\nEND:VCALENDAR");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &two)], false, true, "t3")]);
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!(said["kept"], json!(["Mit Marke"]), "told");
    assert!(s.mailbox.event_changes.is_empty());
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert_eq!(state.sync_token, "", "read whole next");
    let _ = std::fs::remove_dir_all(dir);
}

/// A moved appointment goes off at the time it says here: a reminder the server's document gives
/// as a moment is moved along, and every other alarm of that kind as far as the appointment.
#[test]
fn a_moved_appointment_takes_its_alarms_along() {
    let (mut s, id, e, dir) = theirs_kept("alarms");
    let alarm = |at: &str| format!("BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER;VALUE=DATE-TIME:{at}\r\nEND:VALARM\r\n");
    let doc = event("a", 22, "Zug").replace("END:VEVENT", &format!("{}{}END:VEVENT", alarm("20261122T093000Z"), alarm("20261121T180000Z")));
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], false, true, "t2")]);
    assert_eq!(s.mailbox.event(e).unwrap().reminder_minutes, Some(30));
    s.run("calendar.move", &json!({"id": e, "start": "2026-11-23T12:00"})).unwrap();
    let body = updates(&mut s, id)[0].body.clone();
    assert!(body.contains("TRIGGER:-PT30M") && body.contains("20261122T200000Z") && !body.contains("20261121T180000Z"), "{body}");
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &body)], false, true, "t3")]);
    assert_eq!(s.mailbox.event(e).unwrap().reminder_minutes, Some(30), "as it said here");
    let _ = std::fs::remove_dir_all(dir);
}

/// What is cut away of a text on its way in (two spaces in a title, a joiner in a note) makes no
/// conflict: an appointment made with it, changed or deleted before the first read, is the one
/// the server has.
#[test]
fn texts_that_come_back_tidied_are_no_conflict() {
    for what in ["change", "deletion", "nothing"] {
        let (mut s, id) = session();
        let _kept = kept(&mut s);
        apply(&mut s, id, Some(listing()), vec![read(vec![], true, true, "t1")]);
        let cal = s.mailbox.calendars.iter().find(|c| c.origin.id == COLLECTION).unwrap().id;
        let new = json!({"title": "Zahnarzt", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00", "calendar": cal});
        let event = s.run("calendar.new", &new).unwrap()["id"].as_u64().unwrap();
        {
            let e = s.mailbox.event_mut(event).unwrap();
            (e.title, e.description) = ("Zahnarzt  mit  Kind".into(), "Familie 👨\u{200d}👩\u{200d}👧".into());
        }
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
        match what {
            "change" => drop(s.run("calendar.edit", &json!({"id": event, "location": "Raum 2"})).unwrap()),
            "deletion" => drop(s.run("calendar.delete", &json!({"id": event})).unwrap()),
            _ => {}
        }
        let name = format!("{}.ics", up[0].name);
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
        assert_eq!(said["kept"], json!([]), "{what}");
        assert_eq!(updates(&mut s, id).iter().filter(|u| u.body.contains("LOCATION:Raum 2")).count(), usize::from(what == "change"), "{what}");
        assert_eq!(deletes(&mut s, id).len(), usize::from(what == "deletion"), "{what}");
    }
}

/// A calendar that is gone from the server takes along what waited for a read of it: nothing
/// waits for good, and the owner is told of a change that got lost.
#[test]
fn what_waits_for_a_read_of_a_calendar_that_is_gone_ends_with_it() {
    for what in ["calendar.edit", "calendar.delete"] {
        let (mut s, id, e, _kept) = theirs();
        s.run(what, &json!({"id": e, "title": "Meins"})).unwrap();
        for outcome in [mailcraft_model::DavPutOver::NotNow, mailcraft_model::DavPutOver::Conflict] {
            updates(&mut s, id);
            update_answer(&mut s, id, outcome);
        }
        assert_eq!(s.mailbox.event_changes.len(), 1, "{what}: waits for the read");
        let none = DavListing { calendars: vec![], ..listing() };
        let said = apply(&mut s, id, Some(none), vec![]);
        assert!(s.mailbox.event_changes.is_empty() && !s.can_undo(), "{what}");
        assert!(s.mailbox.calendars.iter().all(|c| c.origin.id != COLLECTION), "{what}: the calendar goes");
        assert_eq!(said["kept"], if what == "calendar.edit" { json!(["Vom Server"]) } else { json!([]) }, "{what}");
    }
}

/// A calendar the server lets the account only read by now: a change that waits is given up and
/// an appointment that waits stays on this computer, both told; neither waits for good.
#[test]
fn what_waits_for_a_calendar_that_may_only_be_read_by_now_is_given_up() {
    let (mut s, id, e, _kept) = theirs();
    let cal = s.mailbox.event(e).unwrap().calendar;
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    s.run("calendar.new", &json!({"title": "Neu", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00", "calendar": cal})).unwrap();
    let mut shut = listing();
    shut.calendars[0].read_only = true;
    let said = apply(&mut s, id, Some(shut), vec![]);
    assert_eq!((&said["kept"], &said["refused"]), (&json!(["Vom Server"]), &json!(["Neu"])));
    assert!(s.mailbox.event_changes.is_empty());
    assert!(s.mailbox.events.values().any(|e| e.title == "Neu" && e.calendar != cal), "kept on this computer");
}

/// A document that can't be read just now is no reason to give a change up.
#[test]
fn a_document_that_can_not_be_read_just_now_keeps_the_change() {
    let (mut s, id, e, dir) = theirs_kept("unreadable");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    let href = format!("{COLLECTION}a.ics");
    let at = crate::store::dav_dir(s.path.as_ref().unwrap()).join(id.to_string()).join(crate::dav_raw::name_of(&href));
    std::fs::write(&at, [crate::dav_raw::name_of("\"7\"").as_bytes(), &[b'\n', 0xff, 0xfe]].concat()).unwrap();
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!((said["kept"].clone(), s.mailbox.event_changes.len()), (json!([]), 1));
    // Nor one that can't be opened (a folder stands for it: no file system reads that as one).
    std::fs::remove_file(&at).unwrap();
    std::fs::create_dir(&at).unwrap();
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!((said["kept"].clone(), s.mailbox.event_changes.len()), (json!([]), 1));
    let _ = std::fs::remove_dir_all(dir);
}

/// Documents that came to hold what MailCraft doesn't show while a change waits: the change is
/// given up, not written into them.
#[test]
fn a_change_is_given_up_for_a_document_that_holds_more_by_now() {
    for more in ["ATTENDEE:mailto:bo@example.org", "RDATE:20261129T100000Z"] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        let doc = event("a", 22, "Am Telefon").replace("SUMMARY", &format!("{more}\r\nSUMMARY"));
        let file = s.path.clone().unwrap();
        assert!(crate::dav_raw::Store::open(&file, id).keep(&format!("{COLLECTION}a.ics"), "\"7\"", &doc, i64::MAX, &Default::default));
        assert!(updates(&mut s, id).is_empty(), "{more}");
        let said = apply(&mut s, id, None, vec![]);
        assert_eq!((&said["kept"], s.mailbox.event_changes.len()), (&json!(["Vom Server"]), 0), "{more}");
    }
}

/// What waits in another calendar of the account stays when one is gone.
#[test]
fn a_calendar_that_is_gone_takes_nothing_of_another_along() {
    const OTHER: &str = "https://dav.example.org/cal/ada/home/";
    let (mut s, id, e, _kept) = theirs();
    let other = || mailcraft_model::DavCalendar { href: OTHER.into(), name: "Home".into(), ..Default::default() };
    let both = DavListing { calendars: vec![listing().calendars[0].clone(), other()], ..listing() };
    apply(&mut s, id, Some(both), vec![]);
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    apply(&mut s, id, Some(listing()), vec![]);
    assert!(s.mailbox.calendars.iter().all(|c| c.origin.id != OTHER), "gone");
    assert_eq!(deletes(&mut s, id).len(), 1, "still to go");
}

/// A document left from another version of the resource (a crash or a full disk kept the newer one
/// from being written) is none: nothing is written into it, and no change made on it goes up.
#[test]
fn a_document_of_another_etag_is_not_written_into() {
    let (mut s, id, e, dir) = theirs_kept("other-etag");
    let (file, href) = (s.path.clone().unwrap(), format!("{COLLECTION}a.ics"));
    assert!(crate::dav_raw::has(&file, id, &href, "\"7\"") && crate::dav_raw::read(&file, id, &href, "\"7\"").is_some());
    assert!(!crate::dav_raw::has(&file, id, &href, "\"8\"") && crate::dav_raw::read(&file, id, &href, "\"8\"").is_none());
    // The mailbox was saved with the next version, its document was not.
    s.mailbox.event_mut(e).unwrap().origin.change_key = "\"8\"".into();
    for (command, params) in [("calendar.edit", json!({"id": e, "title": "Meins"})), ("calendar.delete", json!({"id": e}))] {
        let refused = s.run(command, &params).unwrap_err().to_string();
        assert!(refused.contains("isn't kept on this computer"), "{command}: {refused}");
    }
    // One that waited already is given up, and the owner told.
    s.mailbox.event_mut(e).unwrap().origin.change_key = "\"7\"".into();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    s.mailbox.event_changes[0].base.as_mut().unwrap().origin.change_key = "\"8\"".into();
    assert!(updates(&mut s, id).is_empty());
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!((&said["kept"], s.mailbox.event_changes.len()), (&json!(["Vom Server"]), 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// The documents an earlier version kept don't name their ETag: the events are read again, once,
/// and can be changed after that.
#[test]
fn documents_kept_by_an_earlier_version_are_read_again_once() {
    let (mut s, id, e, dir) = theirs_kept("earlier");
    let (file, href) = (s.path.clone().unwrap(), format!("{COLLECTION}a.ics"));
    let on_disk = crate::store::dav_dir(&file).join(id.to_string()).join(crate::dav_raw::name_of(&href));
    let doc = crate::dav_raw::read(&file, id, &href, "").unwrap();
    std::fs::write(&on_disk, &doc).unwrap();
    assert_eq!(crate::dav_raw::read(&file, id, &href, ""), None, "its first line says nothing of an ETag");
    s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().documents_by_etag = false;
    assert!(s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).is_err());
    apply(&mut s, id, None, vec![read(vec![], false, true, "t2")]);
    let ask = s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"]["collections"][0].clone();
    assert!(ask["syncToken"].as_str().unwrap_or("").is_empty() && ask["known"].as_array().is_none_or(Vec::is_empty), "read whole: {ask}");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t3")]);
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    // Once: the next taking-in leaves the ETags alone.
    apply(&mut s, id, None, vec![read(vec![], false, true, "t4")]);
    assert_eq!(s.mailbox.event(e).unwrap().origin.change_key, "\"7\"");
    let _ = std::fs::remove_dir_all(dir);
}

/// The server's version came again, the same but for its ETag, while a change or a deletion
/// waited: the event goes on with the new ETag, under which its document is kept now.
#[test]
fn an_event_whose_etag_moved_while_something_waited_can_be_changed_again() {
    let (mut s, id, e, dir) = theirs_kept("moved-etag");
    let doc = crate::dav_raw::read(s.path.as_deref().unwrap(), id, &format!("{COLLECTION}a.ics"), "").unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], false, true, "t2")]);
    s.run("calendar.edit", &json!({"id": e, "title": "Meins!"})).unwrap();
    assert_eq!(updates(&mut s, id).iter().map(|u| u.etag.as_str()).collect::<Vec<_>>(), ["\"8\""]);
    let _ = std::fs::remove_dir_all(dir);
    // Undone, the edit or the deletion brings the ETag of before: the event is read again.
    for (command, params) in [("calendar.edit", json!({"title": "Meins"})), ("calendar.delete", json!({}))] {
        let (mut s, id, e, dir) = theirs_kept("moved-etag-undo");
        let mut params = params;
        params["id"] = json!(e);
        s.run(command, &params).unwrap();
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], false, true, "t2")]);
        s.mailbox.event_changes[0].base.as_mut().unwrap().origin.change_key = "\"8\"".into();
        assert!(s.undo());
        assert_eq!(s.mailbox.event(e).unwrap().origin.change_key, "", "{command}");
        let state = s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].clone();
        assert_eq!((state.sync_token.as_str(), state.ctag.as_str()), ("", ""), "{command}: read whole next");
        s.run("calendar.edit", &json!({"id": e, "title": "Danach"})).unwrap();
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], true, true, "t3")]);
        let up = updates(&mut s, id);
        assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains("SUMMARY:Danach"), "{command}: {up:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A document whose bytes were no UTF-8 is shown, and neither changed nor deleted from here: its
/// letters would be lost on the server.
#[test]
fn a_document_that_was_no_utf_8_is_not_changed_from_here() {
    let (mut s, id, e, dir) = theirs_kept("latin");
    let doc = event("a", 22, "B\u{FFFD}ro");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], false, true, "t2")]);
    assert_eq!(titles(&s), ["B\u{FFFD}ro"]);
    assert!(s.run("calendar.edit", &json!({"id": e, "location": "Raum 1"})).is_err());
    assert!(s.run("calendar.delete", &json!({"id": e})).is_err());
    assert!(s.mailbox.event_changes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// What still waited for a server that is put away, or changed for another, goes with it: an edit,
/// and a deletion, whose event is here no more. The owner is told of which events; nothing is left
/// that could go to the account's other server.
#[test]
fn what_waited_for_a_server_that_is_put_away_is_named_and_goes_nowhere() {
    for (command, params) in [("account.davOff", json!({})), ("account.davSet", json!({"username": "grace"}))] {
        let (mut s, id) = session();
        let _folder = kept(&mut s);
        let docs =
            ["Bleibt", "Anders", "Weg"].iter().zip(["a", "b", "c"]).map(|(title, n)| change(&format!("{n}.ics"), "\"1\"", &event(n, 22, title)));
        apply(&mut s, id, Some(listing()), vec![read(docs.collect(), true, true, "t1")]);
        let of = |s: &Session, title: &str| s.mailbox.events.values().find(|e| e.title == title).unwrap().id;
        let (edited, deleted) = (of(&s, "Anders"), of(&s, "Weg"));
        s.run("calendar.edit", &json!({"id": edited, "title": "Meins"})).unwrap();
        s.run("calendar.delete", &json!({"id": deleted})).unwrap();
        // Another account's waits on.
        let other = mailcraft_model::remote::EventChange { account: 77, remote: format!("{COLLECTION}z.ics"), ..Default::default() };
        s.mailbox.event_changes.push(other);
        let mut params = params;
        params["id"] = json!(id);
        params["discard"] = json!(true);
        let said = s.run(command, &params).unwrap();
        assert_eq!((&said["lost"], &said["notDeleted"]), (&json!(["Meins"]), &json!(["Weg"])), "{command}");
        assert_eq!(s.mailbox.event_changes.iter().map(|c| c.account).collect::<Vec<_>>(), [77], "{command}");
        // Nothing waited: nothing is said.
        assert_eq!(s.run(command, &params).unwrap()["lost"], json!([]), "{command}");
    }
}

/// Paste puts appointments into a calendar server's calendar as Copy does, a cut one from this
/// computer moves there, and one of the server's moves within its calendar; what can't go there is
/// refused before anything is changed.
#[test]
fn appointments_are_pasted_and_moved_into_a_calendar_servers_calendar() {
    use mailcraft_model::remote::EventChangeKind::{Create, Update};
    let (mut s, id, e, _kept) = theirs();
    let cal = s.mailbox.event(e).unwrap().calendar;
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).map(|c| c.id).unwrap();
    let new = |s: &mut Session, more: Value| {
        let mut v = json!({"title": "Hier", "start": "2026-11-24T10:00", "end": "2026-11-24T11:00", "calendar": own});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s.run("calendar.new", &v).unwrap()["id"].as_u64().unwrap()
    };
    let waits = |s: &Session| s.mailbox.event_changes.iter().map(|c| (c.kind, c.event)).collect::<Vec<_>>();
    let (here, cut, moved) = (new(&mut s, json!({})), new(&mut s, json!({"title": "Ausgeschnitten"})), new(&mut s, json!({"title": "Umgezogen"})));
    let at = |item: Id, cut: bool, calendar: Id| json!({"items": [{"id": item}], "start": "2026-11-25T10:00", "calendar": calendar, "cut": cut});
    let copy = s.run("calendar.paste", &at(here, false, cal)).unwrap()["ids"][0].as_u64().unwrap();
    s.run("calendar.paste", &at(cut, true, cal)).unwrap();
    s.run("calendar.edit", &json!({"id": moved, "calendar": cal})).unwrap();
    assert_eq!(waits(&s), [(Create, copy), (Create, cut), (Create, moved)]);
    assert_eq!(creates(&mut s, id).len(), 3);
    s.run("calendar.paste", &at(e, true, cal)).unwrap();
    assert_eq!(waits(&s).last(), Some(&(Update, e)));
    assert_eq!(s.mailbox.event(e).unwrap().start.iso(), "2026-11-25T10:00:00");
    // Not a series or a meeting, nor one of the server's out of its calendar; nor with writes off.
    let series = new(&mut s, json!({"title": "Serie", "recurrence": {"freq": "weekly"}}));
    let meeting = new(&mut s, json!({"title": "Treffen", "attendees": "bo@example.org"}));
    let before = s.mailbox.clone();
    let refused = |s: &mut Session, command: &str, v: Value, why: &str| {
        let said = s.run(command, &v).unwrap_err().to_string();
        assert!(said.contains(why), "{command} {v}: {said}");
        assert!(s.mailbox.events == before.events && s.mailbox.event_changes == before.event_changes, "{command} {v}");
    };
    refused(&mut s, "calendar.edit", json!({"id": series, "calendar": cal}), "not series yet");
    refused(&mut s, "calendar.edit", json!({"id": meeting, "calendar": cal, "send": true}), "not meetings yet");
    refused(&mut s, "calendar.paste", at(meeting, true, cal), "not meetings yet");
    refused(&mut s, "calendar.paste", at(e, true, own), "can't send that change");
    s.dav_writes = false;
    refused(&mut s, "calendar.paste", at(here, false, cal), "can only be read");
    refused(&mut s, "calendar.paste", at(here, true, cal), "can only be read");
    refused(&mut s, "calendar.edit", json!({"id": here, "calendar": cal}), "can only be read");
    // Nor a time change of one whose document isn't kept here.
    s.switch_dav(Some("1"));
    let file = s.path.clone().unwrap();
    crate::dav_raw::drop_one(&file, id, &format!("{COLLECTION}a.ics"));
    let mut v = at(e, true, cal);
    v["start"] = json!("2026-11-26T10:00");
    refused(&mut s, "calendar.paste", v, "isn't kept on this computer");
}

/// The token and change tag the calendar is asked from next.
fn from(s: &Session, id: Id) -> (String, String) {
    let c = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    (c.sync_token.clone(), c.ctag.clone())
}

#[test]
fn an_undo_while_a_read_is_out_is_not_passed_over_by_its_answer() {
    for whole in [false, true] {
        let (mut s, id, e, dir) = theirs_kept(if whole { "undo-out-whole" } else { "undo-out" });
        let doc = crate::dav_raw::read(s.path.as_deref().unwrap(), id, &format!("{COLLECTION}a.ics"), "").unwrap();
        if whole {
            let c = &mut s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().collections[0];
            (c.sync_token, c.ctag) = Default::default();
        }
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], false, !whole, if whole { "" } else { "t2" })]);
        s.run("sync.davRequest", &json!({"account": id})).unwrap();
        assert!(s.undo());
        apply(&mut s, id, None, vec![read(vec![change("b.ics", "\"1\"", &event("b", 23, "Anderes"))], false, true, "t3")]);
        assert!(titles(&s).contains(&"Anderes".to_string()), "taken in all the same");
        assert_ne!(from(&s, id).0, "t3", "whole={whole}: asked again from before it");
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], false, true, "t4")]);
        assert_eq!(from(&s, id).0, "t4");
        s.run("calendar.edit", &json!({"id": e, "title": "Danach"})).unwrap();
        assert_eq!(updates(&mut s, id).iter().map(|u| u.etag.as_str()).collect::<Vec<_>>(), ["\"8\""], "whole={whole}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn what_a_read_brought_while_something_else_waited_comes_once_that_is_undone() {
    for (n, (command, params)) in [("calendar.delete", json!({})), ("calendar.edit", json!({"title": "Meins"}))].into_iter().enumerate() {
        let (mut s, id, e, dir) = theirs_kept(&format!("undone-after-read-{n}"));
        let mut params = params;
        params["id"] = json!(e);
        s.run(command, &params).unwrap();
        let theirs = event("a", 22, "Dort geändert");
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &theirs)], false, true, "t2")]);
        assert_eq!(from(&s, id), Default::default(), "{command}: read whole next");
        assert!(s.undo());
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &theirs)], true, true, "t3")]);
        assert_eq!((titles(&s), from(&s, id).0.as_str()), (vec!["Dort geändert".to_string()], "t3"), "{command}");
        s.run("calendar.edit", &json!({"id": e, "title": "Danach"})).unwrap();
        assert_eq!(updates(&mut s, id).len(), 1, "{command}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn an_appointment_moved_up_and_back_by_an_undo_after_a_lost_answer_is_not_there_twice() {
    use mailcraft_model::DavPut;
    let (mut s, id, _, _kept) = theirs();
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap().id;
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
    let new = json!({"title": "Hier", "start": "2026-11-24T10:00", "end": "2026-11-24T11:00", "calendar": own});
    let e = s.run("calendar.new", &new).unwrap()["id"].as_u64().unwrap();
    s.run("calendar.edit", &json!({"id": e, "calendar": cal})).unwrap();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(e, &up[0].name, DavPut::NotNow)]);
    assert!(s.undo());
    assert_eq!(s.mailbox.event(e).unwrap().calendar, own);
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    assert_eq!(s.mailbox.events.values().filter(|e| e.title == "Hier").count(), 1);
    assert_eq!(deletes(&mut s, id).iter().map(|d| d.etag.as_str()).collect::<Vec<_>>(), ["\"e2\""]);
    // Nor when the change before that is undone too.
    let e = s.run("calendar.new", &new).unwrap()["id"].as_u64().unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Dort"})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "calendar": cal})).unwrap();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(e, &up[0].name, DavPut::NotNow)]);
    assert!(s.undo() && s.undo());
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e3\"", &up[0].body)], false, true, "t3")]);
    assert!(s.mailbox.events.values().all(|e| e.title != "Dort"), "{:?}", titles(&s));
    assert!(deletes(&mut s, id).iter().any(|d| d.etag == "\"e3\""));
    // Nor when all of it is undone, its making here too.
    let (mut s, id, _, _kept) = theirs();
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap().id;
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
    let mut new = new.clone();
    new["calendar"] = json!(own);
    let e = s.run("calendar.new", &new).unwrap()["id"].as_u64().unwrap();
    s.run("calendar.edit", &json!({"id": e, "calendar": cal})).unwrap();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(e, &up[0].name, DavPut::NotNow)]);
    assert!(s.undo() && s.undo());
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, Some(listing()), vec![read(vec![change(&name, "\"e4\"", &up[0].body)], false, true, "t3")]);
    assert!(s.mailbox.events.values().all(|e| e.title != "Hier"), "{:?}", titles(&s));
    assert!(deletes(&mut s, id).iter().any(|d| d.etag == "\"e4\""));
}

#[test]
fn an_undone_second_change_leaves_the_first_to_go_over_what_was_read_since() {
    let (mut s, id, e, dir) = theirs_kept("undone-second");
    let doc = crate::dav_raw::read(s.path.as_deref().unwrap(), id, &format!("{COLLECTION}a.ics"), "").unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Eins"})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Zwei"})).unwrap();
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], false, true, "t2")]);
    assert!(s.undo());
    assert!(updates(&mut s, id).is_empty(), "not over the older version");
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &doc)], true, true, "t3")]);
    assert_eq!(said["kept"], json!([]));
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains("SUMMARY:Eins"), "{up:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_day_of_a_servers_series_is_not_cut_and_pasted_at_another_time() {
    let (mut s, id, _, _kept) = theirs();
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap().id;
    let series = event("s", 23, "Serie").replace("SUMMARY", "RRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY");
    apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"8\"", &series)], false, true, "t2")]);
    let serie = s.mailbox.events.values().find(|e| e.title == "Serie").unwrap().id;
    let before = s.mailbox.events.clone();
    let v = json!({"items": [{"id": serie, "day": "2026-11-24"}], "start": "2026-11-24T15:00", "cut": true, "calendar": cal});
    assert!(s.run("calendar.paste", &v).is_err());
    assert!(s.mailbox.events == before && s.mailbox.event_changes.is_empty());
}

#[test]
fn a_deletion_that_waited_with_an_earlier_version_is_made_on_what_is_read_again() {
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().documents_by_etag = false;
    apply(&mut s, id, None, vec![read(vec![], false, true, "t2")]);
    assert_eq!(s.mailbox.event_changes[0].base.as_ref().unwrap().origin.change_key, "");
    assert_eq!(from(&s, id), Default::default(), "read whole, though nothing of it is shown");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &event("a", 22, "Vom Server"))], true, true, "t3")]);
    assert_eq!(deletes(&mut s, id).iter().map(|d| d.etag.as_str()).collect::<Vec<_>>(), ["\"8\""]);
}

#[test]
fn an_undo_leaves_the_etag_of_what_another_server_of_the_account_gave() {
    let (s, id, e, _kept) = theirs();
    let (mut was, mut now) = (s.mailbox.clone(), s.mailbox.clone());
    for (mailbox, key) in [(&mut was, "k1"), (&mut now, "k2")] {
        mailbox.event_mut(e).unwrap().origin =
            mailcraft_model::remote::Origin { account: id, id: "AAMk1".into(), change_key: key.into(), ..Default::default() };
    }
    super::dav_sync::after_undo(&mut was, &now);
    assert_eq!(was.event(e).unwrap().origin.change_key, "k1");
}

#[test]
fn a_document_a_crash_left_old_or_missing_is_fetched_again_once_the_owner_goes_to_change_its_event() {
    for (n, (command, missing)) in [("calendar.edit", false), ("calendar.edit", true), ("calendar.delete", false)].into_iter().enumerate() {
        let (mut s, id, e, dir) = theirs_kept(&format!("crash-{n}"));
        let (file, href) = (s.path.clone().unwrap(), format!("{COLLECTION}a.ics"));
        let on_disk = crate::store::dav_dir(&file).join(id.to_string()).join(crate::dav_raw::name_of(&href));
        crate::dav_raw::settle();
        let old = std::fs::read(&on_disk).unwrap();
        let new = event("a", 22, "Vom Server");
        let other = change("b.ics", "\"1\"", &event("b", 23, "Anderes"));
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &new), other], false, true, "t2")]);
        // The mailbox was saved with the new ETag, and the document never reached the disk.
        crate::dav_raw::settle();
        if missing {
            std::fs::remove_file(&on_disk).unwrap()
        } else {
            std::fs::write(&on_disk, &old).unwrap()
        }
        let ask = |s: &mut Session| s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"]["collections"][0].clone();
        let known = |ask: &Value| ask["known"].as_array().map_or(0, Vec::len);
        let quiet = ask(&mut s);
        assert_eq!((quiet["syncToken"].as_str(), known(&quiet)), (Some("t2"), 2), "nothing is asked for before");
        let params = json!({"id": e, "title": "Meins"});
        let said = s.run(command, &params).unwrap_err().to_string();
        assert!(said.contains("try again in a few minutes"), "{said}");
        let asked = ask(&mut s);
        assert!(asked["syncToken"].as_str().unwrap_or("").is_empty() && asked["ctag"].as_str().unwrap_or("").is_empty(), "{asked}");
        assert_eq!((known(&asked), asked["known"][0]["href"].as_str()), (1, Some(format!("{COLLECTION}b.ics").as_str())), "it alone is fetched");
        assert_eq!(from(&s, id).0, "t2", "the mailbox is as it was");
        // The server wasn't reached: asked for again, a few times.
        apply(&mut s, id, None, vec![]);
        for _ in 2..=super::dav_sync::WANTED_READS {
            assert_eq!(known(&ask(&mut s)), 1, "still wanted");
        }
        assert_eq!(known(&ask(&mut s)), 2, "not for good");
        s.run(command, &params).unwrap_err();
        assert_eq!(known(&ask(&mut s)), 1);
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &new)], false, true, "t3")]);
        let next = ask(&mut s);
        assert_eq!((next["syncToken"].as_str(), known(&next)), (Some("t2"), 2), "asked for once, and what changed since t2 still to come");
        s.run(command, &params).unwrap();
        assert_eq!(updates(&mut s, id).len() + deletes(&mut s, id).len(), 1, "{command}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Only what calendar servers gave counts against their room: not the events the account has from
/// another server (Microsoft's, say).
#[test]
fn events_of_the_accounts_other_server_take_no_room() {
    use mailcraft_model::dav_down::MAX_ACCOUNT_TEXT;
    let (mut s, id) = session();
    let origin = mailcraft_model::Origin { account: id, ..Default::default() };
    s.mailbox.calendars.push(mailcraft_model::Calendar { id: 900, origin: origin.clone(), ..Default::default() });
    let origin = mailcraft_model::Origin { id: "V1".into(), ..origin };
    let event = mailcraft_model::Event { calendar: 900, origin, description: "x".repeat(MAX_ACCOUNT_TEXT), ..Default::default() };
    s.mailbox.add_event(event).unwrap();
    let said = apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &self::event("a", 2, "A"))], true, true, "")]);
    assert_eq!((said["added"].clone(), said["problem"].clone()), (json!(1), json!("none")), "{said}");
}

/// The same homes in another order are the same server: a change that waits goes on waiting when that is
/// undone, whether it went without an answer or not yet.
#[test]
fn an_undo_of_homes_put_in_another_order_keeps_what_waits() {
    for went in [false, true] {
        let (mut s, id, _, _kept) = theirs();
        let (a, b) = ("https://dav.example.org/cal/ada/", "https://dav.example.org/cal/team/");
        s.run("account.davSet", &json!({"id": id, "calendarHomes": [a, b]})).unwrap();
        apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
        let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        if went {
            assert_eq!(updates(&mut s, id).len(), 1);
            update_answer(&mut s, id, mailcraft_model::DavPutOver::NotNow);
        }
        let waits = s.mailbox.event_changes.clone();
        s.run("account.davSet", &json!({"id": id, "calendarHomes": [b, a]})).unwrap();
        assert_eq!(s.mailbox.event_changes, waits, "no other server");
        assert!(s.undo());
        assert_eq!((s.mailbox.event(e).unwrap().title.as_str(), &s.mailbox.event_changes), ("Meins", &waits), "went={went}");
        assert_eq!(updates(&mut s, id).len(), 1, "went={went}");
    }
}

/// A deletion that may have reached the server, undone, and then the step before the event was read:
/// it may be gone in both places, and that is said. Nothing is said of an edit.
#[test]
fn a_deletion_that_went_and_is_passed_by_an_undo_is_said() {
    for deleted in [true, false] {
        let (mut s, id) = session();
        let _kept = kept(&mut s);
        s.run("calendar.new", &json!({"title": "Hier", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00"})).unwrap();
        apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
        let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
        if deleted {
            s.run("calendar.delete", &json!({"id": e})).unwrap();
            assert_eq!(deletes(&mut s, id).len(), 1);
            gone_answer(&mut s, id, mailcraft_model::DavGone::NotNow);
        } else {
            s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
            assert_eq!(updates(&mut s, id).len(), 1);
            update_answer(&mut s, id, mailcraft_model::DavPutOver::NotNow);
        }
        assert!(s.undo());
        assert!(s.undo_said().is_empty(), "{:?}", s.undo_said());
        assert!(s.undo());
        assert_eq!(s.undo_said().len(), usize::from(deleted), "{:?}", s.undo_said());
        assert!(s.mailbox.event(e).is_none() && s.mailbox.event_changes.is_empty());
    }
}

/// What has a calendar server's address for an id is never offered to an Exchange server, also when
/// neither its event nor its calendar is here any more to say whose it is.
#[test]
fn a_change_with_a_web_address_is_never_offered_to_exchange() {
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    let (mut s, id) = session();
    s.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Exchange;
    let deletion = |remote: &str| {
        let origin = mailcraft_model::Origin { account: id, id: remote.into(), change_key: "k".into(), ..Default::default() };
        let base = Some(Box::new(mailcraft_model::Event { calendar: 900, origin, ..Default::default() }));
        EventChange { account: id, event: 901, kind: EventChangeKind::Delete, remote: remote.into(), base, ..Default::default() }
    };
    s.mailbox.event_changes = vec![deletion(&format!("{COLLECTION}a.ics")), deletion("AAMkAGI2")];
    let offered: Vec<_> = super::remote::event_upload(&s, id).unwrap().ops.into_iter().map(|op| op.remote).collect();
    assert_eq!(offered, ["AAMkAGI2"]);
}

/// A new appointment in a calendar that may only be read by now waits for the calendar server, not
/// for the Exchange one.
#[test]
fn what_waits_in_a_calendar_that_became_read_only_is_not_offered_to_exchange() {
    let (mut s, id, cal, e) = made();
    let a = s.mailbox.account_mut(id).unwrap();
    a.kind = mailcraft_model::AccountKind::Exchange;
    a.dav.as_mut().unwrap().collections.iter_mut().for_each(|c| c.read_only = true);
    assert!(!super::remote::dav_addable(&s.mailbox, cal) && s.mailbox.event_changes.iter().any(|c| c.event == e));
    assert!(super::remote::event_upload(&s, id).unwrap().ops.is_empty());
}

/// A calendar a listing brought since stays when only the order of the homes is undone.
#[test]
fn a_calendar_listed_since_stays_when_the_order_of_the_homes_is_undone() {
    let (mut s, id) = session();
    let (a, b) = ("https://dav.example.org/cal/ada/", "https://dav.example.org/cal/team/");
    // (With an event here already, so that the mailbox has its zone.)
    s.run("calendar.new", &json!({"title": "Hier", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00"})).unwrap();
    s.run("account.davSet", &json!({"id": id, "calendarHomes": [a, b]})).unwrap();
    s.run("account.davSet", &json!({"id": id, "calendarHomes": [b, a]})).unwrap();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
    assert!(s.undo());
    assert_eq!(titles(&s), ["Vom Server"]);
}

/// One of the account's homes goes and the other stays, an address book's comes: what waits in the one
/// that stays goes on waiting, sent before or not, with the documents it is written into; what waited in
/// the other is named.
#[test]
fn a_home_that_goes_takes_only_what_waited_in_it() {
    const ADA: &str = "https://dav.example.org/cal/ada/";
    const TEAM: &str = "https://dav.example.org/cal/team/";
    let (mut s, id) = session();
    let _kept = kept(&mut s);
    s.run("account.davSet", &json!({"id": id, "calendarHomes": [ADA, TEAM]})).unwrap();
    let plan = format!("{TEAM}plan/");
    let both = DavListing {
        calendars: vec![
            listing().calendars[0].clone(),
            mailcraft_model::DavCalendar { href: plan.clone(), name: "Plan".into(), ..Default::default() },
        ],
        ..listing()
    };
    let docs = |n: [&str; 2], titles: [&str; 2]| [0, 1].map(|i| change(&format!("{}.ics", n[i]), "\"1\"", &event(n[i], 22, titles[i]))).to_vec();
    let mut other = read(docs(["c", "d"], ["Dort", "Fort"]), true, true, "t1");
    other.href.clone_from(&plan);
    for c in &mut other.changes {
        c.href = c.href.replace(COLLECTION, &plan);
    }
    other.members = other.members.map(|all| all.into_iter().map(|href| href.replace(COLLECTION, &plan)).collect());
    apply(&mut s, id, Some(both), vec![read(docs(["a", "b"], ["Hier", "Weg"]), true, true, "t1"), other]);
    let of = |s: &Session, title: &str| s.mailbox.events.values().find(|e| e.title == title).unwrap().id;
    let (here, gone, there) = (of(&s, "Hier"), of(&s, "Weg"), of(&s, "Dort"));
    s.run("calendar.edit", &json!({"id": here, "title": "Meins"})).unwrap();
    s.run("calendar.delete", &json!({"id": gone})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    s.run("calendar.edit", &json!({"id": there, "title": "Deins"})).unwrap();
    let homes = json!({"id": id, "calendarHomes": [ADA], "contactHomes": ["https://dav.example.org/card/ada/"], "discard": true});
    assert_eq!(s.run("account.davSet", &homes).unwrap()["lost"], json!(["Deins"]));
    assert_eq!(titles(&s), ["Meins"]);
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].body.contains("SUMMARY:Meins"), "{up:?}");
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo_said().is_empty() && !s.can_undo());
    let file = s.path.clone().unwrap();
    assert!(crate::dav_raw::has(&file, id, &format!("{COLLECTION}b.ics"), "\"1\""), "the waiting deletion's");
    assert!(!crate::dav_raw::has(&file, id, &format!("{plan}c.ics"), "\"1\""));
}

/// The calendar was off the server's list for a while, so its event is here under another id: an edit of
/// that whose answer was lost, undone past that, goes on as the change of the event there is.
#[test]
fn a_change_undone_past_a_calendar_read_anew_goes_on_for_the_event_there_is() {
    let (mut s, id, first, _kept) = theirs();
    s.run("calendar.edit", &json!({"id": first, "title": "B"})).unwrap();
    s.run("calendar.edit", &json!({"id": first, "title": "Vom Server"})).unwrap();
    apply(&mut s, id, Some(DavListing { calendars: vec![], ..listing() }), vec![]);
    assert!(s.mailbox.event(first).is_none());
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"9\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    assert_ne!(e, first);
    s.run("calendar.edit", &json!({"id": e, "title": "X"})).unwrap();
    let up = updates(&mut s, id);
    update_answer(&mut s, id, mailcraft_model::DavPutOver::NotNow);
    assert!(s.undo() && s.undo());
    assert_eq!(titles(&s), ["B"]);
    let here = s.mailbox.events.values().find(|e| e.title == "B").unwrap().id;
    assert_eq!(s.mailbox.event_changes.iter().map(|c| c.event).collect::<Vec<_>>(), [here]);
    // The server took X: B goes up over it. (It is asked for under the ETag it has by now here.)
    assert_eq!(s.mailbox.event(here).unwrap().origin.change_key, "\"9\"");
    assert_eq!(updates(&mut s, id).iter().map(|u| u.etag.as_str()).collect::<Vec<_>>(), ["\"9\""]);
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Conflict);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"10\"", &up[0].body)], true, true, "t2")]);
    assert_eq!(titles(&s), ["B"]);
    let again = updates(&mut s, id);
    assert!(again.len() == 1 && again[0].etag == "\"10\"" && again[0].body.contains("SUMMARY:B"), "{again:?}");
}

/// The answer to a change that was out when a contacts server was added is not taken in, and the change is
/// not lost by that: the next run settles it.
#[test]
fn an_answer_under_the_settings_before_is_made_up_for_by_the_next_run() {
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    let up = updates(&mut s, id);
    let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
    let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}a.ics"), outcome: mailcraft_model::DavPutOver::Done }];
    let late = DavDownload { account: id, email: "ada@example.org".into(), server: server_of(&s, id), generation, updated, ..Default::default() };
    s.run("account.davSet", &json!({"id": id, "contactHomes": ["https://dav.example.org/card/ada/"]})).unwrap();
    assert!(s.run("sync.applyDav", &json!({"result": late})).is_err());
    assert_eq!(updates(&mut s, id).len(), 1, "it goes again");
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Conflict);
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &up[0].body)], true, true, "t2")]);
    assert_eq!((said["kept"].clone(), titles(&s)), (json!([]), vec!["Meins".to_string()]));
    assert!(s.mailbox.event_changes.is_empty() && updates(&mut s, id).is_empty());
}

/// What the server failed to take (a 5xx) waits before it goes again, longer after each failure,
/// as a change for Microsoft's calendars does: 30 seconds, then a minute. A run that stopped short
/// (offline, a refused password) holds nothing back by itself: the account waits as a whole.
#[test]
fn a_change_the_server_failed_to_take_waits_longer_after_each_failure() {
    use mailcraft_model::{DavDeleted, DavGone, DavProblem, DavPut, DavPutOver, DavUpdated};
    let gone_href = format!("{COLLECTION}a.ics");
    let failed = |s: &mut Session, id: Id, kind: &str, name: &str, event: Id, problem: DavProblem| {
        let server = server_of(s, id);
        let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
        let mut download = DavDownload { account: id, email: "ada@example.org".into(), server, generation, problem, ..Default::default() };
        match kind {
            "create" => download.created = vec![answer(event, name, DavPut::NotNow)],
            "delete" => download.deleted = vec![DavDeleted { href: gone_href.clone(), outcome: DavGone::NotNow }],
            _ => download.updated = vec![DavUpdated { href: gone_href.clone(), outcome: DavPutOver::NotNow }],
        }
        s.run("sync.applyDav", &json!({"result": download})).unwrap();
    };
    for kind in ["create", "delete", "update"] {
        let (mut s, id, event, dir) = match kind {
            "create" => {
                let (s, id, _, event) = made();
                (s, id, event, None)
            }
            "delete" => {
                let (mut s, id, e, _kept) = theirs();
                s.run("calendar.delete", &json!({"id": e})).unwrap();
                (s, id, e, None)
            }
            _ => {
                let (mut s, id, e, dir) = theirs_kept("failed");
                s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
                (s, id, e, Some(dir))
            }
        };
        let waiting = |s: &mut Session| match kind {
            "create" => creates(s, id).len(),
            "delete" => deletes(s, id).len(),
            _ => updates(s, id).len(),
        };
        let start = 1_793_000_000;
        s.clock.now = Some(start);
        let name = creates(&mut s, id).first().map(|c| c.name.clone()).unwrap_or_default();
        assert_eq!(waiting(&mut s), 1, "{kind}");
        // (Stopped short: tried again at the next run.)
        failed(&mut s, id, kind, &name, event, DavProblem::Unreachable);
        assert_eq!(waiting(&mut s), 1, "{kind}: a run that stopped short holds nothing back");
        failed(&mut s, id, kind, &name, event, DavProblem::ServerErrors);
        assert_eq!(waiting(&mut s), 0, "{kind}: it waits after the server failed");
        s.clock.now = Some(start + 30);
        assert_eq!(waiting(&mut s), 1, "{kind}: and goes again after 30 seconds");
        failed(&mut s, id, kind, &name, event, DavProblem::ServerErrors);
        s.clock.now = Some(start + 30 + 59);
        assert_eq!(waiting(&mut s), 0, "{kind}: the second time, a minute");
        s.clock.now = Some(start + 30 + 60);
        assert_eq!(waiting(&mut s), 1, "{kind}");
        // (Changed while the request was on its way: what failed was the old one.)
        if kind != "delete" {
            s.run("calendar.edit", &json!({"id": event, "title": "Unterwegs"})).unwrap();
            failed(&mut s, id, kind, &name, event, DavProblem::ServerErrors);
            assert_eq!(waiting(&mut s), 1, "{kind}: a change made since it was sent goes at once");
        }
        // (Changed again meanwhile: something new to say doesn't wait out what the last try earned.)
        if kind == "update" {
            failed(&mut s, id, kind, &name, event, DavProblem::ServerErrors);
            assert_eq!(waiting(&mut s), 0);
            s.run("calendar.edit", &json!({"id": event, "title": "Meins, neu"})).unwrap();
            assert_eq!(waiting(&mut s), 1, "a new change goes at once");
        }
        // (The ten minutes a server may ask for are waited out.)
        let now = start + 200;
        s.clock.now = Some(now);
        let until = |s: &mut Session, at: i64| s.mailbox.event_changes.iter_mut().for_each(|c| c.retry_at = at);
        until(&mut s, now + 600);
        assert_eq!(waiting(&mut s), 0, "{kind}: asked for by the server");
        until(&mut s, 0);
        // (It failed while the clock was a day ahead, and that was put right: not a day's wait.)
        s.clock.now = Some(now + 86_400);
        assert_eq!(waiting(&mut s), 1, "{kind}");
        failed(&mut s, id, kind, &name, event, DavProblem::ServerErrors);
        assert_eq!(waiting(&mut s), 0, "{kind}");
        s.clock.now = Some(now);
        assert_eq!(waiting(&mut s), 1, "{kind}: the clock was put back");
        if let Some(dir) = dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// The answer to an earlier put of an appointment comes after it was undone and moved in again by
/// hand: it isn't taken for the put that waits now, which still goes, and what the earlier put
/// made goes from the server once a read shows it as it was sent.
#[test]
fn an_answer_to_an_earlier_put_is_not_taken_for_a_later_one() {
    use mailcraft_model::DavPut;
    let (mut s, id, cal, _) = made();
    let _kept = kept(&mut s);
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).map(|c| c.id).unwrap();
    let e = s.run("calendar.new", &json!({"title": "Umzug", "start": "2026-11-24T10:00", "end": "2026-11-24T11:00", "calendar": own})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("calendar.edit", &json!({"id": e, "calendar": cal})).unwrap();
    let first = creates(&mut s, id).into_iter().find(|c| c.event == e).unwrap();
    assert!(s.undo());
    s.run("calendar.edit", &json!({"id": e, "calendar": cal})).unwrap();
    let said = answered(&mut s, id, vec![answer(e, &first.name, DavPut::Created)]);
    assert_eq!(said["sent"], 0, "{said}");
    assert!(s.mailbox.event(e).unwrap().origin.id.is_empty(), "not tied to the earlier put's address");
    let now = creates(&mut s, id).into_iter().find(|c| c.event == e).expect("the put that waits now still goes");
    assert_ne!(now.name, first.name);
    let name = format!("{}.ics", first.name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e9\"", &first.body)], false, true, "t2")]);
    let gone = deletes(&mut s, id);
    assert!(gone.iter().any(|d| d.href == format!("{COLLECTION}{name}") && d.etag == "\"e9\""), "{gone:?}");
    let here: Vec<_> = s.mailbox.events.values().filter(|x| x.title == "Umzug").collect();
    assert!(here.len() == 1 && here[0].id == e && here[0].calendar == cal, "kept here once, in the server's calendar");
}

/// "There is one already" (412) to the put of a new appointment proves nothing alone: another's
/// document may be at that address, or nothing. Only a read that shows a document with the
/// appointment's UID settles it; under another's it goes again by another name, and nothing there
/// removes nothing here. Nobody is told the server kept its own.
#[test]
fn a_412_to_a_new_appointment_is_taken_only_with_its_document() {
    use mailcraft_model::DavPut;
    use mailcraft_model::remote::EventChangeKind::Create;
    for there in ["another", "known", "nothing", "unread"] {
        let (mut s, id, _, ev) = made();
        let _kept = kept(&mut s);
        s.clock.now = Some(1_793_000_000);
        let token = s.mailbox.event_changes.iter().find(|c| c.event == ev).unwrap().token.clone();
        let name = format!("{token}.ics");
        let theirs = || vec![change(&name, "\"e2\"", &event("someone-else@example.org", 20, "Fremd"))];
        if there == "known" {
            // (Read before the put went: no try of it yet.)
            apply(&mut s, id, None, vec![read(theirs(), false, true, "t1b")]);
        }
        let up = creates(&mut s, id);
        assert_eq!(up[0].name, token, "{there}");
        let said = answered(&mut s, id, vec![answer(ev, &up[0].name, DavPut::Exists)]);
        assert_eq!(said["sent"], 0, "{there}: {said}");
        // ("unread": listed without its text, too large to fetch: it may be the appointment's own.)
        let changes = match there {
            "another" => theirs(),
            "unread" => vec![DavChange { href: format!("{COLLECTION}{name}"), etag: "\"e2\"".into(), ..Default::default() }],
            _ => vec![],
        };
        let said = apply(&mut s, id, None, vec![read(changes, there == "nothing", true, "t2")]);
        assert_eq!(said["kept"], json!([]), "{there}: {said}");
        let mine = s.mailbox.event(ev).unwrap();
        assert_eq!((mine.title.as_str(), mine.origin.id.as_str()), ("Zahnarzt", ""), "{there}: still ours, still to be made");
        assert!(s.mailbox.event_changes.iter().any(|c| c.event == ev && c.kind == Create), "{there}");
        if there == "nothing" || there == "unread" {
            assert!(creates(&mut s, id).is_empty(), "{there}: the put waits a while");
            s.clock.now = Some(1_793_000_000 + 86_400);
            assert_eq!(creates(&mut s, id)[0].name, token, "{there}: then goes again by its name");
        } else {
            assert_eq!(titles(&s), ["Fremd", "Zahnarzt"], "{there}");
            let again = creates(&mut s, id);
            assert!(again.len() == 1 && again[0].name != token, "{there}: by another name, at once: {again:?}");
        }
    }
}

/// As above, and the deletion the undo leaves found no room to wait (the queue was full): what the
/// earlier put made goes from the server all the same.
#[test]
fn what_an_earlier_put_made_goes_though_no_deletion_was_left_for_it() {
    use mailcraft_model::DavPut;
    use mailcraft_model::remote::EventChangeKind::Delete;
    let (mut s, id, cal, _) = made();
    let _kept = kept(&mut s);
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).map(|c| c.id).unwrap();
    let new = json!({"title": "Umzug", "start": "2026-11-24T10:00", "end": "2026-11-24T11:00", "calendar": own});
    let e = s.run("calendar.new", &new).unwrap()["id"].as_u64().unwrap();
    s.run("calendar.edit", &json!({"id": e, "calendar": cal})).unwrap();
    let first = creates(&mut s, id).into_iter().find(|c| c.event == e).unwrap();
    assert!(s.undo());
    s.run("calendar.edit", &json!({"id": e, "calendar": cal})).unwrap();
    s.mailbox.event_changes.retain(|c| c.kind != Delete);
    answered(&mut s, id, vec![answer(e, &first.name, DavPut::Created)]);
    let name = format!("{}.ics", first.name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e9\"", &first.body)], false, true, "t2")]);
    let gone = deletes(&mut s, id);
    assert!(gone.iter().any(|d| d.href == format!("{COLLECTION}{name}") && d.etag == "\"e9\""), "{gone:?}");
}

/// A 412 whose document isn't known has its calendar read whole, or the put would get it again and
/// again.
#[test]
fn a_412_of_an_unknown_document_has_the_calendar_read_whole() {
    use mailcraft_model::DavPut;
    let token_of = |s: &Session, id: Id| s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token.clone();
    let (mut s, id, _, ev) = made();
    let up = creates(&mut s, id);
    assert_eq!(token_of(&s, id), "t1");
    answered(&mut s, id, vec![answer(ev, &up[0].name, DavPut::Exists)]);
    assert_eq!(token_of(&s, id), "", "read whole next");
}

/// A 412 whose document is here already, with the appointment's own UID, is settled at once, and
/// the appointment is here once.
#[test]
fn a_412_of_a_document_known_as_the_appointments_own_is_settled() {
    use mailcraft_model::DavPut;
    let (mut s, id, cal, ev) = made();
    let _kept = kept(&mut s);
    let up = creates(&mut s, id);
    let href = format!("{COLLECTION}{}.ics", up[0].name);
    let uid = s.mailbox.event(ev).unwrap().uid.clone();
    let origin = mailcraft_model::Origin { account: id, id: href.clone(), change_key: "\"e1\"".into(), ..Default::default() };
    s.mailbox.add_event(mailcraft_model::Event { calendar: cal, title: "Zahnarzt".into(), uid, origin, ..Default::default() }).unwrap();
    let said = answered(&mut s, id, vec![answer(ev, &up[0].name, DavPut::Exists)]);
    assert_eq!(said["sent"], 1, "{said}");
    assert!(creates(&mut s, id).is_empty(), "nothing waits");
    assert_eq!(s.mailbox.events.values().filter(|e| e.origin.id == href).count(), 1);
    assert_eq!(titles(&s), ["Zahnarzt"]);
}

/// An appointment that never went to the server leaves nothing to delete there, and its deletion
/// can be undone after the next run.
#[test]
fn an_appointment_deleted_before_it_ever_went_leaves_nothing_for_the_server() {
    let (mut s, id, _, ev) = made();
    s.run("calendar.delete", &json!({"id": ev})).unwrap();
    assert!(s.mailbox.event_changes.is_empty(), "{:?}", s.mailbox.event_changes);
    apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
    assert!(s.undo());
    assert_eq!(creates(&mut s, id).iter().map(|c| c.event).collect::<Vec<_>>(), [ev], "it is back, and goes up");
}

/// A mailbox file that has someone invited to an appointment that waits to go up: it isn't sent,
/// since the server could write to them, but kept on this computer, and the owner told.
#[test]
fn a_waiting_appointment_with_people_in_it_is_not_sent() {
    let (mut s, id, _, ev) = made();
    let guest = mailcraft_model::Attendee { address: mailcraft_model::Address::new("Grace", "grace@example.org"), ..Default::default() };
    s.mailbox.event_mut(ev).unwrap().attendees.push(guest);
    assert!(creates(&mut s, id).is_empty());
    let said = answered(&mut s, id, vec![]);
    assert_eq!(said["refused"], json!(["Zahnarzt"]), "{said}");
    assert!(s.mailbox.event(ev).unwrap().origin.is_local() && s.mailbox.event_changes.is_empty());
}

/// A calendar with an appointment whose title, place, description and categories are longer than
/// what is kept here, read in with its document, and a short one: the session, the account, the
/// two, and the long title.
fn long_and_short() -> (Session, Id, [Id; 2], String, Kept) {
    let (mut s, id) = session();
    let folder = kept(&mut s);
    let many: Vec<String> = (0..60).map(|n| format!("K{n}")).collect();
    // (A space where the title is cut: what is kept ends before it.)
    let title = format!("{} {}", "t".repeat(499), "u".repeat(50));
    let texts =
        format!("LOCATION:{}\r\nDESCRIPTION:{}\r\nCATEGORIES:\u{200b},{}\r\nEND:VEVENT", "o".repeat(600), "d".repeat(100_001), many.join(","));
    let long = event("a", 22, &title).replace("END:VEVENT", &texts);
    let short = event("b", 23, "Kurz").replace("END:VEVENT", "CATEGORIES:K1\r\nEND:VEVENT");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &long), change("b.ics", "\"8\"", &short)], true, true, "t1")]);
    let find = |name: &str| s.mailbox.events.values().find(|e| e.origin.id == format!("{COLLECTION}{name}")).unwrap().id;
    let both = [find("a.ics"), find("b.ics")];
    (s, id, both, title, folder)
}

/// What was cut on its way in is not written back, which would lose the rest on the server: a change
/// of such a text is refused, and one of anything else goes up with the whole texts as they were.
#[test]
fn a_text_that_was_cut_is_not_written_over_the_servers() {
    let (mut s, id, [long, short], title, _kept) = long_and_short();
    assert_eq!(s.mailbox.event(long).unwrap().title.chars().count(), 499);
    for (key, value) in [("title", json!("Neu")), ("location", json!("Neu")), ("description", json!("Neu")), ("categories", json!(["Neu"]))] {
        let said = s.run("calendar.edit", &json!({"id": long, key: value})).map_err(|e| e.to_string());
        assert!(said.as_ref().is_err_and(|e| e.contains("lose the rest")), "{key}: {said:?}");
        s.run("calendar.edit", &json!({"id": short, key: value})).unwrap();
    }
    assert!(s.run("calendar.categorize", &json!({"id": long, "category": "K1"})).is_err());
    assert!(s.mailbox.event_changes.iter().all(|c| c.event == short));
    // (What is long only here since is the owner's to change.)
    for title in ["l".repeat(500), "Wieder kurz".to_string()] {
        s.run("calendar.edit", &json!({"id": short, "title": title})).unwrap();
    }
    s.run("calendar.edit", &json!({"id": long, "private": true})).unwrap();
    let up = updates(&mut s, id);
    // (Folded lines: put together again.)
    let body = up.iter().find(|u| u.href.ends_with("a.ics")).unwrap().body.replace("\r\n ", "");
    assert!(body.contains(&"d".repeat(100_001)) && body.contains(&title) && body.contains("K59") && body.contains("CLASS:PRIVATE"));
}

/// The list of categories is full here though one of the server's shows nothing and is left out:
/// that is how a list that was cut is told.
#[test]
fn a_category_that_shows_nothing_does_not_hide_that_the_list_was_cut() {
    let (s, _, [long, _], _, _kept) = long_and_short();
    assert_eq!(s.mailbox.event(long).unwrap().categories.len(), 50);
}

/// One appointment whose categories may not all be here doesn't stop a category's new name: it gets
/// it here, and the server keeps its own, as for a series.
#[test]
fn a_category_is_renamed_though_an_appointment_has_more_than_are_shown() {
    let (mut s, id, [long, short], _, _kept) = long_and_short();
    s.run("category.set", &json!({"name": "K1", "color": "#cc0000"})).unwrap();
    s.run("category.rename", &json!({"from": "K1", "to": "Blau"})).unwrap();
    assert!(s.mailbox.event(long).unwrap().categories.contains(&"Blau".to_string()));
    assert_eq!(s.mailbox.event(short).unwrap().categories, ["Blau"]);
    assert_eq!(s.mailbox.event_changes.iter().map(|c| c.event).collect::<Vec<_>>(), [short], "only the other goes up");
    // Nor does the list go up with another change of that one, made before a rename or after.
    s.run("calendar.edit", &json!({"id": long, "private": true})).unwrap();
    s.run("category.rename", &json!({"from": "Blau", "to": "Rot"})).unwrap();
    let up = updates(&mut s, id);
    let body = up.iter().find(|u| u.href.ends_with("a.ics")).unwrap().body.replace("\r\n ", "");
    assert!(body.contains("K1,K2,") && body.contains("K59") && body.contains("CLASS:PRIVATE"), "the server's list as it was");
    // What else is changed of it is still taken.
    s.run("calendar.edit", &json!({"id": long, "start": "2026-11-22T12:00", "end": "2026-11-22T13:00"})).unwrap();
}

/// A category deleted leaves fewer than are kept of an appointment that has more on the server:
/// it still counts as one, so none is put on it, and nothing goes up over the server's list.
#[test]
fn an_appointment_with_more_categories_than_are_shown_stays_so_when_one_is_deleted() {
    let (mut s, id, [long, short], _, _kept) = long_and_short();
    let calendar = s.mailbox.event(long).unwrap().calendar;
    let many: Vec<String> = (0..50).map(|n| format!("K{n}")).collect();
    let new = json!({"title": "Neu", "start": "2026-11-25T10:00", "categories": many, "calendar": calendar});
    let unsent = s.run("calendar.new", &new).unwrap()["id"].as_u64().unwrap();
    s.run("category.set", &json!({"name": "K1", "color": "#cc0000"})).unwrap();
    s.run("category.remove", &json!({"name": "K1"})).unwrap();
    assert_eq!(s.mailbox.event(long).unwrap().categories.len(), 49);
    // (One the server doesn't have yet has no more there.)
    assert_eq!(s.mailbox.event(unsent).map(|e| (e.categories.len(), e.categories_cut)).unwrap(), (49, false));
    // Also once the mailbox was saved and opened again.
    let saved = serde_json::to_value(s.mailbox.event(long).unwrap()).unwrap();
    *s.mailbox.event_mut(long).unwrap() = serde_json::from_value(saved).unwrap();
    for (edit, params) in
        [("calendar.categorize", json!({"id": long, "category": "Neu"})), ("calendar.edit", json!({"id": long, "categories": ["Neu"]}))]
    {
        let said = s.run(edit, &params).map_err(|e| e.to_string());
        assert!(said.as_ref().is_err_and(|e| e.contains("lose the rest")), "{edit}: {said:?}");
    }
    // Another change of it goes up, with the server's list as it was.
    s.run("calendar.edit", &json!({"id": long, "private": true})).unwrap();
    let up = updates(&mut s, id);
    let body = up.iter().find(|u| u.href.ends_with("a.ics")).unwrap().body.replace("\r\n ", "");
    assert!(body.contains("K1,K2,") && body.contains("K59") && body.contains("CLASS:PRIVATE"), "{body}");
    // One whose categories are all here may change as ever.
    s.run("calendar.categorize", &json!({"id": short, "category": "Neu"})).unwrap();
    assert!(!s.mailbox.event(short).unwrap().categories_cut);
    // So may one moved into the calendar, which had more on the server it was on before.
    let moved = s.run("calendar.new", &json!({"title": "Umzug", "start": "2026-11-24T10:00", "categories": ["K2"]})).unwrap()["id"].as_u64().unwrap();
    assert_ne!(s.mailbox.event(moved).unwrap().calendar, calendar);
    s.mailbox.event_mut(moved).unwrap().categories_cut = true;
    s.run("calendar.edit", &json!({"id": moved, "calendar": calendar})).unwrap();
    assert_eq!(s.mailbox.event(moved).map(|e| (e.calendar, e.categories_cut)).unwrap(), (calendar, false));
}

#[cfg(unix)]
#[test]
fn a_documents_folder_that_cannot_be_read_is_said_at_the_opening() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("unreadable");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    std::fs::create_dir_all(root.join("5.gone-1-2-3")).unwrap();
    let mut locked = Locked(Vec::new());
    locked.0.push(root.clone());
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o300)).unwrap();
    if std::fs::read_dir(&root).is_ok() {
        eprintln!("SKIPPED: permissions don't bind this user (the superuser)");
        return;
    }
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    assert_eq!(crate::dav_raw::take_refused(&file).folders, [crate::dav_raw::Refused { folder: root.clone() }]);
    locked.up(&root);
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    assert!(crate::dav_raw::take_refused(&file).folders.is_empty(), "read now: nothing is refused, and the folder on its way out is gone");
    assert!(leftovers(&file).is_empty());
}

#[cfg(unix)]
#[test]
fn a_refusal_made_good_before_it_is_said_is_not_said() {
    let scratch = Scratch::new("made-good");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    let stuck = root.join("5.gone-1-2-3");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("doc"), "d").unwrap();
    let mut locked = Locked(Vec::new());
    if !locked.down(&stuck) {
        return;
    }
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    locked.up(&stuck);
    crate::dav_raw::retry_removals(&file);
    crate::dav_raw::settle();
    assert_eq!(crate::dav_raw::take_refused(&file), crate::dav_raw::Refusals::default(), "gone before anyone was told");
}

#[cfg(unix)]
#[test]
fn a_folder_refused_the_move_and_then_moved_by_a_later_drop_is_not_said_under_its_old_name() {
    let (scratch, _s, id) = with_documents("moved-later");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    let mut locked = Locked(Vec::new());
    if !locked.down(&root) {
        return;
    }
    crate::dav_raw::drop_all(&file, id);
    crate::dav_raw::settle();
    locked.up(&root);
    crate::dav_raw::drop_all(&file, id);
    crate::dav_raw::settle();
    assert_eq!(crate::dav_raw::take_refused(&file), crate::dav_raw::Refusals::default());
    assert!(leftovers(&file).is_empty());
}

#[cfg(unix)]
#[test]
fn folders_past_the_limit_refused_again_are_not_counted_again() {
    let scratch = Scratch::new("overflow");
    let file = scratch.file();
    let root = crate::store::dav_dir(&file);
    let mut locked = Locked(Vec::new());
    for n in 0..40 {
        let folder = root.join(format!("{n}.gone-1-2-3"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("doc"), "d").unwrap();
        if !locked.down(&folder) {
            return;
        }
    }
    for _ in 0..3 {
        crate::dav_raw::retry_removals(&file);
    }
    crate::dav_raw::settle();
    let refused = crate::dav_raw::take_refused(&file);
    assert_eq!((refused.folders.len(), refused.more.len()), (32, 8));
}

#[test]
fn the_documents_thread_says_it_is_busy_while_a_job_is_held() {
    let (hold, release) = std::sync::mpsc::channel::<()>();
    let (started, wait) = std::sync::mpsc::channel::<()>();
    crate::dav_raw::queue(Box::new(move || {
        let _ = started.send(());
        let _ = release.recv();
    }));
    wait.recv().unwrap();
    assert!(crate::dav_raw::busy(), "held: busy, whatever else is queued meanwhile");
    hold.send(()).unwrap();
    crate::dav_raw::settle();
}

#[path = "dav_series_tests.rs"]
mod series;

#[cfg(unix)]
#[path = "dav_linked_events_tests.rs"]
mod linked;

#[test]
fn a_deletion_undone_that_found_nothing_there_makes_no_second_appointment() {
    // (404: gone, or a server out of order. The whole read that follows says which.)
    for still_there in [true, false] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        assert_eq!(deletes(&mut s, id).len(), 1);
        assert!(s.undo());
        gone_answer(&mut s, id, mailcraft_model::DavGone::Missing);
        assert!(creates(&mut s, id).is_empty() && updates(&mut s, id).is_empty(), "{still_there}: nothing before the read");
        let there = if still_there { vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))] } else { vec![] };
        apply(&mut s, id, None, vec![read(there, true, true, "t2")]);
        assert_eq!(titles(&s), ["Vom Server"], "{still_there}");
        assert_eq!(creates(&mut s, id).len(), usize::from(!still_there), "{still_there}");
        assert_eq!(s.mailbox.event_changes.len(), usize::from(!still_there), "{still_there}");
    }
}

/// `theirs`, deleted and that undone after the request went; the server had nothing there to delete
/// when `answered`, and nothing said whether it is gone.
fn undone_unread(answered: bool) -> (Session, Id, Kept) {
    let (mut s, id, e, kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    if answered {
        gone_answer(&mut s, id, mailcraft_model::DavGone::Missing);
    }
    assert!(s.mailbox.event_changes.iter().any(|c| c.asked && c.kind == mailcraft_model::remote::EventChangeKind::Update));
    (s, id, kept)
}

/// The one appointment is on this computer, and waits for nothing.
fn stays_here(s: &Session, how: &str) {
    let all: Vec<_> = s.mailbox.events.values().filter(|e| e.title == "Vom Server").collect();
    let [e] = all[..] else { panic!("{how}: {} appointments", all.len()) };
    assert_eq!(e.origin, mailcraft_model::Origin::default(), "{how}");
    assert!(s.mailbox.calendar(e.calendar).is_some_and(|c| c.is_own()), "{how}");
    assert!(s.mailbox.event_changes.is_empty(), "{how}");
}

fn says_a_copy_is_kept(said: &Value, how: &str) {
    let lines = said["messages"].as_array().unwrap();
    assert!(matches!(&lines[..], [line] if line.as_str().unwrap().contains("may have deleted it all the same")), "{how}: {said}");
}

#[test]
fn an_appointment_whose_undone_deletion_nothing_settled_is_kept_when_its_calendar_or_server_goes() {
    for answered in [true, false] {
        for (command, params) in [
            ("account.davOff", json!({"discard": true})),
            ("account.davSet", json!({"calendarHomes": ["https://dav2.example.org/cal/"], "discard": true})),
            ("account.remove", json!({})),
            ("sync.forgetRemote", json!({})),
        ] {
            let how = format!("{command}, answered: {answered}");
            let (mut s, id, _kept) = undone_unread(answered);
            let mut params = params;
            params[if command == "sync.forgetRemote" { "account" } else { "id" }] = json!(id);
            let said = s.run(command, &params).unwrap();
            stays_here(&s, &how);
            says_a_copy_is_kept(&said, &how);
            if command.starts_with("account.dav") {
                assert_eq!((&said["lost"], &said["notDeleted"]), (&json!([]), &json!([])), "{how}: said once");
            }
        }
    }
}

#[test]
fn an_appointment_whose_undone_deletion_nothing_settled_is_kept_when_its_calendar_is_listed_no_more() {
    let none = || DavListing { calendars: Vec::new(), complete: true, capped: false };
    let (mut s, id, _kept) = undone_unread(true);
    let said = apply(&mut s, id, Some(none()), vec![]);
    stays_here(&s, "listed no more");
    says_a_copy_is_kept(&said, "listed no more");
    // (And one an undo brought back without its state.)
    let (mut s, id, _kept) = undone_unread(false);
    s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().collections.clear();
    let said = apply(&mut s, id, Some(none()), vec![]);
    stays_here(&s, "without its state");
    says_a_copy_is_kept(&said, "without its state");
}

#[test]
fn an_undone_deletion_whose_put_is_refused_or_has_no_document_waits_for_the_read() {
    for refused in [true, false] {
        for still_there in [true, false] {
            let how = format!("refused: {refused}, still there: {still_there}");
            let (mut s, id, kept) = undone_unread(false);
            if refused {
                assert_eq!(updates(&mut s, id).len(), 1, "{how}");
                update_answer(&mut s, id, mailcraft_model::DavPutOver::Refused);
            } else {
                // (The document kept here was let go of for room.)
                s.run("sync.davRequest", &json!({"account": id})).unwrap();
                for entry in std::fs::read_dir(&kept.0).unwrap().flatten().filter(|e| e.path().is_dir()) {
                    std::fs::remove_dir_all(entry.path()).unwrap();
                }
                apply(&mut s, id, None, vec![]);
            }
            let there = if still_there { vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))] } else { vec![] };
            apply(&mut s, id, None, vec![read(there, true, true, "t2")]);
            assert_eq!(titles(&s), ["Vom Server"], "{how}");
            assert_eq!(creates(&mut s, id).len(), usize::from(!still_there), "{how}");
        }
    }
}

#[test]
fn an_undone_deletion_the_server_refused_leaves_nothing_in_doubt() {
    for edited in [false, true] {
        let (mut s, id, _kept) = undone_unread(false);
        let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
        if edited {
            s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
        }
        gone_answer(&mut s, id, mailcraft_model::DavGone::Refused);
        // What was changed besides still goes up; nothing else waits.
        assert_eq!(s.mailbox.event_changes.len(), usize::from(edited));
        assert_eq!(updates(&mut s, id).len(), usize::from(edited));
        assert!(s.mailbox.event_changes.iter().all(|c| !c.asked));
        let said = s.run("account.davOff", &json!({"id": id, "discard": true})).unwrap();
        assert_eq!(said["messages"], json!([]), "edited: {edited}: the server has it");
        assert_eq!(said["lost"], if edited { json!(["Mine"]) } else { json!([]) });
    }
}

#[test]
fn an_undone_deletion_waits_on_in_a_calendar_listed_no_more_that_stays_for_another_change() {
    let (mut s, id) = session();
    let _kept = kept(&mut s);
    let both = vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server")), change("b.ics", "\"1\"", &event("b", 23, "B"))];
    apply(&mut s, id, Some(listing()), vec![read(both, true, true, "t1")]);
    let of = |s: &Session, title: &str| s.mailbox.events.values().find(|e| e.title == title).unwrap().id;
    let a = of(&s, "Vom Server");
    s.run("calendar.delete", &json!({"id": a})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    gone_answer(&mut s, id, mailcraft_model::DavGone::Missing);
    let b = of(&s, "B");
    s.run("calendar.edit", &json!({"id": b, "title": "B2"})).unwrap();
    let none = || DavListing { calendars: Vec::new(), complete: true, capped: false };
    let count = |s: &Session| s.mailbox.events.values().filter(|e| e.title == "Vom Server").count();
    let said = apply(&mut s, id, Some(none()), vec![]);
    assert_eq!((count(&s), &said["messages"]), (1, &json!([])), "no copy beside it");
    // The other change is settled: now the calendar goes, and the appointment stays here.
    s.mailbox.event_changes.retain(|c| c.event != b);
    let said = apply(&mut s, id, Some(none()), vec![]);
    stays_here(&s, "then");
    says_a_copy_is_kept(&said, "then");
}

#[test]
fn a_refusal_after_a_deletion_whose_answer_was_lost_waits_for_the_read() {
    for still_there in [true, false] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        // (It went twice: the server may have taken the first, and refuse what is gone.)
        assert_eq!((deletes(&mut s, id).len(), deletes(&mut s, id).len()), (1, 1));
        assert!(s.undo());
        gone_answer(&mut s, id, mailcraft_model::DavGone::Refused);
        let there = if still_there { vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))] } else { vec![] };
        apply(&mut s, id, None, vec![read(there, true, true, "t2")]);
        assert_eq!(titles(&s), ["Vom Server"], "{still_there}");
        assert_eq!(creates(&mut s, id).len(), usize::from(!still_there), "{still_there}");
        assert_eq!(s.mailbox.event_changes.len(), usize::from(!still_there), "{still_there}");
    }
}

#[test]
fn a_refused_deletion_stays_settled_when_a_later_edit_is_undone() {
    let (mut s, id, _kept) = undone_unread(false);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
    gone_answer(&mut s, id, mailcraft_model::DavGone::Refused);
    assert!(s.undo(), "the edit is still the owner's to undo");
    assert_eq!(titles(&s), ["Vom Server"]);
    assert!(s.mailbox.event_changes.is_empty(), "nothing is left to send");
    let said = s.run("account.davOff", &json!({"id": id, "discard": true})).unwrap();
    assert_eq!(said["messages"], json!([]), "the server has it");
}

#[test]
fn a_refused_deletion_is_settled_before_a_listing_that_came_with_it() {
    for with_state in [true, false] {
        let (mut s, id, _kept) = undone_unread(false);
        if !with_state {
            // (An undo brought the calendar back without it.)
            s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().collections.clear();
        }
        let deleted = vec![mailcraft_model::DavDeleted { href: format!("{COLLECTION}a.ics"), outcome: mailcraft_model::DavGone::Refused }];
        let listing = Some(DavListing { calendars: Vec::new(), complete: true, capped: false });
        let download =
            DavDownload { account: id, email: "ada@example.org".into(), server: server_of(&s, id), deleted, listing, ..Default::default() };
        let said = s.run("sync.applyDav", &json!({"result": download})).unwrap();
        // It went with its calendar: the server has both, and there is nothing to warn of.
        assert_eq!(said["messages"], json!([]), "with its state: {with_state}");
        assert!(!s.mailbox.events.values().any(|e| e.title == "Vom Server"), "with its state: {with_state}");
        assert!(s.mailbox.event_changes.is_empty(), "with its state: {with_state}");
    }
}

/// The whole read that shows the appointment of `theirs` as it was.
fn shown_as_it_was(s: &mut Session, id: Id) {
    apply(s, id, None, vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t2")]);
}

fn in_no_doubt(s: &mut Session, id: Id) {
    assert!(s.mailbox.event_changes.iter().all(|c| !c.asked));
    let said = s.run("account.davOff", &json!({"id": id, "discard": true})).unwrap();
    assert_eq!(said["messages"], json!([]), "the server has it");
}

#[test]
fn a_doubt_a_read_settled_stays_settled_when_a_later_edit_is_undone() {
    let (mut s, id, _kept) = undone_unread(false);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Refused);
    shown_as_it_was(&mut s, id);
    assert!(s.undo());
    assert_eq!(titles(&s), ["Vom Server"]);
    in_no_doubt(&mut s, id);
}

#[test]
fn a_doubt_a_read_settled_stays_settled_when_the_deletion_is_done_again() {
    let (mut s, id, _kept) = undone_unread(true);
    shown_as_it_was(&mut s, id);
    assert!(s.mailbox.event_changes.is_empty());
    assert!(s.redo());
    assert!(s.mailbox.event_changes.iter().all(|c| !c.asked), "this one wasn't asked for yet");
    // (It goes now, as any deletion.)
    assert_eq!(deletes(&mut s, id).len(), 1);
}

#[test]
fn a_doubt_a_read_settled_for_a_deletion_stays_settled_when_that_is_undone() {
    let (mut s, id, _kept) = undone_unread(false);
    assert!(s.redo());
    assert_eq!(deletes(&mut s, id).len(), 1);
    // (Changed there: a read is asked for, and shows it as it was.)
    gone_answer(&mut s, id, mailcraft_model::DavGone::Changed);
    shown_as_it_was(&mut s, id);
    assert!(s.mailbox.event_changes.iter().all(|c| !c.asked));
    assert!(s.undo());
    assert_eq!(titles(&s), ["Vom Server"]);
    in_no_doubt(&mut s, id);
}

#[test]
fn a_doubt_nothing_settled_outlasts_an_undo_to_before_the_appointment_came() {
    let (mut s, id) = session();
    s.run("people.new", &json!({"displayName": "Bo"})).unwrap();
    let _kept = kept(&mut s);
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
    let mut steps = 0;
    while s.mailbox.events.values().any(|e| e.origin.id.ends_with("a.ics")) {
        assert!(s.undo(), "back to before it came");
        steps += 1;
    }
    for _ in 0..steps {
        assert!(s.redo());
    }
    assert!(s.mailbox.event_changes.iter().any(|c| c.asked), "the server may have deleted it still");
}

/// Changes to a calendar server's events that came with a mailbox file wait for the owner's yes,
/// neither sent nor dropped.
#[test]
fn changes_that_came_with_a_mailbox_file_wait_for_the_owner() {
    let (mut s, id, e, dir) = theirs_kept("from-file");
    apply(&mut s, id, None, vec![read(vec![change("b.ics", "\"7\"", &event("b", 23, "b"))], false, true, "t2")]);
    let b = s.mailbox.events.values().find(|e| e.title == "b").unwrap().id;
    let cal = s.mailbox.event(e).unwrap().calendar;
    s.run("calendar.new", &json!({"title": "Neu", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00", "calendar": cal})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    s.run("calendar.delete", &json!({"id": b})).unwrap();
    let going = |s: &mut Session| (creates(s, id).len(), updates(s, id).len(), deletes(s, id).len());
    assert_eq!(going(&mut s), (1, 1, 1));
    let waiting = s.mailbox.event_changes.clone();
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    assert_eq!(going(&mut s), (0, 0, 0));
    // A read goes by, and the owner changes one of them again: they wait still.
    apply(&mut s, id, None, vec![read(vec![], false, true, "t3")]);
    s.run("calendar.edit", &json!({"id": e, "title": "Meins, neu"})).unwrap();
    assert_eq!((going(&mut s), s.mailbox.event_changes.len()), ((0, 0, 0), waiting.len()));
    crate::cmd::from_file::tests::yes(&mut s, "sync.sendHeldChanges", json!({})).unwrap();
    assert_eq!(going(&mut s), (1, 1, 1));
    let _ = std::fs::remove_dir_all(dir);
}

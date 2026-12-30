// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A series on a calendar server changed from here (#209 D6): the whole of it, and a day of it
//! skipped, written into the server's own document; what can't be yet is refused.

use mailcraft_model::Id;
use serde_json::json;

use super::*;
use crate::Session;

const ZONE: &str = "BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nTZNAME:CET\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:19700329T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nTZNAME:CEST\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n";

/// Mondays at nine in Berlin from 2 November 2026, eight of them, the 9th skipped.
const RULE: &str = "RRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=8";

fn weekly() -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\n{ZONE}BEGIN:VEVENT\r\nUID:s\r\nDTSTART;TZID=Europe/Berlin:20261102T090000\r\nDTEND;TZID=Europe/Berlin:20261102T093000\r\n{RULE}\r\nEXDATE;TZID=Europe/Berlin:20261109T090000\r\nSUMMARY:Jour fixe\r\nX-OTHER-PROGRAM:kept\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// The series `doc` read in as `s.ics`, with a mailbox file (so its document is kept): the
/// session, the account, the series and the folder.
fn kept(tag: &str, doc: &str) -> (Session, Id, Id, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mc-dav-series-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("mailbox.mailcraft"));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("s.ics", "\"1\"", doc)], true, true, "t1")]);
    let series = s.mailbox.events.values().find(|e| e.recurrence.is_some()).unwrap().id;
    (s, id, series, dir)
}

fn day(iso: &str) -> mailcraft_time::Date {
    mailcraft_time::Date::parse_iso(iso).unwrap()
}

/// What is put is taken, and read back as the server would have it: the series here is as it went.
fn read_back(s: &mut Session, id: Id, body: &str) -> mailcraft_model::Event {
    let server = server_of(s, id);
    let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}s.ics"), outcome: mailcraft_model::DavPutOver::Done }];
    let download = mailcraft_model::DavDownload { account: id, email: "ada@example.org".into(), server, updated, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap();
    apply(s, id, None, vec![read(vec![change("s.ics", "\"2\"", body)], false, true, "t2")]);
    assert!(updates(s, id).is_empty(), "nothing more to send");
    (**s.mailbox.events.values().find(|e| e.recurrence.is_some()).unwrap()).clone()
}

/// What was sent came to the server, whose answer was lost: the next read shows it, so nothing is
/// given up and nothing more is sent.
fn answer_lost(s: &mut Session, id: Id) {
    let up = updates(s, id);
    assert_eq!(up.len(), 1);
    let said = apply(s, id, None, vec![read(vec![change("s.ics", "\"2\"", &up[0].body)], false, true, "t2")]);
    assert_eq!((&said["kept"], s.mailbox.event_changes.len()), (&json!([]), 0), "{}", up[0].body);
}

#[test]
fn a_whole_series_is_changed_there_and_its_rule_stays_as_the_server_wrote_it() {
    let (mut s, id, series, dir) = kept("whole-series", &weekly());
    s.run("calendar.edit", &json!({"id": series, "title": "Wochenrunde"})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    let body = &up[0].body;
    assert_eq!((up[0].href.as_str(), up[0].etag.as_str()), (format!("{COLLECTION}s.ics").as_str(), "\"1\""));
    for kept in [RULE, "EXDATE;TZID=Europe/Berlin:20261109T090000", "X-OTHER-PROGRAM:kept", "SUMMARY:Wochenrunde", "TZID:Europe/Berlin"] {
        assert!(body.contains(kept), "{kept}:\n{body}");
    }
    assert!(!body.contains("Jour fixe"));
    let back = read_back(&mut s, id, body);
    assert_eq!((back.title.as_str(), back.exceptions.as_slice()), ("Wochenrunde", [day("2026-11-09")].as_slice()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_day_deleted_is_skipped_by_the_series_there_and_nothing_else_changes() {
    let (mut s, id, series, dir) = kept("skip", &weekly());
    s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-23"})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1, "the series is changed, not deleted");
    assert!(super::deletes(&mut s, id).is_empty());
    let body = &up[0].body;
    for kept in [RULE, "SUMMARY:Jour fixe", "X-OTHER-PROGRAM:kept", "DTSTART;TZID=Europe/Berlin:20261102T090000"] {
        assert!(body.contains(kept), "{kept}:\n{body}");
    }
    let back = read_back(&mut s, id, body);
    assert_eq!(back.exceptions, [day("2026-11-09"), day("2026-11-23")]);
    assert_eq!(s.mailbox.events.values().filter(|e| e.origin.account == id).count(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn days_deleted_together_go_up_in_one_change_of_the_series() {
    let (mut s, id, series, dir) = kept("batch", &weekly());
    s.run("calendar.delete", &json!({"items": [{"id": series, "day": "2026-11-16"}, {"id": series, "day": "2026-11-30"}]})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    let back = read_back(&mut s, id, &up[0].body);
    assert_eq!(back.exceptions, [day("2026-11-09"), day("2026-11-16"), day("2026-11-30")]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_series_moved_is_written_with_its_rule_and_skipped_days_anew() {
    // Ending at the last one's start: moved later, the rule as the server wrote it would end
    // before the last one (an end is an instant, RFC 5545 section 3.3.10).
    let until = "RRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20261221T080000Z";
    let (mut s, id, series, dir) = kept("moved", &weekly().replace(RULE, until));
    let before = s.mailbox.event(series).unwrap().clone();
    // An hour later (the calendar here is by UTC: nine in Berlin is eight).
    let (start, end) = (before.start.add_minutes(60), before.end.add_minutes(60));
    s.run("calendar.edit", &json!({"id": series, "start": start.iso(), "end": end.iso()})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert!(!up[0].body.contains("EXDATE;TZID=Europe/Berlin:20261109T090000") && !up[0].body.contains(until), "{}", up[0].body);
    let back = read_back(&mut s, id, &up[0].body);
    assert_eq!((back.start, back.end), (start, end));
    assert_eq!(back.exceptions, [day("2026-11-09")], "the skipped day is still skipped at its new time");
    assert_eq!(back.recurrence, before.recurrence);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_day_of_a_series_of_whole_days_or_by_utc_is_skipped_as_the_server_names_it() {
    let whole = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:w\r\nDTSTART;VALUE=DATE:20261102\r\nDTEND;VALUE=DATE:20261103\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Urlaub\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let utc = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:u\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Stand-up\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    for (tag, doc, said) in [("whole", whole, "EXDATE;VALUE=DATE:20261104"), ("utc", utc, "EXDATE:20261104T100000Z")] {
        let (mut s, id, series, dir) = kept(tag, doc);
        s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-04"})).unwrap();
        let up = updates(&mut s, id);
        assert!(up[0].body.contains(said), "{tag}:\n{}", up[0].body);
        assert_eq!(read_back(&mut s, id, &up[0].body).exceptions, [day("2026-11-04")], "{tag}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The weekly series with its 16 November moved to ten, there.
fn with_a_changed_day() -> String {
    weekly().replace(
        "END:VEVENT\r\nEND:VCALENDAR",
        "END:VEVENT\r\nBEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261116T090000\r\nDTSTART;TZID=Europe/Berlin:20261116T100000\r\nDTEND;TZID=Europe/Berlin:20261116T103000\r\nSUMMARY:Jour fixe (später)\r\nEND:VEVENT\r\nEND:VCALENDAR",
    )
}

#[test]
fn what_cant_be_written_yet_is_refused_and_nothing_waits() {
    let (mut s, _, series, dir) = kept("refused", &weekly());
    // One day changed on its own.
    let one = s.run("calendar.edit", &json!({"id": series, "occurrence": "2026-11-16", "title": "Nur heute"}));
    assert!(one.unwrap_err().to_string().contains("can't be changed on its own"));
    assert!(s.mailbox.event_changes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
    // A series with a day changed on its own there: neither it nor a day of it, nor that day, nor
    // the whole of it (its document holds more than one event).
    let (mut s, _, series, dir) = kept("changed-day", &with_a_changed_day());
    let moved = s.mailbox.events.values().find(|e| !e.origin.series.is_empty()).unwrap().id;
    let skipped = s.mailbox.event(series).unwrap().exceptions.clone();
    for (n, v) in [
        json!({"id": series, "title": "Anders"}),
        json!({"id": series, "occurrence": "2026-11-23"}),
        json!({"items": [{"id": series, "day": "2026-11-23"}]}),
        json!({"id": moved, "title": "Anders"}),
        json!({"id": moved}),
        json!({"id": series}),
    ]
    .into_iter()
    .enumerate()
    {
        let cmd = if n == 0 || n == 3 { "calendar.edit" } else { "calendar.delete" };
        let r = s.run(cmd, &v);
        assert!(r.is_err(), "{n}");
    }
    assert!(s.mailbox.event_changes.is_empty() && s.mailbox.event(series).unwrap().exceptions == skipped);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_change_waiting_when_another_program_changes_a_day_there_is_given_up_and_the_series_read_again() {
    let (mut s, id, series, dir) = kept("their-day", &weekly());
    s.run("calendar.edit", &json!({"id": series, "title": "Wochenrunde"})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    // Before it goes, a read brings the series with a day changed on its own: the change can't
    // be written into that document, so it would wait for good.
    apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", &with_a_changed_day())], false, true, "t2")]);
    assert!(updates(&mut s, id).is_empty());
    // The next run finds that it can't go.
    let out = apply(&mut s, id, None, vec![]);
    assert!(s.mailbox.event_changes.is_empty(), "nothing waits");
    assert_eq!(out["kept"], json!(["Jour fixe"]), "the owner is told");
    // Read whole again, which brings the server's version.
    let dav = s.mailbox.account(id).unwrap().dav.as_ref().unwrap();
    assert!(dav.collections.iter().all(|c| c.sync_token.is_empty() && c.ctag.is_empty()));
    assert_eq!(s.mailbox.event(series).unwrap().origin.change_key, "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_series_made_whole_days_has_its_rule_written_anew_to_end_on_a_day() {
    let doc = weekly().replace(RULE, "RRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20261221T080000Z");
    let (mut s, id, series, dir) = kept("whole-days", &doc);
    let first = s.mailbox.event(series).unwrap().start.date;
    s.run("calendar.edit", &json!({"id": series, "allDay": true, "start": first.iso(), "end": first.iso()})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    // A rule of whole days ends on a date, as its start is one (RFC 5545 section 3.3.10).
    let rule = up[0].body.lines().find(|l| l.starts_with("RRULE:")).unwrap();
    assert!(!rule.contains("T080000Z"), "{}", up[0].body);
    let back = read_back(&mut s, id, &up[0].body);
    assert!(back.all_day && back.recurrence.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_day_deleted_while_the_last_change_was_on_its_way_goes_up_after_it() {
    let (mut s, id, series, dir) = kept("while-out", &weekly());
    s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-16"})).unwrap();
    let sent = updates(&mut s, id);
    // Another day, while the first went: the server takes the first, and the second waits over it.
    s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-30"})).unwrap();
    let server = server_of(&s, id);
    let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}s.ics"), outcome: mailcraft_model::DavPutOver::Done }];
    let download = mailcraft_model::DavDownload { account: id, email: "ada@example.org".into(), server, updated, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap();
    apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", &sent[0].body)], false, true, "t2")]);
    assert_eq!(s.mailbox.event(series).unwrap().exceptions, [day("2026-11-09"), day("2026-11-16"), day("2026-11-30")]);
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1, "the second day isn't lost");
    assert_eq!(up[0].etag, "\"2\"");
    let back = {
        let server = server_of(&s, id);
        let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}s.ics"), outcome: mailcraft_model::DavPutOver::Done }];
        let download = mailcraft_model::DavDownload { account: id, email: "ada@example.org".into(), server, updated, ..Default::default() };
        s.run("sync.applyDav", &json!({"result": download})).unwrap();
        apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"3\"", &up[0].body)], false, true, "t3")]);
        s.mailbox.event(series).unwrap().exceptions.clone()
    };
    assert_eq!(back, [day("2026-11-09"), day("2026-11-16"), day("2026-11-30")]);
    assert!(updates(&mut s, id).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// Another program puts another series that reads the same in its place while a change or a deletion
/// waits for its ETag: neither goes to that one.
#[test]
fn what_waits_for_a_series_never_goes_to_another_one_at_its_address() {
    for (cmd, more) in [("calendar.delete", json!({"occurrence": "2026-11-30"})), ("calendar.delete", json!({"scope": "series"}))] {
        let (mut s, id, series, dir) = kept("another", &weekly());
        s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-16"})).unwrap();
        let sent = updates(&mut s, id);
        let mut v = json!({"id": series});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s.run(cmd, &v).unwrap();
        let server = server_of(&s, id);
        let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}s.ics"), outcome: mailcraft_model::DavPutOver::Done }];
        let download = mailcraft_model::DavDownload { account: id, email: "ada@example.org".into(), server, updated, ..Default::default() };
        s.run("sync.applyDav", &json!({"result": download})).unwrap();
        let other = sent[0].body.replace("UID:s\r\n", "UID:another\r\n");
        assert_ne!(other, sent[0].body);
        let out = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", &other)], false, true, "t2")]);
        assert!(updates(&mut s, id).is_empty() && deletes(&mut s, id).is_empty() && s.mailbox.event_changes.is_empty(), "{more}");
        assert_eq!(out["kept"], json!(["Jour fixe"]), "{more}: the owner is told");
        let theirs = s.mailbox.events.values().find(|e| e.recurrence.is_some()).unwrap();
        assert_eq!((theirs.uid.as_str(), theirs.exceptions.as_slice()), ("another", [day("2026-11-09"), day("2026-11-16")].as_slice()), "{more}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A series of which only the first day, or some of its days, are here is changed and deleted on the
/// server alone: written from here, the others would be gone.
#[test]
fn a_series_by_a_rule_held_only_in_part_is_left_to_the_server() {
    for (n, rule) in ["FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", "FREQ=MONTHLY;BYMONTHDAY=2,15"].into_iter().enumerate() {
        let (mut s, id, series, dir) = kept(&format!("in-part-{n}"), &weekly());
        let doc = weekly().replace(RULE, &format!("RRULE:{rule}"));
        apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", &doc)], false, true, "t2")]);
        let before = s.mailbox.event(series).unwrap().clone();
        assert!(before.first_only || before.recurrence.as_ref().is_some_and(|rule| rule.partly), "{rule}");
        for (cmd, v) in [
            ("calendar.edit", json!({"id": series, "title": "Anders"})),
            ("calendar.move", json!({"id": series, "start": before.start.add_minutes(30).iso()})),
            ("calendar.edit", json!({"id": series, "recurrence": {"freq": "daily"}})),
            ("calendar.edit", json!({"id": series, "recurrence": null})),
            ("calendar.delete", json!({"id": series})),
        ] {
            let said = s.run(cmd, &v).unwrap_err().to_string();
            assert!(said.contains("holds more than MailCraft shows"), "{rule} {cmd}: {said}");
            assert!(s.mailbox.event_changes.is_empty() && *s.mailbox.event(series).unwrap() == before, "{rule} {cmd}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The document came to hold a rule read only in part while the series' new times wait: they are given up
/// and told, not written over that rule.
#[test]
fn new_times_are_given_up_for_a_document_whose_rule_is_held_only_in_part_by_now() {
    let (mut s, id, series, dir) = kept("in-part-by-now", &weekly());
    let later = s.mailbox.event(series).unwrap().start.add_minutes(30).iso();
    s.run("calendar.edit", &json!({"id": series, "start": later})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    let doc = weekly().replace(RULE, "RRULE:FREQ=MONTHLY;BYMONTHDAY=2,15");
    let file = s.path.clone().unwrap();
    assert!(crate::dav_raw::Store::open(&file, id).keep(&format!("{COLLECTION}s.ics"), "\"1\"", &doc, i64::MAX, &Default::default));
    assert!(updates(&mut s, id).is_empty());
    let said = apply(&mut s, id, None, vec![]);
    assert_eq!((&said["kept"], s.mailbox.event_changes.len()), (&json!(["Jour fixe"]), 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// Days of its own, a rule that takes days away, or a second rule: not changed and not deleted, on no
/// way there is.
#[test]
fn a_series_with_days_or_rules_not_shown_is_left_to_the_server() {
    for (n, extra) in
        ["RDATE;TZID=Europe/Berlin:20261110T090000", "EXRULE:FREQ=MONTHLY;COUNT=2", "RRULE:FREQ=MONTHLY;COUNT=2"].into_iter().enumerate()
    {
        let (mut s, _, series, dir) = kept(&format!("more-{n}"), &weekly().replace(RULE, &format!("{RULE}\r\n{extra}")));
        let before = s.mailbox.event(series).unwrap().clone();
        let later = before.start.add_minutes(60).iso();
        for (cmd, v) in [
            ("calendar.edit", json!({"id": series, "title": "Anders"})),
            ("calendar.edit", json!({"id": series, "start": later})),
            ("calendar.move", json!({"id": series, "start": later})),
            ("calendar.delete", json!({"id": series})),
            ("calendar.delete", json!({"id": series, "occurrence": "2026-11-16"})),
            ("calendar.delete", json!({"items": [{"id": series, "day": "2026-11-16"}]})),
        ] {
            assert!(s.run(cmd, &v).is_err(), "{extra}: {cmd} {v}");
        }
        assert!(s.mailbox.event_changes.is_empty() && *s.mailbox.event(series).unwrap() == before, "{extra}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A skipped day is named as the document names its start, whatever MailCraft would write; what is
/// skipped already stays as it is written.
#[test]
fn a_skipped_day_takes_the_form_of_the_documents_start_and_the_others_stay() {
    let doc = |start: &str, end: &str, more: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:f\r\nDTSTART{start}\r\nDTEND{end}\r\nRRULE:FREQ=DAILY;COUNT=9\r\n{more}SUMMARY:Form\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    let whole = "X-MICROSOFT-CDO-ALLDAYEVENT:TRUE\r\n";
    for (tag, start, end, there, said, more) in [
        ("floating", ":20261102T090000", ":20261102T093000", "EXDATE:20261103T090000,20261104T090000", "EXDATE:20261106T090000", ""),
        (
            "unknown-zone",
            ";TZID=Nirgendwo:20261102T090000",
            ";TZID=Nirgendwo:20261102T093000",
            "EXDATE;TZID=Nirgendwo:20261103T090000",
            "EXDATE;TZID=Nirgendwo:20261106T090000",
            "",
        ),
        ("midnights", ":20261102T000000", ":20261103T000000", "EXDATE:20261104T000000", "EXDATE:20261106T000000", whole),
    ] {
        let (mut s, id, series, dir) = kept(tag, &doc(start, end, &format!("{there}\r\n{more}")));
        let skipped = s.mailbox.event(series).unwrap().exceptions.clone();
        s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-06"})).unwrap();
        let body = updates(&mut s, id).remove(0).body;
        assert!(body.contains(&format!("{there}\r\n")) && body.contains(&format!("{said}\r\n")), "{tag}:\n{body}");
        assert_eq!(body.matches("EXDATE").count(), 2, "{tag}:\n{body}");
        let mut all = skipped;
        all.push(day("2026-11-06"));
        assert_eq!(read_back(&mut s, id, &body).exceptions, all, "{tag}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A series moved to another day skips the same occurrences and ends with the same one, there and
/// here; one whose rule names its weekdays stays on them, and isn't moved off them.
#[test]
fn a_series_moved_to_another_day_takes_its_skipped_days_and_its_end_along() {
    let moved = |tag: &str, rule: &str, cmd: &str| {
        let (mut s, id, series, dir) = kept(tag, &weekly().replace(RULE, rule));
        let before = s.mailbox.event(series).unwrap().clone();
        s.run(cmd, &json!({"id": series, "start": before.start.add_days(2).iso()})).unwrap();
        let up = updates(&mut s, id);
        let back = read_back(&mut s, id, &up[0].body);
        let _ = std::fs::remove_dir_all(dir);
        back
    };
    for cmd in ["calendar.move", "calendar.edit"] {
        let back = moved("to-wednesday", "RRULE:FREQ=WEEKLY;UNTIL=20261221T080000Z", cmd);
        assert_eq!(back.exceptions, [day("2026-11-11")], "{cmd}");
        assert_eq!(back.recurrence.unwrap().until, Some(day("2026-12-23")), "{cmd}");
    }
    // It repeats on both days: it starts later, and the day it skips is the same.
    assert_eq!(moved("to-its-other-day", "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=8", "calendar.move").exceptions, [day("2026-11-09")]);
    // Named weekdays: refused, as it would start on a day it doesn't repeat on.
    let (mut s, _, series, dir) = kept("off-its-days", &weekly());
    let before = s.mailbox.event(series).unwrap().clone();
    let wednesday = before.start.add_days(2).iso();
    let said = s.run("calendar.move", &json!({"id": series, "start": wednesday})).unwrap_err().to_string();
    assert!(said.contains("doesn't repeat on"), "{said}");
    // With its repetition changed too, it may.
    s.run("calendar.edit", &json!({"id": series, "start": wednesday, "recurrence": {"freq": "weekly", "byDay": ["wed"], "count": 8}})).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// The last day of a month is a day the next may lack: the same occurrences are skipped, and the
/// same one is the last. In a calendar of this computer it is no other.
#[test]
fn a_monthly_series_moved_skips_and_ends_by_occurrence() {
    let (mut s, _) = session();
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
    let v = json!({"title": "Miete", "calendar": own, "start": "2026-10-31T09:00", "recurrence": {"freq": "monthly", "until": "2027-02-28"}});
    let e = s.run("calendar.new", &v).unwrap()["id"].as_u64().unwrap();
    s.run("calendar.delete", &json!({"id": e, "occurrence": "2026-11-30"})).unwrap();
    s.run("calendar.move", &json!({"id": e, "start": "2026-10-28T09:00"})).unwrap();
    let now = s.mailbox.event(e).unwrap();
    assert_eq!((now.exceptions.as_slice(), now.recurrence.as_ref().unwrap().until), ([day("2026-11-28")].as_slice(), Some(day("2027-02-28"))));
    s.run("calendar.edit", &json!({"id": e, "start": "2026-10-31T09:00"})).unwrap();
    let now = s.mailbox.event(e).unwrap();
    assert_eq!((now.exceptions.as_slice(), now.recurrence.as_ref().unwrap().until), ([day("2026-11-30")].as_slice(), Some(day("2027-02-28"))));
}

/// The answer to a day deleted is lost: what was sent is known by the days it skips, so it is neither
/// told as a conflict nor lost, and Undo brings the day back there.
#[test]
fn a_day_deleted_whose_answer_is_lost_is_settled_by_the_read_and_can_be_undone() {
    for (tag, undone) in [("lost-kept", false), ("lost-undone", true)] {
        let (mut s, id, series, dir) = kept(tag, &weekly());
        s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-23"})).unwrap();
        let sent = updates(&mut s, id).remove(0).body;
        let server = server_of(&s, id);
        let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}s.ics"), outcome: mailcraft_model::DavPutOver::NotNow }];
        let lost = mailcraft_model::DavDownload { account: id, email: "ada@example.org".into(), server, updated, ..Default::default() };
        s.run("sync.applyDav", &json!({"result": lost})).unwrap();
        if undone {
            assert!(s.undo());
        }
        assert!(super::super::remote::settle_changes(&mut s).is_empty());
        // (The server names the days it skips in another order.)
        let theirs = sent
            .replace("EXDATE;TZID=Europe/Berlin:20261109T090000\r\n", "")
            .replace("EXDATE;TZID=Europe/Berlin:20261123T090000", "EXDATE;TZID=Europe/Berlin:20261123T090000,20261109T090000");
        assert_ne!(theirs, sent);
        let out = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", &theirs)], false, true, "t2")]);
        assert_eq!(out["kept"], json!([]), "{tag}");
        let up = updates(&mut s, id);
        if undone {
            assert_eq!((up.len(), up[0].etag.as_str()), (1, "\"2\""));
            assert!(up[0].body.contains("EXDATE;TZID=Europe/Berlin:20261109T090000") && !up[0].body.contains("20261123T090000"), "{}", up[0].body);
        } else {
            assert!(up.is_empty() && s.mailbox.event_changes.is_empty());
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A day deleted and nothing else waits as a change: the window's tidying doesn't take it for one
/// that says nothing.
#[test]
fn a_day_deleted_alone_is_a_change_that_says_something() {
    let (mut s, id, series, dir) = kept("says-something", &weekly());
    s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-23"})).unwrap();
    assert!(super::super::remote::settle_changes(&mut s).is_empty());
    assert_eq!(updates(&mut s, id).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// An alarm set to a moment goes along with the series it belongs to.
#[test]
fn an_alarm_at_a_moment_moves_with_the_series() {
    let alarms = "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nBEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER;VALUE=DATE-TIME:20261102T070000Z\r\nEND:VALARM\r\nEND:VEVENT";
    let (mut s, id, series, dir) = kept("alarm", &weekly().replace("END:VEVENT", alarms));
    let start = s.mailbox.event(series).unwrap().start;
    s.run("calendar.move", &json!({"id": series, "start": start.add_minutes(60).iso()})).unwrap();
    let body = updates(&mut s, id).remove(0).body;
    assert!(body.contains("TRIGGER;VALUE=DATE-TIME:20261102T080000Z") && body.contains("TRIGGER:-PT15M"), "{body}");
    let _ = std::fs::remove_dir_all(dir);
}

/// An appointment there made a series here, and a series made one appointment: both can be changed
/// again before they go.
#[test]
fn an_appointment_made_a_series_and_back_goes_up_and_can_be_changed_meanwhile() {
    let single = weekly().replace(&format!("{RULE}\r\nEXDATE;TZID=Europe/Berlin:20261109T090000\r\n"), "");
    let (mut s, id) = session();
    let _kept = super::kept(&mut s);
    apply(&mut s, id, Some(listing()), vec![read(vec![change("s.ics", "\"1\"", &single)], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Jour fixe").unwrap().id;
    s.run("calendar.edit", &json!({"id": e, "recurrence": {"freq": "weekly", "count": 3}})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Reihe"})).unwrap();
    let body = updates(&mut s, id).remove(0).body;
    assert!(body.contains("COUNT=3") && body.contains("SUMMARY:Reihe"), "{body}");
    let back = read_back(&mut s, id, &body);
    assert_eq!(back.recurrence.unwrap().count, Some(3));
    s.run("calendar.edit", &json!({"id": e, "recurrence": null})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Einmal"})).unwrap();
    let body = updates(&mut s, id).remove(0).body;
    // (The zone has rules of its own.)
    assert!(!body.contains("COUNT=3") && !body.contains("EXDATE") && body.contains("SUMMARY:Einmal"), "{body}");
}

/// The appointment window sends the rule along, with the weekday it found in the start: the skipped
/// days go along all the same, and the end is the one that was given.
#[test]
fn a_series_moved_in_the_window_keeps_its_skipped_days_skipped() {
    for (n, rule) in ["RRULE:FREQ=WEEKLY;UNTIL=20261221T080000Z", "RRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20261221T080000Z"].into_iter().enumerate() {
        let (mut s, id, series, dir) = kept(&format!("window-{n}"), &weekly().replace(RULE, rule));
        let start = s.mailbox.event(series).unwrap().start.add_days(2).iso();
        let v = json!({"id": series, "start": start, "recurrence": {"freq": "weekly", "byDay": ["wed"], "until": "2026-12-30"}});
        s.run("calendar.edit", &v).unwrap();
        let up = updates(&mut s, id);
        let back = read_back(&mut s, id, &up[0].body);
        assert_eq!((back.exceptions, back.recurrence.unwrap().until), (vec![day("2026-11-11")], Some(day("2026-12-30"))), "{rule}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Shown by a clock where it crosses midnight, a series moved within its day there skips what it did.
#[test]
fn a_series_moved_past_midnight_here_skips_the_same_days_there() {
    let (mut s, id, series, dir) = kept("past-midnight", &weekly());
    s.clock.offset = None;
    s.clock.zone = Some(mailcraft_time::Zone::named("Europe/Berlin").unwrap());
    s.settle_zone();
    s.clock.zone = Some(mailcraft_time::Zone::named("Asia/Tokyo").unwrap());
    assert!(s.settle_zone());
    let before = s.mailbox.event(series).unwrap().clone();
    assert_eq!((before.start.iso().get(..16), before.exceptions.as_slice()), (Some("2026-11-02T17:00"), [day("2026-11-09")].as_slice()));
    s.run("calendar.move", &json!({"id": series, "start": "2026-11-03T01:00"})).unwrap();
    assert_eq!(s.mailbox.event(series).unwrap().exceptions, [day("2026-11-10")]);
    let body = updates(&mut s, id).remove(0).body;
    assert!(body.contains("EXDATE;TZID=Europe/Berlin:20261109T170000\r\n"), "{body}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A daily series moved within its day here, which is another day by its own clock: the day
/// deleted here stays deleted. So it is with one that names every weekday.
#[test]
fn a_daily_series_moved_within_its_day_here_skips_the_same_day() {
    let starts = ["2026-11-02T02:00", "2026-11-02T17:00", "2026-11-03T02:00", "2026-11-03T17:00", "2026-11-02T17:00"];
    for rule in ["RRULE:FREQ=DAILY", "RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR,SA,SU"] {
        let (mut s, _, series, dir) = kept("daily-elsewhere", &weekly().replace(RULE, rule));
        s.clock.offset = None;
        s.clock.zone = Some(mailcraft_time::Zone::named("Europe/Berlin").unwrap());
        s.settle_zone();
        s.clock.zone = Some(mailcraft_time::Zone::named("Asia/Tokyo").unwrap());
        assert!(s.settle_zone());
        for start in starts {
            s.run("calendar.move", &json!({"id": series, "start": start})).unwrap();
            assert_eq!(s.mailbox.event(series).unwrap().exceptions, [day("2026-11-09")], "{rule} {start}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// From every day to Mondays only, or back, with another start: the day deleted stays deleted.
#[test]
fn a_series_put_on_other_weekdays_with_its_start_skips_the_same_day() {
    let every = json!(["mon", "tue", "wed", "thu", "fri", "sat", "sun"]);
    for (freq, was, is) in [("weekly", every.clone(), json!(["mon"])), ("weekly", json!(["mon"]), every), ("daily", json!([]), json!(["mon"]))] {
        let (mut s, _) = session();
        let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
        let v = json!({"title": "Runde", "calendar": own, "start": "2026-01-05T09:00", "recurrence": {"freq": freq, "byDay": was}});
        let e = s.run("calendar.new", &v).unwrap()["id"].as_u64().unwrap();
        s.run("calendar.delete", &json!({"id": e, "occurrence": "2026-01-19"})).unwrap();
        s.run("calendar.edit", &json!({"id": e, "start": "2026-01-12T09:00", "recurrence": {"freq": freq, "byDay": is}})).unwrap();
        assert_eq!(s.mailbox.event(e).unwrap().exceptions, [day("2026-01-19")], "{freq} {was} to {is}");
    }
}

/// Weeks later and at a time that is another day here, but the same weekday by its own clock:
/// the Monday skipped in Berlin stays skipped, and so when it is moved back.
#[test]
fn a_series_moved_by_weeks_past_midnight_here_skips_the_same_day_there() {
    for rule in ["RRULE:FREQ=WEEKLY", "RRULE:FREQ=WEEKLY;BYDAY=MO", "RRULE:FREQ=WEEKLY;BYDAY=MO,WE"] {
        let (mut s, _, series, dir) = kept("weeks-elsewhere", &weekly().replace(RULE, rule));
        s.clock.offset = None;
        s.clock.zone = Some(mailcraft_time::Zone::named("Asia/Tokyo").unwrap());
        assert!(s.settle_zone());
        s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-30"})).unwrap();
        for (start, skipped) in [("2026-11-17T02:00", ["2026-11-10", "2026-12-01"]), ("2026-11-02T17:00", ["2026-11-09", "2026-11-30"])] {
            s.run("calendar.move", &json!({"id": series, "start": start})).unwrap();
            assert_eq!(s.mailbox.event(series).unwrap().exceptions, skipped.map(day), "{rule} {start}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Named weekdays are those by the series' own clock: Berlin's Monday afternoon is Tuesday in
/// Tokyo, and the occurrence skipped stays skipped, whichever day here it is on.
#[test]
fn a_series_on_named_weekdays_moved_past_midnight_here_skips_the_same_occurrence() {
    for (rule, starts, skipped, wanted) in [
        ("MO,WE", &["2026-11-02T17:00", "2026-11-10T01:00"][..], &["2026-11-09"][..], &["2026-11-10"][..]),
        // The same day here, by another weekday there.
        ("MO,TU,WE,TH,FR", &["2026-11-03T02:00", "2026-11-03T17:00"], &["2026-11-12"], &["2026-11-12"]),
        // (A day skipped before the start says nothing.)
        (
            "MO,TU,WE,TH,FR",
            &["2026-11-03T02:00", "2026-11-10T02:00", "2026-11-10T17:00"],
            &["2026-11-05", "2026-11-12"],
            &["2026-11-05", "2026-11-12"],
        ),
        // It shows only one of the two days skipped then: both go by the weekday there.
        ("MO,TU", &["2026-11-03T02:00", "2026-11-03T17:00"], &["2026-11-10", "2026-11-11"], &["2026-11-09", "2026-11-10"]),
    ] {
        let doc = weekly().replace(RULE, &format!("RRULE:FREQ=WEEKLY;BYDAY={rule}")).replace("EXDATE;TZID=Europe/Berlin:20261109T090000\r\n", "");
        let (mut s, _, series, dir) = kept("named-elsewhere", &doc);
        s.clock.offset = None;
        s.clock.zone = Some(mailcraft_time::Zone::named("Asia/Tokyo").unwrap());
        assert!(s.settle_zone());
        s.run("calendar.move", &json!({"id": series, "start": starts[0]})).unwrap();
        for day in skipped {
            s.run("calendar.delete", &json!({"id": series, "occurrence": day})).unwrap();
        }
        let days = |days: &[&str]| days.iter().map(|d| day(d)).collect::<Vec<_>>();
        assert_eq!(s.mailbox.event(series).unwrap().exceptions, days(skipped), "{rule}");
        for start in &starts[1..] {
            s.run("calendar.move", &json!({"id": series, "start": start})).unwrap();
        }
        assert_eq!(s.mailbox.event(series).unwrap().exceptions, days(wanted), "{rule}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// On two days a week, a series that starts on the other one goes on for as many occurrences.
#[test]
fn a_series_on_named_weekdays_moved_ends_by_occurrence() {
    let (mut s, _) = session();
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
    let rule = json!({"freq": "weekly", "byDay": ["mon", "wed"], "until": "2026-11-30"});
    let v = json!({"title": "Kurs", "calendar": own, "start": "2026-11-02T09:00", "recurrence": rule});
    let e = s.run("calendar.new", &v).unwrap()["id"].as_u64().unwrap();
    for (cmd, start, until) in [("calendar.move", "2026-11-04T09:00", "2026-12-02"), ("calendar.edit", "2026-11-02T10:00", "2026-11-30")] {
        s.run(cmd, &json!({"id": e, "start": start})).unwrap();
        assert_eq!(s.mailbox.event(e).unwrap().recurrence.as_ref().unwrap().until, Some(day(until)), "{cmd}");
    }
}

/// A server's series may start on a day its rule doesn't name: it can still change its time.
#[test]
fn a_series_that_starts_off_its_days_there_may_change_its_time() {
    let (mut s, id, series, dir) = kept("off-already", &weekly().replace(RULE, "RRULE:FREQ=WEEKLY;BYDAY=TU;COUNT=8"));
    let start = s.mailbox.event(series).unwrap().start;
    s.run("calendar.move", &json!({"id": series, "start": start.add_minutes(60).iso()})).unwrap();
    assert!(updates(&mut s, id)[0].body.contains("BYDAY=TU"));
    let _ = std::fs::remove_dir_all(dir);
}

/// Undo and Redo of a day deleted: what goes up says each.
#[test]
fn a_day_deleted_undone_and_deleted_again_goes_up_once() {
    let (mut s, id, series, dir) = kept("redo", &weekly());
    s.run("calendar.delete", &json!({"id": series, "occurrence": "2026-11-23"})).unwrap();
    assert!(s.undo());
    assert!(updates(&mut s, id).is_empty());
    assert!(s.redo());
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].body.contains("EXDATE;TZID=Europe/Berlin:20261123T090000"));
    let _ = std::fs::remove_dir_all(dir);
}

/// Occurrences far apart: the one skipped is found by its number, not in a stretch of days.
#[test]
fn a_series_of_rare_days_moved_skips_the_same_occurrence() {
    let (mut s, _) = session();
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
    let rule = json!({"freq": "monthly", "interval": 2, "byDay": ["fri"], "nth": 5});
    let v = json!({"title": "Selten", "calendar": own, "start": "2026-01-30T09:00", "recurrence": rule});
    let e = s.run("calendar.new", &v).unwrap()["id"].as_u64().unwrap();
    s.run("calendar.delete", &json!({"id": e, "occurrence": "2026-05-29"})).unwrap();
    s.run("calendar.move", &json!({"id": e, "start": "2025-10-31T09:00"})).unwrap();
    assert_eq!(s.mailbox.event(e).unwrap().exceptions, [day("2026-10-30")]);
}

/// A series moved onto days it falls on already (by whole weeks, a daily one by any days) starts
/// sooner or later: the days deleted from it stay deleted, and no other goes.
#[test]
fn a_series_moved_onto_its_own_days_skips_the_same_days() {
    for (freq, start, to, skipped, wanted) in [
        ("weekly", "2026-01-05", "2026-02-02", ["2026-01-12", "2026-03-02"], ["2026-01-12", "2026-03-02"]),
        ("weekly", "2026-02-02", "2026-01-05", ["2026-02-02", "2026-03-02"], ["2026-02-02", "2026-03-02"]),
        ("weekly", "2026-01-05", "2026-02-03", ["2026-01-12", "2026-03-02"], ["2026-02-10", "2026-03-31"]),
        ("daily", "2026-01-05", "2026-01-07", ["2026-01-06", "2026-01-20"], ["2026-01-06", "2026-01-20"]),
        ("daily", "2026-01-05", "2026-01-03", ["2026-01-06", "2026-01-20"], ["2026-01-06", "2026-01-20"]),
        // The last day of February is one of a series on the 31st, which goes on by the 28th.
        ("monthly", "2026-01-31", "2026-02-28", ["2026-01-31", "2026-03-31"], ["2026-01-31", "2026-03-28"]),
    ] {
        for cmd in ["calendar.move", "calendar.edit"] {
            let (mut s, _) = session();
            let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
            let v = json!({"title": "Runde", "calendar": own, "start": format!("{start}T09:00"), "recurrence": {"freq": freq}});
            let e = s.run("calendar.new", &v).unwrap()["id"].as_u64().unwrap();
            for day in skipped {
                s.run("calendar.delete", &json!({"id": e, "occurrence": day})).unwrap();
            }
            s.run(cmd, &json!({"id": e, "start": format!("{to}T10:00")})).unwrap();
            assert_eq!(s.mailbox.event(e).unwrap().exceptions, wanted.map(day), "{cmd} {freq} {start} to {to}");
            if skipped == wanted {
                s.run(cmd, &json!({"id": e, "start": format!("{start}T09:00")})).unwrap();
                assert_eq!(s.mailbox.event(e).unwrap().exceptions, wanted.map(day), "{cmd} {freq} {to} back to {start}");
            }
        }
    }
}

/// A start the rule doesn't give, between two days of the series: it goes on on the same days.
#[test]
fn a_series_by_weekday_of_the_month_that_starts_later_skips_the_same_day() {
    let (mut s, _) = session();
    let own = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
    let rule = json!({"freq": "monthly", "byDay": ["tue"], "nth": 2});
    let v = json!({"title": "Runde", "calendar": own, "start": "2026-01-13T09:00", "recurrence": rule});
    let e = s.run("calendar.new", &v).unwrap()["id"].as_u64().unwrap();
    s.run("calendar.delete", &json!({"id": e, "occurrence": "2026-02-10"})).unwrap();
    s.run("calendar.move", &json!({"id": e, "start": "2026-01-20T09:00"})).unwrap();
    assert_eq!(s.mailbox.event(e).unwrap().exceptions, [day("2026-02-10")]);
}

/// A series the server has on a day it doesn't repeat on has that day too, and may be moved. One that
/// hasn't is not moved to such a day: the server would have it as one more.
#[test]
fn a_series_is_not_moved_off_its_days_unless_it_starts_there() {
    let (mut s, id, series, dir) = kept("off-moved", &weekly().replace(RULE, "RRULE:FREQ=WEEKLY;BYDAY=TU"));
    let start = s.mailbox.event(series).unwrap().start;
    s.run("calendar.edit", &json!({"id": series, "start": start.add_minutes(30).iso()})).unwrap();
    s.run("calendar.move", &json!({"id": series, "start": start.add_days(2).iso()})).unwrap();
    assert!(updates(&mut s, id)[0].body.contains("RRULE:FREQ=WEEKLY;BYDAY=TU\r\n"));
    answer_lost(&mut s, id);
    let _ = std::fs::remove_dir_all(dir);
    let (mut s, _, series, dir) = kept("on-moved", &weekly());
    let v = json!({"id": series, "start": start.add_days(1).iso(), "recurrence": {"freq": "weekly", "byDay": ["mon"]}});
    let said = s.run("calendar.edit", &v).unwrap_err().to_string();
    assert!(said.contains("doesn't repeat on"), "{said}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether it starts on one of its days goes by its own clock: Monday evening in New York is Tuesday
/// here, and Wednesday evening Thursday.
#[test]
fn a_series_moved_onto_its_days_is_the_same_by_its_own_clock() {
    let doc = weekly().replace(RULE, "RRULE:FREQ=WEEKLY;BYDAY=WE");
    let doc = doc.replace("Europe/Berlin:20261102T090000", "America/New_York:20261102T200000");
    let (mut s, id, series, dir) = kept("off-by-its-clock", &doc.replace("Europe/Berlin:20261102T093000", "America/New_York:20261102T203000"));
    let start = s.mailbox.event(series).unwrap().start;
    assert_eq!(start.date, day("2026-11-03"));
    s.run("calendar.move", &json!({"id": series, "start": start.add_days(2).iso()})).unwrap();
    answer_lost(&mut s, id);
    assert!(!s.mailbox.event(series).unwrap().recurrence.as_ref().unwrap().start_counts);
    let _ = std::fs::remove_dir_all(dir);
}

/// More skipped days than are read: writing them anew would bring the rest back on the server.
#[test]
fn a_series_that_skips_more_days_than_are_read_keeps_them() {
    let days: Vec<String> = (1..=5001).map(|n| format!("{}T090000", day("2026-11-02").add_days(n * 7).iso().replace('-', ""))).collect();
    let skips = format!("RRULE:FREQ=WEEKLY\r\nEXDATE;TZID=Europe/Berlin:{}", days.join(","));
    let (mut s, id, series, dir) = kept("many-skipped", &weekly().replace(RULE, &skips));
    let start = s.mailbox.event(series).unwrap().start;
    let said = s.run("calendar.edit", &json!({"id": series, "start": start.add_minutes(30).iso()})).unwrap_err().to_string();
    assert!(said.contains("only in part"), "{said}");
    s.run("calendar.edit", &json!({"id": series, "title": "Anders"})).unwrap();
    let up = updates(&mut s, id);
    assert!(up[0].body.contains(days.last().unwrap()) && up[0].body.contains("SUMMARY:Anders"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A monthly series on the 31st has nothing in a shorter month (RFC 5545 section 3.3.10). Moved to
/// the 28th, the month skipped stays the month skipped, and the month it ends in the month it ends in.
#[test]
fn a_series_on_the_31st_moved_skips_and_ends_in_the_same_months() {
    let doc = weekly().replace("20261102", "20270131").replace(RULE, "RRULE:FREQ=MONTHLY;UNTIL=20270531T070000Z").replace("20261109", "20270331");
    let (mut s, id, series, dir) = kept("the-31st", &doc);
    let start = s.mailbox.event(series).unwrap().start;
    s.run("calendar.move", &json!({"id": series, "start": start.add_days(-3).iso()})).unwrap();
    let up = updates(&mut s, id);
    assert!(up[0].body.contains("EXDATE;TZID=Europe/Berlin:20270328T090000"), "{}", up[0].body);
    answer_lost(&mut s, id);
    let back = s.mailbox.event(series).unwrap().clone();
    assert_eq!((back.exceptions.as_slice(), back.recurrence.unwrap().until), ([day("2027-03-28")].as_slice(), Some(day("2027-05-28"))));
    let _ = std::fs::remove_dir_all(dir);
}

/// A day deleted here that another program changed there meanwhile: the server's day stays, and the
/// owner is told. (One changed on another day is nothing of it, nor one called off there too.)
#[test]
fn a_day_deleted_that_another_program_changed_is_told() {
    let cases = [("same-day", "2026-11-16", json!(["Jour fixe"])), ("other-day", "2026-11-23", json!([])), ("cancelled", "2026-11-16", json!([]))];
    for (tag, deleted, kept_there) in cases {
        let (mut s, id, series, dir) = kept(tag, &weekly());
        s.run("calendar.delete", &json!({"id": series, "occurrence": deleted})).unwrap();
        let mut theirs = with_a_changed_day();
        if tag == "other-day" {
            // (The day skipped before is one of its own there now; the one deleted here is skipped there too.)
            theirs = theirs.replace("20261109T090000", "20261123T090000").replace("20261116T", "20261109T");
        }
        if tag == "cancelled" {
            theirs = theirs.replace("SUMMARY:Jour fixe (", "STATUS:CANCELLED\r\nSUMMARY:Jour fixe (");
        }
        let out = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", &theirs)], false, true, "t2")]);
        assert_eq!(out["kept"], kept_there, "{tag}");
        assert!(s.mailbox.event_changes.is_empty(), "{tag}");
        assert!(s.mailbox.events.values().any(|e| e.title == "Jour fixe (sp\u{e4}ter)"), "{tag}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A UID with a character taken out on the way in, or cut, doesn't say which event it is: what waits
/// for its ETag goes to neither.
#[test]
fn what_waits_never_goes_by_a_uid_that_isnt_kept_whole() {
    let long = "u".repeat(mailcraft_model::remote::MAX_KEY);
    let pairs = [("ab", "a\u{200b}b"), ("a\u{200b}b", "ab"), ("a\u{200b}b", "a\u{200c}b")].map(|(a, b)| (a.to_string(), b.to_string()));
    for (n, (ours, theirs)) in pairs.into_iter().chain([(format!("{long}1"), format!("{long}2"))]).enumerate() {
        for cmd in ["calendar.edit", "calendar.delete"] {
            let of = |uid: &str| weekly().replace("UID:s\r\n", &format!("UID:{uid}\r\n"));
            let (mut s, id, series, dir) = kept(&format!("uid-{n}-{cmd}"), &of(&ours));
            s.run(cmd, &json!({"id": series, "title": "Anders", "scope": "series"})).unwrap();
            assert_eq!(updates(&mut s, id).len() + deletes(&mut s, id).len(), 1, "{n} {cmd}: it can be changed all the same");
            // (As a change made before its document's ETag was known.)
            s.mailbox.event_changes[0].base.as_mut().unwrap().origin.change_key.clear();
            let out = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", &of(&theirs))], false, true, "t2")]);
            assert_eq!(out["kept"], json!(["Jour fixe"]), "{n} {cmd}");
            assert!(updates(&mut s, id).is_empty() && deletes(&mut s, id).is_empty() && s.mailbox.event_changes.is_empty(), "{n} {cmd}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

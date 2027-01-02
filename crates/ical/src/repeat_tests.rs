// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The days a repeating event falls on are the ones RFC 5545 gives its rule (section 3.3.10), also
//! once MailCraft has written it again; and a rule whose days can't be kept puts it on no others.

use mailcraft_model::{Event, Freq, Recurrence};
use mailcraft_time::{Date, DateTime, Timestamp, Weekday, Zone};
use proptest::prelude::*;

use crate::{IcsFile, WriteOptions, parse, write, write_in};

fn d(y: i32, m: u8, day: u8) -> Date {
    Date::new(y, m, day).unwrap()
}

fn read(lines: &str, offset: i32) -> IcsFile {
    parse(&format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:rent@example.org\nSUMMARY:Rent\n{lines}\nEND:VEVENT\nEND:VCALENDAR\n"), &|_| offset)
}

/// The days everything in the file starts on, to the end of 2040, the first few of them.
fn days(file: &IcsFile, offset: i32) -> Vec<String> {
    let mut all: Vec<Date> =
        file.events.iter().flat_map(|e| e.occurrences_in(d(1990, 1, 1), d(2040, 12, 31), &|_| offset)).map(|o| o.start.date).collect();
    all.sort();
    all.into_iter().take(8).map(Date::iso).collect()
}

/// The event's days as read, and that they are still those when it is given another title here and
/// written: in a zone, and without one when none is named.
fn read_days(lines: &str, offset: i32) -> Vec<String> {
    let mut file = read(lines, offset);
    let first = days(&file, offset);
    file.events.iter_mut().for_each(|event| event.title = "Rent, new".into());
    let events: Vec<&Event> = file.events.iter().collect();
    let options = WriteOptions::default();
    let zone = Zone::named(if offset == 0 { "UTC" } else { "UTC+01:00" }).unwrap();
    let zone = if offset < 0 { Zone::named("UTC-05:00").unwrap() } else { zone };
    let plain = (!lines.contains("TZID")).then(|| write(&events, &[], &options));
    for text in plain.into_iter().chain([write_in(&events, &[], &options, Some(zone))]) {
        let back = parse(&text, &|_| offset);
        assert_eq!(days(&back, offset), first, "{lines}\n{text}");
        let rules = |file: &IcsFile| file.events.iter().map(|e| e.recurrence.clone()).collect::<Vec<_>>();
        assert_eq!(rules(&back), rules(&file), "{text}");
    }
    first
}

#[test]
fn a_month_without_the_day_is_passed_over() {
    // February, April and June have no 31st, and only February has no 30th or 29th.
    let on = |start: &str, rule: &str| read_days(&format!("DTSTART:{start}T090000\nRRULE:{rule}"), 0);
    let thirty_first = ["2027-01-31", "2027-03-31", "2027-05-31", "2027-07-31", "2027-08-31"];
    assert_eq!(on("20270131", "FREQ=MONTHLY;COUNT=5"), thirty_first);
    assert_eq!(on("20270131", "FREQ=MONTHLY;BYMONTHDAY=31;COUNT=5"), thirty_first);
    assert_eq!(on("20270131", "FREQ=MONTHLY;UNTIL=20270831T090000"), thirty_first);
    assert_eq!(on("20270130", "FREQ=MONTHLY;COUNT=3"), ["2027-01-30", "2027-03-30", "2027-04-30"]);
    assert_eq!(on("20270129", "FREQ=MONTHLY;COUNT=3"), ["2027-01-29", "2027-03-29", "2027-04-29"]);
    assert_eq!(on("20280129", "FREQ=MONTHLY;COUNT=3"), ["2028-01-29", "2028-02-29", "2028-03-29"]);
    // Every third month: April 30th is no 31st.
    assert_eq!(on("20270131", "FREQ=MONTHLY;INTERVAL=3;COUNT=3"), ["2027-01-31", "2027-07-31", "2027-10-31"]);
    // February 29th is there every fourth year.
    let leap = ["2024-02-29", "2028-02-29", "2032-02-29"];
    assert_eq!(on("20240229", "FREQ=YEARLY;COUNT=3"), leap);
    assert_eq!(on("20240229", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29;COUNT=3"), leap);
    assert_eq!(read_days("DTSTART;VALUE=DATE:20240229\nRRULE:FREQ=YEARLY;UNTIL=20330101", 0), leap);
    // Seen a day earlier than it is where the series was made, it is still on the 31st there.
    let seen = ["2027-01-30", "2027-03-30", "2027-05-30"];
    assert_eq!(read_days("DTSTART;TZID=Asia/Tokyo:20270131T080000\nRRULE:FREQ=MONTHLY;COUNT=3", 0), seen);
}

#[test]
fn a_rule_for_the_last_day_is_on_the_last_day() {
    let on = |start: &str, rule: &str| read_days(&format!("DTSTART:{start}T090000\nRRULE:{rule}"), 0);
    assert_eq!(on("20270131", "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=4"), ["2027-01-31", "2027-02-28", "2027-03-31", "2027-04-30"]);
    assert_eq!(on("20270130", "FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1;COUNT=3"), ["2027-01-30", "2027-02-28", "2027-03-30"]);
    assert_eq!(on("20240229", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1;COUNT=3"), ["2024-02-29", "2025-02-28", "2026-02-28"]);
}

/// A series made in MailCraft (or kept by an Exchange server) for the 31st is on the last day of a
/// short month: it is written so that a program that goes by RFC 5545 has it on the same days.
#[test]
fn a_series_made_here_for_the_31st_is_written_with_its_last_days() {
    for (start, freq, rule, on) in [
        (d(2027, 1, 31), Freq::Monthly, "FREQ=MONTHLY;BYMONTHDAY=-1", ["2027-01-31", "2027-02-28", "2027-03-31"]),
        (d(2027, 1, 30), Freq::Monthly, "FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1", ["2027-01-30", "2027-02-28", "2027-03-30"]),
        (d(2027, 1, 29), Freq::Monthly, "FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1", ["2027-01-29", "2027-02-28", "2027-03-29"]),
        (d(2027, 1, 28), Freq::Monthly, "FREQ=MONTHLY", ["2027-01-28", "2027-02-28", "2027-03-28"]),
        (d(2024, 2, 29), Freq::Yearly, "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1", ["2024-02-29", "2025-02-28", "2026-02-28"]),
    ] {
        let start = DateTime::at_midnight(start);
        let event = Event {
            uid: "own@example.org".into(),
            start,
            end: start.add_days(1),
            all_day: true,
            recurrence: Some(Recurrence::every(freq)),
            ..Default::default()
        };
        let text = write(&[&event], &[], &WriteOptions::default());
        assert!(text.contains(&format!("\r\nRRULE:{rule}\r\n")), "{text}");
        let back = parse(&text, &|_| 0);
        assert_eq!(days(&back, 0)[..3], on);
        assert_eq!(back.events, [event]);
    }
}

/// The two series RFC 5545 (section 3.8.5.3) gives to show what `WKST` decides.
#[test]
fn every_other_week_is_counted_from_the_day_the_rule_says() {
    let on = |start: &str, rule: &str| read_days(&format!("DTSTART;TZID=America/New_York:{start}T090000\nRRULE:{rule}"), -300);
    let monday = ["1997-08-05", "1997-08-10", "1997-08-19", "1997-08-24"];
    assert_eq!(on("19970805", "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO"), monday);
    assert_eq!(on("19970805", "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU"), monday);
    let sunday = ["1997-08-05", "1997-08-17", "1997-08-19", "1997-08-31"];
    assert_eq!(on("19970805", "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU"), sunday);
    // Weeks from Thursday to Wednesday: the Monday after the first Thursday is in its week.
    // 2027-01-07 is a Thursday.
    let thursday = ["2027-01-07", "2027-01-11", "2027-01-21", "2027-01-25"];
    assert_eq!(on("20270107", "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=MO,TH;WKST=TH"), thursday);
    // Where it decides nothing, the rule is as any other.
    for rule in ["FREQ=WEEKLY;BYDAY=TU,SU;WKST=SU", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TU;WKST=SU", "FREQ=WEEKLY;INTERVAL=2;WKST=SU"] {
        let file = read(&format!("DTSTART:19970805T090000\nRRULE:{rule}"), 0);
        assert_eq!(file.events[0].recurrence.as_ref().unwrap().week_start, Weekday::Mon, "{rule}");
    }
}

#[test]
fn the_start_is_the_first_day_whatever_the_rule_names() {
    // 2027-01-05 is a Tuesday.
    let on = |rule: &str| read_days(&format!("DTSTART:20270105T090000\nRRULE:{rule}"), 0);
    assert_eq!(on("FREQ=WEEKLY;BYDAY=MO;COUNT=3"), ["2027-01-05", "2027-01-11", "2027-01-18"]);
    assert_eq!(on("FREQ=WEEKLY;BYDAY=MO;UNTIL=20270118T090000"), ["2027-01-05", "2027-01-11", "2027-01-18"]);
    assert_eq!(on("FREQ=DAILY;BYDAY=SA,SU;COUNT=3"), ["2027-01-05", "2027-01-09", "2027-01-10"]);
    assert_eq!(on("FREQ=MONTHLY;BYDAY=2TU;COUNT=3"), ["2027-01-05", "2027-01-12", "2027-02-09"]);
    assert_eq!(on("FREQ=WEEKLY;BYDAY=MO;COUNT=1"), ["2027-01-05"]);
    assert_eq!(on("FREQ=WEEKLY;BYDAY=MO,TU;COUNT=3"), ["2027-01-05", "2027-01-11", "2027-01-12"]);
    // Left out, it still counts.
    let without = read_days("DTSTART:20270105T090000\nRRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=3\nEXDATE:20270105T090000", 0);
    assert_eq!(without, ["2027-01-11", "2027-01-18"]);
}

/// A series made here begins on the first day its rule names, and is written as beginning there:
/// another program would have it on the start as well.
#[test]
fn a_series_made_here_is_written_from_the_first_day_it_has() {
    // From Tuesday, every other Monday, three times: the Monday of the next week but one is the first.
    let start = DateTime::new(d(2027, 1, 5), 9, 0, 0).unwrap();
    let rule = Recurrence { interval: 2, by_day: vec![Weekday::Mon], count: Some(3), ..Recurrence::every(Freq::Weekly) };
    let event = Event { uid: "own@example.org".into(), start, end: start.add_minutes(30), recurrence: Some(rule), ..Default::default() };
    let on = ["2027-01-18", "2027-02-01", "2027-02-15"];
    let berlin = Zone::named("Europe/Berlin").unwrap();
    for text in [write(&[&event], &[], &WriteOptions::default()), write_in(&[&event], &[], &WriteOptions::default(), Some(berlin))] {
        assert!(text.contains(":20270118T090000\r\n") && text.contains(":20270118T093000\r\n") && !text.contains("20270105"), "{text}");
        assert!(text.contains("RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO;COUNT=3\r\n"), "{text}");
        assert_eq!(days(&parse(&text, &|_| 60), 60), on);
    }
    assert_eq!(days(&IcsFile { events: vec![event], ..Default::default() }, 60), on);
}

/// When its first day can't be written as the start (the clocks skip its time that day), or would be
/// another day where the calendar is shown, the start stays, and is left out.
#[test]
fn a_series_whose_first_day_is_an_odd_one_is_written_with_the_same_occurrences() {
    let berlin = Zone::named("Europe/Berlin").unwrap();
    let written = |event: &Event, here: Zone| {
        let text = write_in(&[event], &[], &WriteOptions::default(), Some(here));
        let clock = |instant: Timestamp| here.offset_at(instant);
        let back = parse(&text, &clock);
        let at = |event: &Event| -> Vec<Timestamp> {
            let all = event.occurrences_in(d(2027, 1, 1), d(2027, 12, 31), &clock);
            all.into_iter().map(|o| here.instant(o.start)).collect()
        };
        assert_eq!(at(&back.events[0]), at(event), "{text}");
        at(event).into_iter().map(|instant| berlin.wall(instant).iso()).collect::<Vec<_>>()
    };
    let start = |day: Date, hour: u8| DateTime::new(day, hour, 30, 0).unwrap();
    // Sundays from Friday, March 26th 2027: at 02:30 on the 28th the clocks have moved on.
    let sundays = Recurrence { by_day: vec![Weekday::Sun], count: Some(3), ..Recurrence::every(Freq::Weekly) };
    for zone in ["", "Europe/Berlin"] {
        let begins = start(d(2027, 3, 26), 2);
        let event = Event {
            uid: "own@example.org".into(),
            start: begins,
            end: begins.add_minutes(60),
            start_zone: zone.into(),
            recurrence: Some(sundays.clone()),
            ..Default::default()
        };
        assert_eq!(written(&event, berlin), ["2027-03-28T03:30:00", "2027-04-04T02:30:00", "2027-04-11T02:30:00"], "{zone}");
    }
    // Mondays at 01:30 in Berlin, but for April 5th, in a calendar shown in UTC: the first is
    // on Sunday there, by summer time.
    let begins = start(d(2027, 3, 26), 0);
    let mondays = Recurrence { by_day: vec![Weekday::Mon], count: Some(4), ..Recurrence::every(Freq::Weekly) };
    let event = Event {
        uid: "own@example.org".into(),
        start: begins,
        end: begins.add_minutes(60),
        start_zone: "Europe/Berlin".into(),
        recurrence: Some(mondays),
        exceptions: vec![d(2027, 4, 5)],
        ..Default::default()
    };
    assert_eq!(written(&event, Zone::UTC), ["2027-03-29T01:30:00", "2027-04-12T01:30:00", "2027-04-19T01:30:00"]);
}

#[test]
fn spaces_in_a_rule_are_passed_over() {
    let file = read("DTSTART:20270104T090000\nRRULE:FREQ = WEEKLY;BYDAY=MO;COUNT = 3", 0);
    assert_eq!(days(&file, 0), ["2027-01-04", "2027-01-11", "2027-01-18"]);
}

#[test]
fn a_series_ends_at_the_moment_its_rule_gives() {
    let four = ["2027-01-04", "2027-01-05", "2027-01-06", "2027-01-07"];
    // At nine every day.
    let on = |until: &str, offset: i32| read_days(&format!("DTSTART:20270104T090000\nRRULE:FREQ=DAILY;UNTIL={until}"), offset);
    assert_eq!(on("20270107T090000", 0), four);
    assert_eq!(on("20270107T085959", 0), four[..3]);
    // Only a day: all of it.
    assert_eq!(on("20270107", 0), four);
    // In UTC, against a start by the clock here (an hour ahead).
    assert_eq!(on("20270107T080000Z", 60), four);
    assert_eq!(on("20270107T075959Z", 60), four[..3]);
    // Midnight in UTC is seven in the evening before in New York.
    let new_york = |start: &str| read_days(&format!("DTSTART;TZID=America/New_York:{start}\nRRULE:FREQ=DAILY;UNTIL=20270108T000000Z"), -300);
    assert_eq!(new_york("20270104T190000"), four);
    assert_eq!(new_york("20270104T193000"), four[..3]);
    // Whole days, their end given as a midnight: that day, also where the clock is behind UTC.
    for offset in [-300, 0, 60] {
        assert_eq!(read_days("DTSTART;VALUE=DATE:20270104\nRRULE:FREQ=DAILY;UNTIL=20270107T000000Z", offset), four, "{offset}");
    }
    // 02:30 comes twice on October 31st in Berlin, first at 00:30 UTC: that is the occurrence.
    let berlin = |until: &str| read_days(&format!("DTSTART;TZID=Europe/Berlin:20271029T023000\nRRULE:FREQ=DAILY;UNTIL={until}"), 0);
    let three = ["2027-10-29", "2027-10-30", "2027-10-31"];
    assert_eq!(berlin("20271031T010000Z"), three);
    assert_eq!(berlin("20271031T003000Z"), three);
    assert_eq!(berlin("20271031T002959Z"), three[..2]);
    // In Nuuk the clocks go from 23:00 to midnight on March 27th, so 23:30 is 00:30 or 01:30 in UTC, by
    // the clock of after or of before. Later than both is too late.
    let nuuk = |until: &str| {
        let zone = Zone::named("America/Nuuk").unwrap();
        let text = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20270320T233000\r\nRRULE:FREQ=WEEKLY;UNTIL={until}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        parse(&text, &|at| zone.offset_at(at)).events[0].recurrence.as_ref().and_then(|rule| rule.until).map(|day| day.iso())
    };
    for (until, last) in [("20270328T000000Z", "2027-03-26"), ("20270328T002959Z", "2027-03-26"), ("20270328T003000Z", "2027-03-27")] {
        assert_eq!(nuuk(until).as_deref(), Some(last), "{until}");
    }
    // One that ends before its first time of day is over is on the day it starts.
    assert_eq!(on("20270104T080000", 0), four[..1]);
}

/// A day that is changed or left out is taken out of its series, whichever days those are.
#[test]
fn changed_and_deleted_days_leave_no_other_beside_them() {
    let changed = |start: &str, rule: &str, id: &str, to: &str| {
        let more = format!(
            "DTSTART:{start}\nRRULE:{rule}\nEND:VEVENT\nBEGIN:VEVENT\nUID:rent@example.org\nSUMMARY:Rent, moved\nRECURRENCE-ID:{id}\nDTSTART:{to}"
        );
        days(&read(&more, 0), 0)
    };
    // The 31st of March left out, the one of May moved to June 1st.
    let rule = "FREQ=MONTHLY;COUNT=5\nEXDATE:20270331T090000";
    assert_eq!(changed("20270131T090000", rule, "20270531T090000", "20270601T090000"), ["2027-01-31", "2027-06-01", "2027-07-31", "2027-08-31"]);
    // Sunday the 17th moved to Monday, Sunday the 31st left out.
    let rule = "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU\nEXDATE:19970831T090000";
    assert_eq!(changed("19970805T090000", rule, "19970817T090000", "19970818T090000"), ["1997-08-05", "1997-08-18", "1997-08-19"]);
    // The start, which the rule doesn't name, moved to the day after.
    let rule = "FREQ=WEEKLY;BYDAY=MO;COUNT=3";
    assert_eq!(changed("20270105T090000", rule, "20270105T090000", "20270106T090000"), ["2027-01-06", "2027-01-11", "2027-01-18"]);
}

#[test]
fn a_rule_that_cannot_be_kept_puts_the_event_on_no_other_day() {
    for rule in [
        "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
        "FREQ=MONTHLY;BYDAY=2TU,3TU",
        "FREQ=MONTHLY;BYDAY=-2TU",
        "FREQ=MONTHLY;BYMONTHDAY=1,15",
        "FREQ=MONTHLY;BYMONTHDAY=15",
        "FREQ=MONTHLY;BYMONTHDAY=-1",
        "FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13",
        "FREQ=MONTHLY;INTERVAL=2;BYDAY=TU",
        "FREQ=MONTHLY;BYMONTH=1,2",
        "FREQ=YEARLY;BYMONTH=2,7",
        "FREQ=YEARLY;BYMONTH=3;BYDAY=1TU",
        "FREQ=YEARLY;BYDAY=20MO",
        "FREQ=YEARLY;BYMONTHDAY=6",
        "FREQ=YEARLY;BYYEARDAY=5,100",
        "FREQ=YEARLY;BYWEEKNO=20;BYDAY=MO",
        "FREQ=DAILY;BYMONTH=1",
        "FREQ=WEEKLY;BYDAY=TU,TH;BYSETPOS=1",
        "FREQ=DAILY;BYHOUR=9,15",
        "FREQ=DAILY;INTERVAL=1001",
        "FREQ=HOURLY",
    ] {
        let file = read(&format!("DTSTART:20270105T090000\nRRULE:{rule}"), 0);
        assert_eq!(days(&file, 0), ["2027-01-05"], "{rule}");
        assert!(file.notes.len() == 1 && file.notes[0].contains("\"Rent\""), "{rule}: {:?}", file.notes);
        assert!(file.events[0].first_only, "{rule}");
    }
    // A month has one last day, and no second one; February one 29th.
    for (start, rule) in [("20270131", "FREQ=MONTHLY;BYMONTHDAY=-1;BYSETPOS=2"), ("20280229", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1;BYSETPOS=2")] {
        let file = read(&format!("DTSTART:{start}T090000\nRRULE:{rule}"), 0);
        assert!(file.events[0].first_only && file.notes.len() == 1 && days(&file, 0).len() == 1, "{rule}: {:?}", days(&file, 0));
    }
    // What only says again what the start says is kept, and nothing is said of it.
    for rule in [
        "FREQ=MONTHLY;BYMONTHDAY=5",
        "FREQ=MONTHLY;BYMONTH=1,2,3,4,5,6,7,8,9,10,11,12",
        "FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=5",
        "FREQ=YEARLY;BYDAY=1TU",
        "FREQ=YEARLY;BYMONTH=1;BYDAY=TU;BYSETPOS=1",
        "FREQ=WEEKLY;BYDAY=TU;BYSETPOS=1;BYHOUR=9;BYMINUTE=0;BYSECOND=0",
    ] {
        let file = read(&format!("DTSTART:20270105T090000\nRRULE:{rule}"), 0);
        assert!(file.events[0].recurrence.is_some() && file.notes.is_empty() && !file.events[0].first_only, "{rule}: {:?}", file.notes);
    }
}

/// Of several days that a rule names, those of the one the series starts on are kept, and it is told
/// that they aren't all.
#[test]
fn a_rule_that_can_be_kept_in_part_has_the_days_that_are_surely_its_own() {
    let part = |start: &str, rule: &str| {
        let file = read(&format!("DTSTART:{start}T090000\nRRULE:{rule}"), 0);
        assert!(file.events[0].recurrence.as_ref().is_some_and(|rule| rule.partly) && !file.events[0].first_only, "{rule}");
        assert_eq!(file.notes, ["\"Rent\" repeats in a way that can't be kept: it is only on some of its days."], "{rule}");
        let mut on = days(&file, 0);
        on.truncate(4);
        on
    };
    let first = ["2027-01-01", "2027-02-01", "2027-03-01", "2027-04-01"];
    assert_eq!(part("20270101", "FREQ=MONTHLY;BYMONTHDAY=1,15"), first);
    assert_eq!(part("20270115", "FREQ=MONTHLY;BYMONTHDAY=1,15"), ["2027-01-15", "2027-02-15", "2027-03-15", "2027-04-15"]);
    assert_eq!(part("20270115", "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=15,-1"), ["2027-01-15", "2027-03-15", "2027-05-15", "2027-07-15"]);
    assert_eq!(part("20270131", "FREQ=MONTHLY;BYMONTHDAY=15,-1"), ["2027-01-31", "2027-02-28", "2027-03-31", "2027-04-30"]);
    assert_eq!(part("20270131", "FREQ=MONTHLY;BYMONTHDAY=15,31"), ["2027-01-31", "2027-03-31", "2027-05-31", "2027-07-31"]);
    // The first Monday of January 2027 is the 4th, and the third the 18th.
    let mondays = ["2027-01-04", "2027-02-01", "2027-03-01", "2027-04-05"];
    assert_eq!(part("20270104", "FREQ=MONTHLY;BYDAY=1MO,3MO"), mondays);
    assert_eq!(part("20270104", "FREQ=MONTHLY;BYDAY=MO;BYSETPOS=1,3"), mondays);
    assert_eq!(part("20270118", "FREQ=MONTHLY;BYDAY=1MO,3MO"), ["2027-01-18", "2027-02-15", "2027-03-15", "2027-04-19"]);
    assert_eq!(part("20270105", "FREQ=YEARLY;BYMONTH=1,7"), ["2027-01-05", "2028-01-05", "2029-01-05", "2030-01-05"]);
    assert_eq!(part("20270104", "FREQ=YEARLY;BYMONTH=1,7;BYDAY=1MO"), ["2027-01-04", "2028-01-03", "2029-01-01", "2030-01-07"]);
    // It ends when the rule says.
    assert_eq!(part("20270101", "FREQ=MONTHLY;BYMONTHDAY=1,15;UNTIL=20270315T090000"), first[..3]);
    // The 1st and the 15th, five times: the last is the 1st of March, and of six the 15th of it.
    assert_eq!(part("20270101", "FREQ=MONTHLY;BYMONTHDAY=1,15;COUNT=5"), first[..3]);
    assert_eq!(part("20270101", "FREQ=MONTHLY;BYMONTHDAY=1,15;COUNT=6"), first[..3]);
    assert_eq!(part("20270101", "FREQ=MONTHLY;BYMONTHDAY=1,15;COUNT=7"), first);
    assert_eq!(part("20270104", "FREQ=MONTHLY;BYDAY=1MO,3MO;COUNT=4"), mondays[..2]);
    // January 5th, July 5th, January 5th.
    assert_eq!(part("20270105", "FREQ=YEARLY;BYMONTH=1,7;COUNT=3"), ["2027-01-05", "2028-01-05"]);
    // Too many to count: the first day alone.
    let file = read("DTSTART:20270101T090000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=1,15;COUNT=5000", 0);
    assert_eq!((days(&file, 0), file.events[0].first_only), (vec!["2027-01-01".to_string()], true));
}

/// The parts of a rule, as the property below puts them together.
#[derive(Clone, Debug)]
struct Parts {
    freq: &'static str,
    interval: i64,
    count: usize,
    days: Vec<(Option<i64>, Weekday)>,
    months: Vec<u8>,
    month_days: Vec<i64>,
    positions: Vec<i64>,
    week_start: Weekday,
}

impl Parts {
    fn text(&self) -> String {
        let mut out = format!("FREQ={};INTERVAL={};COUNT={};WKST={}", self.freq, self.interval, self.count, self.week_start.ical());
        let mut list = |name: &str, values: Vec<String>| {
            if !values.is_empty() {
                out.push_str(&format!(";{name}={}", values.join(",")));
            }
        };
        list("BYDAY", self.days.iter().map(|(n, day)| format!("{}{}", n.map(|n| n.to_string()).unwrap_or_default(), day.ical())).collect());
        list("BYMONTH", self.months.iter().map(u8::to_string).collect());
        list("BYMONTHDAY", self.month_days.iter().map(i64::to_string).collect());
        list("BYSETPOS", self.positions.iter().map(i64::to_string).collect());
        out
    }

    /// The days of the series, found the long way: every day of each period, asked of the rule.
    fn days(&self, start: Date) -> Vec<Date> {
        let mut out = vec![start];
        for p in 0..200 {
            let n = p * self.interval;
            let months = i32::try_from(n).unwrap();
            let (from, to) = match self.freq {
                "DAILY" => (start.add_days(n), start.add_days(n)),
                "WEEKLY" => (start.start_of_week(self.week_start).add_days(7 * n), start.start_of_week(self.week_start).add_days(7 * n + 6)),
                "MONTHLY" => (start.start_of_month().add_months(months), start.start_of_month().add_months(months).end_of_month()),
                _ => (d(start.year + months, 1, 1), d(start.year + months, 12, 31)),
            };
            let set: Vec<Date> = (0..=from.days_until(to)).map(|k| from.add_days(k)).filter(|day| self.picks(*day, start)).collect();
            let last = i64::try_from(set.len()).unwrap();
            let placed = |k: i64| self.positions.is_empty() || self.positions.contains(&(k + 1)) || self.positions.contains(&(k - last));
            out.extend((0i64..).zip(&set).filter(|(k, day)| placed(*k) && **day > start).map(|(_, day)| *day));
            if out.len() >= self.count {
                break;
            }
        }
        out.truncate(self.count);
        out
    }

    fn picks(&self, day: Date, start: Date) -> bool {
        let (number, length) = (i64::from(day.day), i64::from(day.end_of_month().day));
        let (year, whole) = (d(day.year, 1, 1).days_until(day), d(day.year, 1, 1).days_until(d(day.year, 12, 31)));
        let of_year = self.freq == "YEARLY" && self.months.is_empty();
        let (before, after) = if of_year { (year, whole - year) } else { (number - 1, length - number) };
        let on_weekday = self
            .days
            .iter()
            .any(|(n, weekday)| *weekday == day.weekday() && n.is_none_or(|n| if n > 0 { before / 7 + 1 == n } else { after / 7 + 1 == -n }));
        let on_day = self.month_days.contains(&number) || self.month_days.contains(&(number - length - 1));
        let free = self.days.is_empty() && self.month_days.is_empty();
        (self.months.is_empty() || self.months.contains(&day.month))
            && (self.days.is_empty() || on_weekday)
            && (self.month_days.is_empty() || on_day)
            && match self.freq {
                "WEEKLY" => !self.days.is_empty() || day.weekday() == start.weekday(),
                "MONTHLY" => !free || day.day == start.day,
                "YEARLY" => !free || (day.day == start.day && (!self.months.is_empty() || day.month == start.month)),
                _ => true,
            }
    }
}

fn parts() -> impl Strategy<Value = Parts> {
    let freq = proptest::sample::select(vec!["DAILY", "WEEKLY", "MONTHLY", "YEARLY"]);
    let weekdays = proptest::sample::subsequence(Weekday::ALL.to_vec(), 0..=3);
    let ordinals = proptest::option::weighted(0.6, proptest::sample::select(vec![1i64, 2, 3, 4, 5, -1, -2]));
    let few = |values: Vec<i64>| prop_oneof![4 => Just(Vec::new()), 2 => proptest::sample::subsequence(values.clone(), 1), 1 => proptest::sample::subsequence(values, 2..=3)];
    let month_days = prop_oneof![5 => few(vec![1, 15, 28, 29, 30, 31, -1, -2]), 1 => Just(vec![28, 29, 30]), 1 => Just(vec![28, 29])];
    let week_start = proptest::sample::select(Weekday::ALL.to_vec());
    (freq, 1i64..4, 1usize..12, weekdays, ordinals, few(vec![1, 2, 3, 12]), month_days, few(vec![1, 2, -1]), week_start).prop_map(
        |(freq, interval, count, days, ordinal, months, month_days, positions, week_start)| {
            let ordinal = ordinal.filter(|_| matches!(freq, "MONTHLY" | "YEARLY"));
            let days = days.into_iter().map(|day| (ordinal, day)).collect();
            let months = months.into_iter().map(|m| u8::try_from(m).unwrap()).collect();
            Parts { freq, interval, count, days, months, month_days, positions, week_start }
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]
    /// Whatever a rule says, the event is on the days it says, or on some of them (the first at
    /// least), and that is told; and written again it is on the same.
    #[test]
    fn an_event_is_on_the_days_of_its_rule_or_says_that_it_is_not(
        parts in parts(), month in prop_oneof![2 => Just(1u8), 2 => Just(2u8), 1 => 1u8..=12], day in prop_oneof![1 => 1u8..=31, 2 => 27u8..=31], year in 2023i32..2029,
    ) {
        let first = d(year, month, 1);
        let start = Date { day: day.min(first.end_of_month().day), ..first };
        let lines = format!("DTSTART:{}T090000\nRRULE:{}", start.iso().replace('-', ""), parts.text());
        let file = read(&lines, 0);
        let event = &file.events[0];
        // (A rule for a day that hardly any year has goes on past that, and past what `days` looks at.)
        let end = d(2200, 1, 1);
        let all = |event: &Event| -> Vec<Date> {
            event.occurrences(d(2000, 1, 1), end).into_iter().map(|o| o.start.date).collect()
        };
        let partly = event.recurrence.as_ref().is_some_and(|rule| rule.partly);
        prop_assert_eq!(file.notes.is_empty(), event.recurrence.is_some() && !partly);
        prop_assert_eq!(event.first_only, event.recurrence.is_none());
        let mut want = if event.recurrence.is_some() { parts.days(start) } else { vec![start] };
        want.retain(|day| *day < end);
        if partly {
            let here = all(event);
            prop_assert_eq!(here.first(), Some(&start), "{}", lines);
            want.retain(|day| here.contains(day));
        }
        prop_assert_eq!(all(event), want, "{}", lines);
        let zone = Zone::named("Europe/Berlin").unwrap();
        let text = write_in(&[event], &[], &WriteOptions::default(), Some(zone));
        let back = parse(&text, &|instant: Timestamp| zone.offset_at(instant));
        prop_assert_eq!(all(&back.events[0]), all(event), "{}", text);
        // (What is written is a rule of its own, all of whose days are kept.)
        let written = event.recurrence.clone().map(|rule| Recurrence { partly: false, ..rule });
        prop_assert_eq!(&back.events[0].recurrence, &written, "{}", text);
    }
}

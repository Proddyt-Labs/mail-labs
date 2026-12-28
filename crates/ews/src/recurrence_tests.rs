// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A series' rule on its way to an Exchange server and back (#2415): every rule the event form
//! makes comes back as the same days; one the schema can't say as it is is refused, never sent as
//! another series; and one read that the model can't keep whole is not kept as a rule at all.

use mailcraft_model::{Freq, Recurrence};
use mailcraft_time::{Date, Weekday};

use super::*;
use crate::reply::Reply;
use crate::soap::{MESSAGES, SOAP};

/// The rule a series with `recurrence` (a `t:Recurrence` element) as its rule is read with.
fn read_back(recurrence: &str) -> Option<Recurrence> {
    let body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"{SOAP}\" xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><s:Body><m:FindItemResponse>\
         <m:ResponseMessages><m:FindItemResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode>\
         <m:RootFolder IncludesLastItemInRange=\"true\" TotalItemsInView=\"1\"><t:Items>\
         <t:CalendarItem><t:ItemId Id=\"s-1\" ChangeKey=\"k\"/><t:Start>2026-10-12T13:00:00Z</t:Start><t:End>2026-10-12T14:00:00Z</t:End>\
         <t:CalendarItemType>RecurringMaster</t:CalendarItemType>{recurrence}</t:CalendarItem>\
         </t:Items></m:RootFolder></m:FindItemResponseMessage></m:ResponseMessages></m:FindItemResponse></s:Body></s:Envelope>"
    );
    let reply = Reply::parse(body.as_bytes()).unwrap();
    let page = FindItems::new("folder", 0, 10).answer(&reply).unwrap();
    page.items.into_iter().next().unwrap().recurrence
}

/// A rule's pattern, counted from `first` with no end.
fn pattern(pattern: &str, first: &str) -> Option<Recurrence> {
    read_back(&format!("<t:Recurrence>{pattern}<t:NoEndRecurrence><t:StartDate>{first}</t:StartDate></t:NoEndRecurrence></t:Recurrence>"))
}

fn rule(freq: Freq, interval: u32, by_day: &[Weekday], nth: Option<i8>) -> Recurrence {
    Recurrence { freq, interval, by_day: by_day.to_vec(), nth, ..Recurrence::default() }
}

const WEEKDAYS: [Weekday; 5] = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri];

/// The rules the event form makes, each with the day it starts on (the form counts a weekday of
/// the month from that day, and a weekly rule names at least the start's own day).
fn form_rules() -> Vec<(Recurrence, Date)> {
    let monday = Date { year: 2026, month: 10, day: 12 };
    let last_friday = Date { year: 2026, month: 10, day: 30 };
    let third_tuesday = Date { year: 2026, month: 10, day: 20 };
    let thirty_first = Date { year: 2026, month: 10, day: 31 };
    let mut rules = vec![
        (rule(Freq::Daily, 1, &[], None), monday),
        (rule(Freq::Daily, 3, &[], None), monday),
        (rule(Freq::Daily, 1, &WEEKDAYS, None), monday),
        (rule(Freq::Daily, 1, &[Weekday::Mon, Weekday::Thu], None), monday),
        (rule(Freq::Weekly, 1, &[Weekday::Mon], None), monday),
        (rule(Freq::Weekly, 1, &[Weekday::Mon, Weekday::Wed, Weekday::Fri], None), monday),
        (rule(Freq::Weekly, 2, &[Weekday::Mon, Weekday::Thu], None), monday),
        (rule(Freq::Weekly, 1, &[Weekday::Mon, Weekday::Sun], None), monday),
        (rule(Freq::Weekly, 2, &[Weekday::Sun], None), Date { year: 2026, month: 10, day: 18 }),
        (rule(Freq::Monthly, 1, &[], None), monday),
        (rule(Freq::Monthly, 2, &[], None), thirty_first),
        (rule(Freq::Monthly, 1, &[Weekday::Mon], Some(2)), monday),
        (rule(Freq::Monthly, 3, &[Weekday::Tue], Some(3)), third_tuesday),
        (rule(Freq::Monthly, 1, &[Weekday::Fri], Some(-1)), last_friday),
        (rule(Freq::Monthly, 1, &[Weekday::Fri], Some(4)), Date { year: 2026, month: 10, day: 23 }),
        (rule(Freq::Monthly, 1, &[Weekday::Thu], Some(1)), Date { year: 2026, month: 10, day: 1 }),
        (rule(Freq::Yearly, 1, &[], None), monday),
        (rule(Freq::Yearly, 1, &[Weekday::Fri], Some(-1)), last_friday),
        (rule(Freq::Yearly, 1, &[Weekday::Tue], Some(3)), third_tuesday),
    ];
    // Each of them with each way of ending.
    for (rule, first) in rules.clone() {
        rules.push((Recurrence { count: Some(10), ..rule.clone() }, first));
        rules.push((Recurrence { count: Some(999), ..rule.clone() }, first));
        rules.push((Recurrence { until: Some(Date { year: 2028, month: 3, day: 1 }), ..rule }, first));
    }
    rules
}

/// The days a rule falls on in the four years from `first`.
fn days(rule: &Recurrence, first: Date) -> Vec<Date> {
    rule.dates(first, first, first.add_days(4 * 366), &[])
}

#[test]
fn every_rule_the_form_makes_comes_back_as_the_same_days() {
    for (rule, first) in form_rules() {
        let written = recurrence_element(&rule, Some(first)).unwrap_or_else(|| panic!("{rule:?} is refused")).write();
        let read = read_back(&written).unwrap_or_else(|| panic!("{rule:?} read back as no rule: {written}"));
        assert_eq!(days(&read, first), days(&rule, first), "{rule:?}: {written}");
        // "Every weekday" goes as a week with those days in it, and comes back so; the rest
        // come back as they went.
        if rule.freq == Freq::Daily && !rule.by_day.is_empty() {
            assert_eq!((read.freq, read.interval, &read.by_day), (Freq::Weekly, 1, &rule.by_day), "{written}");
        } else {
            let mut expected = rule.clone();
            if expected.freq == Freq::Weekly && expected.by_day.is_empty() {
                expected.by_day = vec![first.weekday()];
            }
            assert_eq!(read, expected, "{written}");
        }
        // And what is read is written again as it was.
        assert_eq!(recurrence_element(&read, Some(first)).unwrap().write(), written, "{rule:?}");
    }
}

#[test]
fn every_weekday_goes_as_a_week_with_those_days_never_as_every_day() {
    let monday = Date { year: 2026, month: 10, day: 12 };
    let written = recurrence_element(&rule(Freq::Daily, 1, &WEEKDAYS, None), Some(monday)).unwrap().write();
    assert!(!written.contains("DailyRecurrence"), "{written}");
    assert!(
        written.contains("<t:WeeklyRecurrence><t:Interval>1</t:Interval><t:DaysOfWeek>Monday Tuesday Wednesday Thursday Friday</t:DaysOfWeek>"),
        "{written}"
    );
}

#[test]
fn a_rule_the_schema_cant_say_as_it_is_is_refused() {
    let monday = Date { year: 2026, month: 10, day: 12 };
    let refused = [
        // Every other day, on weekdays only.
        rule(Freq::Daily, 2, &WEEKDAYS, None),
        // The fifth Monday (the schema's index has no fifth).
        rule(Freq::Monthly, 1, &[Weekday::Mon], Some(5)),
        rule(Freq::Yearly, 1, &[Weekday::Mon], Some(5)),
        // Every other year (the yearly patterns have no interval).
        rule(Freq::Yearly, 2, &[], None),
        rule(Freq::Yearly, 3, &[Weekday::Mon], Some(2)),
        // The second Monday and the second Wednesday (a relative pattern counts one weekday).
        rule(Freq::Monthly, 1, &[Weekday::Mon, Weekday::Wed], Some(2)),
        // Every other week on Sunday and Monday: weeks are counted from Monday here.
        rule(Freq::Weekly, 2, &[Weekday::Sun, Weekday::Mon], None),
        // More days between than a server is told.
        rule(Freq::Daily, 1_000, &[], None),
        // More occurrences than a server is told, or none.
        Recurrence { count: Some(1_000), ..rule(Freq::Daily, 1, &[], None) },
        Recurrence { count: Some(0), ..rule(Freq::Daily, 1, &[], None) },
        // Both a count and a last day (a range ends one way).
        Recurrence { count: Some(10), until: Some(Date { year: 2026, month: 10, day: 14 }), ..rule(Freq::Daily, 1, &[], None) },
        // Every other week on Sunday, from a Monday: a week from Sunday has that Sunday in the
        // first week, one from Monday not.
        rule(Freq::Weekly, 2, &[Weekday::Sun], None),
    ];
    let counted_otherwise = [
        // Every other week on Monday and Sunday, in weeks from Sunday: what comes back is read as
        // weeks from Monday.
        Recurrence { week_start: Weekday::Sun, ..rule(Freq::Weekly, 2, &[Weekday::Sun, Weekday::Mon], None) },
        // From a Monday, which counts, every Tuesday: the server leaves the Monday out.
        Recurrence { start_counts: true, ..rule(Freq::Weekly, 1, &[Weekday::Tue], None) },
    ];
    for rule in refused.into_iter().chain(counted_otherwise) {
        assert!(recurrence_element(&rule, Some(monday)).is_none(), "{rule:?}");
        assert!(!repeat_kept(&rule, Some(monday)), "{rule:?}");
        let event = RemoteEvent { recurrence: Some(rule.clone()), series_day: Some(monday), ..RemoteEvent::default() };
        assert!(calendar_item(&event, "", None).is_none(), "{rule:?}");
        let fields = mailcraft_model::remote::EventFields {
            repeat: Some(mailcraft_model::remote::EventRepeat { rule: Some(rule.clone()), first: monday }),
            ..Default::default()
        };
        assert!(update_event(&fields, "e-1", "k-1", false, "").is_none(), "{rule:?}");
    }
}

/// A server has the 31st on the last day of a short month, as a series made here does. One that
/// passes over those months, as a calendar document may, isn't sent as that.
#[test]
fn a_series_that_passes_over_short_months_is_refused() {
    let day = |year: i32, month: u8, day: u8| Date { year, month, day };
    for (freq, first) in [(Freq::Monthly, day(2027, 1, 31)), (Freq::Monthly, day(2027, 1, 29)), (Freq::Yearly, day(2024, 2, 29))] {
        let own = rule(freq, 1, &[], None);
        assert!(recurrence_element(&own, Some(first)).is_some(), "{first:?}");
        let over = Recurrence { skip_short_months: true, ..own };
        assert!(recurrence_element(&over, Some(first)).is_none() && !repeat_kept(&over, Some(first)), "{first:?}");
        // On a day that every month has, there is nothing to pass over.
        assert!(recurrence_element(&over, Some(day(2027, 1, 28))).is_some());
    }
}

#[test]
fn a_relative_rule_on_a_kind_of_day_is_not_kept_as_one_weekday() {
    // "The last weekday of the month", "the first weekend day", "the second day": the model has
    // no way of saying them, and they are not read as the last Monday.
    for kind in ["Weekday", "WeekendDay", "Day", "Monday Tuesday", "Funday", ""] {
        let monthly = format!(
            "<t:RelativeMonthlyRecurrence><t:Interval>1</t:Interval><t:DaysOfWeek>{kind}</t:DaysOfWeek><t:DayOfWeekIndex>Last</t:DayOfWeekIndex></t:RelativeMonthlyRecurrence>"
        );
        assert_eq!(pattern(&monthly, "2026-10-12"), None, "{kind}");
        let yearly = format!(
            "<t:RelativeYearlyRecurrence><t:DaysOfWeek>{kind}</t:DaysOfWeek><t:DayOfWeekIndex>First</t:DayOfWeekIndex><t:Month>October</t:Month></t:RelativeYearlyRecurrence>"
        );
        assert_eq!(pattern(&yearly, "2026-10-12"), None, "{kind}");
    }
}

#[test]
fn a_weekly_rule_on_a_kind_of_day_is_read_as_those_days() {
    let weekly = |days: &str| {
        pattern(&format!("<t:WeeklyRecurrence><t:Interval>1</t:Interval><t:DaysOfWeek>{days}</t:DaysOfWeek></t:WeeklyRecurrence>"), "2026-10-12")
    };
    assert_eq!(weekly("Weekday").map(|rule| rule.by_day), Some(WEEKDAYS.to_vec()));
    assert_eq!(weekly("WeekendDay").map(|rule| rule.by_day), Some(vec![Weekday::Sat, Weekday::Sun]));
    assert_eq!(weekly("Day").map(|rule| rule.by_day.len()), Some(7));
    // A day it doesn't know, or none: not a rule it can keep.
    assert_eq!(weekly("Monday Funday"), None);
    // A list longer than any way of naming days is not cut short and read as fewer days.
    assert_eq!(weekly(&format!("{}Tuesday", "Monday ".repeat(16))), None);
    assert_eq!(weekly(""), None);
}

#[test]
fn a_rule_that_says_another_day_than_its_first_is_not_kept() {
    // The model counts from the rule's first day: a 15th of the month counted from the 12th
    // would be written back as the 12th.
    let monthly = "<t:AbsoluteMonthlyRecurrence><t:Interval>1</t:Interval><t:DayOfMonth>15</t:DayOfMonth></t:AbsoluteMonthlyRecurrence>";
    assert_eq!(pattern(monthly, "2026-10-12"), None);
    assert!(pattern(monthly, "2026-10-15").is_some());
    let yearly = "<t:AbsoluteYearlyRecurrence><t:DayOfMonth>12</t:DayOfMonth><t:Month>November</t:Month></t:AbsoluteYearlyRecurrence>";
    assert_eq!(pattern(yearly, "2026-10-12"), None);
    let relative = "<t:RelativeYearlyRecurrence><t:DaysOfWeek>Monday</t:DaysOfWeek><t:DayOfWeekIndex>Second</t:DayOfWeekIndex><t:Month>March</t:Month></t:RelativeYearlyRecurrence>";
    assert_eq!(pattern(relative, "2026-10-12"), None);
}

#[test]
fn a_rule_whose_weeks_start_on_sunday_is_kept_only_when_that_changes_nothing() {
    let weekly = |interval: u32, days: &str, first_day: &str| {
        pattern(
            &format!(
                "<t:WeeklyRecurrence><t:Interval>{interval}</t:Interval><t:DaysOfWeek>{days}</t:DaysOfWeek><t:FirstDayOfWeek>{first_day}</t:FirstDayOfWeek></t:WeeklyRecurrence>"
            ),
            "2026-10-12",
        )
    };
    assert_eq!(weekly(2, "Sunday Monday", "Sunday"), None);
    assert!(weekly(2, "Sunday Monday", "Monday").is_some());
    assert!(weekly(1, "Sunday Monday", "Sunday").is_some());
    assert!(weekly(2, "Monday Tuesday", "Sunday").is_some());
    // Weeks from Tuesday split Monday and Tuesday apart, as weeks from Monday don't.
    assert_eq!(weekly(2, "Monday Tuesday", "Tuesday"), None);
    assert!(weekly(2, "Tuesday Wednesday", "Tuesday").is_none(), "the first day, a Monday, is before Tuesday");
    assert_eq!(weekly(2, "Monday", "Funday"), None);
    // Not said: not known to be Monday.
    let unsaid = "<t:WeeklyRecurrence><t:Interval>2</t:Interval><t:DaysOfWeek>Sunday Monday</t:DaysOfWeek></t:WeeklyRecurrence>";
    assert_eq!(pattern(unsaid, "2026-10-12"), None);
}

#[test]
fn an_unreadable_end_or_interval_is_not_read_as_another_series() {
    let daily = "<t:DailyRecurrence><t:Interval>1</t:Interval></t:DailyRecurrence>";
    // An end that can't be read is not "no end".
    let until = format!(
        "<t:Recurrence>{daily}<t:EndDateRecurrence><t:StartDate>2026-10-12</t:StartDate><t:EndDate>soon</t:EndDate></t:EndDateRecurrence></t:Recurrence>"
    );
    assert_eq!(read_back(&until), None);
    let count = format!(
        "<t:Recurrence>{daily}<t:NumberedRecurrence><t:StartDate>2026-10-12</t:StartDate><t:NumberOfOccurrences>0</t:NumberOfOccurrences></t:NumberedRecurrence></t:Recurrence>"
    );
    assert_eq!(read_back(&count), None);
    // Nor an interval out of reach every day.
    assert_eq!(pattern("<t:DailyRecurrence><t:Interval>0</t:Interval></t:DailyRecurrence>", "2026-10-12"), None);
    assert_eq!(pattern("<t:DailyRecurrence><t:Interval>many</t:Interval></t:DailyRecurrence>", "2026-10-12"), None);
}

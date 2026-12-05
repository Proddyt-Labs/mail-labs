// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the calendar operations read and write: the shapes of `FindItem`, `FindFolder` and a
//! calendar item, held to what the model keeps.

use mailcraft_model::remote::{EventFields, RemoteEventKind};

use super::*;
use crate::reply::Reply;
use crate::soap::{MESSAGES, SOAP, TYPES};

fn answer(operation: &str, message: &str) -> Reply {
    let body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"{SOAP}\" xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><s:Body><m:{operation}Response>\
         <m:ResponseMessages><m:{operation}ResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode>{message}\
         </m:{operation}ResponseMessage></m:ResponseMessages></m:{operation}Response></s:Body></s:Envelope>"
    );
    Reply::parse(body.as_bytes()).unwrap()
}

fn find_items(items: &str) -> ItemsPage {
    let reply = answer(
        "FindItem",
        &format!("<m:RootFolder IncludesLastItemInRange=\"true\" TotalItemsInView=\"1\"><t:Items>{items}</t:Items></m:RootFolder>"),
    );
    FindItems::new("folder", 0, 100).answer(&reply).unwrap()
}

#[test]
fn a_calendar_item_is_read_as_an_event() {
    let page = find_items(
        "<t:CalendarItem><t:ItemId Id=\"event-1\" ChangeKey=\"key-1\"/><t:Subject>Budget review</t:Subject>\
         <t:Body BodyType=\"Text\">Numbers</t:Body><t:Start>2026-10-12T13:00:00Z</t:Start><t:End>2026-10-12T14:00:00Z</t:End>\
         <t:IsAllDayEvent>false</t:IsAllDayEvent><t:Location>Room 1</t:Location><t:LegacyFreeBusyStatus>Busy</t:LegacyFreeBusyStatus>\
         <t:IsResponseRequested>true</t:IsResponseRequested><t:AllowNewTimeProposal>true</t:AllowNewTimeProposal>\
         <t:CalendarItemType>Single</t:CalendarItemType><t:UID>uid-1</t:UID><t:Categories><t:String>Work</t:String></t:Categories>\
         <t:RequiredAttendees><t:Attendee><t:Mailbox><t:Name>Cy</t:Name><t:EmailAddress>cy@example.org</t:EmailAddress><t:RoutingType>SMTP</t:RoutingType></t:Mailbox><t:ResponseType>Accept</t:ResponseType></t:Attendee></t:RequiredAttendees>\
         </t:CalendarItem>",
    );
    assert!(page.last);
    let event = &page.items[0];
    assert_eq!(event.id, "event-1");
    assert_eq!(event.title, "Budget review");
    assert_eq!(event.start, mailcraft_time::iso_to_timestamp("2026-10-12T13:00:00Z", 0).unwrap());
    assert_eq!(event.end, mailcraft_time::iso_to_timestamp("2026-10-12T14:00:00Z", 0).unwrap());
    assert_eq!(event.organizer, None);
    assert_eq!(event.attendees.len(), 1);
    assert_eq!(event.attendees[0].address.email, "cy@example.org");
    assert_eq!(event.categories, ["Work"]);
    assert_eq!(event.kind, RemoteEventKind::Single);
}

#[test]
fn a_folder_listing_keeps_its_class_and_rights() {
    let reply = answer(
        "FindFolder",
        "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Folders><t:CalendarFolder><t:FolderId Id=\"cal-2\"/><t:DisplayName>Team</t:DisplayName>\
         <t:FolderClass>IPF.Appointment</t:FolderClass><t:EffectiveRights><t:Read>true</t:Read><t:Modify>false</t:Modify></t:EffectiveRights>\
         </t:CalendarFolder></t:Folders></m:RootFolder>",
    );
    let page = crate::folder::FindFolder::new(crate::folder::DistinguishedFolder::MessageRoot, true, 0, 100).answer(&reply).unwrap();
    assert!(page.last);
    assert_eq!(page.folders[0].display_name, "Team");
    assert_eq!(page.folders[0].class, "IPF.Appointment");
    assert_eq!(page.folders[0].rights, mailcraft_model::Rights::Read);
}

#[test]
fn an_empty_answer_has_no_items() {
    let page = find_items("");
    assert!(page.items.is_empty());
    assert!(page.last);
}

/// A whole-day event at midnight in its own zone is the evening before in UTC; the instant is
/// kept as it came and the day is read in that zone, not by UTC's date.
#[test]
fn an_all_day_event_keeps_the_instant_and_the_day_of_its_zone() {
    let page = find_items(
        "<t:CalendarItem><t:ItemId Id=\"event-2\" ChangeKey=\"key-2\"/><t:Subject>Holiday</t:Subject>\
         <t:Start>2026-11-22T23:00:00Z</t:Start><t:End>2026-11-23T23:00:00Z</t:End>\
         <t:IsAllDayEvent>true</t:IsAllDayEvent><t:CalendarItemType>Single</t:CalendarItemType><t:UID>uid-2</t:UID>\
         <t:StartTimeZone Id=\"W. Europe Standard Time\" Name=\"W. Europe Standard Time\"/></t:CalendarItem>",
    );
    let event = page.items.first().unwrap();
    assert!(event.all_day);
    assert_eq!(event.start_zone, "W. Europe Standard Time");
    assert_eq!((event.start, event.end), (1_795_388_400, 1_795_474_800), "the instants the server gave");
    let day = all_day_day("2026-11-22T23:00:00Z", "W. Europe Standard Time");
    assert_eq!(day.map(|day| (day.year, day.month, day.day)), Some((2026, 11, 23)), "midnight there, not UTC's date");
}

/// Only the people a server can name go in a meeting: an address in SMTP form, or a directory
/// name as `EX`. A blank field or a bare name is not sent (a server answers that the people
/// couldn't be resolved, as Grommunio does).
#[test]
fn only_the_people_a_server_can_name_are_written() {
    let people = vec![
        Attendee { address: Address::new("Ada", "ada@example.org"), optional: false, response: Response::None },
        Attendee { address: Address::new("No Address", ""), optional: false, response: Response::None },
        Attendee {
            address: Address::new("Directory", "/o=example/ou=Exchange Administrative Group/cn=Someone"),
            optional: true,
            response: Response::None,
        },
    ];
    let event = RemoteEvent { title: "Review".into(), start: 1_795_000_000, end: 1_795_001_800, attendees: people, ..Default::default() };
    let written = calendar_item(&event, "", None).write();
    assert!(written.contains("<t:EmailAddress>ada@example.org</t:EmailAddress>"), "the address: {written}");
    assert!(written.contains("<t:RoutingType>SMTP</t:RoutingType>"), "as SMTP: {written}");
    assert!(written.contains("<t:RoutingType>EX</t:RoutingType>"), "the directory name as EX: {written}");
    assert!(!written.contains("<t:EmailAddress></t:EmailAddress>"), "no blank invitee: {written}");
    assert!(!written.contains("No Address"), "nothing of one without an address: {written}");
}

/// The same for a change: only the people the server can name are set, and a list that has none
/// of them is cleared rather than written half.
#[test]
fn a_change_writes_only_the_people_a_server_can_name() {
    let fields = EventFields {
        attendees: Some(vec![
            Attendee { address: Address::new("Ada", "ada@example.org"), optional: false, response: Response::None },
            Attendee { address: Address::new("No Address", ""), optional: false, response: Response::None },
        ]),
        ..Default::default()
    };
    let written = update_event(&fields, "event-1", "key-1", false, "").unwrap().write();
    assert!(written.contains("calendar:RequiredAttendees"), "the list is set: {written}");
    assert!(written.contains("ada@example.org"), "the address: {written}");
    assert!(!written.contains("No Address"), "nothing of one without an address: {written}");
    let none = EventFields { attendees: Some(vec![people_without_an_address()]), ..Default::default() };
    let written = update_event(&none, "event-1", "key-1", false, "").unwrap().write();
    assert!(written.contains("calendar:RequiredAttendees") && written.contains("DeleteItemField"), "cleared, not half written: {written}");
}

fn people_without_an_address() -> Attendee {
    Attendee { address: Address::new("No Address", ""), optional: false, response: Response::None }
}

/// An appointment made here names this account as its sender (`PR_SENT_REPRESENTING_*`), so that
/// the server keeps an organizer: Grommunio keeps none for a plain appointment made over EWS,
/// and then its window says the participants can't be resolved.
#[test]
fn an_appointment_made_here_names_this_account_as_its_sender() {
    let event = RemoteEvent { title: "Review".into(), start: 1_795_000_000, end: 1_795_001_800, ..Default::default() };
    let written = calendar_item(&event, "", Some(&Address::new("", "ada@example.org"))).write();
    assert!(written.contains("PropertyTag=\"0x0042\""), "the name: {written}");
    assert!(written.contains("PropertyTag=\"0x0065\""), "the address: {written}");
    assert!(written.contains("PropertyTag=\"0x0064\""), "how it is named: {written}");
    assert!(written.contains("<t:Value>ada@example.org</t:Value>"), "the account: {written}");
    let plain = calendar_item(&event, "", None).write();
    assert!(!plain.contains("0x0042") && !plain.contains("0x0065"), "nothing of the sender when there is none: {plain}");
}

/// A plain appointment says it is not a meeting (`PidLidAppointmentStateFlags` = 0): a server
/// keeps no such value for one made over EWS, and an older Grommunio reads it with
/// `getItemProp`, fails with E-3127 when it is absent, and then leaves the item out of
/// `FindItem` (the event seems to vanish). A meeting leaves the value to the server.
#[test]
fn a_plain_appointment_says_it_is_not_a_meeting() {
    let plain = RemoteEvent { title: "Lunch".into(), start: 1_795_000_000, end: 1_795_001_800, ..Default::default() };
    let written = calendar_item(&plain, "", None).write();
    assert!(written.contains("PropertyId=\"33303\""), "the appointment state flags: {written}");
    assert!(written.contains("PropertySetId=\"00062002-0000-0000-C000-000000000046\""), "in the appointment's own set: {written}");
    // Before Start, where the item's own part of the schema puts extended properties.
    let flags = written.find("33303").unwrap_or(usize::MAX);
    let start = written.find("<t:Start>").unwrap_or(0);
    assert!(flags < start, "before the calendar's own fields: {written}");

    let meeting = RemoteEvent {
        title: "Review".into(),
        start: 1_795_000_000,
        end: 1_795_001_800,
        attendees: vec![Attendee { address: Address::new("Ada", "ada@example.org"), optional: false, response: Response::None }],
        ..Default::default()
    };
    let written = calendar_item(&meeting, "", None).write();
    assert!(!written.contains("33303"), "the server sets the flags of a meeting: {written}");
}

/// A series as a server has it, with `pattern` as its rule.
fn series(pattern: &str) -> RemoteEvent {
    let page = find_items(&format!(
        "<t:CalendarItem><t:ItemId Id=\"s-1\" ChangeKey=\"k\"/><t:Start>2026-10-12T13:00:00Z</t:Start><t:End>2026-10-12T14:00:00Z</t:End>\
         <t:CalendarItemType>RecurringMaster</t:CalendarItemType><t:Recurrence>{pattern}<t:NoEndRecurrence><t:StartDate>2026-10-12Z</t:StartDate>\
         </t:NoEndRecurrence></t:Recurrence></t:CalendarItem>"
    ));
    page.items.into_iter().next().unwrap()
}

#[test]
fn a_weekly_series_keeps_every_day_it_falls_on() {
    let event = series("<t:WeeklyRecurrence><t:Interval>1</t:Interval><t:DaysOfWeek>Monday Wednesday Friday</t:DaysOfWeek></t:WeeklyRecurrence>");
    let rule = event.recurrence.unwrap();
    assert_eq!((rule.freq, rule.by_day), (Freq::Weekly, vec![Weekday::Mon, Weekday::Wed, Weekday::Fri]));
}

#[test]
fn a_yearly_series_on_a_date_keeps_its_rule() {
    let event = series("<t:AbsoluteYearlyRecurrence><t:DayOfMonth>12</t:DayOfMonth><t:Month>October</t:Month></t:AbsoluteYearlyRecurrence>");
    assert_eq!(event.recurrence.map(|rule| rule.freq), Some(Freq::Yearly));
}

#[test]
fn a_new_event_s_parts_are_in_the_schema_s_order() {
    let event = RemoteEvent {
        title: "Plan".into(),
        private: true,
        description: "Notes".into(),
        categories: vec!["Work".into()],
        reminder_minutes: Some(15),
        token: "tok-1".into(),
        start: 1_800_000_000,
        end: 1_800_003_600,
        location: "Room 1".into(),
        recurrence: Some(Recurrence { freq: Freq::Weekly, interval: 1, ..Recurrence::default() }),
        series_day: Some(Date { year: 2027, month: 1, day: 15 }),
        ..RemoteEvent::default()
    };
    let written = calendar_item(&event, "Europe/London", None).write();
    let order = [
        "<t:Subject>",
        "<t:Sensitivity>",
        "<t:Body",
        "<t:Categories>",
        "<t:Importance>",
        "<t:ReminderIsSet>",
        "<t:ExtendedProperty>",
        "<t:Start>",
        "<t:End>",
        "<t:IsAllDayEvent>",
        "<t:LegacyFreeBusyStatus>",
        "<t:Location>",
        "<t:IsResponseRequested>",
        "<t:Recurrence>",
        "<t:StartTimeZone",
        "<t:AllowNewTimeProposal>",
    ];
    let at: Vec<usize> = order.iter().map(|tag| written.find(tag).unwrap_or_else(|| panic!("{tag} in {written}"))).collect();
    assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{written}");
    // A series counts from its own first day, a day as the schema has it.
    assert!(written.contains("<t:StartDate>2027-01-15</t:StartDate>") && written.contains("<t:DaysOfWeek>Friday</t:DaysOfWeek>"), "{written}");
}

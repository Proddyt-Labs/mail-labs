// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the calendar operations read and write: the shapes of `FindItem`, `FindFolder` and a
//! calendar item, held to what the model keeps.

use mailcraft_model::remote::{EventFields, EventTime, EventZones, RemoteEventKind};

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

/// Rights the server says, that grant nothing at all, are not taken for the right to change the
/// folder: it is shown, never changed (#2416). Rights it doesn't say are the owner's own.
#[test]
fn rights_that_grant_nothing_are_no_right_to_change() {
    let rights = |said: &str| {
        let reply = answer(
            "FindFolder",
            &format!(
                "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Folders><t:CalendarFolder><t:FolderId Id=\"cal-2\"/><t:DisplayName>Team</t:DisplayName>\
                 <t:FolderClass>IPF.Appointment</t:FolderClass>{said}</t:CalendarFolder></t:Folders></m:RootFolder>"
            ),
        );
        crate::folder::FindFolder::new(crate::folder::DistinguishedFolder::MessageRoot, true, 0, 100).answer(&reply).unwrap().folders[0].rights
    };
    let none = "<t:EffectiveRights><t:Read>false</t:Read><t:Modify>false</t:Modify><t:CreateContents>false</t:CreateContents><t:Delete>false</t:Delete></t:EffectiveRights>";
    assert_eq!(rights(none), mailcraft_model::Rights::Read);
    assert_eq!(rights("<t:EffectiveRights/>"), mailcraft_model::Rights::Read);
    assert_eq!(rights("<t:EffectiveRights><t:Modify>true</t:Modify></t:EffectiveRights>"), mailcraft_model::Rights::Edit);
    assert_eq!(rights(""), mailcraft_model::Rights::Edit);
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
    let written = calendar_item(&event, "", None).unwrap().write();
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
    let written = calendar_item(&event, "", Some(&Address::new("", "ada@example.org"))).unwrap().write();
    assert!(written.contains("PropertyTag=\"0x0042\""), "the name: {written}");
    assert!(written.contains("PropertyTag=\"0x0065\""), "the address: {written}");
    assert!(written.contains("PropertyTag=\"0x0064\""), "how it is named: {written}");
    assert!(written.contains("<t:Value>ada@example.org</t:Value>"), "the account: {written}");
    let plain = calendar_item(&event, "", None).unwrap().write();
    assert!(!plain.contains("0x0042") && !plain.contains("0x0065"), "nothing of the sender when there is none: {plain}");
}

/// A plain appointment says it is not a meeting (`PidLidAppointmentStateFlags` = 0): a server
/// keeps no such value for one made over EWS, and an older Grommunio reads it with
/// `getItemProp`, fails with E-3127 when it is absent, and then leaves the item out of
/// `FindItem` (the event seems to vanish). A meeting leaves the value to the server.
#[test]
fn a_plain_appointment_says_it_is_not_a_meeting() {
    let plain = RemoteEvent { title: "Lunch".into(), start: 1_795_000_000, end: 1_795_001_800, ..Default::default() };
    let written = calendar_item(&plain, "", None).unwrap().write();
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
    let written = calendar_item(&meeting, "", None).unwrap().write();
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
    let written = calendar_item(&event, "Europe/London", None).unwrap().write();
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

/// The zone written to a server is named as the server names it: an Exchange server refuses the
/// IANA name ("A time zone with the specified ID could not be found."), and a zone read from the
/// server (a Windows name) goes out unchanged. A zone Windows has no name for goes as it came.
#[test]
fn a_written_event_names_its_zone_as_the_server_does() {
    let event = RemoteEvent { title: "Stand".into(), start: 1_800_000_000, end: 1_800_003_600, ..RemoteEvent::default() };
    let written = calendar_item(&event, "Europe/Berlin", None).unwrap().write();
    assert!(
        written.contains(r#"<t:StartTimeZone Id="W. Europe Standard Time""#) && written.contains(r#"<t:EndTimeZone Id="W. Europe Standard Time""#),
        "{written}"
    );
    assert!(!written.contains("Europe/Berlin"), "{written}");
    let read_back = calendar_item(&event, "W. Europe Standard Time", None).unwrap().write();
    assert!(read_back.contains(r#"<t:StartTimeZone Id="W. Europe Standard Time""#), "{read_back}");
    let unknown = calendar_item(&event, "Mars/Olympus_Mons", None).unwrap().write();
    assert!(unknown.contains(r#"<t:StartTimeZone Id="Mars/Olympus_Mons""#), "{unknown}");
    let time = Some(EventTime { start: 1_800_000_000, end: 1_800_003_600, all_day: false });
    // A change names the zone the server has for the event when it knows one; else the clock
    // the send/receive runs by, said the server's way too.
    let fields = EventFields {
        time,
        zones: Some(EventZones { start: "W. Europe Standard Time".into(), end: "W. Europe Standard Time".into() }),
        ..EventFields::default()
    };
    let changed = update_event(&fields, "id-1", "key-1", false, "Europe/Berlin").unwrap().write();
    assert!(changed.contains(r#"<t:StartTimeZone Id="W. Europe Standard Time""#), "{changed}");
    let fields = EventFields { time, ..EventFields::default() };
    let changed = update_event(&fields, "id-1", "key-1", false, "Europe/Berlin").unwrap().write();
    assert!(changed.contains(r#"<t:StartTimeZone Id="W. Europe Standard Time""#) && !changed.contains("Europe/Berlin"), "{changed}");
}

/// A contacts listing gives ids and counts what it put in the page, whatever it was; the request
/// names the default contacts folder of a mailbox, or one by its id.
#[test]
fn a_contact_page_lists_ids_and_counts_what_came() {
    let reply = answer(
        "FindItem",
        "<m:RootFolder IncludesLastItemInRange=\"false\" TotalItemsInView=\"3\"><t:Items>\
         <t:Contact><t:ItemId Id=\"c-1\" ChangeKey=\"k-1\"/></t:Contact>\
         <t:Contact><t:ItemId Id=\"c-2\"/></t:Contact>\
         <t:CalendarItem><t:ItemId Id=\"odd-1\"/></t:CalendarItem>\
         </t:Items></m:RootFolder>",
    );
    let page = FindContacts::new("", 0, 512).in_mailbox("ada@example.org").answer(&reply).unwrap();
    assert_eq!(page.ids, vec![("c-1".to_string(), "k-1".to_string()), ("c-2".to_string(), String::new())]);
    assert_eq!(page.listed, 3, "the odd item is neither read nor read again, but it did take a place");
    assert_eq!(page.contacts, 2, "the calendar item is no contact, read or not");
    assert!(!page.last);
    // "0" is the other lexical form of false (xs:boolean): it must not end the paging early.
    let reply = answer(
        "FindItem",
        "<m:RootFolder IncludesLastItemInRange=\"0\"><t:Items><t:Contact><t:ItemId Id=\"c-1\"/></t:Contact></t:Items></m:RootFolder>",
    );
    let page = FindContacts::new("", 0, 512).answer(&reply).unwrap();
    assert!(!page.last, "a page that says \"0\" goes on");
    // A partial answer that doesn't say at all is not taken for the end either.
    let reply = answer("FindItem", "<m:RootFolder><t:Items><t:Contact><t:ItemId Id=\"c-1\"/></t:Contact></t:Items></m:RootFolder>");
    let page = FindContacts::new("", 0, 512).answer(&reply).unwrap();
    assert!(!page.last, "a page that says nothing goes on");
    let written = FindContacts::new("", 0, 512).in_mailbox("ada@example.org").element().write();
    assert!(written.contains("<t:BaseShape>IdOnly</t:BaseShape>"), "{written}");
    assert!(written.contains(r#"<t:DistinguishedFolderId Id="contacts">"#), "{written}");
    assert!(written.contains("<t:EmailAddress>ada@example.org</t:EmailAddress>"), "{written}");
    let written = FindContacts::new("folder-9", 0, 512).element().write();
    assert!(written.contains(r#"<t:FolderId Id="folder-9"/>"#) && !written.contains("DistinguishedFolderId"), "{written}");
}

/// A contact read whole: its dictionaries keep the labels their server keys stand for, and the
/// rest of what the model keeps comes with it.
#[test]
fn a_contact_is_read_with_the_labels_its_keys_stand_for() {
    let reply = answer(
        "GetItem",
        "<m:Items><t:Contact><t:ItemId Id=\"c-1\" ChangeKey=\"k-9\"/>\
         <t:DisplayName>Grace Hopper</t:DisplayName><t:GivenName>Grace</t:GivenName><t:MiddleName>Brewster</t:MiddleName>\
         <t:Surname>Hopper</t:Surname><t:Nickname>Amazing Grace</t:Nickname><t:CompanyName>Navy</t:CompanyName>\
         <t:JobTitle>Rear Admiral</t:JobTitle><t:Department>Computation</t:Department>\
         <t:EmailAddresses><t:Entry Key=\"EmailAddress1\">grace@navy.example</t:Entry><t:Entry Key=\"EmailAddress2\">grace@example.org</t:Entry></t:EmailAddresses>\
         <t:PhoneNumbers><t:Entry Key=\"MobilePhone\">+1 555 0100</t:Entry><t:Entry Key=\"BusinessPhone\">+1 555 0101</t:Entry></t:PhoneNumbers>\
         <t:PhysicalAddresses><t:Entry Key=\"Business\"><t:Street>1 Navy Yard</t:Street><t:City>Washington</t:City><t:State>DC</t:State><t:PostalCode>20374</t:PostalCode><t:CountryOrRegion>USA</t:CountryOrRegion></t:Entry></t:PhysicalAddresses>\
         <t:Birthday>1906-12-09T00:00:00Z</t:Birthday><t:BusinessHomePage>https://navy.example/grace</t:BusinessHomePage>\
         <t:Body BodyType=\"Text\">Rear Admiral.</t:Body>\
         <t:Categories><t:String>Navy</t:String></t:Categories>\
         <t:LastModifiedTime>2026-10-12T13:00:00Z</t:LastModifiedTime>\
         </t:Contact></m:Items>",
    );
    let got = GetContactItems::new(&[("c-1".to_string(), String::new())]).answer(&reply).unwrap();
    let GotContact::Item(contact) = &got[0] else { panic!("the contact was read: {got:?}") };
    assert_eq!((contact.id.as_str(), contact.change_key.as_str()), ("c-1", "k-9"));
    assert_eq!(contact.display_name, "Grace Hopper");
    assert_eq!(contact.emails, vec![Labeled::new("work", "grace@navy.example"), Labeled::new("home", "grace@example.org")]);
    assert_eq!(contact.phones.iter().map(|p| p.label.as_str()).collect::<Vec<_>>(), ["mobile", "business"]);
    assert_eq!((contact.addresses[0].label.as_str(), contact.addresses[0].postal_code.as_str()), ("business", "20374"));
    assert_eq!(contact.birthday.map(|d| (d.year, d.month, d.day)), Some((1906, 12, 9)));
    assert_eq!(contact.websites, vec!["https://navy.example/grace".to_string()]);
    assert_eq!(contact.notes, "Rear Admiral.");
    assert_eq!(contact.categories.as_deref(), Some(["Navy".to_string()].as_slice()));
    assert!(contact.modified > 0);
}

/// Every phone key the server has keeps a label of its own, so an edit writes each number back
/// under the key it was read from: a callback number never takes the place of the "other" one.
#[test]
fn phone_numbers_keep_their_server_keys_across_an_edit() {
    let keys = ["Callback", "Isdn", "OtherTelephone", "PrimaryPhone", "RadioPhone", "Telex", "TtyTddPhone"];
    let entries: String = keys.iter().enumerate().map(|(n, k)| format!(r#"<t:Entry Key="{k}">+1 555 02{n:02}</t:Entry>"#)).collect();
    let reply = answer(
        "GetItem",
        &format!(r#"<m:Items><t:Contact><t:ItemId Id="c-1" ChangeKey="k-9"/><t:PhoneNumbers>{entries}</t:PhoneNumbers></t:Contact></m:Items>"#),
    );
    let got = GetContactItems::new(&[("c-1".to_string(), String::new())]).answer(&reply).unwrap();
    let GotContact::Item(contact) = &got[0] else { panic!("the contact was read: {got:?}") };
    let mut contact = contact.clone();
    contact.phones.push(Labeled::new("mobile", "+1 555 0300"));
    let fields = [ContactField::Phones].into_iter().collect();
    let written = update_contact(&fields, &contact, "c-1", "k-9").expect("a version is named").write();
    for (n, key) in keys.iter().enumerate() {
        assert!(written.contains(&format!(r#"<t:Entry Key="{key}">+1 555 02{n:02}</t:Entry>"#)), "{key}: {written}");
    }
}

/// Of a `GetItem` answered one item at a time: the gone one says so, any other trouble fails
/// that one alone, and answers for fewer than were asked leave the rest unread.
#[test]
fn a_gone_contact_says_so_and_a_broken_one_fails_alone() {
    let body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"{SOAP}\" xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><s:Body><m:GetItemResponse><m:ResponseMessages>\
         <m:GetItemResponseMessage ResponseClass=\"Error\"><m:MessageText>No such contact.</m:MessageText><m:ResponseCode>ErrorItemNotFound</m:ResponseCode></m:GetItemResponseMessage>\
         <m:GetItemResponseMessage ResponseClass=\"Error\"><m:MessageText>Nothing to say.</m:MessageText><m:ResponseCode>ErrorInternalServerError</m:ResponseCode></m:GetItemResponseMessage>\
         </m:ResponseMessages></m:GetItemResponse></s:Body></s:Envelope>"
    );
    let reply = Reply::parse(body.as_bytes()).unwrap();
    let got = GetContactItems::new(&[("c-1".to_string(), String::new()), ("c-2".to_string(), String::new())]).answer(&reply).unwrap();
    assert!(matches!(got[0], GotContact::Gone), "{got:?}");
    assert!(matches!(got[1], GotContact::Failed), "{got:?}");
    // An answer for one of two asks: the other stays unread.
    let reply = answer("GetItem", "<m:Items><t:Contact><t:ItemId Id=\"c-1\"/><t:DisplayName>Only</t:DisplayName></t:Contact></m:Items>");
    let got = GetContactItems::new(&[("c-1".to_string(), String::new()), ("c-2".to_string(), String::new())]).answer(&reply).unwrap();
    assert!(matches!(got[0], GotContact::Item(_)), "{got:?}");
    assert!(matches!(got[1], GotContact::Failed), "{got:?}");
}

/// A new contact is written in the order the schema has them, with the server's own keys standing
/// in the dictionary entries; the item's inherited fields come before the contact's own.
#[test]
fn a_new_contact_is_written_in_the_schemas_order() {
    let contact = RemoteContact {
        display_name: "Grace Hopper".into(),
        first: "Grace".into(),
        middle: "Brewster".into(),
        last: "Hopper".into(),
        nickname: "Amazing Grace".into(),
        company: "Navy".into(),
        title: "Rear Admiral".into(),
        department: "Computation".into(),
        emails: vec![Labeled::new("work", "grace@navy.example")],
        phones: vec![Labeled::new("business", "+1 555 0101")],
        addresses: vec![PostalAddress { label: "business".into(), street: "1 Navy Yard".into(), city: "Washington".into(), ..Default::default() }],
        websites: vec!["https://navy.example/grace".into()],
        birthday: Some(Date { year: 1906, month: 12, day: 9 }),
        notes: "Rear Admiral.".into(),
        categories: Some(vec!["Navy".into()]),
        ..Default::default()
    };
    let written = contact_item(&contact).write();
    let read = GetContactItems::new(&[("c-1".to_string(), String::new())]).element().write();
    assert!(
        read.contains(r#"<t:FieldURI FieldURI="contacts:DisplayName"/>"#) && read.contains(r#"<t:FieldURI FieldURI="contacts:EmailAddresses"/>"#),
        "{read}"
    );
    assert!(read.contains(r#"<t:FieldURI FieldURI="item:Body"/>"#) && !read.contains(r#""contact:"#), "{read}");
    let order = [
        "<t:Body",
        "<t:Categories>",
        "<t:DisplayName>",
        "<t:GivenName>",
        "<t:MiddleName>",
        "<t:Nickname>",
        "<t:CompanyName>",
        "<t:EmailAddresses>",
        "<t:PhysicalAddresses>",
        "<t:PhoneNumbers>",
        "<t:Birthday>1906-12-09T00:00:00Z</t:Birthday>",
        "<t:BusinessHomePage>",
        "<t:Department>",
        "<t:JobTitle>",
        "<t:Surname>",
    ];
    let at: Vec<usize> = order.iter().map(|tag| written.find(tag).unwrap_or_else(|| panic!("{tag} in {written}"))).collect();
    assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{written}");
    assert!(written.contains(r#"<t:Entry Key="EmailAddress1">grace@navy.example</t:Entry>"#), "{written}");
    assert!(written.contains(r#"<t:Entry Key="BusinessPhone">"#), "{written}");
    assert!(written.contains(r#"<t:Entry Key="Business">"#), "{written}");
}

/// A change writes the fields it names and nothing else — a field it doesn't name keeps what the
/// server has. Dictionary members go through their indexed field URIs; a key the contact leaves
/// empty is cleared. Without a version to name there is nothing to write.
#[test]
fn a_contact_change_writes_only_what_the_change_names_and_only_to_its_version() {
    let contact = RemoteContact {
        display_name: "Grace Hopper".into(),
        company: "Navy".into(),
        emails: vec![Labeled::new("work", "grace@navy.example")],
        ..Default::default()
    };
    let fields = [ContactField::Company, ContactField::Emails].into_iter().collect();
    let written = update_contact(&fields, &contact, "c-1", "k-1").expect("a version is named").write();
    assert!(written.contains(r#"ConflictResolution="NeverOverwrite""#), "{written}");
    assert!(written.contains(r#"Id="c-1" ChangeKey="k-1""#), "{written}");
    assert!(written.contains("contacts:CompanyName"), "{written}");
    assert!(written.contains("<t:CompanyName>Navy</t:CompanyName>"), "{written}");
    assert!(written.contains(r#"FieldURI="contacts:EmailAddress" FieldIndex="EmailAddress1""#), "{written}");
    // A field not named is never written.
    assert!(!written.contains("DisplayName") && !written.contains("Surname"), "{written}");
    // The other keys of the dictionary are cleared: it is rewritten whole.
    assert!(written.contains(r#"FieldIndex="EmailAddress2""#), "{written}");
    // No version to name: never written blind.
    assert!(update_contact(&fields, &contact, "c-1", "").is_none());
}

/// A dictionary member the contact leaves empty — a key no entry takes, a value that cleans to
/// nothing, or one part of an address that is there — is cleared with a `DeleteItemField` on its
/// indexed field URI, never written as an empty value through a `SetItemField`, which a strict
/// server may refuse (#2301). What the contact has stays a `SetItemField` with its value.
#[test]
fn an_empty_dictionary_member_is_deleted_not_written_empty() {
    let deleted =
        |uri: &str, key: &str| format!(r#"<t:DeleteItemField><t:IndexedFieldURI FieldURI="{uri}" FieldIndex="{key}"/></t:DeleteItemField>"#);
    let set = |uri: &str, key: &str, holder: &str| {
        format!(r#"<t:SetItemField><t:IndexedFieldURI FieldURI="{uri}" FieldIndex="{key}"/><t:Contact>{holder}</t:Contact></t:SetItemField>"#)
    };
    let fields = [ContactField::Emails, ContactField::Phones, ContactField::Addresses].into_iter().collect();
    let contact = RemoteContact {
        display_name: "Grace Hopper".into(),
        // The home e-mail and number are only a control character: each takes a key, but its
        // value cleans to nothing.
        emails: vec![Labeled::new("work", "grace@navy.example"), Labeled::new("home", "\u{7}")],
        phones: vec![Labeled::new("business", "+1 555 0101"), Labeled::new("home", "\u{7}")],
        addresses: vec![
            PostalAddress {
                label: "business".into(),
                street: "1 Navy Yard".into(),
                city: "Washington".into(),
                region: " ".into(),
                postal_code: "\n".into(),
                ..Default::default()
            },
            // A home address with no part filled in.
            PostalAddress { label: "home".into(), ..Default::default() },
        ],
        ..Default::default()
    };
    let written = update_contact(&fields, &contact, "c-1", "k-1").expect("a version is named").write();
    // What the contact has is written, with its value.
    assert!(
        written.contains(&set(
            "contacts:EmailAddress",
            "EmailAddress1",
            r#"<t:EmailAddresses><t:Entry Key="EmailAddress1">grace@navy.example</t:Entry></t:EmailAddresses>"#
        )),
        "{written}"
    );
    assert!(
        written.contains(&set(
            "contacts:PhoneNumber",
            "BusinessPhone",
            r#"<t:PhoneNumbers><t:Entry Key="BusinessPhone">+1 555 0101</t:Entry></t:PhoneNumbers>"#
        )),
        "{written}"
    );
    assert!(
        written.contains(&set(
            "contacts:PhysicalAddress:Street",
            "Business",
            r#"<t:PhysicalAddresses><t:Entry Key="Business"><t:Street>1 Navy Yard</t:Street></t:Entry></t:PhysicalAddresses>"#
        )),
        "{written}"
    );
    assert!(
        written.contains(&set(
            "contacts:PhysicalAddress:City",
            "Business",
            r#"<t:PhysicalAddresses><t:Entry Key="Business"><t:City>Washington</t:City></t:Entry></t:PhysicalAddresses>"#
        )),
        "{written}"
    );
    // Every other key is deleted: the keys nothing takes, the home e-mail's and number's, and the
    // five of the empty home address.
    for key in EMAIL_KEYS.iter().filter(|key| **key != "EmailAddress1") {
        assert!(written.contains(&deleted("contacts:EmailAddress", key)), "{key}: {written}");
    }
    for key in PHONE_KEYS.iter().filter(|key| **key != "BusinessPhone") {
        assert!(written.contains(&deleted("contacts:PhoneNumber", key)), "{key}: {written}");
    }
    for key in ADDRESS_KEYS.iter().filter(|key| **key != "Business") {
        for (uri, _) in ADDRESS_PARTS {
            assert!(written.contains(&deleted(uri, key)), "{key} {uri}: {written}");
        }
    }
    // The parts the business address leaves empty (a blank state and a postal code that is only a
    // line break among them) are deleted too.
    for uri in ["contacts:PhysicalAddress:State", "contacts:PhysicalAddress:PostalCode", "contacts:PhysicalAddress:CountryOrRegion"] {
        assert!(written.contains(&deleted(uri, "Business")), "{uri}: {written}");
    }
    // Nothing else: the four values above are the only ones set, so none is set empty.
    assert_eq!(written.matches("<t:SetItemField>").count(), 4, "{written}");
    assert_eq!(
        written.matches("<t:DeleteItemField>").count(),
        (EMAIL_KEYS.len() - 1) + (PHONE_KEYS.len() - 1) + (ADDRESS_KEYS.len() - 1) * ADDRESS_PARTS.len() + 3,
        "{written}"
    );

    // A contact left with no address, number or e-mail: every key is deleted, nothing is set.
    let written = update_contact(&fields, &RemoteContact { display_name: "Grace Hopper".into(), ..Default::default() }, "c-1", "k-1")
        .expect("a version is named")
        .write();
    assert!(!written.contains("<t:SetItemField>"), "{written}");
    assert_eq!(
        written.matches("<t:DeleteItemField>").count(),
        EMAIL_KEYS.len() + PHONE_KEYS.len() + ADDRESS_KEYS.len() * ADDRESS_PARTS.len(),
        "{written}"
    );
}

/// #2302: a second mobile or pager isn't sent as a business number — the server would give it back
/// labelled "business". A new contact leaves it out; a change clears the business keys rather
/// than put it there. It stays on this computer ([`mailcraft_model::contact_sync::keep_ews_overflow`]).
#[test]
fn a_second_mobile_or_pager_is_not_sent_as_a_business_number() {
    let contact = RemoteContact {
        display_name: "Grace Hopper".into(),
        phones: vec![
            Labeled::new("mobile", "+1 555 0100"),
            Labeled::new("mobile", "+1 555 0101"),
            Labeled::new("pager", "+1 555 0102"),
            Labeled::new("pager", "+1 555 0103"),
        ],
        ..Default::default()
    };
    let written = contact_item(&contact).write();
    assert!(written.contains(r#"<t:Entry Key="MobilePhone">+1 555 0100</t:Entry>"#), "{written}");
    assert!(written.contains(r#"<t:Entry Key="Pager">+1 555 0102</t:Entry>"#), "{written}");
    assert!(!written.contains("BusinessPhone") && !written.contains("+1 555 0101") && !written.contains("+1 555 0103"), "{written}");
    let fields = [ContactField::Phones].into_iter().collect();
    let written = update_contact(&fields, &contact, "c-1", "k-1").expect("a version is named").write();
    assert!(!written.contains("+1 555 0101") && !written.contains("+1 555 0103"), "{written}");
    assert!(
        written.contains(r#"<t:DeleteItemField><t:IndexedFieldURI FieldURI="contacts:PhoneNumber" FieldIndex="BusinessPhone"/></t:DeleteItemField>"#),
        "the business key is cleared: {written}"
    );
}

/// A contact made here with a first and a last name alone, as the contact form leaves it (#2747):
/// its full name is `DisplayName` ([MS-OXOCNTC] 2.2.1.1.8: the client makes it of the name parts),
/// which the server was given empty. What the contact hasn't is left out, never written empty,
/// in the order the schema has the rest.
#[test]
fn a_new_contact_is_given_its_full_name_and_nothing_empty() {
    let contact = RemoteContact {
        first: "Grace".into(),
        last: "Hopper".into(),
        company: "Navy".into(),
        // (Each a control character alone: nothing is left of it.)
        emails: vec![Labeled::new("work", "\u{7f}")],
        phones: vec![Labeled::new("business", "\u{7f}")],
        addresses: vec![PostalAddress { label: "home".into(), city: "Arlington".into(), ..Default::default() }],
        ..Default::default()
    };
    assert_eq!(
        contact_item(&contact).write(),
        "<t:Contact><t:DisplayName>Grace Hopper</t:DisplayName><t:GivenName>Grace</t:GivenName><t:CompanyName>Navy</t:CompanyName>\
         <t:PhysicalAddresses><t:Entry Key=\"Home\"><t:City>Arlington</t:City></t:Entry></t:PhysicalAddresses>\
         <t:Surname>Hopper</t:Surname></t:Contact>"
    );
    // The name the owner gave it stands as it is, and isn't taken apart.
    let named = RemoteContact { display_name: "Grace - Navy".into(), ..Default::default() };
    assert_eq!(contact_item(&named).write(), "<t:Contact><t:DisplayName>Grace - Navy</t:DisplayName></t:Contact>");
}

/// A name part changed of a contact with no name of its own to show: its full name on the server
/// goes with it ([MS-OXOCNTC] 3.1.5.1), or it would keep the old one (#2747).
#[test]
fn a_changed_name_part_changes_the_full_name_made_of_it() {
    let contact = RemoteContact { first: "Grace".into(), last: "Hopper".into(), ..Default::default() };
    let written = |contact: &RemoteContact| update_contact(&[ContactField::Last].into(), contact, "c-1", "k-1").unwrap().write();
    let full = written(&contact);
    assert!(full.contains("<t:DisplayName>Grace Hopper</t:DisplayName>") && full.contains("<t:Surname>Hopper</t:Surname>"), "{full}");
    let named = written(&RemoteContact { display_name: "Amazing Grace".into(), ..contact });
    assert!(!named.contains("DisplayName"), "{named}");
}

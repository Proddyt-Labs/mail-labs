// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a calendar run makes of an upload and of what a server answers.

use std::future::{Future, ready};
use std::sync::Mutex;

use mailcraft_model::Importance;
use mailcraft_model::remote::{EventChangeKind, EventFields, EventOp, EventTime, RemoteContact};

use super::*;

struct RefusedUpdate;

impl crate::http::HttpExchange for RefusedUpdate {
    fn exchange(&self, request: &crate::http::HttpRequest) -> impl Future<Output = Result<crate::http::HttpResponse, crate::http::TransportError>> {
        assert!(String::from_utf8_lossy(request.body()).contains("<m:UpdateItem"));
        let body = crate::standin::response(
            "UpdateItem",
            r#"<m:UpdateItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorAccessDenied</m:ResponseCode></m:UpdateItemResponseMessage>"#,
        );
        ready(Ok(crate::http::HttpResponse::new(200, body.into_bytes())))
    }
}

#[test]
fn an_event_update_refused_inside_http_success_is_denied() {
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new("test")).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        changes: Some(mailcraft_model::remote::EventsUpload {
            ops: vec![EventOp {
                kind: EventChangeKind::Update,
                remote: "event-id".into(),
                change_key: "key-1".into(),
                fields: EventFields { title: Some("New title".into()), ..Default::default() },
                ..Default::default()
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &RefusedUpdate, &request, &cancel, &mut |_| true)).unwrap();
    assert_eq!(result.uploaded.unwrap().outcomes[0].result, EventResult::Denied);
}

#[test]
fn an_event_to_make_has_the_fields_it_was_sent_with() {
    let op = EventOp {
        kind: EventChangeKind::Create,
        fields: EventFields {
            title: Some("Lunch".into()),
            time: Some(EventTime { start: 1_800, end: 3_600, all_day: false }),
            importance: Some(Importance::High),
            ..Default::default()
        },
        ..Default::default()
    };
    let event = event_from_fields(&op);
    assert_eq!(event.title, "Lunch");
    assert_eq!((event.start, event.end), (1_800, 3_600));
    assert_eq!(event.importance, Importance::High);
    assert!(!event.all_day);
}

#[test]
fn a_stand_in_answers_a_directory_read() {
    let standin = crate::standin::StandIn::new();
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        url: "http://127.0.0.1/EWS/Exchange.asmx".into(),
        calendars: true,
        from: 1,
        to: 2_000_000_000,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &standin, &request, &cancel, &mut |_| true)).unwrap();
    assert!(result.errors.is_empty(), "{}", result.errors.join("; "));
    assert!(!result.auth_refused);
}

/// The stand-in, with every request it was asked written down.
struct Logged {
    standin: crate::standin::StandIn,
    bodies: Mutex<Vec<String>>,
}

impl crate::http::HttpExchange for Logged {
    fn exchange(&self, request: &crate::http::HttpRequest) -> impl Future<Output = Result<crate::http::HttpResponse, crate::http::TransportError>> {
        self.bodies.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(String::from_utf8_lossy(request.body()).into_owned());
        self.standin.exchange(request)
    }
}

/// A read of the calendar alone (#1274) asks for the calendars and nothing else, and sends nothing.
#[test]
fn a_calendar_read_asks_for_the_calendars_alone() {
    let logged = Logged { standin: crate::standin::StandIn::new(), bodies: Mutex::new(Vec::new()) };
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        url: "http://127.0.0.1/EWS/Exchange.asmx".into(),
        calendars: true,
        from: 1_791_000_000,
        to: 1_793_000_000,
        background: true,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &logged, &request, &cancel, &mut |_| true)).unwrap();
    assert!(result.errors.is_empty(), "{}", result.errors.join("; "));
    assert!(result.calendars.is_some());
    assert!(result.events.iter().all(|download| (download.from, download.to) == (request.from, request.to)));
    let bodies = logged.bodies.lock().unwrap().clone();
    assert!(bodies.iter().any(|body| body.contains("\"calendar\"")), "{bodies:?}");
    assert!(bodies.iter().all(|body| !body.contains("CreateItem") && !body.contains("UpdateItem") && !body.contains("DeleteItem")));
}

struct TruncatedCalendar(crate::standin::StandIn);

impl crate::http::HttpExchange for TruncatedCalendar {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body());
        let item = |id: &str, start: &str, end: &str| {
            format!(r#"<t:CalendarItem><t:ItemId Id="{id}" /><t:Start>{start}</t:Start><t:End>{end}</t:End></t:CalendarItem>"#)
        };
        // Each item read whole, in the order asked.
        if body.contains("<m:GetItem") {
            let messages: String = ["long", "short"]
                .into_iter()
                .filter(|id| body.contains(&format!(r#"Id="{id}""#)))
                .map(|id| {
                    let whole = if id == "long" {
                        item("long", "2026-11-01T00:00:00Z", "2026-11-03T00:00:00Z")
                    } else {
                        item("short", "2026-11-02T12:00:00Z", "2026-11-02T13:00:00Z")
                    };
                    format!(r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>{whole}</m:Items></m:GetItemResponseMessage>"#)
                })
                .collect();
            return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()));
        }
        if !body.contains("<m:CalendarView") {
            return self.0.exchange(request).await;
        }
        let first = body.contains("StartDate=\"2026-11-01T00:00:00Z\"");
        let second = body.contains("EndDate=\"2026-11-03T00:00:00Z\"");
        let last = !(first && second);
        let mut items = item("long", "2026-11-01T00:00:00Z", "2026-11-03T00:00:00Z");
        if second && last {
            items.push_str(&item("short", "2026-11-02T12:00:00Z", "2026-11-02T13:00:00Z"));
        }
        let reply = crate::standin::response(
            "FindItem",
            &format!(
                r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="{last}"><t:Items>{items}</t:Items></m:RootFolder></m:FindItemResponseMessage>"#
            ),
        );
        Ok(crate::http::HttpResponse::new(200, reply.into_bytes()))
    }
}

#[test]
fn an_overlapping_long_event_does_not_hide_the_next_appointment() {
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let server = TruncatedCalendar(crate::standin::StandIn::new());
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        calendars: true,
        from: mailcraft_time::iso_to_timestamp("2026-11-01T00:00:00Z", 0).unwrap(),
        to: mailcraft_time::iso_to_timestamp("2026-11-03T00:00:00Z", 0).unwrap(),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &server, &request, &cancel, &mut |_| true)).unwrap();
    let main = result.events.iter().find(|d| d.calendar.is_empty()).unwrap();
    assert!(main.complete);
    assert_eq!(main.events.iter().filter(|e| e.id == "long").count(), 1);
    assert!(main.events.iter().any(|e| e.id == "short"));
}

/// The stand-in, with every request about the calendar refused.
struct CalendarRefused(crate::standin::StandIn);

impl crate::http::HttpExchange for CalendarRefused {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body());
        if !body.contains("Id=\"calendar\"") {
            return self.0.exchange(request).await;
        }
        let operation = ["GetFolder", "FindFolder", "FindItem"].into_iter().find(|op| body.contains(&format!("<m:{op}"))).unwrap_or("GetFolder");
        let reply = crate::standin::response(
            operation,
            &format!(
                r#"<m:{operation}ResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorInvalidRequest</m:ResponseCode></m:{operation}ResponseMessage>"#
            ),
        );
        Ok(crate::http::HttpResponse::new(200, reply.into_bytes()))
    }
}

/// A calendar part that fails leaves the mail run whole, and its lines with the calendar's piece
/// (CodeRabbit on #962): a mail run is never held up by the calendar, and a calendar stretch that
/// wasn't read is not taken for read.
#[test]
fn a_calendar_part_that_fails_leaves_the_mail_run_whole() {
    let exchange = CalendarRefused(crate::standin::StandIn::new());
    let client = crate::Client::new("https://mail.example.org/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsMailRequest {
        email: "ada@example.org".into(),
        url: "https://mail.example.org/EWS/Exchange.asmx".into(),
        list_folders: true,
        directory: Some(Box::new(mailcraft_model::sync::EwsDirectoryRequest {
            account: 1,
            email: "ada@example.org".into(),
            calendars: true,
            from: 1_791_000_000,
            to: 1_793_000_000,
            ..Default::default()
        })),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut pieces = Vec::new();
    crate::standin::block_on(crate::sync_mail(&client, &exchange, &request, &cancel, &mut |_| true, &mut |piece| pieces.push(piece))).unwrap();
    let calendar = pieces.iter().find_map(|piece| piece.directory.as_deref()).unwrap();
    assert!(!calendar.errors.is_empty() && !calendar.whole());
    let mail = pieces.last().unwrap();
    assert!(mail.whole && mail.errors.is_empty(), "{:?}", mail.errors);
}

/// Ask the stand-in `operation`: its answer, as text.
fn ask_standin(operation: &Element) -> String {
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = client.request(operation).unwrap();
    let answer = crate::standin::block_on(crate::http::HttpExchange::exchange(&crate::standin::StandIn::new(), &request)).unwrap().unwrap();
    String::from_utf8_lossy(answer.body()).into_owned()
}

/// The stand-in pages a folder listing as a server does (CodeRabbit on #962): a page that
/// doesn't reach the end says so, and where the next one starts.
#[test]
fn the_stand_in_says_when_a_folder_listing_goes_on() {
    let first = ask_standin(&FindFolder::new(DistinguishedFolder::MessageRoot, true, 0, 1).element());
    assert!(first.contains(r#"IndexedPagingOffset="1""#) && first.contains(r#"IncludesLastItemInRange="false""#), "{first}");
    let all = ask_standin(&FindFolder::new(DistinguishedFolder::MessageRoot, true, 0, 1000).element());
    assert!(all.contains(r#"IncludesLastItemInRange="true""#), "{all}");
}

/// The stand-in refuses a `FindItem` that names no folder (CodeRabbit on #962), as a server would.
#[test]
fn the_stand_in_refuses_a_find_without_its_folder() {
    let shape = Element::new("m:ItemShape").child(Element::new("t:BaseShape").text("IdOnly"));
    let view = Element::new("m:IndexedPageItemView").attr("MaxEntriesReturned", "10").attr("Offset", "0").attr("BasePoint", "Beginning");
    let answer = ask_standin(&Element::new("m:FindItem").attr("Traversal", "Shallow").child(shape).child(view));
    assert!(answer.contains("ErrorInvalidRequest") || answer.contains("ErrorSchemaValidation"), "{answer}");
    assert!(!answer.contains("NoError"), "{answer}");
}

/// A deep listing under a folder gives what lies under it, not its siblings (CodeRabbit on #962).
#[test]
fn the_stand_in_lists_only_what_lies_under_the_folder() {
    let deep = ask_standin(&FindFolder::new(DistinguishedFolder::Calendar, true, 0, 1000).element());
    assert!(deep.contains("NoError") && !deep.contains("<t:DisplayName>Inbox</t:DisplayName>"), "{deep}");
    let all = ask_standin(&FindFolder::new(DistinguishedFolder::MessageRoot, true, 0, 1000).element());
    assert!(all.contains("<t:DisplayName>Inbox</t:DisplayName>"), "{all}");
}

/// A stand-in that answers the address books as well: one contact in the main contacts folder, a
/// made one answered with its new id, a deletion acknowledged — and it remembers every `UpdateItem`
/// that reaches the server.
struct WithContacts {
    stand_in: crate::standin::StandIn,
    updates: Mutex<Vec<String>>,
}

impl WithContacts {
    fn new() -> WithContacts {
        WithContacts { stand_in: crate::standin::StandIn::new(), updates: Mutex::new(Vec::new()) }
    }
}

impl crate::http::HttpExchange for WithContacts {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body());
        let reply =
            |operation: &str, message: &str| Ok(crate::http::HttpResponse::new(200, crate::standin::response(operation, message).into_bytes()));
        if body.contains("<m:CreateItem") {
            return reply(
                "CreateItem",
                r#"<m:CreateItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="made-1" ChangeKey="mk-1"/></t:Contact></m:Items></m:CreateItemResponseMessage>"#,
            );
        }
        if body.contains("<m:UpdateItem") {
            self.updates.lock().unwrap().push(body.into_owned());
            return reply(
                "UpdateItem",
                r#"<m:UpdateItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-2" ChangeKey="k-2"/></t:Contact></m:Items></m:UpdateItemResponseMessage>"#,
            );
        }
        if body.contains("<m:DeleteItem") {
            return reply(
                "DeleteItem",
                r#"<m:DeleteItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode></m:DeleteItemResponseMessage>"#,
            );
        }
        if body.contains("<m:GetItem") {
            return reply(
                "GetItem",
                r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-1" ChangeKey="k-1"/><t:DisplayName>Grace Hopper</t:DisplayName><t:CompanyName>Navy</t:CompanyName></t:Contact></m:Items></m:GetItemResponseMessage>"#,
            );
        }
        if body.contains("<m:FindItem") && !body.contains("<m:CalendarView") {
            assert!(body.contains("<m:ParentFolderIds><t:FolderId Id="), "the run asks the contacts folder by its id: {body}");
            return reply(
                "FindItem",
                r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="true" TotalItemsInView="1"><t:Items><t:Contact><t:ItemId Id="c-1" ChangeKey="k-1"/></t:Contact></t:Items></m:RootFolder></m:FindItemResponseMessage>"#,
            );
        }
        self.stand_in.exchange(request).await
    }
}

/// A create whose answer was lost may well have been made: it comes back unnamed, which the
/// engine lets a whole read settle — it is never sent again on its own.
#[test]
fn a_contact_create_whose_answer_was_lost_waits_for_a_read() {
    use mailcraft_model::contact_sync::{ContactChangeKind, ContactOp, ContactResult, ContactsUpload};
    struct LostCreate(crate::standin::StandIn);
    impl crate::http::HttpExchange for LostCreate {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            if String::from_utf8_lossy(request.body()).contains("<m:CreateItem") {
                return Err(crate::http::TransportError::TimedOut);
            }
            self.0.exchange(request).await
        }
    }
    let exchange = LostCreate(crate::standin::StandIn::new());
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        contact_changes: Some(ContactsUpload {
            account: 1,
            email: "ada@example.org".into(),
            ops: vec![ContactOp {
                kind: ContactChangeKind::Create,
                contact: 7,
                values: RemoteContact { display_name: "Grace Hopper".into(), ..Default::default() },
                ..Default::default()
            }],
        }),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    let outcomes = &result.contacts_uploaded.expect("the change was answered").outcomes;
    assert_eq!(outcomes[0].result, ContactResult::Done, "the answer was lost: the server may have it");
    assert!(outcomes[0].remote.is_empty(), "unnamed: a read settles it");
}

/// What one run may hold of contacts is bounded: once the notes of what it read spend the
/// run's budget, the folder is not taken as whole — an unread rest removes nothing here.
#[test]
fn a_run_reads_no_more_contact_notes_than_one_run_may_hold() {
    struct BigNotes(crate::standin::StandIn);
    impl crate::http::HttpExchange for BigNotes {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body());
            let reply =
                |operation: &str, message: &str| Ok(crate::http::HttpResponse::new(200, crate::standin::response(operation, message).into_bytes()));
            if body.contains("<m:GetItem") {
                // One response message per contact asked for, as a server answers: the reader
                // takes one contact from each message.
                let messages: String = (1..=500)
                    .filter(|n| body.contains(&format!(r#"Id="c-{n}""#)))
                    .map(|n| format!(r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-{n}" ChangeKey="k-{n}"/><t:DisplayName>Big {n}</t:DisplayName><t:Body BodyType="Text">{}</t:Body></t:Contact></m:Items></m:GetItemResponseMessage>"#, "x".repeat(100_000)))
                    .collect();
                return reply("GetItem", &messages);
            }
            if body.contains("<m:FindItem") && !body.contains("<m:CalendarView") {
                let ids: String = (1..=500).map(|n| format!(r#"<t:Contact><t:ItemId Id="c-{n}" ChangeKey="k-{n}"/></t:Contact>"#)).collect();
                return reply(
                    "FindItem",
                    &format!(
                        r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="true"><t:Items>{ids}</t:Items></m:RootFolder></m:FindItemResponseMessage>"#
                    ),
                );
            }
            self.0.exchange(request).await
        }
    }
    let exchange = BigNotes(crate::standin::StandIn::new());
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    let list = result
        .contacts
        .iter()
        .find(|list| !list.contacts.is_empty() || list.folder.as_ref().is_some_and(|f| f.name == "Contacts"))
        .expect("the contacts folder was read");
    assert!(list.contacts.len() >= 250, "whole batches were read before the budget spent: {}", list.contacts.len());
    assert!(list.contacts.len() < 500, "the run stopped at its budget, not at the server's list: {}", list.contacts.len());
    assert!(!list.complete, "what it didn't read is not taken for read");
    // Every contact it kept is whole of itself: the budget stops reads, it doesn't cut them.
    assert!(list.contacts.iter().all(|c| c.notes.chars().all(|x| x == 'x')), "kept contacts are complete");
}

/// The budget counts everything kept of a contact, not its notes alone: full dictionaries spend
/// it too, so a server can't make one run hold them without end.
#[test]
fn a_run_counts_full_dictionaries_against_its_budget() {
    const LISTED: usize = 300;
    struct BigDictionaries(crate::standin::StandIn);
    impl crate::http::HttpExchange for BigDictionaries {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body());
            let reply =
                |operation: &str, message: &str| Ok(crate::http::HttpResponse::new(200, crate::standin::response(operation, message).into_bytes()));
            if body.contains("<m:GetItem") {
                let long = "x".repeat(500);
                let entries: String = (0..50).map(|k| format!(r#"<t:Entry Key="k{k}">{long}</t:Entry>"#)).collect();
                let addresses: String = (0..50)
                    .map(|_| format!(r#"<t:Entry Key="Home"><t:Street>{long}</t:Street><t:City>{long}</t:City><t:State>{long}</t:State></t:Entry>"#))
                    .collect();
                let messages: String = (1..=LISTED)
                    .filter(|n| body.contains(&format!(r#"Id="c-{n}""#)))
                    .map(|n| format!(r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-{n}" ChangeKey="k-{n}"/><t:EmailAddresses>{entries}</t:EmailAddresses><t:PhoneNumbers>{entries}</t:PhoneNumbers><t:PhysicalAddresses>{addresses}</t:PhysicalAddresses></t:Contact></m:Items></m:GetItemResponseMessage>"#))
                    .collect();
                return reply("GetItem", &messages);
            }
            if body.contains("<m:FindItem") && !body.contains("<m:CalendarView") {
                let ids: String = (1..=LISTED).map(|n| format!(r#"<t:Contact><t:ItemId Id="c-{n}" ChangeKey="k-{n}"/></t:Contact>"#)).collect();
                return reply(
                    "FindItem",
                    &format!(
                        r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="true"><t:Items>{ids}</t:Items></m:RootFolder></m:FindItemResponseMessage>"#
                    ),
                );
            }
            self.0.exchange(request).await
        }
    }
    let exchange = BigDictionaries(crate::standin::StandIn::new());
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    let list = result.contacts.iter().find(|list| !list.contacts.is_empty()).expect("the contacts folder was read");
    assert!(list.contacts.len() < LISTED, "the dictionaries spent the budget: {}", list.contacts.len());
    assert!(!list.complete, "what it didn't read is not taken for read");
    let held: usize = list
        .contacts
        .iter()
        .flat_map(|c| {
            c.emails.iter().chain(&c.phones).map(|e| e.value.len()).chain(c.addresses.iter().map(|a| a.street.len() + a.city.len() + a.region.len()))
        })
        .sum();
    assert!(held <= 32 * 1024 * 1024, "{held}");
}

/// A run that listed the address books whole carries the whole set along — a book whose
/// contacts couldn't be read is still listed — so the merge can tell what the server dropped;
/// a listing that didn't come whole says nothing.
#[test]
fn a_run_carries_the_whole_set_of_address_books() {
    struct TwoBooks {
        stand_in: crate::standin::StandIn,
        last: &'static str,
    }
    impl crate::http::HttpExchange for TwoBooks {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body());
            if body.contains("<m:FindFolder") && body.contains(r#"Id="msgfolderroot""#) {
                let reply = self.stand_in.exchange(request).await?;
                let text = String::from_utf8_lossy(reply.body()).into_owned();
                // (A second book the stand-in doesn't itself hold: its item listing will fail.)
                let extra = r#"<t:ContactsFolder><t:FolderId Id="ab-2" ChangeKey="k-9"/><t:DisplayName>Second</t:DisplayName><t:FolderClass>IPF.Contact</t:FolderClass></t:ContactsFolder>"#;
                let text = text.replace("<t:Folders/>", "<t:Folders></t:Folders>");
                if let Some(at) = text.find("</t:Folders>") {
                    let mut text = format!("{}{extra}{}", &text[..at], &text[at..]);
                    if self.last == "false" {
                        text = text.replace("IncludesLastItemInRange=\"true\"", "IncludesLastItemInRange=\"false\"");
                    }
                    return Ok(crate::http::HttpResponse::new(200, text.into_bytes()));
                }
                return Ok(reply);
            }
            if body.contains("<m:FindItem") && body.contains(r#"Id="ab-2""#) {
                // (The second book isn't one the stand-in holds: its item listing fails.)
                return Ok(crate::http::HttpResponse::new(
                    200,
                    crate::standin::response(
                        "FindItem",
                        r#"<m:FindItemResponseMessage ResponseClass="Error"><m:MessageText>The folder is gone.</m:MessageText><m:ResponseCode>ErrorNonExistentFolder</m:ResponseCode><m:DescriptiveLinkKey>0</m:DescriptiveLinkKey></m:FindItemResponseMessage>"#,
                    )
                    .into_bytes(),
                ));
            }
            self.stand_in.exchange(request).await
        }
    }
    let read = |last: &'static str| {
        let exchange = TwoBooks { stand_in: crate::standin::StandIn::new(), last };
        let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
        let request = mailcraft_model::sync::EwsDirectoryRequest {
            account: 1,
            email: "ada@example.org".into(),
            calendars: false,
            contacts: true,
            read_at: 1,
            ..Default::default()
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true))
    };
    let result = read("true").unwrap();
    let listed = &result.contact_listed;
    assert_eq!(listed.len(), 1, "one owner's books were listed whole");
    assert_eq!(listed[0].books.len(), 2, "both books: {:?}", listed[0].books);
    assert!(listed[0].books.iter().any(|b| b.is_empty()), "the main book by the empty id: {:?}", listed[0].books);
    assert!(listed[0].books.iter().any(|b| b == "ab-2"), "a book whose items couldn't be read is still listed: {:?}", listed[0].books);
    assert!(result.errors.iter().any(|e| e.contains("a folder")), "the failed book read is said: {:?}", result.errors);
    let result = read("false").unwrap();
    assert!(result.contact_listed.is_empty(), "a listing that didn't come whole says nothing about books");
}

/// A connection that died on a create may have died after the request went out: the create is
/// taken like a lost answer — unnamed, waiting for a read — and never sent again on its own.
/// One the run stopped before was never sent at all: it stays queued and tries again.
#[test]
fn a_contact_create_the_connection_died_on_waits_for_a_read() {
    use mailcraft_model::contact_sync::{ContactChangeKind, ContactOp, ContactResult, ContactsUpload};
    struct Dropped(crate::standin::StandIn);
    impl crate::http::HttpExchange for Dropped {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            if String::from_utf8_lossy(request.body()).contains("<m:CreateItem") {
                return Err(crate::http::TransportError::Unreachable);
            }
            self.0.exchange(request).await
        }
    }
    let exchange = Dropped(crate::standin::StandIn::new());
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        contact_changes: Some(ContactsUpload {
            account: 1,
            email: "ada@example.org".into(),
            ops: vec![
                ContactOp {
                    kind: ContactChangeKind::Create,
                    contact: 7,
                    values: RemoteContact { display_name: "Grace Hopper".into(), ..Default::default() },
                    ..Default::default()
                },
                // (Asked second, after the run stopped: never sent, so it waits in the queue —
                // the unnamed wait is only for a create that was actually asked.)
                ContactOp {
                    kind: ContactChangeKind::Create,
                    contact: 8,
                    values: RemoteContact { display_name: "Alan Turing".into(), ..Default::default() },
                    ..Default::default()
                },
            ],
        }),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    let outcomes = &result.contacts_uploaded.expect("the changes were answered").outcomes;
    assert_eq!(outcomes[0].result, ContactResult::Done, "the server may have made it: not retried on its own");
    assert!(outcomes[0].remote.is_empty(), "unnamed: a read settles it");
    assert_eq!(outcomes[1].result, ContactResult::Failed, "never sent: it tries again with the next run");
}

/// A Send/Receive's address-book part: the folder comes with its name and whether it may be
/// written, the contact with the id the server gave it, and the read carries the moment the run
/// made it (a create that waits for an answer is only lost after a read made later).
#[test]
fn the_address_books_come_down_with_their_folder_and_the_moment_they_were_read() {
    let exchange = WithContacts::new();
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        url: "http://127.0.0.1/EWS/Exchange.asmx".into(),
        calendars: false,
        contacts: true,
        read_at: 1_800_000_000,
        turn: 7,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let list = &result.contacts[0];
    assert!(list.complete, "one page said it was the last");
    assert_eq!(list.read_at, 1_800_000_000);
    assert_eq!(result.turn, 7, "which request it answers");
    assert_eq!(list.contacts.len(), 1);
    assert_eq!((list.contacts[0].id.as_str(), list.contacts[0].change_key.as_str()), ("c-1", "k-1"));
    assert_eq!(list.contacts[0].display_name, "Grace Hopper");
    let folder = list.folder.as_ref().expect("the folder the contact came from");
    assert_eq!(folder.id, "", "the main contacts folder is named by nothing");
    assert_eq!(folder.name, "Contacts");
    assert!(folder.writable);
}

/// Contact changes go up: a made one is answered with the id the server gave it; a change that
/// cannot name the server's version is refused here and never reaches the server — never write
/// blind; a deletion with its version is acknowledged.
#[test]
fn contact_changes_go_up_and_a_change_without_a_version_never_reaches_the_server() {
    use mailcraft_model::contact_sync::{ContactChangeKind, ContactOp, ContactResult, ContactsUpload};
    let op = |kind: ContactChangeKind, contact: u64, remote: &str, change_key: &str| ContactOp {
        kind,
        contact,
        remote: remote.into(),
        values: RemoteContact { change_key: change_key.into(), display_name: "Grace Hopper".into(), ..Default::default() },
        ..Default::default()
    };
    let exchange = WithContacts::new();
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        contact_changes: Some(ContactsUpload {
            account: 1,
            email: "ada@example.org".into(),
            ops: vec![
                op(ContactChangeKind::Create, 7, "", ""),
                op(ContactChangeKind::Change, 8, "c-2", ""),
                op(ContactChangeKind::Delete, 9, "c-3", "k-3"),
            ],
        }),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    let outcomes = &result.contacts_uploaded.expect("the changes were answered").outcomes;
    assert_eq!(outcomes.len(), 3);
    assert_eq!(outcomes[0].result, ContactResult::Done);
    assert_eq!((outcomes[0].remote.as_str(), outcomes[0].change_key.as_str()), ("made-1", "mk-1"));
    assert_eq!(outcomes[1].result, ContactResult::Refused, "no version to name: never written blind");
    assert!(!outcomes[1].error.is_empty(), "{:?}", outcomes[1]);
    assert_eq!(outcomes[2].result, ContactResult::Done);
    assert_eq!(outcomes[2].remote, "", "a deleted contact has no id left");
    assert!(exchange.updates.lock().unwrap().is_empty(), "a change without a version never reaches the server");
}

/// What one run may hold of events is bounded across its calendars (#2411): once the notes of
/// what it read spend the run's budget, the rest is not read, and nothing that wasn't read whole
/// is taken as whole — a budget-cut run removes nothing here, neither events nor calendars.
#[test]
fn a_run_reads_no_more_calendar_notes_than_one_run_may_hold_and_deletes_nothing() {
    const CALENDARS: [&str; 3] = ["calendar", "cal-2", "cal-3"];
    const LISTED: usize = 512;
    struct BigCalendars(crate::standin::StandIn);
    impl crate::http::HttpExchange for BigCalendars {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body());
            let reply =
                |operation: &str, message: &str| Ok(crate::http::HttpResponse::new(200, crate::standin::response(operation, message).into_bytes()));
            let item = |id: &str, more: &str| {
                format!(
                    r#"<t:CalendarItem><t:ItemId Id="{id}" ChangeKey="k"/><t:Start>2026-10-10T10:00:00Z</t:Start><t:End>2026-10-10T11:00:00Z</t:End>{more}</t:CalendarItem>"#
                )
            };
            if body.contains("<m:FindFolder") && body.contains(r#"Id="msgfolderroot""#) {
                let text = String::from_utf8_lossy(self.0.exchange(request).await?.body()).replace("<t:Folders/>", "<t:Folders></t:Folders>");
                let extra: String = CALENDARS[1..]
                    .iter()
                    .map(|id| format!(r#"<t:CalendarFolder><t:FolderId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName><t:FolderClass>IPF.Appointment</t:FolderClass></t:CalendarFolder>"#))
                    .collect();
                let text = text.replacen("</t:Folders>", &format!("{extra}</t:Folders>"), 1);
                return Ok(crate::http::HttpResponse::new(200, text.into_bytes()));
            }
            if body.contains("<m:GetItem") {
                let notes = format!(r#"<t:Body BodyType="Text">{}</t:Body>"#, "x".repeat(100_000));
                let messages: String = CALENDARS
                    .iter()
                    .flat_map(|calendar| (1..=LISTED).map(move |n| format!("{calendar}-{n}")))
                    .filter(|id| body.contains(&format!(r#"Id="{id}""#)))
                    .map(|id| format!(r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>{}</m:Items></m:GetItemResponseMessage>"#, item(&id, &notes)))
                    .collect();
                return reply("GetItem", &messages);
            }
            if body.contains("<m:FindItem") {
                // The series listing has none; the view lists the whole calendar in one page.
                // (The main calendar is asked for by the stand-in's own id: whatever isn't another.)
                let calendar = CALENDARS[1..].iter().find(|id| body.contains(&format!(r#"Id="{id}""#))).unwrap_or(&CALENDARS[0]);
                let items: String = if body.contains("<m:CalendarView") {
                    (1..=LISTED).map(|n| item(&format!("{calendar}-{n}"), "")).collect()
                } else {
                    String::new()
                };
                return reply(
                    "FindItem",
                    &format!(
                        r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="true"><t:Items>{items}</t:Items></m:RootFolder></m:FindItemResponseMessage>"#
                    ),
                );
            }
            self.0.exchange(request).await
        }
    }
    let exchange = BigCalendars(crate::standin::StandIn::new());
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: true,
        from: 1_791_000_000,
        to: 1_793_000_000,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    let list = result.calendars.as_ref().expect("the calendars were listed");
    assert_eq!(list.calendars.len(), CALENDARS.len(), "listed is listed, read or not: {:?}", list.calendars);
    assert!(!list.complete, "a budget-cut run takes no calendar for gone");
    let kept: usize = result.events.iter().map(|d| d.events.len()).sum();
    assert!(kept >= LISTED, "whole batches were read before the budget spent: {kept}");
    assert!(kept < CALENDARS.len() * LISTED, "the run stopped at its budget, not at the server's list: {kept}");
    // Nothing missing from a download is taken for deleted unless the download is whole.
    assert!(
        result.events.iter().all(|d| d.events.len() == LISTED || !d.complete),
        "a cut read is never whole: {:?}",
        result.events.iter().map(|d| (&d.calendar, d.events.len(), d.complete)).collect::<Vec<_>>()
    );
    assert!(result.events.iter().any(|d| !d.complete), "the read was cut");
    assert!(result.events.iter().all(|d| d.gone.is_empty()), "no series is said gone");
    // Every event it kept is whole of itself: the budget stops reads, it doesn't cut them.
    assert!(result.events.iter().flat_map(|d| &d.events).all(|e| e.description.len() == 100_000), "kept events are complete");
}

/// The run's event budget counts events as well as bytes, and everything kept of an event —
/// attendees too, not its notes alone.
#[test]
fn the_event_budget_counts_events_and_everything_kept_of_them() {
    let mut room = EventsRoom::new();
    let small = RemoteEvent::default();
    assert!((0..MAX_EVENTS_RUN).all(|_| room.spend(&small)), "a run holds as many small events as it may");
    assert!(room.spent() && !room.spend(&small), "and not one more");
    let invited = |n: usize| RemoteEvent {
        attendees: (0..n)
            .map(|k| mailcraft_model::Attendee {
                address: mailcraft_model::Address::new("n".repeat(200), format!("p{k}@example.org")),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    assert!(event_bytes(&invited(500)) > event_bytes(&invited(0)) + 500 * 200, "attendees spend the budget");
    // One that doesn't fit spends the room whole: nothing more is read in the run.
    let mut room = EventsRoom { events: 10, bytes: event_bytes(&small) };
    assert!(!room.spend(&invited(1)) && room.spent() && !room.spend(&small));
    // Room left for no event at all is spent: no more is asked for (CodeRabbit on #2450).
    assert!(EventsRoom { events: 10, bytes: 0 }.spent());
    assert!(EventsRoom { events: 10, bytes: event_bytes(&small) - 1 }.spent());
    assert!(!EventsRoom { events: 10, bytes: event_bytes(&small) }.spent());
}

/// A calendar's download cut to what a download is taken with is not whole: what was cut is
/// never taken for deleted (CodeRabbit on #2411).
#[test]
fn a_download_cut_to_size_is_not_whole() {
    let full = |n: usize| EventsDownload { complete: true, events: vec![RemoteEvent::default(); n], ..Default::default() };
    let mut at_cap = full(mailcraft_model::remote::MAX_EVENTS);
    cap_download(&mut at_cap);
    assert!(at_cap.complete && at_cap.events.len() == mailcraft_model::remote::MAX_EVENTS, "a download at its size is left whole");
    let mut over = full(mailcraft_model::remote::MAX_EVENTS + 1);
    cap_download(&mut over);
    assert!(!over.complete && over.events.len() == mailcraft_model::remote::MAX_EVENTS);
}

/// A stand-in whose mailbox has a calendar and an address book of its own, one of each the owner
/// deleted elsewhere (in Deleted Items, one of them in a folder there), and that refuses to list
/// Deleted Items when `refuse_deleted`.
struct WithDeleted {
    stand_in: crate::standin::StandIn,
    refuse_deleted: bool,
}

impl WithDeleted {
    fn new(refuse_deleted: bool) -> Self {
        let stand_in = crate::standin::StandIn::new();
        {
            let mut state = stand_in.state();
            let id_of = |name: &str| state.folders.iter().find(|folder| folder.distinguished == name).map(|folder| folder.id.clone()).unwrap();
            let (top, deleted) = (id_of("msgfolderroot"), id_of("deleteditems"));
            let folder = |id: &str, parent: &str, class: &str| crate::standin::Folder {
                distinguished: String::new(),
                id: format!("AAMk{id}AAA="),
                name: id.to_owned(),
                total: 0,
                unread: 0,
                parent: parent.to_owned(),
                class: class.to_owned(),
            };
            let kept = folder("TeamDiary", &top, "IPF.Appointment");
            let gone = folder("OldDiary", &deleted, "IPF.Appointment");
            let box_of_old = folder("OldStuff", &deleted, "IPF.Note");
            let deep = folder("OldPeople", &box_of_old.id, "IPF.Contact");
            state.folders.extend([kept, gone, box_of_old, deep]);
        }
        Self { stand_in, refuse_deleted }
    }
}

impl crate::http::HttpExchange for WithDeleted {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body());
        if self.refuse_deleted && body.contains("<m:FindFolder") && body.contains(r#"Id="deleteditems""#) {
            let refused = crate::standin::response("FindFolder", &crate::standin::error_message("FindFolder", "ErrorAccessDenied"));
            return Ok(crate::http::HttpResponse::new(200, refused.into_bytes()));
        }
        self.stand_in.exchange(request).await
    }
}

fn read_with_deleted(refuse_deleted: bool) -> mailcraft_model::sync::EwsDirectoryResult {
    let exchange = WithDeleted::new(refuse_deleted);
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        url: "http://127.0.0.1/EWS/Exchange.asmx".into(),
        calendars: true,
        contacts: true,
        from: 1,
        to: 2_000_000_000,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap()
}

/// A calendar or an address book the owner deleted elsewhere lies in Deleted Items until that is
/// emptied (#2416): it is not listed as live, and the list that leaves it out is whole, so it
/// goes here as it went there.
#[test]
fn a_calendar_or_address_book_in_deleted_items_is_not_listed() {
    let result = read_with_deleted(false);
    let list = result.calendars.unwrap();
    let names: Vec<&str> = list.calendars.iter().map(|calendar| calendar.name.as_str()).collect();
    assert_eq!(names, ["", "TeamDiary"], "the main calendar and the live one");
    assert!(list.complete);
    let books: Vec<&str> = result.contacts.iter().filter_map(|download| download.folder.as_ref()).map(|book| book.name.as_str()).collect();
    assert!(!books.contains(&"OldPeople"), "{books:?}");
    assert_eq!(result.contact_listed.len(), 1, "the books were listed whole");
}

/// When which folders are in Deleted Items can't be told, nothing is left out of the list on a
/// guess, and the list is not whole: nothing goes here for not being in it.
#[test]
fn a_list_that_cant_tell_what_is_deleted_is_not_whole() {
    let result = read_with_deleted(true);
    let list = result.calendars.unwrap();
    assert!(!list.complete);
    assert!(list.calendars.iter().any(|calendar| calendar.name == "TeamDiary"));
    assert!(result.contact_listed.is_empty(), "no whole set of books is said");
}
/// A contact that doesn't fit the run's bytes is refused for itself alone: the slots stay for
/// copies that do fit and for a confirmation that hands bytes back, and the room only counts as
/// spent when the bytes left hold no contact at all (#2416, #1270 review round 36).
#[test]
fn a_contact_that_does_not_fit_leaves_the_room_for_the_ones_that_do() {
    let small = RemoteContact::default();
    let big = RemoteContact { notes: "n".repeat(1000), ..Default::default() };
    let mut room = ContactsRoom { contacts: 10, bytes: kept_bytes(&small) };
    assert!(!room.spend(&big), "a copy bigger than the bytes left fits nowhere");
    assert!(!room.spent(), "and the bytes left still hold the smallest contact");
    assert!(room.spend(&small), "the next copy of a fitting size is still kept");
    assert!(room.spent(), "its bytes spent, the room is spent");
    // Room left for no contact at all is spent.
    assert!(ContactsRoom { contacts: 10, bytes: kept_bytes(&small) - 1 }.spent());
    assert!(!ContactsRoom { contacts: 10, bytes: kept_bytes(&small) }.spent());
}

/// A directory run over `server`, for reading one account's folders and calendars.
fn directory_run<'a, E: crate::http::HttpExchange>(client: &'a crate::Client, server: &'a E) -> crate::run::Run<'a, E> {
    static CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    crate::run::Run {
        client,
        exchange: server,
        cancel: &CANCEL,
        wait: Box::leak(Box::new(|_| true)),
        shape: crate::items::Shape::Full,
        flag_lacking: false,
        preview_lacking: false,
        read_unsaid: false,
        own: Default::default(),
        reread_folders: false,
        needs_change_key: false,
        recipients_unsaid: false,
        one_at_a_time: crate::run::ONE_AT_A_TIME,
        rows_at_a_time: crate::run::ONE_AT_A_TIME,
        confirm_at_a_time: crate::run::CONFIRM_ONE_AT_A_TIME,
        page: crate::run::PAGE,
        page_said: false,
        store: crate::folder::Store::Primary,
        on_screen: &crate::run::no_folder,
        waits: 0,
    }
}

fn calendar_client() -> crate::Client {
    crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap()
}

/// As [`find_ok`], with the server's count of the whole listing alongside.
fn find_ok_total(items: &str, last: bool, total: u32) -> String {
    find_ok_text_total(items, last, &total.to_string())
}

/// As [`find_ok_total`], with the count as the server writes it: also one that isn't a number.
fn find_ok_text_total(items: &str, last: bool, total: &str) -> String {
    crate::standin::response(
        "FindItem",
        &format!(
            r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="{last}" TotalItemsInView="{total}"><t:Items>{items}</t:Items></m:RootFolder></m:FindItemResponseMessage>"#
        ),
    )
}

/// A listing walked page by page is whole only while each page leads with the entry the page
/// before ended with: after a shift the plain step ahead steps over whoever moved up, and a list
/// taken over such a shift must not say a live contact is gone (#1365 review).
#[test]
fn a_shifted_contacts_listing_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let steady = PagedContacts { book: Book::Steady };
    let mut run = directory_run(&client, &steady);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert!(whole, "pages that hold still are whole");
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2", "c-3", "c-4"], "the stepped-back entry is not kept twice");
    let shifted = PagedContacts { book: Book::Shifted };
    let mut run = directory_run(&client, &shifted);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert!(!whole, "a listing that shifted between its pages says nothing: {ids:?}");
}

/// A listing stays whole when a distribution list stands at a page boundary: the step back
/// re-lists the group itself, the raw page-boundary ids line up, and no contact moved — a
/// listing checked against the contacts alone would cry shift on every refresh and leave
/// server-side deletions unapplied (#1365 review).
#[test]
fn a_page_ending_with_a_group_is_still_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let steady = PagedContacts { book: Book::GroupAtEdge };
    let mut run = directory_run(&client, &steady);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert!(whole, "a group at the boundary is re-listed, not read as a shift: {ids:?}");
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2", "c-3"], "the group takes no contact's place");
}

/// A page that ends with a group the server gave no id can't say what its last entry was: the
/// step back overlaps an entry nobody can name, and the page after it could lead with anything —
/// a listing walked over that must not say a live contact is gone (#1365 review).
#[test]
fn a_page_ending_with_an_idless_group_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let idless = PagedContacts { book: Book::IdlessTail };
    let mut run = directory_run(&client, &idless);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert!(!whole, "the overlap with a nameless group can't be checked: {ids:?}");
}

/// A page that leads with a group the server gave no id can't confirm its overlap either: the
/// id of a later item must never stand in for the name of its first listed entry — with one,
/// the run would take a shifted listing for a steady one (#1365 review).
#[test]
fn a_page_leading_with_an_idless_group_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let idless = PagedContacts { book: Book::IdlessLead };
    let mut run = directory_run(&client, &idless);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert!(!whole, "the page's first listed entry stays nameless: {ids:?}");
}

/// A page of a single entry steps whole: the page after it starts after that entry with nothing
/// to check it against. When the server deleted the entry between the two requests, its
/// neighbour moves up and the plain step ahead goes over it — a listing walked over such a
/// boundary must not say a live contact is gone (#1270 review).
#[test]
fn a_page_of_one_entry_leaves_the_next_boundary_unverified() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let one = PagedContacts { book: Book::OneEntry };
    let mut run = directory_run(&client, &one);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-3", "c-4"], "the walk moves on rather than standing still");
    assert!(!whole, "the page after a one-entry page can't be checked against anything: {ids:?}");
}

/// A terminal page whose count promises entries past where the walk ended: an entry the server
/// counted but never put in front of the walk may still stand in the book unseen, so the listing
/// may not say what became of what it did bring (#1270 review).
#[test]
fn a_terminal_page_counting_more_than_the_walk_reached_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let lying = PagedContacts { book: Book::LyingTotal };
    let mut run = directory_run(&client, &lying);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2", "c-3", "c-4"], "what the pages did bring stands");
    assert!(!whole, "the count promises an entry no page brought: the listing says nothing about deletions: {ids:?}");
}

/// A walk that spends its page allowance without ever getting a last page: only the count can say
/// it reached the book's end. As many entries as it counted: it saw the whole book; more counted
/// than walked, or no count at all: entries no page brought may stand in the book, and the
/// listing says nothing of what became of them (CodeRabbit on #3093).
#[test]
fn a_walk_out_of_pages_is_whole_only_when_the_count_says_it_reached_the_end() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let walked = |book| {
        let server = PagedContacts { book };
        let mut run = directory_run(&client, &server);
        crate::standin::block_on(run.list_book_paged(&folder, None))
    };
    let Some(Ok((ids, listed, pages, gap))) = walked(Book::NeverEndsCounted) else { panic!("the book wasn't listed") };
    assert_eq!(pages, super::MAX_PAGES, "the walk went page after page to its allowance");
    assert_eq!(ids.len(), 2 * super::MAX_PAGES + 1, "the entries it walked stand");
    assert!(!listed, "no page said it was the last");
    assert!(!gap, "as many entries as the count says were walked: the walk reached the end");
    let Some(Ok((_, _, _, gap))) = walked(Book::NeverEndsBlind) else { panic!("the book wasn't listed") };
    assert!(gap, "a walk out of pages that never counted has no evidence of its end");
    let Some(Ok((_, _, _, gap))) = walked(Book::NeverEndsLying) else { panic!("the book wasn't listed") };
    assert!(gap, "the count promises entries no page brought: the listing says nothing about deletions");
}

/// A terminal page whose count can't be read leaves the own book without its completeness: the
/// contacts it named stand, but nothing is taken for gone on a count nobody can check (#1270
/// review).
#[test]
fn an_unreadable_total_on_the_terminal_page_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let bad = PagedContacts { book: Book::BadTotal };
    let mut run = directory_run(&client, &bad);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2", "c-3", "c-4"], "what the pages did bring stands");
    assert!(!whole, "an unreadable count is no evidence of deletions: {ids:?}");
}

/// An unreadable count on an early page is not forgotten when the terminal page's count is fine:
/// the own book isn't whole, so nothing is taken for gone from the listing (#1270 review).
#[test]
fn an_unreadable_total_on_an_early_page_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let bad = PagedContacts { book: Book::BadFirstTotal };
    let mut run = directory_run(&client, &bad);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2", "c-3", "c-4"], "what the pages did bring stands");
    assert!(!whole, "the first page's unreadable count is no evidence of deletions: {ids:?}");
}

/// The own-book reader refuses a terminal page whose count falls below the distinct contacts the
/// walk read, like the public reader: a count that doesn't even hold what the pages brought says
/// nothing about the contacts none of them brought (#1270 review).
#[test]
fn a_terminal_page_counting_fewer_contacts_than_the_walk_read_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let under = PagedContacts { book: Book::TotalUnder };
    let mut run = directory_run(&client, &under);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2", "c-3", "c-4"], "what the pages did bring stands");
    assert!(!whole, "the count holds less than the walk read: the listing says nothing about deletions: {ids:?}");
}

#[test]
fn a_fitting_contact_still_comes_after_one_that_is_too_large() {
    struct DifferentSizes;
    impl crate::http::HttpExchange for DifferentSizes {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body());
            assert!(body.contains("<m:GetItem") && body.contains(r#"Id="large""#) && body.contains(r#"Id="small""#));
            let reply: String = [("large", "x".repeat(2048)), ("small", String::new())]
                .into_iter()
                .map(|(id, notes)| {
                    format!(r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="{id}" ChangeKey="new"/><t:DisplayName>{id}</t:DisplayName><t:Body BodyType="Text">{notes}</t:Body></t:Contact></m:Items></m:GetItemResponseMessage>"#)
                })
                .collect();
            Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &reply).into_bytes()))
        }
    }

    let client = calendar_client();
    let mut run = directory_run(&client, &DifferentSizes);
    let mut room = ContactsRoom::sized(2, 1024);
    let Some(Ok((found, whole, out_of_room, _hole, missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &[("large".into(), "old".into()), ("small".into(), "old".into())],
        &mut room,
        false,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    assert!(!whole && out_of_room && missing.is_empty(), "the oversized card leaves the read incomplete, not a deletion");
    assert_eq!(found.iter().map(|contact| (contact.id.as_str(), contact.change_key.as_str())).collect::<Vec<_>>(), [("small", "new")]);
}

/// A stable own book can fill the run's room exactly and leave no slot for the confirmation of a
/// deleted contact — yet a confirmed Gone needs no slot: the confirmation asks on, and only a
/// live answer that can't be kept marks the read cut, never authorizing a removal (#1270
/// review, round 19).
#[test]
fn a_confirmation_asks_about_a_gone_contact_though_the_room_is_spent() {
    let client = calendar_client();
    let server = SlippedBetweenPages { single: true, gone: "c-9", deny: "" };
    let mut run = directory_run(&client, &server);
    let mut room = ContactsRoom::sized(0, 0);
    // (An ordinary read against the spent room: not asked for, and the read says it was cut.)
    let Some(Ok((found, whole, out_of_room, _hole, _missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &[("c-1".into(), "k".into())],
        &mut room,
        false,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    assert!(found.is_empty() && !whole && out_of_room, "an ordinary read stops at the spent room: {found:?}");
    // (The same room before a confirmation: the gone answer needs no slot.)
    let Some(Ok((found, whole, out_of_room, _hole, missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &[("c-9".into(), "k".into())],
        &mut room,
        true,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the confirmation didn't answer")
    };
    assert!(found.is_empty() && whole && !out_of_room, "the confirmed Gone costs no slot: {found:?} whole {whole} cut {out_of_room}");
    assert_eq!(missing, ["c-9".to_owned()], "the server's own gone answer names the id for the merge: {missing:?}");
    // (A live answer that can't be kept is no authorized removal: nothing comes in, and the
    // read says the room cut it.)
    let Some(Ok((found, _whole, out_of_room, _hole, _missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &[("c-1".into(), "k".into())],
        &mut room,
        true,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the confirmation didn't answer")
    };
    assert!(found.is_empty() && out_of_room, "a live contact that doesn't fit is not kept: {found:?}");
}

/// The headline case of the by-id confirmation: a listing of several pages whose seams line up
/// steps over a contact that is still there (`c-5`). The listing alone would take it for deleted;
/// its own `GetItem` says it stands, so it comes back in the book, which is whole, and the held id
/// the server answers "not found" for (`c-8`) is named gone (#3093 review).
#[test]
fn a_listing_that_steps_over_a_living_contact_confirms_it_and_the_gone_one() {
    let client = calendar_client();
    let server = SlippedBetweenPages { single: false, gone: "c-8", deny: "" };
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let held: Vec<String> = (1..=8).map(|n| format!("c-{n}")).collect();
    let mut run = directory_run(&client, &server);
    let mut room = ContactsRoom::new();
    let Some(Ok((contacts, whole, gone, walked))) = crate::standin::block_on(run.read_book(&folder, None, &mut room, Some(&held), 0, 200, &mut None))
    else {
        panic!("the book wasn't read")
    };
    let mut kept: Vec<&str> = contacts.iter().map(|c| c.id.as_str()).collect();
    kept.sort_unstable();
    assert_eq!(kept, ["c-1", "c-2", "c-3", "c-4", "c-5", "c-6", "c-7"], "the living contact the pages stepped over is in the book: {kept:?}");
    assert!(whole, "every held id was answered: the book is whole");
    assert_eq!(gone, ["c-8"], "only the id the server said it no longer has is named gone: {gone:?}");
    assert_eq!(walked, 2, "both candidates were answered");
}

/// The one book of a server (`people-1`, a listing of several pages that steps over `c-5`) as
/// `read_contacts` reads it: what it says it holds (`held`, `None` when the caller says nothing)
/// and how many lookups the confirmations may spend.
fn read_the_book<E: crate::http::HttpExchange>(server: &E, held: Option<&[&str]>, lookups: u32) -> ContactsDownload {
    let client = calendar_client();
    let mut run = directory_run(&client, server);
    run.confirm_at_a_time = lookups;
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: held.map(|ids| {
            vec![mailcraft_model::sync::BookHeld { book: String::new(), ids: ids.iter().map(|id| (*id).to_owned()).collect(), cursor: 0 }]
        }),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the book wasn't read") };
    out.contacts.into_iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the book's download")
}

/// What stops a book from being taken for whole when it isn't: the merge takes a whole listing's
/// absences for deletions, so a living contact the pages stepped over (`c-5`) must never be named
/// gone nor leave the book complete while the server hasn't answered for it (#3093 review).
fn assert_not_taken_for_whole(book: &ContactsDownload, why: &str) {
    assert!(!book.complete, "{why}: the book isn't complete");
    assert!(book.gone.is_empty(), "{why}: the living contact isn't named gone: {:?}", book.gone);
}

/// A candidate the server refuses is no answer: the book isn't complete, and the contact isn't
/// named gone.
#[test]
fn a_candidate_the_server_refuses_leaves_the_book_incomplete() {
    let book =
        read_the_book(&SlippedBetweenPages { single: false, gone: "", deny: "c-5" }, Some(&["c-1", "c-2", "c-3", "c-4", "c-5", "c-6", "c-7"]), 200);
    assert_not_taken_for_whole(&book, "refused");
    assert!(book.contacts.iter().all(|c| c.id != "c-5"), "nothing came for the refused contact");
}

/// More candidates than the book's share can ask about leave the rest unasked: the book isn't
/// complete until they are, and none is named gone. With the lookups to ask about both, it is.
#[test]
fn more_candidates_than_the_share_can_ask_leave_the_book_incomplete() {
    let held = ["c-1", "c-2", "c-3", "c-4", "c-5", "c-6", "c-7", "c-8"];
    let server = SlippedBetweenPages { single: false, gone: "", deny: "" };
    // (Two lookups: one candidate. `c-5` and `c-8` both stand on the server.)
    let book = read_the_book(&server, Some(&held), 2);
    assert_not_taken_for_whole(&book, "a share of one candidate");
    assert!(book.through, "though it was read to the end of what a run reads of it");
    assert_eq!(book.confirm_walked, 1, "the one candidate asked was walked");
    let all = read_the_book(&server, Some(&held), 200);
    assert!(all.complete, "with the lookups for both, every held id was answered");
}

/// A server that says where its folders are at (`S1`), before the book is read.
struct SaysWhereItIs(SlippedBetweenPages);
impl crate::http::HttpExchange for SaysWhereItIs {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        if String::from_utf8_lossy(request.body()).contains("<m:SyncFolderItems") {
            let said = r#"<m:SyncFolderItemsResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:SyncState>S1</m:SyncState><m:IncludesLastItemInRange>true</m:IncludesLastItemInRange><m:Changes></m:Changes></m:SyncFolderItemsResponseMessage>"#;
            return Ok(crate::http::HttpResponse::new(200, crate::standin::response("SyncFolderItems", said).into_bytes()));
        }
        self.0.exchange(request).await
    }
}

/// Where a book is at is kept only once it is whole, the confirmation of what its pages left out
/// included: kept before that, the next run would find the book unchanged and never ask about the
/// rest (#3093 with #3027).
#[test]
fn where_a_book_is_at_waits_for_its_confirmation() {
    let held = ["c-1", "c-2", "c-3", "c-4", "c-5", "c-6", "c-7", "c-8"];
    let server = |single| SaysWhereItIs(SlippedBetweenPages { single, gone: "", deny: "" });
    let part = read_the_book(&server(false), Some(&held), 2);
    assert!(!part.complete && part.delta.is_empty(), "one of two was asked about: {}", part.delta);
    let unsaid = read_the_book(&server(false), None, 200);
    assert!(!unsaid.complete && unsaid.delta.is_empty(), "nobody said what is held: {}", unsaid.delta);
    let all = read_the_book(&server(false), Some(&held), 200);
    assert!(all.complete && all.delta == "S1", "both were answered: {}", all.delta);
    let single = read_the_book(&server(true), None, 200);
    assert!(single.complete && single.delta == "S1", "one page needs no confirmation: {}", single.delta);
}

/// A server that answers the confirmation with something that can't be read — an error that isn't
/// a stop: the run goes on, the book isn't complete, and nothing is named gone.
struct UnreadableConfirm {
    book: SlippedBetweenPages,
}
impl crate::http::HttpExchange for UnreadableConfirm {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if body.contains("<m:GetItem") && body.contains(r#"Id="c-5""#) {
            return Ok(crate::http::HttpResponse::new(200, b"<not-soap".to_vec()));
        }
        self.book.exchange(request).await
    }
}

#[test]
fn a_confirmation_that_fails_without_a_stop_leaves_the_book_incomplete() {
    let server = UnreadableConfirm { book: SlippedBetweenPages { single: false, gone: "", deny: "" } };
    let book = read_the_book(&server, Some(&["c-1", "c-2", "c-3", "c-4", "c-5", "c-6", "c-7"]), 200);
    assert_not_taken_for_whole(&book, "an unreadable answer");
    assert!(book.contacts.iter().all(|c| c.id != "c-5"), "nothing came for the contact whose answer failed");
}

/// A caller that doesn't say what the mailbox holds (`held == None`) gets no deletion authority
/// from a listing of several pages: nothing is asked, the book isn't complete.
#[test]
fn a_listing_of_several_pages_without_held_ids_is_not_complete() {
    let book = read_the_book(&SlippedBetweenPages { single: false, gone: "", deny: "" }, None, 200);
    assert_not_taken_for_whole(&book, "no held ids");
    // (The control: the same book on one page is whole whatever the caller says.)
    let whole = read_the_book(&SlippedBetweenPages { single: true, gone: "", deny: "" }, None, 200);
    assert!(whole.complete, "a listing of one page needs no confirmation");
    assert!(book.through && whole.through, "both were read through");
}

/// Two books, each a listing of several pages that steps over `c-5`, and held ids the pages leave
/// out (`c-5` stands, `c-8` too): the confirmation of the first book that asks for them stops.
struct StopsOnFirstConfirm {
    stand_in: crate::standin::StandIn,
}
impl crate::http::HttpExchange for StopsOnFirstConfirm {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if body.contains("<m:GetItem") && body.contains(r#"Id="c-5""#) {
            return Err(crate::http::TransportError::Unreachable);
        }
        if body.contains("<m:FindFolder") && body.contains(r#"Id="msgfolderroot""#) {
            let reply = self.stand_in.exchange(request).await?;
            let text = String::from_utf8_lossy(reply.body()).into_owned();
            let extra = r#"<t:ContactsFolder><t:FolderId Id="ab-2" ChangeKey="k-9"/><t:DisplayName>Second</t:DisplayName><t:FolderClass>IPF.Contact</t:FolderClass></t:ContactsFolder>"#;
            let text = text.replace("<t:Folders/>", "<t:Folders></t:Folders>");
            if let Some(at) = text.find("</t:Folders>") {
                let text = format!("{}{extra}{}", &text[..at], &text[at..]);
                return Ok(crate::http::HttpResponse::new(200, text.into_bytes()));
            }
            return Ok(reply);
        }
        SlippedBetweenPages { single: false, gone: "", deny: "" }.exchange(request).await
    }
}

/// A stop in one book's confirmation ends the run, and the book still waiting for its own can't
/// be complete: it is published with the stop, not whole, naming nothing gone — what the merge
/// would otherwise take for a deletion (#3093 review).
#[test]
fn a_stop_in_one_books_confirmation_leaves_every_waiting_book_incomplete() {
    let client = calendar_client();
    let server = StopsOnFirstConfirm { stand_in: crate::standin::StandIn::new() };
    let mut run = directory_run(&client, &server);
    let held: Vec<String> = (1..=8).map(|n| format!("c-{n}")).collect();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![
            mailcraft_model::sync::BookHeld { book: String::new(), ids: held.clone(), cursor: 0 },
            mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: held, cursor: 0 },
        ]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let stopped = crate::standin::block_on(run.read_contacts(&request, None, &mut out));
    assert!(matches!(stopped, Some(Err(Asked::Stop(_)))), "the run is stopped");
    // (The books that hold ids: the main one, whose confirmation stopped, and the second, whose
    // confirmation is still to come.)
    let waiting: Vec<&ContactsDownload> =
        out.contacts.iter().filter(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty() || f.id == "ab-2")).collect();
    assert_eq!(waiting.len(), 2, "both books are published with the stop");
    for book in waiting {
        assert!(!book.through, "nor was either read through");
        assert_not_taken_for_whole(book, "a book that has its confirmation to come or stopped in it");
    }
}

/// A confirmation that settled nothing says so, whatever else: no copies and no removals, and the
/// book it belongs to doesn't come out whole.
#[test]
fn an_unsettled_confirmation_settles_no_book() {
    let confirmed = Confirmed::unsettled(3);
    assert!(!confirmed.settled && confirmed.contacts.is_empty() && confirmed.gone.is_empty());
    assert_eq!(confirmed.walked, 3, "what it walked stays walked");
    let mut download = ContactsDownload { complete: true, ..Default::default() };
    confirmed.apply_to(&mut download, true, "S1".into());
    assert!(!download.complete, "a read that was whole is not once its confirmation settled nothing");
}

/// A server that answers for contacts `c-8` ("not found") and then, for `c-9` asked alone, can't
/// be reached: a stop in the middle of the confirmations.
struct StopsMidConfirm;

impl crate::http::HttpExchange for StopsMidConfirm {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if body.contains("<m:GetFolder") || body.contains("<m:FindFolder") {
            return SlippedBetweenPages { single: false, gone: "", deny: "" }.exchange(request).await;
        }
        if body.contains("<m:FindItem") {
            // (A book of three in two pages that line up at the seam.)
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next().and_then(|n| n.parse().ok())).unwrap_or(0);
            let item = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
            let xml = if offset == 0 {
                find_ok_total(&["c-1", "c-2"].map(item).concat(), false, 3)
            } else {
                find_ok_total(&["c-2", "c-3"].map(item).concat(), true, 3)
            };
            return Ok(crate::http::HttpResponse::new(200, xml.into_bytes()));
        }
        let ids: Vec<String> = body.split(r#"Id="c-"#).skip(1).map(|rest| rest.chars().take_while(|c| c.is_ascii_digit()).collect()).collect();
        if ids == ["9"] {
            return Err(crate::http::TransportError::Unreachable);
        }
        let row = |n: &str| {
            if ids.len() > 1 && (n == "8" || n == "9") {
                // (Asked together, the two settle nothing: each is asked again alone.)
                r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Not now.</m:MessageText><m:ResponseCode>ErrorAccessDenied</m:ResponseCode></m:GetItemResponseMessage>"#.to_owned()
            } else if n == "8" {
                r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorItemNotFound</m:ResponseCode></m:GetItemResponseMessage>"#
                    .to_owned()
            } else {
                format!(
                    r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-{n}" ChangeKey="k"/><t:DisplayName>Person {n}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                )
            }
        };
        let messages: String = ids.iter().map(|n| row(n)).collect();
        Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()))
    }
}

/// A stop partway through the confirmations ends the run, but what it had is not lost: the
/// download is the incomplete read it is, with only the id the server already said it no longer
/// has named gone, the contacts the main read brought carried, and the positions answered so far
/// kept in the window's step (#3093 review).
#[test]
fn a_stop_partway_through_the_confirmations_carries_what_the_run_had() {
    let client = calendar_client();
    let mut run = directory_run(&client, &StopsMidConfirm);
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![mailcraft_model::sync::BookHeld {
            book: String::new(),
            ids: ["c-1", "c-2", "c-3", "c-8", "c-9"].iter().map(|s| s.to_string()).collect(),
            cursor: 0,
        }]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let stopped = crate::standin::block_on(run.read_contacts(&request, None, &mut out));
    assert!(matches!(stopped, Some(Err(Asked::Stop(_)))), "the run is stopped");
    let book =
        out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the book's download is published with the stop");
    assert!(!book.complete, "a stopped read is not whole");
    assert_eq!(book.gone, ["c-8"], "only the first confirmation's word is named: {:?}", book.gone);
    let mut kept: Vec<&str> = book.contacts.iter().map(|c| c.id.as_str()).collect();
    kept.sort_unstable();
    assert_eq!(kept, ["c-1", "c-2", "c-3"], "what the main read brought is carried across the stop: {kept:?}");
    assert_eq!(book.confirm_walked, 1, "the one position answered before the stop stays walked");
    assert!(!out.contact_listed.is_empty(), "the inventory of books the listing settled is published with the stop");
}

/// Two books of three contacts more than one request asks for: the main one, and `ab-2`, whose
/// second request for contacts finds the server gone when it `Stops`, whose every contact the
/// server refuses when it `Refuses`, or whose list is just the `Lists` given: the first one, then
/// the second.
struct TwoLongBooks {
    folders: TwoHeldBooks,
    second: SecondBook,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SecondBook {
    Answers,
    Stops,
    Refuses,
    Lists([List; 2]),
}

/// One page of a list: the contacts it names, whether it says it is the last, and the count.
type List = (&'static [&'static str], bool, Option<u32>);

impl crate::http::HttpExchange for TwoLongBooks {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let ok = |xml: String| Ok(crate::http::HttpResponse::new(200, xml.into_bytes()));
        if body.contains("<m:FindItem") {
            let book = if body.contains(r#"Id="ab-2""#) { "b" } else { "a" };
            if let (SecondBook::Lists([first, second]), "b") = (self.second, book) {
                let (ids, last, total) = if body.contains(r#"Offset="0""#) { first } else { second };
                let rows: String = ids.iter().map(|id| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#)).collect();
                return ok(total.map_or_else(|| find_ok(&rows, last), |total| find_ok_total(&rows, last, total)));
            }
            let count = directory::GET_BATCH + 3;
            let rows: String = (0..count).map(|n| format!(r#"<t:Contact><t:ItemId Id="{book}-{n}" ChangeKey="k"/></t:Contact>"#)).collect();
            return ok(find_ok_total(&rows, true, u32::try_from(count).unwrap()));
        }
        if body.contains("<m:GetItem") {
            if self.second == SecondBook::Stops && body.contains(&format!(r#"Id="b-{}""#, directory::GET_BATCH)) {
                return Err(crate::http::TransportError::Unreachable);
            }
            let ids = body.split(r#"ItemId Id=""#).skip(1).filter_map(|rest| rest.split('"').next());
            let rows: String = ids
                .map(|id| {
                    if self.second == SecondBook::Refuses && id.starts_with("b-") {
                        return r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorAccessDenied</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#.to_owned();
                    }
                    format!(
                        r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                    )
                })
                .collect();
            return ok(crate::standin::response("GetItem", &rows));
        }
        self.folders.exchange(request).await
    }
}

/// Each book says for itself whether it was read through: not one whose read was stopped after its
/// first contacts, though the one before it was; not one of which the server refused every contact,
/// or whose list broke off, moved or contradicts itself; and not one left out because the run had
/// no room left by then. One the room ran out in was read all the same: no later run need read more
/// of it (benandez and CodeRabbit on #3093).
#[test]
fn each_book_says_whether_it_was_read_through() {
    const NONE: List = (&[], true, None);
    let (batch, long) = (directory::GET_BATCH, directory::GET_BATCH + 3);
    // (What becomes of the second book, the room, and what is said of the two.)
    let cases = [
        (SecondBook::Answers, usize::MAX, [(true, long), (true, long)]),
        (SecondBook::Stops, usize::MAX, [(true, long), (false, batch)]),
        (SecondBook::Answers, long, [(true, long), (false, 0)]),
        (SecondBook::Answers, long + 1, [(true, long), (true, 1)]),
        (SecondBook::Refuses, usize::MAX, [(true, long), (false, 0)]),
        // (Empty; and empty, but with more counted, or not said to be all.)
        (SecondBook::Lists([(&[], true, Some(0)), NONE]), usize::MAX, [(true, long), (true, 0)]),
        (SecondBook::Lists([(&[], true, Some(5)), NONE]), usize::MAX, [(true, long), (false, 0)]),
        (SecondBook::Lists([(&[], false, None), NONE]), usize::MAX, [(true, long), (false, 0)]),
        // (Two pages that meet, and a list never said to end that is as long as counted.)
        (SecondBook::Lists([(&["b-1", "b-2"], false, Some(3)), (&["b-2", "b-3"], true, Some(3))]), usize::MAX, [(true, long), (true, 3)]),
        (SecondBook::Lists([(&["b-1"], false, Some(1)), (&[], false, Some(1))]), usize::MAX, [(true, long), (true, 1)]),
        // (Pages of one, which can't be checked against each other: only the count says that is all.)
        (SecondBook::Lists([(&["b-1"], false, Some(2)), (&["b-2"], true, Some(2))]), usize::MAX, [(true, long), (true, 2)]),
        (SecondBook::Lists([(&["b-1"], false, None), (&["b-2"], true, None)]), usize::MAX, [(true, long), (false, 2)]),
        // (One that breaks off, counts more or fewer than it brings, counts anew, has pages that
        // don't meet, and names one again.)
        (SecondBook::Lists([(&["b-1"], false, None), (&[], false, None)]), usize::MAX, [(true, long), (false, 1)]),
        (SecondBook::Lists([(&["b-1", "b-2"], true, Some(3)), NONE]), usize::MAX, [(true, long), (false, 2)]),
        (SecondBook::Lists([(&["b-1", "b-2"], true, Some(1)), NONE]), usize::MAX, [(true, long), (false, 2)]),
        (SecondBook::Lists([(&["b-1", "b-2"], false, Some(3)), (&["b-2", "b-3"], true, Some(4))]), usize::MAX, [(true, long), (false, 3)]),
        (SecondBook::Lists([(&["b-1", "b-2"], false, None), (&["b-3", "b-4"], true, None)]), usize::MAX, [(true, long), (false, 4)]),
        (SecondBook::Lists([(&["b-1", "b-2"], false, None), (&["b-2", "b-1", "b-3"], true, None)]), usize::MAX, [(true, long), (false, 3)]),
    ];
    for (second, contacts, said) in cases {
        let client = calendar_client();
        let server = TwoLongBooks { folders: TwoHeldBooks { stand_in: crate::standin::StandIn::new() }, second };
        let mut run = directory_run(&client, &server);
        let request = mailcraft_model::sync::EwsDirectoryRequest {
            account: 1,
            email: "ada@example.org".into(),
            contacts: true,
            read_at: 1,
            ..Default::default()
        };
        let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
        let room = ContactsRoom { contacts, bytes: usize::MAX };
        let ended = crate::standin::block_on(run.read_contacts_in(&request, None, &mut out, room)).expect("it ends");
        assert_eq!(ended.is_err(), second == SecondBook::Stops);
        let of = |book: &str| {
            let download = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id == book)).expect("the book is told");
            (download.through, download.contacts.len())
        };
        assert_eq!([of(""), of("ab-2")], said, "the second {second:?}, room for {contacts}");
    }
}

/// A walk out of a run's pages is read through only when the count says the pages were all the
/// book has; a tail the count holds back is no read through, and neither is a listing whose pages
/// contradicted one another, brought more than are counted, or came in two parts of which only one
/// is read: the next read may do better (CodeRabbit on #3093).
#[test]
fn a_list_without_an_end_is_read_through_unless_it_contradicts_itself() {
    struct Endless(&'static str);
    impl crate::http::HttpExchange for Endless {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            if !body.contains("<m:FindItem") {
                return TwoLongBooks { folders: TwoHeldBooks { stand_in: crate::standin::StandIn::new() }, second: SecondBook::Answers }
                    .exchange(request)
                    .await;
            }
            let from: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            let row = |n: u32| {
                let kind = if self.0 == "fewer, of lists" && n > 0 { "DistributionList" } else { "Contact" };
                format!(r#"<t:{kind}><t:ItemId Id="a-{n}" ChangeKey="k"/></t:{kind}>"#)
            };
            let rows: String = (from..from + 2).map(row).collect();
            let total = match self.0 {
                "count" if from == 3 => 9_001,
                "fewer" | "fewer, of lists" => 100,
                // (One entry more walked than there are whole pages: the last page steps by one,
                // and the count says the walk saw every entry.)
                "just" => super::MAX_PAGES as u32 + 1,
                _ => 9_000,
            };
            let mut page = find_ok_total(&rows, false, total);
            if from == 3 && self.0 == "unreadable" {
                page = find_ok_text_total(&rows, false, "many");
            }
            if from == 3 && self.0 == "split" {
                page = page.replace("</t:Items>", r#"</t:Items><t:Items><t:Contact><t:ItemId Id="lost" ChangeKey="k"/></t:Contact></t:Items>"#);
            }
            Ok(crate::http::HttpResponse::new(200, page.into_bytes()))
        }
    }
    for (fault, through) in
        [("", false), ("just", true), ("count", false), ("fewer", false), ("fewer, of lists", false), ("unreadable", false), ("split", false)]
    {
        let book = read_the_book(&Endless(fault), None, 0);
        assert!(!book.complete && !book.contacts.is_empty());
        assert_eq!(book.through, through, "{fault}");
    }
}

/// A stand-in server that answers everything as the stand-in does, except that an address book's
/// contacts can't be listed: the server is gone by then.
struct GoneForContacts {
    stand_in: crate::standin::StandIn,
}
impl crate::http::HttpExchange for GoneForContacts {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        // (The stand-in's address book is the folder whose id ends in 101.)
        if body.contains("<m:FindItem") && body.contains("000101+Tk") {
            return Err(crate::http::TransportError::Unreachable);
        }
        self.stand_in.exchange(request).await
    }
}

/// The calendars are read before the address books: a stop in the books leaves the inventory of
/// calendars as it was read — whole — so Send/Receive can still reconcile it; a stop in the
/// calendars themselves doesn't (CodeRabbit on #3093).
#[test]
fn a_stop_in_the_address_books_leaves_the_calendar_inventory_whole() {
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let exchange = GoneForContacts { stand_in: crate::standin::StandIn::new() };
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        url: "http://127.0.0.1/EWS/Exchange.asmx".into(),
        calendars: true,
        contacts: true,
        from: 1,
        to: 2_000_000_000,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    assert!(result.errors.iter().any(|e| e.contains("reach the server")), "the run was stopped in the books: {:?}", result.errors);
    let list = result.calendars.expect("the calendars were read before the stop");
    assert!(list.complete, "a stop after the calendars leaves their inventory whole");
}

/// The server is gone when it is asked where a folder is at, the first thing asked of a calendar.
struct GoneWhenAsked(crate::standin::StandIn);
impl crate::http::HttpExchange for GoneWhenAsked {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        if String::from_utf8_lossy(request.body()).contains("<m:SyncFolderItems") {
            return Err(crate::http::TransportError::Unreachable);
        }
        self.0.exchange(request).await
    }
}

/// A run that stops there has listed only some of the calendars: the list isn't whole, or those it
/// didn't reach would be taken for gone (#3093 with #3027).
#[test]
fn a_stop_while_asking_where_a_calendar_is_at_leaves_their_list_incomplete() {
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new(crate::standin::AUTHORIZATION)).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        url: "http://127.0.0.1/EWS/Exchange.asmx".into(),
        calendars: true,
        from: 1,
        to: 2_000_000_000,
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let server = GoneWhenAsked(crate::standin::StandIn::new());
    let result = crate::standin::block_on(sync_directory(&client, &server, &request, &cancel, &mut |_| true)).unwrap();
    assert!(result.errors.iter().any(|e| e.contains("reach the server")), "the run was stopped: {:?}", result.errors);
    let list = result.calendars.expect("what was listed of the calendars is carried");
    assert!(!list.complete, "a list stopped part way is not whole: {list:?}");
}

/// A batch whose rows say "not found" for one contact and refuse the other identifies neither
/// row; re-read alone, the first says the server no longer has it — and that word is named to
/// the caller by id even though the sibling's refusal leaves the read a hole. With all its
/// siblings standing, the re-read "not found" costs the read nothing at all: the matched
/// success stays and the read stays whole (#1270 review round 21).
#[test]
fn a_confirmed_gone_stands_in_the_answer_though_its_batch_sibling_refused() {
    let client = calendar_client();
    let server = SlippedBetweenPages { single: true, gone: "c-9", deny: "c-1" };
    let mut run = directory_run(&client, &server);
    let mut room = ContactsRoom::new();
    let Some(Ok((found, whole, _cut, hole, missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &[("c-9".into(), "k".into()), ("c-1".into(), "k".into())],
        &mut room,
        true,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    assert!(found.is_empty(), "neither contact came: {found:?}");
    assert!(!whole && hole, "the refused contact leaves a hole: whole {whole} hole {hole}");
    assert_eq!(missing, ["c-9".to_owned()], "the re-read gone is named for the merge: {missing:?}");
    // (With the batch's other row standing, the settled "not found" is the server's own word:
    // the success stands, the id is named, and the read stays whole.)
    let mut room = ContactsRoom::new();
    let Some(Ok((found, whole, _cut, hole, missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &[("c-9".into(), "k".into()), ("c-2".into(), "k".into())],
        &mut room,
        true,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    assert_eq!(found.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c-2"], "the matched success stands: {found:?}");
    assert!(whole && !hole, "a settled not-found is the server's own word, not a hole: whole {whole} hole {hole}");
    assert_eq!(missing, ["c-9".to_owned()], "and the gone id is still named: {missing:?}");
}

/// The step back overlaps one entry, so only the page's first row may repeat it: a repeat
/// further inside the page says the listing moved between the requests — the head seam lines up,
/// and only the row-by-row look hears that somebody moved up and was stepped over (#1270,
/// #1365 reviews).
#[test]
fn a_repeat_inside_the_page_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "People".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let shifted = PagedContacts { book: Book::RepeatInside };
    let mut run = directory_run(&client, &shifted);
    let Some(Ok((ids, whole))) = crate::standin::block_on(run.list_book(&folder, None)) else { panic!("the book wasn't listed") };
    assert!(!whole, "a contact listed twice inside the pages says the listing moved: {ids:?}");
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2", "c-3", "c-4"], "the contacts the walk brought still stand");
}

/// A listing is held to the count its pages report: two pages counting one listing differently
/// contradict each other the way a mid-walk shift does, even when the last page's count is
/// exactly backed by what the walk came with — and a last page that says no count at all must
/// not erase the count an earlier page gave (#1270 review round 28).
#[test]
fn a_listing_whose_pages_report_different_totals_is_not_whole() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-1").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    fn listed_with<E: crate::http::HttpExchange>(client: &crate::Client, server: &E, folder: &crate::folder::FolderInfo) -> (Vec<String>, bool) {
        let mut run = directory_run(client, server);
        let Some(Ok((ids, listed, ..))) = crate::standin::block_on(run.list_book_paged(folder, None)) else { panic!("the book wasn't listed") };
        (ids.into_iter().map(|(id, _)| id).collect(), listed)
    }
    // (Pages that agree about the count of four: the walk holds four contacts and the count
    // backs that up - the listing is whole.)
    let (ids, listed) = listed_with(&client, &ShiftingTotals { first: "4", last: Some("4"), last_rows: &["c-2", "c-3", "c-4"] }, &folder);
    assert_eq!(ids, ["c-1", "c-2", "c-3", "c-4"]);
    assert!(listed, "pages that agree about the count leave the listing whole");
    // (The last page counts four and the walk holds four - its word settles nothing by itself.
    // The first page counted two: the pages contradict each other, which is what a listing
    // that moved mid-walk looks like.)
    let (_ids, listed) = listed_with(&client, &ShiftingTotals { first: "2", last: Some("4"), last_rows: &["c-2", "c-3", "c-4"] }, &folder);
    assert!(!listed, "two pages counting one listing differently say the listing moved: {_ids:?}");
    // (The first page counted three; the last page brings one contact and says no count at all:
    // its silence must not erase the count the walk is held to - one short of three, somebody
    // moved.)
    let (_ids, listed) = listed_with(&client, &ShiftingTotals { first: "3", last: None, last_rows: &["c-2"] }, &folder);
    assert!(!listed, "a last page without a count must not erase the first page's: {_ids:?}");
}

/// The own book's walk checks its page seams by the raw rows, not only by the contacts it keeps:
/// a distribution list back again away from the step-back row shows the listing moved between the
/// two requests — a contact moved up with it, and the walk that trusts its kept contacts alone
/// would call the shifted listing whole (#1270 review round 28).
#[test]
fn a_relisted_distribution_list_away_from_the_seam_cuts_the_own_listing() {
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let mut run = directory_run(&client, &ListsAcrossSeam);
    let Some(Ok((ids, listed, ..))) = crate::standin::block_on(run.list_book_paged(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-3"], "the contact the pages brought stands");
    assert!(!listed, "a distribution list back away from the step back says the listing moved");
}

/// The raw rows of a listing live under a byte budget: a book of page on page of 1,024-byte
/// distribution-list ids could else make one walk hold a hundred megabytes of ids it keeps
/// nothing of. Past the budget the walk stops retaining rows - and says the listing isn't
/// whole, so no absence follows from it (#1270 review round 32). The distinct ids cross the
/// budget here, without counting the seam's repeats (#1270 review round 33).
#[test]
fn rows_past_the_raw_budget_leave_the_own_listing_incomplete() {
    struct RowsPastTheBudget;
    impl crate::http::HttpExchange for RowsPastTheBudget {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            // (Ids of exactly the longest the reader takes: the two full pages of distinct ids
            // leave one place in the budget, and the last page's new rows cross it.)
            let row = |n: u32| format!(r#"<t:DistributionList><t:ItemId Id="g-{:04x}{}" ChangeKey="k"/></t:DistributionList>"#, n, "0".repeat(1_018));
            let xml = if offset == 0 {
                find_ok_text_total(&(0..512).map(row).collect::<String>(), false, "1026")
            } else if offset == 511 {
                // (Leading with the page before's last, as the step back asks.)
                find_ok_text_total(&(511..1_023).map(row).collect::<String>(), false, "1026")
            } else {
                find_ok_text_total(
                    &[row(1_022), row(1_023), row(1_024), r#"<t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact>"#.to_owned()].concat(),
                    true,
                    "1026",
                )
            };
            Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
        }
    }
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let mut run = directory_run(&client, &RowsPastTheBudget);
    let Some(Ok((ids, listed, ..))) = crate::standin::block_on(run.list_book_paged(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-3"], "the contact the pages brought stands");
    assert!(!listed, "a walk that stopped retaining raw rows says nothing of what the book holds");
}

/// The seam's expected repeat is a row the walk already holds: it costs no byte of the raw
/// budget, so a stable listing whose distinct ids fit stays whole however many pages it
/// steps back across (#1270 review round 33).
#[test]
fn a_stable_seam_repeat_spends_no_raw_budget() {
    struct SeamRepeatsWithinBudget;
    impl crate::http::HttpExchange for SeamRepeatsWithinBudget {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            // (1,023 distinct 1,024-byte ids and the short contact fit the 1 MiB budget with
            // one id spare; the two seam repeats are what an over-charging walk would trip on.)
            let row = |n: u32| format!(r#"<t:DistributionList><t:ItemId Id="g-{:04x}{}" ChangeKey="k"/></t:DistributionList>"#, n, "0".repeat(1_018));
            let xml = if offset == 0 {
                find_ok_text_total(&(0..512).map(row).collect::<String>(), false, "1024")
            } else if offset == 511 {
                find_ok_text_total(&(511..1_023).map(row).collect::<String>(), false, "1024")
            } else {
                find_ok_text_total(&[row(1_022), r#"<t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact>"#.to_owned()].concat(), true, "1024")
            };
            Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
        }
    }
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let mut run = directory_run(&client, &SeamRepeatsWithinBudget);
    let Some(Ok((ids, listed, ..))) = crate::standin::block_on(run.list_book_paged(&folder, None)) else { panic!("the book wasn't listed") };
    assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["c-3"], "the contact the pages brought stands");
    assert!(listed, "the distinct ids fit the budget and the seam's repeats cost nothing");
}

/// The raw-id budget withholds what the pages could say about their steadiness - and the next
/// refresh hits the very same cutoff, so a deleted contact would never get its confirmation
/// from a listing that must stay no authority on absence. The ids the walk left out are asked
/// for by their own id anyway: each one-item answer is that id's word, and its "not found"
/// carries the deletion forward while the book stays not whole (#1270 review round 33).
#[test]
fn a_raw_budget_cut_walk_still_confirms_the_left_out_contacts() {
    struct BudgetCutWalk;
    impl crate::http::HttpExchange for BudgetCutWalk {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            if body.contains("<m:GetItem") {
                let contact = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact>"#);
                let row = |inner: String| {
                    format!(
                        r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>{inner}</m:Items></m:GetItemResponseMessage>"#
                    )
                };
                let gone_row = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorItemNotFound</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#;
                let messages = if body.contains(r#"Id="c-gone""#) && body.contains(r#"Id="c-stands""#) {
                    format!("{gone_row}{}", row(contact("c-stands")))
                } else if body.contains(r#"Id="c-gone""#) {
                    gone_row.to_owned()
                } else if body.contains(r#"Id="c-stands""#) {
                    row(contact("c-stands"))
                } else {
                    row(contact("c-3"))
                };
                return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()));
            }
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            let row = |n: u32| format!(r#"<t:DistributionList><t:ItemId Id="g-{:04x}{}" ChangeKey="k"/></t:DistributionList>"#, n, "0".repeat(1_018));
            let xml = if offset == 0 {
                find_ok_text_total(&(0..512).map(row).collect::<String>(), false, "1026")
            } else if offset == 511 {
                find_ok_text_total(&(511..1_023).map(row).collect::<String>(), false, "1026")
            } else {
                // (Distinct ids crossing the budget on the last page, as in the walk test above.)
                find_ok_text_total(
                    &[row(1_022), row(1_023), row(1_024), r#"<t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact>"#.to_owned()].concat(),
                    true,
                    "1026",
                )
            };
            Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
        }
    }
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let mut run = directory_run(&client, &BudgetCutWalk);
    let mut room = ContactsRoom::new();
    let held = ["c-3".to_owned(), "c-gone".to_owned(), "c-stands".to_owned()];
    let Some(Ok((_contacts, whole, gone, _walked))) =
        crate::standin::block_on(run.read_book(&folder, None, &mut room, Some(&held), 0, crate::run::CONFIRM_ONE_AT_A_TIME as usize, &mut None))
    else {
        panic!("the book wasn't read")
    };
    assert!(!whole, "the budget still withholds the listing's word: the book isn't whole");
    assert!(gone.iter().any(|g| g == "c-gone"), "the contacts the walk left out are asked about on their own: {gone:?}");
    assert!(!gone.iter().any(|g| g == "c-stands"), "and one the server has is not gone: {gone:?}");
}

/// A middle of the walk says its piece: the first page splits its payload over two `Items`
/// containers and the walk never returns to it — a later clean last page must not make the
/// listing whole again. The flag is told per page; only the last one's accumulation made a split
/// first page invisible once its own answer came clean (#1270 review round 34).
#[test]
fn a_split_first_page_is_not_mended_by_a_clean_last_page() {
    struct SplitFirstPage;
    impl crate::http::HttpExchange for SplitFirstPage {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            let contact = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
            if body.contains("<m:GetItem") {
                let row = |id: &str| {
                    format!(
                        r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                    )
                };
                let id = ["c-a", "c-b", "c-c", "c-hidden"].into_iter().find(|id| body.contains(&format!(r#"Id="{id}""#))).unwrap_or("c-a");
                return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &row(id)).into_bytes()));
            }
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            let xml = if offset == 0 {
                // (Two containers in one answer: the walk reads one of them and can't tell which
                // one holds the listing.)
                crate::standin::response(
                    "FindItem",
                    &format!(
                        r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="false" TotalItemsInView="3"><t:Items>{}{}</t:Items><t:Items>{}</t:Items></m:RootFolder></m:FindItemResponseMessage>"#,
                        contact("c-a"),
                        contact("c-b"),
                        contact("c-hidden"),
                    ),
                )
            } else {
                find_ok_total(&format!("{}{}", contact("c-b"), contact("c-c")), true, 3)
            };
            Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
        }
    }
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let mut run = directory_run(&client, &SplitFirstPage);
    let mut room = ContactsRoom::new();
    // (c-hidden stands in the split page's unread container; the by-id question answers it alive.)
    let held = ["c-hidden".to_owned()];
    let Some(Ok((contacts, whole, gone, _walked))) =
        crate::standin::block_on(run.read_book(&folder, None, &mut room, Some(&held), 0, crate::run::CONFIRM_ONE_AT_A_TIME as usize, &mut None))
    else {
        panic!("the book wasn't read")
    };
    assert!(!whole, "the clean last page doesn't mend the split first one: whole {whole}");
    let kept: Vec<&str> = contacts.iter().map(|c| c.id.as_str()).collect();
    assert!(kept.contains(&"c-a") && kept.contains(&"c-c"), "the contacts the walk did bring stand: {kept:?}");
    assert!(!gone.iter().any(|g| g == "c-hidden"), "the confirmed live contact is not gone: {gone:?}");
}

/// An answer that carries a contact nobody asked for leaves a gap the retries can't close:
/// every asked id may settle on its own afterwards, yet the stranger's word - maybe the very
/// contact the listing left out while it still stands on the server - is lost in them, and the
/// read isn't whole (#1270 review round 32).
#[test]
fn an_answer_with_a_stranger_row_leaves_the_read_not_whole() {
    struct BatchWithStranger;
    impl crate::http::HttpExchange for BatchWithStranger {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            let contact = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact>"#);
            let row = |inner: String| {
                format!(
                    r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>{inner}</m:Items></m:GetItemResponseMessage>"#
                )
            };
            let messages = if body.contains(r#"Id="c-1""#) && body.contains(r#"Id="c-2""#) {
                // (Both asked ones - and a third the read didn't ask for.)
                format!("{}{}{}", row(contact("c-1")), row(contact("c-2")), row(contact("c-9")))
            } else if body.contains(r#"Id="c-1""#) {
                row(contact("c-1"))
            } else {
                row(contact("c-2"))
            };
            Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()))
        }
    }
    let client = calendar_client();
    let mut run = directory_run(&client, &BatchWithStranger);
    let ids = [("c-1".to_owned(), "k".to_owned()), ("c-2".to_owned(), "k".to_owned())];
    let mut room = ContactsRoom::new();
    let Some(Ok((found, whole, _cut, _hole, _missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &ids,
        &mut room,
        false,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    assert_eq!(found.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c-1", "c-2"], "both asked contacts came");
    assert!(!whole, "the stranger's word is lost in the retries: the book isn't taken as settled");
}

/// The same gap hides in an answer whose row count matches the ask: c-1's row carries c-9 in a
/// second `m:Items` container. `sole_items` rejects the row and the one-at-a-time retry brings
/// c-1 clean — every asked id settles on its own, and only the extra-payload flag remembers
/// that c-9's word went unread (#1270 review round 33).
#[test]
fn a_second_items_container_in_a_contact_row_leaves_the_read_not_whole() {
    struct BatchWithHiddenStranger;
    impl crate::http::HttpExchange for BatchWithHiddenStranger {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            let contact = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact>"#);
            let row = |inner: String| {
                format!(
                    r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>{inner}</m:Items></m:GetItemResponseMessage>"#
                )
            };
            let messages = if body.contains(r#"Id="c-1""#) && body.contains(r#"Id="c-2""#) {
                // (One row per asked contact - and c-1's row carries c-9 in a second
                // container, so the count still matches the ask.)
                format!(
                    r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items>{}</m:Items><m:Items>{}</m:Items></m:GetItemResponseMessage>{}"#,
                    contact("c-1"),
                    contact("c-9"),
                    row(contact("c-2"))
                )
            } else if body.contains(r#"Id="c-1""#) {
                row(contact("c-1"))
            } else {
                row(contact("c-2"))
            };
            Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()))
        }
    }
    let client = calendar_client();
    let mut run = directory_run(&client, &BatchWithHiddenStranger);
    let ids = [("c-1".to_owned(), "k".to_owned()), ("c-2".to_owned(), "k".to_owned())];
    let mut room = ContactsRoom::new();
    let Some(Ok((found, whole, _cut, _hole, _missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &ids,
        &mut room,
        false,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    // (c-2 settles on the batch, c-1 only through its retry — order is the read's, not the ask's.)
    let ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
    assert!(ids.contains(&"c-1") && ids.contains(&"c-2") && ids.len() == 2, "both asked contacts came: {ids:?}");
    assert!(!whole, "the count matched, yet a second container hid a stranger: the book isn't taken as settled");
}

/// A batch whose rows settle nothing gets read again one at a time - and a confirmation read
/// spends the allowance held apart for confirmations: the run's ordinary one-at-a-time budget
/// can be spent before this book gets its turn (the calendars' reads take it), which must not
/// leave the book's deletions unconfirmable. The ordinary read with no allowance left says the
/// hole plainly instead of walking past the allowance (#1270 review round 28).
#[test]
fn a_confirmation_read_spends_its_own_one_at_a_time_allowance() {
    struct BatchRefusedSinglesGone;
    impl crate::http::HttpExchange for BatchRefusedSinglesGone {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            let messages: String = if body.contains("Id=\"c-42-1\"") && body.contains("Id=\"c-42-2\"") {
                // (A batch that settles nothing per row: neither row's word can be trusted.)
                ["c-42-1", "c-42-2"]
                    .iter()
                    .map(|_| r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Not now.</m:MessageText><m:ResponseCode>ErrorInternalServerError</m:ResponseCode></m:GetItemResponseMessage>"#)
                    .collect()
            } else {
                // (Alone, the server says plainly it has neither contact.)
                ["c-42-1", "c-42-2"]
                    .iter()
                    .filter(|id| body.contains(&format!(r#"Id="{id}""#)))
                    .map(|_| r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Gone.</m:MessageText><m:ResponseCode>ErrorItemNotFound</m:ResponseCode></m:GetItemResponseMessage>"#)
                    .collect()
            };
            Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()))
        }
    }
    let client = calendar_client();
    let mut run = directory_run(&client, &BatchRefusedSinglesGone);
    // (The ordinary allowance is spent - the calendars' reads took it before this book's turn.
    // The confirmation allowance stands whole.)
    run.one_at_a_time = 0;
    let ids = [("c-42-1".to_owned(), "k".to_owned()), ("c-42-2".to_owned(), "k".to_owned())];
    let mut room = ContactsRoom::new();
    let Some(Ok((found, whole, cut, hole, missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &ids,
        &mut room,
        true,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the confirmation didn't answer")
    };
    assert!(
        found.is_empty() && whole && !cut && !hole,
        "the confirmation settles both gone on its own allowance: whole {whole} cut {cut} hole {hole}"
    );
    assert_eq!(missing, ["c-42-1".to_owned(), "c-42-2".to_owned()], "both gone answers are the server's own word: {missing:?}");
    assert_eq!(run.one_at_a_time, 0, "the confirmation spent the allowance held apart, not the run's");
    // (The same book read ordinarily with no allowance left: the failed rows can't be settled
    // one at a time, and the read says so - a hole, not a budget silently walked past.)
    let mut room = ContactsRoom::new();
    let Some(Ok((found, whole, _cut, hole, missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &ids,
        &mut room,
        false,
        false,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    assert!(found.is_empty() && !whole && hole, "no ordinary allowance left is said as a hole: whole {whole} hole {hole}");
    assert!(missing.is_empty(), "a settled nothing is no gone word: {missing:?}");
    // (The batch's two by-id lookups spend the allowance too, and the two retried rows spend a
    // lookup of their own each: four of its own in all (#1270 review).)
    assert_eq!(
        run.confirm_at_a_time,
        crate::run::CONFIRM_ONE_AT_A_TIME - 4,
        "the confirmation spent its batch's two lookups and their two retries: {}",
        run.confirm_at_a_time
    );
}

/// A batch whose first copy doesn't fit swallows the decoded rows behind it: the retention loop
/// breaks at the refusal and never reaches A's row, whose body is the server's word that A
/// stands. Every stood row of a decoded answer is reported before any copy is kept — keeping
/// asks for nothing more after a capacity stop (#1270 review round 34).
#[test]
fn a_batch_refused_at_one_contact_reports_the_contacts_behind_it_as_standing() {
    struct BigThenSmall;
    impl crate::http::HttpExchange for BigThenSmall {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            assert!(body.contains("<m:GetItem"), "only the batch read is asked for here");
            let fat = format!(
                r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-x" ChangeKey="k"/><t:DisplayName>{}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#,
                "0".repeat(8_000)
            );
            let thin = r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-a" ChangeKey="k"/><t:DisplayName>c-a</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#;
            Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &format!("{fat}{thin}")).into_bytes()))
        }
    }
    let client = calendar_client();
    let mut run = directory_run(&client, &BigThenSmall);
    let ids = [("c-x".to_owned(), "k".to_owned()), ("c-a".to_owned(), "k".to_owned())];
    let mut stood: Vec<String> = Vec::new();
    // (Room for the smallest contact a book could hold and no more: the fat copy is refused.)
    let cap_bytes = kept_bytes(&RemoteContact::default());
    let mut room = ContactsRoom::sized(MAX_CONTACTS_RUN, cap_bytes);
    let Some(Ok((found, _whole, cut, _hole, _missing))) = crate::standin::block_on(run.read_contacts_whole_reporting(
        &ids,
        &mut room,
        false,
        false,
        &mut Vec::new(),
        &mut stood,
        &mut Vec::new(),
        &mut 0u32,
    )) else {
        panic!("the read didn't answer")
    };
    assert!(found.is_empty() && cut, "the batch stopped at the copy that wouldn't fit: {found:?}");
    assert!(stood.iter().any(|s| s == "c-x"), "the refused row itself said the server has it: {stood:?}");
    assert!(stood.iter().any(|s| s == "c-a"), "and so did the row behind it, though no copy of it was kept: {stood:?}");
}

/// A copy bigger than the bytes left stops this read from keeping more, but says nothing about
/// the room itself: the slots stay for the next book, where a confirmation that carries a gone
/// contact frees bytes again. A refusal that erased the whole slot count left later books
/// without room a freed contact had handed back (#1270 review round 36).
#[test]
fn a_too_big_copy_refused_for_bytes_leaves_the_rooms_slots() {
    let small = RemoteContact { id: "c-1".into(), ..Default::default() };
    let big = RemoteContact { id: "c-2".into(), display_name: "N".repeat(8_000), ..Default::default() };
    let mut room = ContactsRoom::sized(3, kept_bytes(&small) * 3);
    assert!(room.spend(&small), "the first copy fits");
    assert!(!room.spend(&big), "the oversized copy is refused for its bytes");
    assert!(!room.spent(), "the refusal leaves the other slots where they are: {:?}", (room.contacts, room.bytes));
    assert!(room.spend(&small), "the next copy of its size still has room");
}

/// The own books' confirmation window rotates with the book's own cursor: a prefix of
/// candidates that all refuse stops the book's asking after its first batch of them, so each
/// refresh walks one batch, and the next refresh reaches behind the prefix: a deletion waiting
/// there settles while every refused contact stays cached. Every refresh reads the same book
/// from the same listing; only the cursor the engine carried on stands between them (#1270
/// review round 40).
#[test]
fn the_own_books_confirmation_window_walks_on_from_its_cursor() {
    struct DeniedPrefix {
        singles: Mutex<Vec<String>>,
    }
    impl crate::http::HttpExchange for DeniedPrefix {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            if body.contains("<m:GetItem") {
                if body.contains("c-live-") {
                    let rows: String = body
                        .split(r#"Id="c-live-"#)
                        .skip(1)
                        // (Each row names the id it was asked for: the listed contacts' read
                        // stands whole, so only the confirmations decide whether the book is.)
                        .map(|rest| {
                            let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                            format!(
                                r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-live-{n}" ChangeKey="k"/><t:DisplayName>Live</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                            )
                        })
                        .collect();
                    return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &rows).into_bytes()));
                }
                let ids: Vec<String> =
                    body.split(r#"Id="c-x-"#).skip(1).map(|rest| rest.chars().take_while(|c| c.is_ascii_digit()).collect::<String>()).collect();
                if ids.len() == 1 {
                    self.singles.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).extend(ids.iter().cloned());
                }
                let mut rows = String::new();
                for n in &ids {
                    // (The deleted one answers "not there" — in a batch that settles nothing,
                    // but its lookup of its own makes it the deletion's word. The rest refuse
                    // in a way no batch row can settle: every one spends a lookup of its own.)
                    let code = if n == "250" { "ErrorItemNotFound" } else { "ErrorMailboxStoreUnavailable" };
                    rows.push_str(&format!(
                        r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>{code}</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#
                    ));
                }
                return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &rows).into_bytes()));
            }
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            let live = |n: u32| format!(r#"<t:Contact><t:ItemId Id="c-live-{n}" ChangeKey="k"/></t:Contact>"#);
            let xml = if offset == 0 {
                find_ok_text_total(&(0..5).map(live).collect::<String>(), false, "6")
            } else {
                find_ok_text_total(&[live(4), live(5)].concat(), true, "6")
            };
            Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
        }
    }
    let server = DeniedPrefix { singles: Mutex::new(Vec::new()) };
    let client = calendar_client();
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let held: Vec<String> = (0..300).map(|i| format!("c-x-{i}")).collect();
    let book = |cursor: u64| {
        let mut run = directory_run(&client, &server);
        // (One run's confirmation allowance: enough for a hundred lookups, no more.)
        run.confirm_at_a_time = 100;
        let mut room = ContactsRoom::new();
        crate::standin::block_on(run.read_book(&folder, None, &mut room, Some(&held), cursor, crate::run::CONFIRM_ONE_AT_A_TIME as usize, &mut None))
    };
    // (The first batch's twenty-five reads all fail one at a time: this book asks no more
    // that refresh, and its window walks those twenty-five alone. Every refresh walks on from
    // its head until the head stands at the deletion.)
    for refresh in 0..10u64 {
        let Some(Ok((_contacts, whole, gone, walked))) = book(refresh * 25) else { panic!("the book wasn't read") };
        assert_eq!(walked, 25, "refresh {refresh}: the window walks as far as the book's first batch worked: {walked}");
        assert!(gone.is_empty(), "refresh {refresh}: the deletion behind the refused prefix waits unseen: {gone:?}");
        assert!(!whole, "unverified omissions keep the book not whole");
    }
    let Some(Ok((_contacts, whole, gone, _walked))) = book(250) else { panic!("the book wasn't read") };
    assert!(gone.iter().any(|g| g == "c-x-250"), "the head stands at the deletion and its lookup settles it: {gone:?}");
    assert!(
        !gone.iter().any(|g| g == "c-x-249" || g == "c-x-251"),
        "a refused contact stays cached — only the deletion's own answer removes: {gone:?}"
    );
    assert!(!whole, "the refusals leave the book not whole as before");
}

/// An omission check that fetches an updated contact and then gets a per-item refusal for
/// another candidate keeps the body that fits: one candidate's refusal is no word about
/// another's copy, and with the same replies the next refresh would else leave the held copy
/// stale for good. The book stays not whole for the refused one, and the refusal names it
/// gone nowhere (#1270 review round 40).
#[test]
fn a_refused_candidate_leaves_the_fetched_body_of_another_in_the_book() {
    struct FitsThenDenied;
    impl crate::http::HttpExchange for FitsThenDenied {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            if body.contains("<m:GetItem") {
                let body_row = r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-fit" ChangeKey="k2"/><t:DisplayName>Fits now</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#;
                let denied = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Not now.</m:MessageText><m:ResponseCode>ErrorMailboxStoreUnavailable</m:ResponseCode></m:GetItemResponseMessage>"#;
                if body.contains("c-live-") {
                    // (The listed contacts' read: each row names the id it was asked for, so the
                    // listing stands whole and only the refusal keeps the book from it.)
                    let rows: String = body
                        .split(r#"Id="c-live-"#)
                        .skip(1)
                        .map(|rest| {
                            let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                            format!(
                                r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-live-{n}" ChangeKey="k"/><t:DisplayName>Live</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                            )
                        })
                        .collect();
                    return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &rows).into_bytes()));
                }
                let messages = if body.contains(r#"Id="c-fit""#) && body.contains(r#"Id="c-deny""#) {
                    // (A batch that settles nothing per row: each id needs its own ask.)
                    format!("{denied}{denied}")
                } else if body.contains(r#"Id="c-fit""#) {
                    body_row.to_owned()
                } else if body.contains(r#"Id="c-deny""#) {
                    denied.to_owned()
                } else {
                    return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", "").into_bytes()));
                };
                return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()));
            }
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            // (Two pages that overlap at an entry both name: the listing checks out whole, so
            // only the refusal keeps the book from standing whole.)
            let live = |n: u32| format!(r#"<t:Contact><t:ItemId Id="c-live-{n}" ChangeKey="k"/></t:Contact>"#);
            let xml = if offset == 0 {
                find_ok_text_total(&[live(0), live(1)].concat(), false, "3")
            } else {
                find_ok_text_total(&[live(1), live(2)].concat(), true, "3")
            };
            Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
        }
    }
    let client = calendar_client();
    let mut run = directory_run(&client, &FitsThenDenied);
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let mut room = ContactsRoom::new();
    let held = ["c-fit".to_owned(), "c-deny".to_owned()];
    let Some(Ok((contacts, whole, gone, _walked))) =
        crate::standin::block_on(run.read_book(&folder, None, &mut room, Some(&held), 0, crate::run::CONFIRM_ONE_AT_A_TIME as usize, &mut None))
    else {
        panic!("the book wasn't read")
    };
    let kept: Vec<&str> = contacts.iter().map(|c| c.id.as_str()).collect();
    assert!(kept.contains(&"c-fit"), "the candidate whose own answer was a body that fits rides the book: {kept:?}");
    assert!(!whole, "the refused candidate keeps the book from standing whole");
    assert!(!gone.iter().any(|g| g == "c-deny"), "a per-item refusal is no gone word: {gone:?}");
}

/// What the server did to a two-page contacts listing between its pages.
#[derive(Clone, Copy)]
enum Book {
    /// Each page leads with the entry the page before ended with: nothing moved.
    Steady,
    /// The second page leads with the entry after the one the first ended with — what the
    /// listing looks like when a contact was deleted while it was being read.
    Shifted,
    /// The first page ends with a distribution list and the page after leads with it again:
    /// what a group standing at the page boundary looks like on the server.
    GroupAtEdge,
    /// The first page ends with a group the server gave no id and the page after leads with
    /// it: the overlap it stands for can't be checked against anything.
    IdlessTail,
    /// The pages line up, but the page after leads with a group the server gave no id: its
    /// first listed entry can't be named, so the overlap can't be confirmed either.
    IdlessLead,
    /// The first page holds a single entry and isn't the last: it steps whole, and the page
    /// after it starts after that entry with nothing to check it against.
    OneEntry,
    /// The pages line up, but the last one counts the listing fuller than the walk reached:
    /// entries it never put in front of the walk may still stand in the book.
    LyingTotal,
    /// The second page leads with the entry the step back asked for, but lists a contact from
    /// further back again inside itself: the listing moved between the requests and somebody
    /// moved up.
    RepeatInside,
    /// The pages line up, but the last one counts the listing smaller than the walk reached:
    /// the walk read contacts the count doesn't hold, so it says nothing about contacts no
    /// page brought.
    TotalUnder,
    /// The pages line up, but the last one says a count that isn't a number: the walk can't tell
    /// whether the listing holds more than it reached.
    BadTotal,
    /// The first page says a count that isn't a number, the terminal one a good count.
    BadFirstTotal,
    /// The pages line up and none says it is the last: the walk spends its page allowance on a
    /// book of four hundred and one entries, all of which it walks.
    NeverEndsCounted,
    /// As [`Book::NeverEndsCounted`], but every page counts more entries than the walk reaches.
    NeverEndsLying,
    /// As [`Book::NeverEndsCounted`], but no page says a count at all.
    NeverEndsBlind,
}

/// A contacts listing as two pages, answered as `book` plays out between them.
struct PagedContacts {
    book: Book,
}

impl crate::http::HttpExchange for PagedContacts {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body());
        assert!(body.contains("<m:FindItem"), "{body}");
        // (The exact offset asked for: three entries listed means a step back to offset 2 —
        // one page may not quietly ask where it likes. A single-entry page steps whole, so its
        // page after comes at 1; anything else at 2, and a request without a clean offset is a
        // fixture failure, not offset 0 (#1365 review).)
        let offset: u32 = body
            .split(r#"Offset=""#)
            .nth(1)
            .and_then(|rest| rest.split('"').next().and_then(|n| n.parse().ok()))
            .expect("every listing asks for an offset");
        let expected = if matches!(self.book, Book::OneEntry) { 1 } else { 2 };
        // (A walk that never gets a last page steps on by two entries at a time, so its offsets
        // keep growing — still always at the overlap.)
        let walking = matches!(self.book, Book::NeverEndsCounted | Book::NeverEndsLying | Book::NeverEndsBlind);
        assert!(
            offset == 0 || offset == expected || (walking && offset.is_multiple_of(2)),
            "the page after is asked for at the overlap offset {expected} — or at 0 where the walk starts — not at {offset}"
        );
        let item = |id: &str| match id {
            "g" => "<t:DistributionList/>".to_string(),
            id if id.starts_with("d-") => format!(r#"<t:DistributionList><t:ItemId Id="{id}" ChangeKey="k"/></t:DistributionList>"#),
            id => format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#),
        };
        let page = |ids: &[&str], last: bool| {
            let items: String = ids.iter().map(|id| item(id)).collect();
            find_ok(&items, last)
        };
        // (A listing that never says its last page: the page at `offset` leads with entry
        // `offset + 1`, so it lines up with the page before it, and lists three. Two hundred
        // pages walk entries one through four hundred and one.)
        let never_page = |offset: u32, total: Option<u32>| {
            let items: String = (1..=3u32).map(|k| item(&format!("c-{}", offset + k))).collect();
            match total {
                None => find_ok(&items, false),
                Some(total) => find_ok_total(&items, false, total),
            }
        };
        let xml = match (offset, self.book) {
            (0, Book::NeverEndsCounted) => never_page(0, Some(401)),
            (0, Book::NeverEndsLying) => never_page(0, Some(900)),
            (0, Book::GroupAtEdge) => page(&["c-1", "c-2", "d-1"], false),
            (0, Book::IdlessTail) => page(&["c-1", "c-2", "g"], false),
            (0, Book::OneEntry) => page(&["c-1"], false),
            (0, Book::BadFirstTotal) => find_ok_text_total(
                r#"<t:Contact><t:ItemId Id="c-1" ChangeKey="k"/></t:Contact><t:Contact><t:ItemId Id="c-2" ChangeKey="k"/></t:Contact><t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact>"#,
                false,
                "bad",
            ),
            (0, _) => page(&["c-1", "c-2", "c-3"], false),
            (_, Book::NeverEndsBlind) => never_page(offset, None),
            (_, Book::NeverEndsCounted) => never_page(offset, Some(401)),
            (_, Book::NeverEndsLying) => never_page(offset, Some(900)),
            (_, Book::Steady) => page(&["c-3", "c-4"], true),
            (_, Book::Shifted) => page(&["c-4", "c-5"], true),
            (_, Book::GroupAtEdge) => page(&["d-1", "c-3"], true),
            (_, Book::IdlessTail) => page(&["g", "c-3"], true),
            (_, Book::IdlessLead) => page(&["g", "c-3", "c-4"], true),
            // (c-2 is gone from the server's list: whoever took its place is never seen.)
            (_, Book::OneEntry) => page(&["c-3", "c-4"], true),
            // (The seam lines up at the head; inside the page, c-2 stands twice — the listing
            // moved and whoever took its place was stepped over.)
            (_, Book::RepeatInside) => page(&["c-3", "c-2", "c-4"], true),
            // (The pages hold still, but the terminal one counts five entries where the walk
            // ended with four: an entry no page brought may still stand in the book.)
            (_, Book::LyingTotal) => find_ok_total(
                r#"<t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact><t:Contact><t:ItemId Id="c-4" ChangeKey="k"/></t:Contact>"#,
                true,
                5,
            ),
            // (The walk ended with four distinct contacts, the terminal page counts two: entries
            // the walk never saw can't be judged gone against a count that doesn't even hold
            // what it brought.)
            (_, Book::BadTotal) => find_ok_text_total(
                r#"<t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact><t:Contact><t:ItemId Id="c-4" ChangeKey="k"/></t:Contact>"#,
                true,
                "bad",
            ),
            (_, Book::BadFirstTotal) => find_ok_total(
                r#"<t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact><t:Contact><t:ItemId Id="c-4" ChangeKey="k"/></t:Contact>"#,
                true,
                4,
            ),
            (_, Book::TotalUnder) => find_ok_total(
                r#"<t:Contact><t:ItemId Id="c-3" ChangeKey="k"/></t:Contact><t:Contact><t:ItemId Id="c-4" ChangeKey="k"/></t:Contact>"#,
                true,
                2,
            ),
        };
        Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
    }
}

/// As [`StoodOver`], with a book of six contacts in two pages: the inventory shifted between the
/// requests, so the second page leads with the entry the step back asked for and still lets one
/// contact (`c-5`) slip between the pages, the count staying at six (#1270 review).
struct SlippedBetweenPages {
    /// The whole book on one page instead.
    single: bool,
    /// The contact `GetItem` says the server no longer has; empty when it has every one asked
    /// for.
    gone: &'static str,
    /// The contact `GetItem` answers with an error; empty when it answers every ask.
    deny: &'static str,
}

impl crate::http::HttpExchange for SlippedBetweenPages {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if body.contains("<m:GetFolder") {
            let folder = r#"<t:ContactsFolder><t:FolderId Id="people-1" ChangeKey="k"/><t:DisplayName>Contacts</t:DisplayName></t:ContactsFolder>"#;
            let answer = format!(
                r#"<m:GetFolderResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Folders>{folder}</m:Folders></m:GetFolderResponseMessage>"#
            );
            return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetFolder", &answer).into_bytes()));
        }
        if body.contains("<m:FindFolder") {
            let answer = r#"<m:FindFolderResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder TotalItemsInView="0" IncludesLastItemInRange="true"><t:Folders/></m:RootFolder></m:FindFolderResponseMessage>"#;
            return Ok(crate::http::HttpResponse::new(200, crate::standin::response("FindFolder", answer).into_bytes()));
        }
        if body.contains("<m:FindItem") {
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next().and_then(|n| n.parse().ok())).unwrap_or(0);
            let item = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
            let xml = if self.single {
                find_ok_total(&["c-1", "c-2", "c-3"].map(item).concat(), true, 3)
            } else if offset == 0 {
                find_ok_total(&["c-1", "c-2", "c-3", "c-4"].map(item).concat(), false, 6)
            } else {
                find_ok_total(&["c-4", "c-7", "c-6"].map(item).concat(), true, 6)
            };
            return Ok(crate::http::HttpResponse::new(200, xml.into_bytes()));
        }
        let ids: Vec<String> = body.split(r#"Id="c-"#).skip(1).map(|rest| rest.chars().take_while(|c| c.is_ascii_digit()).collect()).collect();
        let messages: String = ids
            .iter()
            .map(|n| {
                if format!("c-{n}") == self.gone {
                    // (The server has it no longer: the reader takes the contact for gone.)
                    return r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Gone.</m:MessageText><m:ResponseCode>ErrorItemNotFound</m:ResponseCode></m:GetItemResponseMessage>"#.to_owned();
                }
                if format!("c-{n}") == self.deny {
                    // (The server has it and won't say how: the reader leaves the list not whole.)
                    return r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Not now.</m:MessageText><m:ResponseCode>ErrorAccessDenied</m:ResponseCode></m:GetItemResponseMessage>"#.to_owned();
                }
                format!(
                    r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-{n}" ChangeKey="k"/><t:DisplayName>Person {n}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                )
            })
            .collect();
        Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &messages).into_bytes()))
    }
}

/// A two-page book whose pages report their counts as the server writes them.
struct ShiftingTotals {
    /// The count the first page reports.
    first: &'static str,
    /// The count the last page reports; none when it says nothing.
    last: Option<&'static str>,
    /// The contacts the last page lists.
    last_rows: &'static [&'static str],
}

impl crate::http::HttpExchange for ShiftingTotals {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next().and_then(|n| n.parse().ok())).unwrap_or(0);
        let item = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
        let xml = if offset == 0 {
            find_ok_text_total(&[item("c-1"), item("c-2")].concat(), false, self.first)
        } else {
            let rows: String = self.last_rows.iter().map(|id| item(id)).collect();
            match self.last {
                Some(total) => find_ok_text_total(&rows, true, total),
                None => find_ok(&rows, true),
            }
        };
        Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
    }
}

/// A two-page book whose pages come with distribution lists among their rows.
struct ListsAcrossSeam;

impl crate::http::HttpExchange for ListsAcrossSeam {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
        let list = |id: &str| format!(r#"<t:DistributionList><t:ItemId Id="{id}" ChangeKey="k"/></t:DistributionList>"#);
        let contact = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
        // (The step back re-lists the entry the page before ended with — the second page leading
        // with the same distribution list is the seam working. Its other lead: the first page's
        // first list, returned where it stood before nothing: the listing moved.)
        let xml = if offset == 0 {
            find_ok_text_total(&[list("g-1"), list("g-2")].concat(), false, "4")
        } else {
            find_ok_text_total(&[list("g-2"), list("g-1"), contact("c-3")].concat(), true, "4")
        };
        Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
    }
}

fn find_ok(items: &str, last: bool) -> String {
    crate::standin::response(
        "FindItem",
        &format!(
            r#"<m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="{last}"><t:Items>{items}</t:Items></m:RootFolder></m:FindItemResponseMessage>"#
        ),
    )
}

/// Two books in the folder's inventory, each walking a two-page listing of one contact;
/// every held id the server plainly doesn't have (#1270 review).
struct TwoHeldBooks {
    stand_in: crate::standin::StandIn,
}
impl crate::http::HttpExchange for TwoHeldBooks {
    async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if body.contains("<m:FindFolder") && body.contains(r#"Id="msgfolderroot""#) {
            let reply = self.stand_in.exchange(request).await?;
            let text = String::from_utf8_lossy(reply.body()).into_owned();
            let extra = r#"<t:ContactsFolder><t:FolderId Id="ab-2" ChangeKey="k-9"/><t:DisplayName>Second</t:DisplayName><t:FolderClass>IPF.Contact</t:FolderClass></t:ContactsFolder>"#;
            let text = text.replace("<t:Folders/>", "<t:Folders></t:Folders>");
            if let Some(at) = text.find("</t:Folders>") {
                let text = format!("{}{extra}{}", &text[..at], &text[at..]);
                return Ok(crate::http::HttpResponse::new(200, text.into_bytes()));
            }
            return Ok(reply);
        }
        if body.contains("<m:FindItem") {
            // (Both books walk two pages, one contact each: the confirmation window needs
            // a walked multi-page listing.)
            let second = body.contains(r#"Id="ab-2""#);
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            let row = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
            let (items, last) = match (second, offset) {
                (false, 0) => (row("c-1"), "false"),
                (false, _) => (String::new(), "true"),
                (true, 0) => (row("c-b1"), "false"),
                (true, _) => (String::new(), "true"),
            };
            let items: &str = &items;
            return Ok(crate::http::HttpResponse::new(200, find_ok_text_total(items, last == "true", "1").into_bytes()));
        }
        if body.contains("<m:GetItem") {
            let notfound = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorItemNotFound</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#;
            let body_row = |id: &str| {
                format!(
                    r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                )
            };
            let mut rows = String::new();
            for id in ["c-1", "c-b1"] {
                if body.contains(&format!(r#"Id="{id}""#)) {
                    rows.push_str(&body_row(id));
                }
            }
            for id in ["a-1", "a-2", "a-3", "a-4", "b-1", "b-2"] {
                if body.contains(&format!(r#"Id="{id}""#)) {
                    rows.push_str(notfound);
                }
            }
            return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &rows).into_bytes()));
        }
        self.stand_in.exchange(request).await
    }
}

/// One book's left-out contacts must not spend the whole confirmation allowance before a
/// later book's deletions are ever asked about: the books read in one run share what is left
/// of the allowance, each asking at most its share of its window. The share the first book
/// leaves over rides in its rotated window and a later refresh reaches it — and the later
/// book's own "not found" answers carry its deletions, complete.
#[test]
fn a_hungry_book_leaves_the_later_books_their_confirmation_share() {
    let client = calendar_client();
    let exchange = TwoHeldBooks { stand_in: crate::standin::StandIn::new() };
    let mut run = directory_run(&client, &exchange);
    // (Eight lookups: a deleted contact costs two — its batch row and its own ask — so each
    // book's share of four lookups asks two of them.)
    run.confirm_at_a_time = 8;
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![
            mailcraft_model::sync::BookHeld {
                book: String::new(),
                ids: ["a-1", "a-2", "a-3", "a-4"].iter().map(|s| s.to_string()).collect(),
                cursor: 0,
            },
            mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: ["b-1", "b-2"].iter().map(|s| s.to_string()).collect(), cursor: 0 },
        ]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the books weren't read") };
    let a = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the main book was read");
    assert_eq!(a.gone, ["a-1", "a-2"], "the first book asks only its share of the allowance: {:?}", a.gone);
    let b = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id == "ab-2")).expect("the second book was read");
    assert_eq!(b.gone, ["b-1", "b-2"], "the second book's deletions are confirmed, not starved: {:?}", b.gone);
    assert_eq!(b.confirm_walked, 2, "the second book's window walked its own candidates");
}

/// The confirmation window's lookups — a batch's by-id reads and the one-at-a-time retries behind
/// it — are the allowance's, and a book's share bounds them together: a book whose share is
/// three lookups spends three, not four, so that the books behind it keep what was reserved for
/// them. The candidate the share can't reach stays unconfirmed, not absent (CodeRabbit on #3093).
#[test]
fn the_confirmation_lookups_of_a_book_stay_within_its_share() {
    let client = calendar_client();
    let exchange = TwoHeldBooks { stand_in: crate::standin::StandIn::new() };
    let mut run = directory_run(&client, &exchange);
    // (Six lookups for two books: each book's share is three. Its two candidates' batch costs
    // two lookups and the first one's own ask the third: the first candidate is confirmed gone,
    // the second stays unconfirmed. Each book ends on the three it was given, the second one
    // too — nothing overspent, nothing left.)
    run.confirm_at_a_time = 6;
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![
            mailcraft_model::sync::BookHeld { book: String::new(), ids: ["a-1", "a-2"].iter().map(|s| s.to_string()).collect(), cursor: 0 },
            mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: ["b-1", "b-2"].iter().map(|s| s.to_string()).collect(), cursor: 0 },
        ]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the books weren't read") };
    let a = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the main book was read");
    assert_eq!(a.gone, ["a-1"], "the first book's lookups stop at its share of three: {:?}", a.gone);
    assert_eq!(a.confirm_walked, 1, "the window walked the one candidate its share confirmed");
    assert!(!a.complete, "the candidate the share couldn't reach stays unconfirmed, not absent");
    let b = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id == "ab-2")).expect("the second book was read");
    assert_eq!(b.gone, ["b-1"], "the second book still has its own share: {:?}", b.gone);
    assert_eq!(b.confirm_walked, 1);
    assert!(!b.complete);
    assert_eq!(run.confirm_at_a_time, 0, "each book spent what it was given, and no more: {}", run.confirm_at_a_time);
}

/// Books that hold nothing to confirm reserve nothing of the allowance: the one that does is
/// served whatever its place in the rotation, instead of finding the allowance set aside for
/// books that will never ask (CodeRabbit on #3093).
#[test]
fn a_book_without_held_ids_reserves_no_lookups() {
    let client = calendar_client();
    let exchange = TwoHeldBooks { stand_in: crate::standin::StandIn::new() };
    let mut run = directory_run(&client, &exchange);
    run.confirm_at_a_time = 2;
    // (The first book holds a deleted contact; the second holds none. A cursor sum of one puts
    // the first book last in the service order — it is still read first, and still gets the
    // lookups the second one doesn't need.)
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![
            mailcraft_model::sync::BookHeld { book: String::new(), ids: vec!["a-1".into()], cursor: 1 },
            mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: Vec::new(), cursor: 0 },
        ]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the books weren't read") };
    let a = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the main book was read");
    assert_eq!(a.gone, ["a-1"], "the book with something to ask gets the lookups: {:?}", a.gone);
    // (Each book's download says where its cursor stood when the read began, so the engine
    // steps it from there alone (CodeRabbit on #3093).)
    assert_eq!(a.confirm_from, 1, "the main book's read began at the cursor its request carried");
    let b = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id == "ab-2")).expect("the second book was read");
    assert_eq!(b.confirm_from, 0, "and the second book's at its own");
}

/// The books are all read before any confirmation is asked, so the lookups go to the books that
/// have something to ask — not to places held ahead for books that turn out to ask nothing: a
/// book whose listing names every id it holds takes none, whatever its place in the rotation
/// (CodeRabbit on #3093).
#[test]
fn an_idle_book_served_first_leaves_the_lookups_to_the_one_with_something_to_ask() {
    let client = calendar_client();
    let exchange = TwoHeldBooks { stand_in: crate::standin::StandIn::new() };
    let mut run = directory_run(&client, &exchange);
    // (Two lookups, and a cursor sum of one: the second book is served first. It holds only the
    // contact its listing names, so it asks nothing — and the first book's deleted contact is
    // asked about in this very refresh, not left to a later one.)
    run.confirm_at_a_time = 2;
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![
            mailcraft_model::sync::BookHeld { book: String::new(), ids: vec!["a-1".into(), "c-1".into()], cursor: 1 },
            mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: vec!["c-b1".into()], cursor: 0 },
        ]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the books weren't read") };
    let a = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the main book was read");
    assert_eq!(a.gone, ["a-1"], "the book with something to ask gets the lookups: {:?}", a.gone);
    let b = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id == "ab-2")).expect("the second book was read");
    assert!(b.gone.is_empty(), "{:?}", b.gone);
    assert_eq!(run.confirm_at_a_time, 1, "only the book with something to ask spends a lookup: {}", run.confirm_at_a_time);
}

/// A shared book's main folder is named by the empty id as the account's own is: a contact the
/// run made there is no candidate of the own main book's confirmations, where a matching body
/// would enter a download tagged as the own book's (CodeRabbit on #3093).
#[test]
fn a_contact_made_in_a_shared_book_is_not_an_own_books_candidate() {
    use mailcraft_model::contact_sync::{ContactChangeKind, ContactOp, ContactOutcome, ContactResult, ContactsUploaded, FolderOwner};
    let made = |owner: FolderOwner, remote: &str| ContactOutcome {
        op: ContactOp { kind: ContactChangeKind::Create, owner, ..Default::default() },
        result: ContactResult::Done,
        remote: remote.into(),
        ..Default::default()
    };
    let out = mailcraft_model::sync::EwsDirectoryResult {
        contacts_uploaded: Some(ContactsUploaded {
            outcomes: vec![made(FolderOwner::Own, "c-own"), made(FolderOwner::Person("friend@example.org".into()), "c-shared")],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(created_contacts(&out), vec![(String::new(), "c-own".to_owned())]);
}

/// The confirmation allowance can be smaller than the books are many: the books read first
/// must not take it every refresh while the last ones are never asked about. The cursors the
/// engine carries only grow, by what each refresh's confirmations answered, and their sum moves
/// the book read first on — so the service goes round the books (CodeRabbit on #3093).
#[test]
fn the_confirmation_service_goes_round_the_books() {
    let client = calendar_client();
    let exchange = TwoHeldBooks { stand_in: crate::standin::StandIn::new() };
    let read = |a_cursor: u64| {
        let mut run = directory_run(&client, &exchange);
        // (One lookup for two books: whoever is read first takes it.)
        run.confirm_at_a_time = 1;
        let request = mailcraft_model::sync::EwsDirectoryRequest {
            account: 1,
            email: "ada@example.org".into(),
            calendars: false,
            contacts: true,
            read_at: 1,
            contact_held: Some(vec![
                mailcraft_model::sync::BookHeld {
                    book: String::new(),
                    ids: ["a-1", "a-2"].iter().map(|s| s.to_string()).collect(),
                    cursor: a_cursor,
                },
                mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: ["b-1", "b-2"].iter().map(|s| s.to_string()).collect(), cursor: 0 },
            ]),
            ..Default::default()
        };
        let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
        let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the books weren't read") };
        let gone = |main: bool| {
            out.contacts
                .iter()
                .find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty() == main))
                .map(|d| d.gone.clone())
                .expect("the book was read")
        };
        (gone(true), gone(false))
    };
    let (a, b) = read(0);
    assert_eq!((a, b), (vec!["a-1".to_string()], Vec::<String>::new()), "the first refresh serves the first book");
    // (The engine adds the one answered position to the first book's cursor.)
    let (a, b) = read(1);
    assert_eq!((a, b), (Vec::<String>::new(), vec!["b-1".to_string()]), "the next refresh serves the book the first one left out");
}

/// The confirmations go round the books, the reads don't: a book the server lists first is read
/// first whatever the window's cursors say, so a large book served first by the rotation can't
/// take the run's room from a book that was readable before (CodeRabbit on #3093).
#[test]
fn the_service_going_round_leaves_the_order_of_the_reads_alone() {
    let client = calendar_client();
    let exchange = TwoHeldBooks { stand_in: crate::standin::StandIn::new() };
    let read = |a_cursor: u64| {
        let mut run = directory_run(&client, &exchange);
        run.confirm_at_a_time = 1;
        let request = mailcraft_model::sync::EwsDirectoryRequest {
            account: 1,
            email: "ada@example.org".into(),
            calendars: false,
            contacts: true,
            read_at: 1,
            contact_held: Some(vec![
                mailcraft_model::sync::BookHeld { book: String::new(), ids: vec!["a-1".into()], cursor: a_cursor },
                mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: vec!["b-1".into()], cursor: 0 },
            ]),
            ..Default::default()
        };
        let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
        // (Room for one contact: whichever book is read first takes it.)
        let room = ContactsRoom::sized(1, MAX_CONTACT_BYTES_RUN);
        let Some(Ok(())) = crate::standin::block_on(run.read_contacts_in(&request, None, &mut out, room)) else { panic!("the books weren't read") };
        let read_ids = |main: bool| -> Vec<String> {
            out.contacts
                .iter()
                .find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty() == main))
                .map(|d| d.contacts.iter().map(|c| c.id.clone()).collect())
                .expect("the book has an entry")
        };
        (read_ids(true), read_ids(false))
    };
    let expected = (vec!["c-1".to_string()], Vec::<String>::new());
    assert_eq!(read(0), expected, "the first book is read first");
    assert_eq!(read(1), expected, "a cursor that moves the service on doesn't move the reads");
}

/// A batch whose decoded rows all refuse, and whose one-at-a-time retries all fail too, stops
/// that book's asking of its own: the batches behind it — candidates beyond one batch — still
/// read their rows, but no longer spend one-at-a-time lookups on the failed ones. Their
/// positions stay unconfirmed, the book isn't whole, and the allowance stands for the books
/// read after it (CodeRabbit on #3093).
#[test]
fn a_refusing_batch_stops_the_retries_behind_it() {
    struct AllDenied {
        stand_in: crate::standin::StandIn,
    }
    impl crate::http::HttpExchange for AllDenied {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            if body.contains("<m:FindItem") {
                // (The listing walks two pages, one contact: the confirmation window needs a
                // walked multi-page listing.)
                let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
                let items = if offset == 0 { r#"<t:Contact><t:ItemId Id="c-1" ChangeKey="k"/></t:Contact>"#.to_owned() } else { String::new() };
                return Ok(crate::http::HttpResponse::new(200, find_ok_text_total(&items, offset != 0, "1").into_bytes()));
            }
            if body.contains("<m:GetItem") {
                let denied = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Not now.</m:MessageText><m:ResponseCode>ErrorAccessDenied</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#;
                let body_row = r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="c-1" ChangeKey="k"/><t:DisplayName>Live</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#;
                let mut rows = String::new();
                if body.contains(r#"Id="c-1""#) {
                    rows.push_str(body_row);
                }
                for n in 0..27 {
                    if body.contains(&format!(r#"Id="h-{n}""#)) {
                        rows.push_str(denied);
                    }
                }
                return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &rows).into_bytes()));
            }
            self.stand_in.exchange(request).await
        }
    }
    let client = calendar_client();
    let exchange = AllDenied { stand_in: crate::standin::StandIn::new() };
    let mut run = directory_run(&client, &exchange);
    // (Twenty-seven candidates: their batch lookups, plus the first batch's one-at-a-time
    // retries of its twenty-five rows, spend exactly this — and nothing is left for the
    // second batch's rows to retry, so the guard's silence is what says the refusal stands.)
    run.confirm_at_a_time = 60;
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![mailcraft_model::sync::BookHeld {
            book: String::new(),
            ids: (0..27).map(|n| format!("h-{n}")).collect(),
            cursor: 0,
        }]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the book wasn't read") };
    let a = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the main book was read");
    assert!(a.gone.is_empty(), "a refusal says no removal: {:?}", a.gone);
    assert!(!a.complete, "the refusals leave the book not whole");
    assert_eq!(
        run.confirm_at_a_time,
        60 - 27 - 25,
        "the batches asked every candidate and only the first batch's rows were read one at a time: {}",
        run.confirm_at_a_time
    );
}

/// The one-id ask a window of one candidate leaves is that candidate's own word: a refusal, and
/// an answer the reader can't use, move the window's head on alike — the read stays incomplete
/// and no removal is said for the refused one — so the next refresh reaches behind them. A head
/// that never moved would pin the window on one refused contact while a deletion waiting behind
/// it never came up (CodeRabbit on #3093).
#[test]
fn the_single_ask_refusal_moves_the_confirmation_head() {
    struct OneAtATimeServer;
    impl crate::http::HttpExchange for OneAtATimeServer {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            if body.contains("<m:GetItem") {
                let refused = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Not now.</m:MessageText><m:ResponseCode>ErrorAccessDenied</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#;
                let notfound = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorItemNotFound</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#;
                if body.contains(r#"Id="d-refused""#) {
                    return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", refused).into_bytes()));
                }
                if body.contains(r#"Id="d-junk""#) {
                    // (An answer the reader can't use at all: the ask itself ran.)
                    return Ok(crate::http::HttpResponse::new(200, b"not an answer".to_vec()));
                }
                let body_row = |id: &str| {
                    format!(
                        r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                    )
                };
                let mut rows = String::new();
                for id in ["c-1", "c-2"] {
                    if body.contains(&format!(r#"Id="{id}""#)) {
                        rows.push_str(&body_row(id));
                    }
                }
                if body.contains(r#"Id="d-gone""#) {
                    rows.push_str(notfound);
                }
                return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &rows).into_bytes()));
            }
            let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            let row = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
            // (The listing walks two pages — the second leads with the entry the first ended
            // with, the seam working — so the omissions get confirmed.)
            let xml = if offset == 0 {
                find_ok_text_total(&row("c-1"), false, "2")
            } else {
                find_ok_text_total(&[row("c-1"), row("c-2")].concat(), true, "2")
            };
            Ok(crate::http::HttpResponse::new(200, xml.into_bytes()))
        }
    }
    let client = calendar_client();
    let exchange = OneAtATimeServer;
    let folder = crate::folder::FolderInfo {
        id: crate::folder::FolderId::new("people-9").unwrap(),
        change_key: None,
        display_name: "Contacts".into(),
        total_count: None,
        unread_count: None,
        child_folder_count: None,
        class: "IPF.Contact".into(),
        rights: mailcraft_model::Rights::Edit,
    };
    let held: Vec<String> = ["d-refused", "d-junk", "d-gone"].iter().map(|s| s.to_string()).collect();
    let book = |cursor: u64| {
        let mut run = directory_run(&client, &exchange);
        // (One lookup's share: the window asks its head alone, as a crowded run's first books do.)
        let mut room = ContactsRoom::new();
        crate::standin::block_on(run.read_book(&folder, None, &mut room, Some(&held), cursor, 1, &mut None))
    };
    let Some(Ok((_contacts, whole, gone, walked))) = book(0) else { panic!("the book wasn't read") };
    assert_eq!(walked, 1, "the refused one-ask is answered: its position walked");
    assert!(gone.is_empty(), "a refusal says no removal: {gone:?}");
    assert!(!whole, "the refused candidate keeps the book not whole");
    let Some(Ok((_contacts, _whole, gone, walked))) = book(1) else { panic!("the book wasn't read") };
    assert_eq!(walked, 1, "the unreadable one-ask is answered too: its position walked");
    assert!(gone.is_empty(), "an unusable answer says no removal: {gone:?}");
    let Some(Ok((_contacts, _whole, gone, _walked))) = book(2) else { panic!("the book wasn't read") };
    assert!(gone.iter().any(|g| g == "d-gone"), "the third refresh's head stands behind the two answered ones and settles the deletion: {gone:?}");
}

/// The book whose confirmation reads all fail one at a time stops its own asking but does not
/// spend the run's confirmation allowance: the book read after it stands on its own answers in
/// the same refresh. The refusing book's window turns back to its refused ids on every rotation,
/// so spending the whole allowance there would hold the later books' deletions back on every
/// refresh forever (CodeRabbit follow-up on #3093).
#[test]
fn a_refusing_book_does_not_spend_the_later_books_their_share() {
    struct RefusingAndHealthy {
        stand_in: crate::standin::StandIn,
    }
    impl crate::http::HttpExchange for RefusingAndHealthy {
        async fn exchange(&self, request: &crate::http::HttpRequest) -> Result<crate::http::HttpResponse, crate::http::TransportError> {
            let body = String::from_utf8_lossy(request.body()).into_owned();
            if body.contains("<m:FindFolder") && body.contains(r#"Id="msgfolderroot""#) {
                let reply = self.stand_in.exchange(request).await?;
                let text = String::from_utf8_lossy(reply.body()).into_owned();
                let extra = r#"<t:ContactsFolder><t:FolderId Id="ab-2" ChangeKey="k-9"/><t:DisplayName>Second</t:DisplayName><t:FolderClass>IPF.Contact</t:FolderClass></t:ContactsFolder>"#;
                let text = text.replace("<t:Folders/>", "<t:Folders></t:Folders>");
                if let Some(at) = text.find("</t:Folders>") {
                    let text = format!("{}{extra}{}", &text[..at], &text[at..]);
                    return Ok(crate::http::HttpResponse::new(200, text.into_bytes()));
                }
                return Ok(reply);
            }
            if body.contains("<m:FindItem") {
                // (Both books walk two pages, one contact each: the confirmation window needs
                // a walked multi-page listing.)
                let second = body.contains(r#"Id="ab-2""#);
                let offset: u32 = body.split(r#"Offset=""#).nth(1).and_then(|rest| rest.split('"').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
                let row = |id: &str| format!(r#"<t:Contact><t:ItemId Id="{id}" ChangeKey="k"/></t:Contact>"#);
                let (items, last) = match (second, offset) {
                    (false, 0) => (row("c-1"), "false"),
                    (false, _) => (String::new(), "true"),
                    (true, 0) => (row("c-b1"), "false"),
                    (true, _) => (String::new(), "true"),
                };
                let items: &str = &items;
                return Ok(crate::http::HttpResponse::new(200, find_ok_text_total(items, last == "true", "1").into_bytes()));
            }
            if body.contains("<m:GetItem") {
                let refused = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:MessageText>Not now.</m:MessageText><m:ResponseCode>ErrorAccessDenied</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#;
                let notfound = r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorItemNotFound</m:ResponseCode><m:Items/></m:GetItemResponseMessage>"#;
                if body.contains(r#"Id="a-x""#) && body.contains(r#"Id="a-y""#) {
                    // (An answer that can't be read as a reply at all: both candidates are
                    // then read one at a time — where the server refuses them.)
                    return Ok(crate::http::HttpResponse::new(200, crate::standin::response("Nothing", "").into_bytes()));
                }
                let body_row = |id: &str| {
                    format!(
                        r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Contact><t:ItemId Id="{id}" ChangeKey="k"/><t:DisplayName>{id}</t:DisplayName></t:Contact></m:Items></m:GetItemResponseMessage>"#
                    )
                };
                let mut rows = String::new();
                for id in ["a-x", "a-y"] {
                    if body.contains(&format!(r#"Id="{id}""#)) {
                        rows.push_str(refused);
                    }
                }
                for id in ["c-1", "c-b1"] {
                    if body.contains(&format!(r#"Id="{id}""#)) {
                        rows.push_str(&body_row(id));
                    }
                }
                for id in ["b-1", "b-2"] {
                    if body.contains(&format!(r#"Id="{id}""#)) {
                        rows.push_str(notfound);
                    }
                }
                return Ok(crate::http::HttpResponse::new(200, crate::standin::response("GetItem", &rows).into_bytes()));
            }
            self.stand_in.exchange(request).await
        }
    }
    let client = calendar_client();
    let exchange = RefusingAndHealthy { stand_in: crate::standin::StandIn::new() };
    let mut run = directory_run(&client, &exchange);
    // (The books' batches spend from the allowance besides their retries: the refusing book
    // spends its four lookups, and the second book's two deletions stand well inside the
    // four that are left (#1270 review).)
    run.confirm_at_a_time = 8;
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        calendars: false,
        contacts: true,
        read_at: 1,
        contact_held: Some(vec![
            mailcraft_model::sync::BookHeld { book: String::new(), ids: ["a-x", "a-y"].iter().map(|s| s.to_string()).collect(), cursor: 0 },
            mailcraft_model::sync::BookHeld { book: "ab-2".into(), ids: ["b-1", "b-2"].iter().map(|s| s.to_string()).collect(), cursor: 0 },
        ]),
        ..Default::default()
    };
    let mut out = mailcraft_model::sync::EwsDirectoryResult::default();
    let Some(Ok(())) = crate::standin::block_on(run.read_contacts(&request, None, &mut out)) else { panic!("the books weren't read") };
    let a = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id.is_empty())).expect("the main book was read");
    assert!(a.gone.is_empty(), "a refusal says no removal: {:?}", a.gone);
    assert!(!a.complete, "the refusals leave the refusing book not whole");
    assert_eq!(a.confirm_walked, 2, "the refused reads were answered: this book's head moved past them");
    let b = out.contacts.iter().find(|d| d.folder.as_ref().is_some_and(|f| f.id == "ab-2")).expect("the second book was read");
    assert_eq!(b.gone, ["b-1", "b-2"], "the later book's deletions are confirmed on the refusing book's refresh: {:?}", b.gone);
    assert_eq!(b.confirm_walked, 2, "the later book's window walked its own candidates");
}

/// A change to a contact's postal addresses names each part by the dictionary URI the schema has
/// for it ([MS-OXWSCDATA] 2.2.5.8 `DictionaryURIType`): the country's is
/// `contacts:PhysicalAddress:CountryOrRegion`. The shorter `contacts:PhysicalAddress:Country` the
/// `IndexedFieldURI` reference page lists isn't in the schema, and a server that checks requests
/// against it would refuse the whole change.
#[test]
fn an_address_change_names_the_country_by_the_schemas_uri() {
    use mailcraft_model::PostalAddress;
    use mailcraft_model::contact_sync::{ContactChangeKind, ContactField, ContactOp, ContactResult, ContactsUpload};

    use super::rules_tests::{Script, ok};

    /// The schema's URIs for the parts of an address.
    const SCHEMA: [&str; 5] = [
        "contacts:PhysicalAddress:Street",
        "contacts:PhysicalAddress:City",
        "contacts:PhysicalAddress:State",
        "contacts:PhysicalAddress:CountryOrRegion",
        "contacts:PhysicalAddress:PostalCode",
    ];
    let address = PostalAddress {
        label: "business".into(),
        street: "1 Navy Yard".into(),
        city: "Washington".into(),
        region: "DC".into(),
        postal_code: "20374".into(),
        country: "USA".into(),
        ..Default::default()
    };
    let op = ContactOp {
        kind: ContactChangeKind::Change,
        contact: 8,
        remote: "c-1".into(),
        fields: [ContactField::Addresses].into_iter().collect(),
        values: RemoteContact { change_key: "k-1".into(), display_name: "Grace Hopper".into(), addresses: vec![address], ..Default::default() },
        ..Default::default()
    };
    let server = Script::new(&[ok("UpdateItem", r#"<t:Contact><t:ItemId Id="c-1" ChangeKey="k-2"/></t:Contact>"#)]);
    let client = crate::Client::new("http://127.0.0.1/EWS/Exchange.asmx", crate::Secret::new("test")).unwrap();
    let request = mailcraft_model::sync::EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        contact_changes: Some(ContactsUpload { account: 1, email: "ada@example.org".into(), ops: vec![op] }),
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &server, &request, &cancel, &mut |_| true)).unwrap();
    let outcomes = result.contacts_uploaded.expect("the change was answered").outcomes;
    assert_eq!(outcomes[0].result, ContactResult::Done, "{outcomes:?}");
    let asked = server.asked();
    let sent = asked.iter().find(|body| body.contains("<m:UpdateItem")).expect("the change was sent");
    // The country the address has is set under the schema's URI, in its own element...
    assert!(
        sent.contains(
            r#"<t:SetItemField><t:IndexedFieldURI FieldURI="contacts:PhysicalAddress:CountryOrRegion" FieldIndex="Business"/><t:Contact><t:PhysicalAddresses><t:Entry Key="Business"><t:CountryOrRegion>USA</t:CountryOrRegion></t:Entry></t:PhysicalAddresses></t:Contact></t:SetItemField>"#
        ),
        "{sent}"
    );
    // ...and that of each key the contact leaves unused is deleted under the same URI.
    for key in ["Home", "Other"] {
        assert!(
            sent.contains(&format!(
                r#"<t:DeleteItemField><t:IndexedFieldURI FieldURI="contacts:PhysicalAddress:CountryOrRegion" FieldIndex="{key}"/></t:DeleteItemField>"#
            )),
            "{key}: {sent}"
        );
    }
    // Each key names each of the schema's five URIs once, and no other (CodeRabbit on #2735): the
    // address the contact has is set part by part under Business, and the two keys it leaves unused
    // are deleted part by part. Counts alone would miss Home naming the street twice and Other not
    // at all.
    let mut schema = SCHEMA;
    schema.sort_unstable();
    assert_eq!(uris_under(sent, "SetItemField", "Business"), schema, "{sent}");
    assert!(uris_under(sent, "DeleteItemField", "Business").is_empty(), "{sent}");
    for key in ["Home", "Other"] {
        assert_eq!(uris_under(sent, "DeleteItemField", key), schema, "{key}: {sent}");
        assert!(uris_under(sent, "SetItemField", key).is_empty(), "{key}: {sent}");
    }
    // Nothing else is named: no other key, and no field of another kind.
    assert_eq!(sent.matches(r#" FieldURI=""#).count(), SCHEMA.len() * 3, "{sent}");
}

/// The field URIs `sent` names under the dictionary key `key` in its `op` elements
/// (`SetItemField` or `DeleteItemField`), sorted, each as often as it is named.
fn uris_under<'a>(sent: &'a str, op: &str, key: &str) -> Vec<&'a str> {
    let index = format!(r#" FieldIndex="{key}"/>"#);
    let mut uris: Vec<&str> = sent
        .split(&format!(r#"<t:{op}><t:IndexedFieldURI FieldURI=""#))
        .skip(1)
        .filter_map(|rest| rest.split_once('"').filter(|(_, after)| after.starts_with(&index)).map(|(uri, _)| uri))
        .collect();
    uris.sort_unstable();
    uris
}

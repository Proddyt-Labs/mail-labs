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
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let result = crate::standin::block_on(sync_directory(&client, &exchange, &request, &cancel, &mut |_| true)).unwrap();
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let list = &result.contacts[0];
    assert!(list.complete, "one page said it was the last");
    assert_eq!(list.read_at, 1_800_000_000);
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

/// A contact that doesn't fit the run's bytes spends the room whole, as an event does: no later
/// folder is listed, nor a batch fetched, only to be thrown away (#2416).
#[test]
fn a_contact_that_does_not_fit_spends_the_room_whole() {
    let small = RemoteContact::default();
    let big = RemoteContact { notes: "n".repeat(1000), ..Default::default() };
    let mut room = ContactsRoom { contacts: 10, bytes: kept_bytes(&small) };
    assert!(!room.spend(&big) && room.spent() && !room.spend(&small));
    // Room left for no contact at all is spent.
    assert!(ContactsRoom { contacts: 10, bytes: kept_bytes(&small) - 1 }.spent());
    assert!(!ContactsRoom { contacts: 10, bytes: kept_bytes(&small) }.spent());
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

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a calendar run makes of an upload and of what a server answers.

use std::future::{Future, ready};
use std::sync::Mutex;

use mailcraft_model::Importance;
use mailcraft_model::remote::{EventChangeKind, EventFields, EventOp, EventTime};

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

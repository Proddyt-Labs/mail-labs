// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::cell::RefCell;

use mailcraft_dav::http::{HttpExchange, HttpRequest, HttpResponse, TransportError};
use mailcraft_dav::standin::{Quirks, StandIn};
use mailcraft_model::{DavAsk, DavDownload, DavProblem};

use crate::dav::{Limits, run};

const ORIGIN: &str = "https://dav.example.org";
const USER: &str = "owner@example.org";
const PRINCIPAL: &str = "https://dav.example.org/dav/principals/owner/";
const NOW: i64 = 1_791_993_600;

fn server(addresses: &[&str], user_type: &str) -> StandIn {
    let s = StandIn::new(ORIGIN, USER, "test-only-not-a-secret").unwrap();
    s.set_quirks(Quirks { user_addresses: addresses.iter().map(|a| a.to_string()).collect(), user_type: user_type.into(), ..Quirks::default() });
    s.add_calendar("work", "Work", false);
    let event = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261201T100000Z\r\nSUMMARY:a\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    s.put_directly("work", "a.ics", event).unwrap();
    s
}

type Answer = Result<HttpResponse, TransportError>;

/// The stand-in, but for the requests `instead` answers; and what was asked of either.
struct Partly<'a> {
    server: &'a StandIn,
    instead: Box<dyn Fn(&HttpRequest) -> Option<Answer> + 'a>,
    asked: RefCell<Vec<String>>,
}

impl HttpExchange for Partly<'_> {
    fn exchange(&self, request: &HttpRequest) -> Answer {
        self.asked.borrow_mut().push(request.url().to_string());
        (self.instead)(request).unwrap_or_else(|| self.server.exchange(request))
    }
}

fn read<'a>(server: &'a StandIn, own: bool, instead: impl Fn(&HttpRequest) -> Option<Answer> + 'a) -> (DavDownload, Vec<String>) {
    read_with(server, own, false, instead)
}

/// The same; with `scheduling` the calendars' server is asked about answers to meetings as well.
fn read_with<'a>(
    server: &'a StandIn,
    own: bool,
    scheduling: bool,
    instead: impl Fn(&HttpRequest) -> Option<Answer> + 'a,
) -> (DavDownload, Vec<String>) {
    let x = Partly { server, instead: Box::new(instead), asked: RefCell::default() };
    let ask = DavAsk {
        account: 7,
        email: "Owner@Example.org".into(),
        username: USER.into(),
        homes: vec![format!("{ORIGIN}/dav/cal/owner/")],
        list_homes: true,
        own_addresses: own,
        scheduling,
        ..Default::default()
    };
    let out = run(&ask, &|_| Some("test-only-not-a-secret".to_string()), &x, NOW, &Limits::default());
    assert!(server.violations().is_empty(), "{:?}", server.violations());
    (out, x.asked.into_inner())
}

#[test]
fn the_addresses_of_who_is_signed_in_come_after_the_calendars_when_they_are_asked_for() {
    let s = server(&["mailto:info@example.org", "/dav/principals/owner/", "mailto:owner@example.org", "mailto:o.lane@example.net"], "INDIVIDUAL");
    let (out, asked) = read(&s, true, |_| None);
    assert_eq!(out.own_addresses.unwrap(), ["owner@example.org", "info@example.org", "o.lane@example.net"]);
    assert_eq!((asked.last().map(String::as_str), out.problem, out.collections.len()), (Some(PRINCIPAL), DavProblem::None, 1));
    let (out, asked) = read(&s, false, |_| None);
    assert!(out.own_addresses.is_none() && !asked.iter().any(|url| url == PRINCIPAL));
}

#[test]
fn a_principal_that_isnt_the_accounts_owner_gives_no_address() {
    // A group's, one the account's address isn't in, and a server that hasn't them.
    for (addresses, kind) in [
        (&["mailto:owner@example.org", "mailto:team@example.org"][..], "GROUP"),
        (&["mailto:bob@example.org", "mailto:bob.two@example.org"][..], "INDIVIDUAL"),
        (&[][..], ""),
    ] {
        let s = server(addresses, kind);
        assert_eq!(read(&s, true, |_| None).0.own_addresses, Some(Vec::new()), "{addresses:?}");
    }
}

/// The question for who is signed in, alone: the listing asks for it beside the rest.
const WHO: &str = "<d:prop><d:current-user-principal/><d:resourcetype/></d:prop>";

#[test]
fn only_who_is_signed_in_is_asked_about_and_never_on_another_server() {
    let s = server(&["mailto:owner@example.org"], "");
    let says = |who: &str| {
        HttpResponse::new(
            207,
            format!(
                "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/dav/cal/owner/</d:href><d:propstat><d:prop><d:owner><d:href>/dav/principals/bob/</d:href></d:owner>\
                 {who}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"
            )
            .into_bytes(),
        )
    };
    let asks_who = |r: &HttpRequest| String::from_utf8_lossy(r.body()).contains(WHO);
    let elsewhere = "<d:current-user-principal><d:href>https://other.example.net/p/</d:href></d:current-user-principal>";
    for who in [elsewhere, "<d:current-user-principal><d:unauthenticated/></d:current-user-principal>", ""] {
        let (out, asked) = read(&s, true, |r| asks_who(r).then(|| Ok(says(who))));
        assert_eq!(out.own_addresses, Some(Vec::new()), "{who}");
        assert!(asked.iter().all(|url| url.starts_with("https://dav.example.org/dav/cal/")), "{asked:?}");
    }
}

#[test]
fn a_server_that_fails_at_it_has_no_answer_and_the_read_is_as_it_was() {
    let s = server(&["mailto:owner@example.org", "mailto:info@example.org"], "");
    let (plain, _) = read(&s, false, |_| None);
    let answers: [fn() -> Answer; 8] = [
        || Ok(HttpResponse::new(500, Vec::new())),
        || Ok(HttpResponse::new(503, Vec::new()).with_field("retry-after", "120")),
        || Ok(HttpResponse::new(401, Vec::new()).with_field("www-authenticate", "Basic realm=\"dav\"")),
        || Ok(HttpResponse::new(403, Vec::new())),
        || Ok(HttpResponse::new(302, Vec::new()).with_field("location", "https://other.example.net/")),
        || Ok(HttpResponse::new(207, b"<html>Sign in</html>".to_vec())),
        || Err(TransportError::Unreachable),
        || Err(TransportError::BodyTooLarge),
    ];
    for (n, answer) in answers.into_iter().enumerate() {
        let (out, _) = read(&s, true, |r| (r.url() == PRINCIPAL).then(answer));
        assert!(out == plain, "{n}: {out:?}");
    }
    // It answers, but not who is signed in.
    let unsaid = "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/dav/cal/owner/</d:href><d:propstat><d:prop><d:current-user-principal/></d:prop>\
                  <d:status>HTTP/1.1 503 Service Unavailable</d:status></d:propstat></d:response></d:multistatus>";
    let asks_who = |r: &HttpRequest| String::from_utf8_lossy(r.body()).contains(WHO);
    let (out, _) = read(&s, true, |r| asks_who(r).then(|| Ok(HttpResponse::new(207, unsaid.as_bytes().to_vec()))));
    assert!(out == plain, "{out:?}");
    // One that the calendars' server sent on to itself isn't about who was asked.
    let (out, _) =
        read(&s, true, |r| (r.url() == PRINCIPAL).then(|| Ok(HttpResponse::new(302, Vec::new()).with_field("location", "/dav/cal/owner/"))));
    assert!(out == plain, "{out:?}");
}

/// A server that fails at the questions about answers (#209) is asked for the addresses all the same.
#[test]
fn the_addresses_come_from_a_server_that_fails_at_the_questions_about_answers() {
    use mailcraft_dav::http::Method;
    let s = server(&["mailto:owner@example.org", "mailto:info@example.org"], "");
    let answers: [fn() -> Answer; 4] = [
        || Ok(HttpResponse::new(401, Vec::new()).with_field("www-authenticate", "Basic realm=\"dav\"")),
        || Ok(HttpResponse::new(503, Vec::new()).with_field("retry-after", "120")),
        || Ok(HttpResponse::new(302, Vec::new()).with_field("location", "https://other.example.net/")),
        || Err(TransportError::Unreachable),
    ];
    for (n, answer) in answers.into_iter().enumerate() {
        let instead = |r: &HttpRequest| (r.method() == Method::Options && r.field("authorization").is_some()).then(answer);
        let (out, _) = read_with(&s, true, true, instead);
        assert_eq!(out.own_addresses.unwrap_or_default(), ["owner@example.org", "info@example.org"], "{n}");
        let schedules = out.listing.unwrap().calendars[0].schedules;
        assert_eq!((out.problem, out.wait, out.refused.len(), schedules), (DavProblem::None, 0, 0, None), "{n}");
    }
}

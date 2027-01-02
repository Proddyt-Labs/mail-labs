// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host's half of answering a meeting, against the stand-in that schedules.

use std::cell::Cell;

use mailcraft_dav::http::{HttpExchange, HttpRequest, HttpResponse, Method, TransportError};
use mailcraft_dav::standin::StandIn;
use mailcraft_model::{DavAsk, DavDownload, DavProblem, DavPutOver, DavUpdate};

use crate::dav::{Limits, run};

const ORIGIN: &str = "https://dav.example.org";
const USER: &str = "owner@example.org";
const PASSWORD: &str = "test-only-not-a-secret";
/// The question for the owner alone: the listing asks for it beside the rest.
const OWNER: &str = "<d:prop><d:owner/></d:prop>";

fn meeting(answer: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:m1\r\nDTSTART:20261220T100000Z\r\nSUMMARY:Plan\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT={answer}:mailto:{USER}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn server(scheduling: bool) -> StandIn {
    let s = StandIn::new(ORIGIN, USER, PASSWORD).unwrap();
    s.add_calendar("work", "Work", false);
    s.add_calendar("shared", "Shared", true);
    s.set_scheduling(scheduling);
    s.put_directly("work", "m.ics", &meeting("NEEDS-ACTION")).unwrap();
    s
}

fn ask(list: bool) -> DavAsk {
    DavAsk {
        account: 7,
        email: USER.into(),
        username: USER.into(),
        homes: vec![format!("{ORIGIN}/dav/cal/owner/")],
        list_homes: list,
        scheduling: true,
        ..Default::default()
    }
}

fn go(x: &dyn HttpExchange, ask: &DavAsk) -> DavDownload {
    run(ask, &|_| Some(PASSWORD.to_string()), x, 1_791_993_600, &Limits::default())
}

fn answer(s: &StandIn, etag: &str) -> DavAsk {
    let work = s.collection_url("work");
    let update = DavUpdate { href: format!("{work}m.ics"), collection: work, etag: etag.into(), body: meeting("ACCEPTED") };
    DavAsk { answers: vec![update], ..ask(false) }
}

fn schedules(out: &DavDownload, name: &str) -> Option<bool> {
    out.listing.as_ref().unwrap().calendars.iter().find(|c| c.name == name).unwrap().schedules
}

#[test]
fn a_calendars_server_is_asked_whether_it_sends_answers_and_is_never_taken_to() {
    for said in [true, false] {
        let s = server(said);
        let out = go(&s, &ask(true));
        assert_eq!(schedules(&out, "Work"), Some(said));
        assert_eq!(schedules(&out, "Shared"), None, "one that can't be written to isn't asked");
        let asked: Vec<String> = s.seen().into_iter().filter(|r| r.method == "OPTIONS").map(|r| r.path).collect();
        assert_eq!(asked, vec!["/dav/cal/owner/work/".to_string()]);
        assert!(s.violations().is_empty());
    }
    // An address book is asked nothing of the kind.
    let s = server(true);
    s.add_address_book("people", "People", false);
    let homes = vec![format!("{ORIGIN}/dav/card/owner/")];
    let out = go(&s, &DavAsk { contacts: true, homes, ..ask(true) });
    assert_eq!(schedules(&out, "People"), None);
    assert!(s.seen().iter().all(|r| r.method != "OPTIONS"));
    // Nor is anything while no answer may go there.
    let s = server(true);
    let out = go(&s, &DavAsk { scheduling: false, ..ask(true) });
    assert_eq!((schedules(&out, "Work"), out.problem), (None, DavProblem::None));
    assert!(s.seen().iter().all(|r| r.method != "OPTIONS" && !r.path.contains("principals")));
    // Without a new listing nothing is asked again.
    let s = server(true);
    go(&s, &ask(false));
    assert!(s.seen().iter().all(|r| r.method != "OPTIONS"));
}

/// A server sends an answer only for an address of the principal the calendar belongs to (RFC 6638
/// section 3.1): with another one it would keep the document and tell nobody, so it is not said to
/// schedule for the owner there.
#[test]
fn a_calendar_whose_owner_has_another_address_there_sends_no_answers_of_ours() {
    let s = server(true);
    s.set_addresses(&["me@cal.example", "OWNER@example.org"]);
    assert_eq!(schedules(&go(&s, &ask(true)), "Work"), Some(true), "one of several, however written");
    for addresses in [&["me@cal.example"][..], &[]] {
        let s = server(true);
        s.set_addresses(addresses);
        assert_eq!(schedules(&go(&s, &ask(true)), "Work"), Some(false), "{addresses:?}");
    }
    // A colleague's calendar, which the owner may write to, among the owner's.
    let s = server(true);
    s.add_calendar("cy", "Cy", false);
    s.add_calendar("more", "More", false);
    s.set_colleagues("cy");
    let out = go(&s, &ask(true));
    assert_eq!(["Work", "Cy", "More"].map(|name| schedules(&out, name)), [Some(true), Some(false), Some(true)]);
    let asked = |path: &str| s.seen().iter().filter(|r| r.path == path && r.method == "PROPFIND").count();
    assert_eq!(asked("/dav/principals/owner/"), 1, "once for all its calendars");
    assert!(s.violations().is_empty());
}

/// The calendar's owner is on another server, or the server doesn't say who it is or which addresses
/// it has: no answer is given to it, and nothing goes to the other server.
#[test]
fn an_owner_the_server_hides_or_puts_elsewhere_is_nobody_to_answer_for() {
    struct Says<'a>(&'a StandIn, &'a str, Option<(u16, &'a str)>, Cell<usize>);
    impl HttpExchange for Says<'_> {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            assert!(request.url().starts_with(ORIGIN), "never to another server: {}", request.url());
            let answer = self.0.exchange(request)?;
            if request.field("authorization").is_none() || !String::from_utf8_lossy(request.body()).contains(self.1) {
                return Ok(answer);
            }
            self.3.set(self.3.get() + 1);
            let Some((code, prop)) = self.2 else { return Err(TransportError::Failed) };
            let path = request.url().trim_start_matches(ORIGIN);
            let body = format!(
                "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:response><d:href>{path}</d:href><d:propstat><d:prop>{prop}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"
            );
            Ok(HttpResponse::new(code, body.into_bytes()).with_field("content-type", "application/xml"))
        }
    }
    let elsewhere = "<d:owner><d:href>https://evil.example.net/p/</d:href></d:owner>";
    let principal = "<c:calendar-user-address-set><d:href>/dav/principals/owner/</d:href><d:href>urn:uuid:1</d:href></c:calendar-user-address-set>";
    for (of, with, said) in [
        (OWNER, Some((207, elsewhere)), Some(false)),
        (OWNER, Some((207, "")), Some(false)),
        (OWNER, Some((403, "")), Some(false)),
        (OWNER, Some((500, "")), None),
        (OWNER, None, None),
        ("calendar-user-address-set", Some((207, principal)), Some(false)),
        ("calendar-user-address-set", Some((404, "")), Some(false)),
        ("calendar-user-address-set", Some((503, "")), None),
        // (Answered, but for the one property: the server couldn't say just now.)
        (
            OWNER,
            Some((
                207,
                "</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:owner/></d:prop><d:status>HTTP/1.1 503 Busy</d:status></d:propstat><d:propstat><d:prop>",
            )),
            None,
        ),
        (
            "calendar-user-address-set",
            Some((
                207,
                "</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><c:calendar-user-address-set/></d:prop><d:status>HTTP/1.1 503 Busy</d:status></d:propstat><d:propstat><d:prop>",
            )),
            None,
        ),
        (
            "calendar-user-address-set",
            Some((
                207,
                "</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><c:calendar-user-address-set/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat><d:propstat><d:prop>",
            )),
            Some(false),
        ),
    ] {
        let s = server(true);
        let x = Says(&s, of, with, Cell::new(0));
        let out = go(&x, &ask(true));
        assert_eq!((schedules(&out, "Work"), out.problem, x.3.get() > 0), (said, DavProblem::None, true), "{of} {with:?}");
    }
}

/// What a server says of another resource is no answer about the one that was asked, also when it says
/// nothing else; another spelling of the same address is the same one.
#[test]
fn an_answer_about_another_resource_is_none() {
    struct Renamed<'a>(&'a StandIn, &'a str, &'a str, &'a str);
    impl HttpExchange for Renamed<'_> {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let answer = self.0.exchange(request)?;
            if request.field("authorization").is_none() || !String::from_utf8_lossy(request.body()).contains(self.1) {
                return Ok(answer);
            }
            let body = String::from_utf8_lossy(answer.body()).replacen(self.2, self.3, 1);
            assert!(body.contains(self.3), "{body}");
            Ok(HttpResponse::new(207, body.into_bytes()).with_field("content-type", "application/xml"))
        }
    }
    let (calendar, principal) = ("/dav/cal/owner/work/", "/dav/principals/owner/");
    for (of, asked, says, said) in [
        (OWNER, calendar, "/dav/cal/owner/other/", false),
        (OWNER, calendar, "/dav/cal/owner/", false),
        (OWNER, calendar, "/dav/cal/owner/work", true),
        (OWNER, calendar, "/dav/cal/./owner/w%6Frk/", true),
        ("calendar-user-address-set", principal, "/dav/principals/cy/", false),
        ("calendar-user-address-set", principal, "/dav/principals/owner", true),
    ] {
        let s = server(true);
        let out = go(&Renamed(&s, of, asked, says), &ask(true));
        assert_eq!((schedules(&out, "Work"), out.problem), (Some(said), DavProblem::None), "{of} {says}");
    }
}

/// The same where the principal's address has a query: a slash more at its end is another query, and what is
/// said there of the owner's address is not said of the calendar's owner.
#[test]
fn an_answer_about_another_query_is_none() {
    struct Queried<'a>(&'a StandIn, &'a str);
    impl HttpExchange for Queried<'_> {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let asked = String::from_utf8_lossy(request.body()).into_owned();
            let (href, prop) = if request.field("authorization").is_some() && asked.contains(OWNER) {
                (request.url().trim_start_matches(ORIGIN), "<d:owner><d:href>/dav/p?id=a</d:href></d:owner>".to_string())
            } else if asked.contains("calendar-user-address-set") && request.url().ends_with("/dav/p?id=a") {
                let mine = format!("<c:calendar-user-address-set><d:href>mailto:{USER}</d:href></c:calendar-user-address-set>");
                (self.1, mine)
            } else {
                return self.0.exchange(request);
            };
            let body = format!(
                "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:response><d:href>{href}</d:href><d:propstat><d:prop>{prop}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"
            );
            Ok(HttpResponse::new(207, body.into_bytes()).with_field("content-type", "application/xml"))
        }
    }
    for (says, said) in [("/dav/p?id=a", true), ("/dav/p/?id=a", true), ("/dav/p?id=a/", false), ("/dav/p?id=b", false)] {
        let s = server(true);
        let out = go(&Queried(&s, says), &ask(true));
        assert_eq!((schedules(&out, "Work"), out.problem), (Some(said), DavProblem::None), "{says}");
    }
}

/// A server that wants another sign-in for one of these questions says nothing of the password, which
/// it took for all the rest: it isn't said to be refused, for the window to forget it.
#[test]
fn a_question_that_is_turned_away_says_nothing_of_the_password() {
    struct Shut<'a>(&'a StandIn, Method, &'a str);
    impl HttpExchange for Shut<'_> {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let asked = request.method() == self.1 && String::from_utf8_lossy(request.body()).contains(self.2);
            if asked && request.field("authorization").is_some() {
                return Ok(HttpResponse::new(401, Vec::new()).with_field("www-authenticate", "Basic realm=\"x\""));
            }
            self.0.exchange(request)
        }
    }
    for (method, body) in [(Method::Options, ""), (Method::Propfind, OWNER), (Method::Propfind, "calendar-user-address-set")] {
        let s = server(true);
        let plain = go(&s, &ask(true));
        let out = go(&Shut(&s, method, body), &ask(true));
        assert_eq!((schedules(&out, "Work"), out.problem, out.refused.len(), out.skipped), (None, DavProblem::None, 0, plain.skipped), "{body}");
        assert_eq!(out.signed_in, plain.signed_in);
    }
}

/// A first read that takes several runs: the question is asked in the first all the same, since the
/// calendars are listed again only after an hour.
#[test]
fn the_question_is_asked_in_a_run_that_stops_at_its_limits() {
    let s = server(true);
    for n in 0..10 {
        s.put_directly("work", &format!("{n}.ics"), &meeting("NEEDS-ACTION").replace("UID:m1", &format!("UID:n{n}"))).unwrap();
    }
    let out = run(&ask(true), &|_| Some(PASSWORD.to_string()), &s, 1_791_993_600, &Limits { changes: 4, ..Limits::default() });
    assert_eq!((out.problem, schedules(&out, "Work")), (DavProblem::Limits, Some(true)));
}

/// Two servers behind one account: the first with another password by now, or asking to be left
/// alone (`busy`), or unreachable; the second goes dead when its calendars are read (`dead`).
struct Two<'a> {
    first: &'a StandIn,
    second: &'a StandIn,
    busy: bool,
    dead: bool,
}

impl HttpExchange for Two<'_> {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        if request.url().starts_with(ORIGIN) {
            let answer = self.first.exchange(request)?;
            return Ok(if self.busy { HttpResponse::new(503, Vec::new()).with_field("retry-after", "600") } else { answer });
        }
        if self.dead {
            return Err(TransportError::Unreachable);
        }
        self.second.exchange(request)
    }
}

/// What stopped an answer on one server is what the run ends with, however the read of the other
/// ended: at the run's limits, or with a trouble of its own that says less.
#[test]
fn what_stopped_an_answer_is_said_over_the_limits_of_the_run() {
    const OTHER: &str = "https://cal.example.net";
    for (busy, dead) in [(false, false), (true, false), (false, true)] {
        let first = StandIn::new(ORIGIN, USER, if busy { PASSWORD } else { "changed" }).unwrap();
        first.add_calendar("work", "Work", false);
        let second = StandIn::new(OTHER, USER, PASSWORD).unwrap();
        second.add_calendar("big", "Big", false);
        for n in 0..10 {
            second.put_directly("big", &format!("{n}.ics"), &meeting("ACCEPTED").replace("UID:m1", &format!("UID:n{n}"))).unwrap();
        }
        let mut ask = DavAsk { list_homes: true, ..answer(&first, "\"1\"") };
        ask.homes.push(format!("{OTHER}/dav/cal/owner/"));
        let x = Two { first: &first, second: &second, busy, dead };
        let out = run(&ask, &|_| Some(PASSWORD.to_string()), &x, 1_791_993_600, &Limits { changes: 4, ..Limits::default() });
        let expected = if busy { (DavProblem::Busy, 600) } else { (DavProblem::WrongPassword, 0) };
        assert_eq!((out.problem, out.wait), expected, "{busy} {dead}");
        assert_eq!(out.collections.iter().map(|c| c.changes.len()).sum::<usize>(), if dead { 0 } else { 4 }, "the other's came");
        let refused: &[&str] = if busy { &[] } else { &[ORIGIN] };
        assert_eq!(out.refused, refused, "never the one that wasn't reached");
        assert!(first.seen().iter().filter(|r| r.credential).count() <= 1, "one request with the password, not one more");
    }
}

/// A server that stumbles over one method: what it answers (`None`: the connection breaks), after
/// handling the request or instead of it.
struct Stumbles<'a> {
    inner: &'a StandIn,
    over: Method,
    with: Option<u16>,
    handled: bool,
    count: Cell<usize>,
}

impl HttpExchange for Stumbles<'_> {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        // (The challenge is answered first, as by the server it stands before.)
        if request.method() != self.over || request.field("authorization").is_none() {
            return self.inner.exchange(request);
        }
        self.count.set(self.count.get() + 1);
        if self.handled {
            self.inner.exchange(request)?;
        }
        self.with.map(|code| HttpResponse::new(code, Vec::new())).ok_or(TransportError::Failed)
    }
}

#[test]
fn a_server_that_stumbles_over_the_question_is_read_all_the_same_and_nothing_is_assumed() {
    for with in [None, Some(405), Some(503), Some(302)] {
        let s = server(true);
        let x = Stumbles { inner: &s, over: Method::Options, with, handled: false, count: Cell::new(0) };
        let out = go(&x, &ask(true));
        assert_eq!((out.problem, out.wait), (DavProblem::None, 0), "{with:?}");
        assert!(out.collections.iter().any(|c| !c.changes.is_empty() && c.complete), "{with:?}: read before it was asked");
        assert_eq!(schedules(&out, "Work"), None, "{with:?}");
    }
}

#[test]
fn an_answer_is_put_once_over_the_version_it_was_made_on() {
    let s = server(true);
    let out = go(&s, &answer(&s, &s.etag_of("work", "m.ics").unwrap()));
    assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![DavPutOver::Done]);
    assert_eq!(s.body_of("work", "m.ics"), Some(meeting("ACCEPTED")));
    assert_eq!(s.replies().len(), 1, "the server tells the organizer");
    // Another version there: nothing is overwritten, nobody told.
    let s = server(true);
    let out = go(&s, &answer(&s, "\"stale\""));
    assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![DavPutOver::Conflict]);
    assert_eq!((s.body_of("work", "m.ics"), s.replies().len()), (Some(meeting("NEEDS-ACTION")), 0));
}

#[test]
fn an_answer_whose_word_was_lost_is_not_sent_again() {
    for with in [None, Some(500), Some(503), Some(202), Some(302)] {
        let s = server(true);
        let etag = s.etag_of("work", "m.ics").unwrap();
        let x = Stumbles { inner: &s, over: Method::Put, with, handled: true, count: Cell::new(0) };
        let out = go(&x, &answer(&s, &etag));
        // (Not known: never said to be done, nor to be refused.)
        assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![DavPutOver::NotNow], "{with:?}");
        assert_eq!((x.count.get(), s.replies().len()), (1, 1), "{with:?}");
    }
}

#[test]
fn an_answer_off_the_homes_or_with_an_etag_no_server_wrote_goes_nowhere() {
    let s = server(true);
    let mut off = answer(&s, "\"1\"");
    off.answers[0].collection = "https://elsewhere.example.net/cal/".into();
    off.answers[0].href = "https://elsewhere.example.net/cal/m.ics".into();
    // (One that can never go is refused, so that the owner is told.)
    let never = DavPutOver::Refused;
    for (ask, said) in [(off, DavPutOver::NotNow), (answer(&s, "\"1\"\r\nX-Injected: 1"), never), (answer(&s, "*"), never)] {
        let out = go(&s, &ask);
        assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![said]);
    }
    assert!(s.seen().iter().all(|r| r.method != "PUT"));
}

/// The resource that is asked about has a status of its own in the answer: a server error says nothing of
/// whether it schedules.
#[test]
fn a_server_error_for_the_resource_itself_is_no_answer() {
    struct Status<'a>(&'a StandIn, &'a str, &'a str);
    impl HttpExchange for Status<'_> {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            if request.field("authorization").is_none() || !String::from_utf8_lossy(request.body()).contains(self.1) {
                return self.0.exchange(request);
            }
            let body = format!(
                "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>{}</d:href><d:status>HTTP/1.1 {}</d:status></d:response></d:multistatus>",
                request.url(),
                self.2
            );
            Ok(HttpResponse::new(207, body.into_bytes()).with_field("content-type", "application/xml"))
        }
    }
    for of in [OWNER, "calendar-user-address-set"] {
        for (status, said) in [("503 Busy", None), ("507 Insufficient Storage", None), ("404 Not Found", Some(false))] {
            let s = server(true);
            let out = go(&Status(&s, of, status), &ask(true));
            assert_eq!((schedules(&out, "Work"), out.problem), (said, DavProblem::None), "{of} {status}");
        }
    }
}

/// Whose each calendar and address book is comes with the listing: the account's own, a
/// colleague's, and nothing where the server doesn't say.
#[test]
fn the_listing_says_whose_a_calendar_is() {
    let s = server(true);
    s.add_calendar("cy", "Cy", false);
    s.set_colleagues("cy");
    let out = go(&s, &ask(true));
    let theirs = |out: &DavDownload, name: &str| {
        out.listing.as_ref().and_then(|l| l.calendars.iter().find(|c| c.name == name)).unwrap_or_else(|| panic!("no {name}")).theirs
    };
    assert_eq!((theirs(&out, "Work"), theirs(&out, "Cy")), (Some(false), Some(true)));
    struct Silent<'a>(&'a StandIn);
    impl HttpExchange for Silent<'_> {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let answer = self.0.exchange(request)?;
            if answer.status() != 207 {
                return Ok(answer);
            }
            let body = String::from_utf8_lossy(answer.body()).replace("d:owner", "d:nobody").into_bytes();
            Ok(HttpResponse::new(answer.status(), body).with_field("content-type", "application/xml"))
        }
    }
    let out = go(&Silent(&s), &DavAsk { scheduling: false, ..ask(true) });
    assert_eq!(theirs(&out, "Work"), None);
}

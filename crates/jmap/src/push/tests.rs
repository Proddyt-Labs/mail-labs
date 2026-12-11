// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Push against the in-process stand-in: the request (types, closeafter, ping, the credential in the header
//! and never in the address), what a StateChange and a ping say, when a stream is opened again and how
//! long after, the catch-up after every opening, the first StateChange of an opening heard as the later
//! ones, a credential turned down and renewed, one the event source alone turns down, a busy server, and
//! the ends of a watch. The host is a fake with a clock of its own that hands the stand-in's answers over
//! in small chunks.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use mailcraft_model::sync::{IdleEnd, IdleNote, JmapMailRequest};
use serde_json::json;

use super::*;
use crate::session::Session;
use crate::standin::{ACCOUNT, SESSION, StandIn, TOKEN};
use crate::test_support::block_on;
use crate::{Address, Credentials, HttpResponse, Method, RequestKind};

/// How the fake host reads a stream once the stand-in's answer is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Then {
    /// The stream ends.
    Ends,
    /// Nothing more comes: the wait for the next chunk times out.
    Silent,
}

struct Host {
    server: StandIn,
    /// The credentials handed over before each opening, the last one again and again, or none once they
    /// are all handed over when `run_out` is set (a page's hook that times out).
    secrets: RefCell<VecDeque<String>>,
    run_out: bool,
    /// Set: a new credential on every ask instead (a page that renews its token each time), the stand-in
    /// told of it when `true`; and how many it made.
    mints: Option<bool>,
    minted: Cell<u32>,
    clock: Rc<Cell<i64>>,
    /// The waits it was asked for, and the `within` of every read.
    paused: RefCell<Vec<u32>>,
    withins: Rc<RefCell<Vec<u32>>>,
    /// The streams it opened (their requests), and the flag it sets once it has opened `stop_after`.
    opened: RefCell<Vec<HttpRequest>>,
    /// The `within` of every opening, and how many openings get no answer at all (they time out).
    open_withins: RefCell<Vec<u32>>,
    unanswered: Cell<usize>,
    stop: AtomicBool,
    stop_after: Option<usize>,
    then: Then,
    /// The seconds each chunk of a stream takes to come.
    pace: i64,
    /// The changes the stand-in makes right before each stream is opened, a stream at a time.
    changes: RefCell<VecDeque<Vec<&'static [&'static str]>>>,
    /// The status each opening is answered with instead of a stream, an opening at a time.
    refusals: RefCell<VecDeque<Option<u16>>>,
    timing: Timing,
}

impl Host {
    fn new(server: &StandIn) -> Host {
        Host {
            server: server.clone(),
            secrets: RefCell::new(VecDeque::from([TOKEN.to_string()])),
            run_out: false,
            mints: None,
            minted: Cell::new(0),
            clock: Rc::new(Cell::new(1_000_000)),
            paused: RefCell::default(),
            withins: Rc::default(),
            opened: RefCell::default(),
            open_withins: RefCell::default(),
            unanswered: Cell::new(0),
            stop: AtomicBool::new(false),
            stop_after: None,
            then: Then::Ends,
            pace: 0,
            changes: RefCell::default(),
            refusals: RefCell::default(),
            timing: Timing::default(),
        }
    }

    /// Watch the stand-in's account until the watch ends: what it said.
    fn watch(&self) -> Vec<IdleNote> {
        let request = JmapMailRequest { account: 1, email: "ada@example.org".into(), session: SESSION.into(), bearer: true, ..Default::default() };
        let mut notes = Vec::new();
        block_on(watch(self, &request, &self.stop, self.timing, &mut |note| notes.push(note)));
        notes
    }

    /// Watch as [`Host::watch`] does: how many times each stream said [`IdleNote::Arrived`], its catch-up
    /// among them.
    fn arrived_by_stream(&self) -> Vec<usize> {
        let request = JmapMailRequest { account: 1, email: "ada@example.org".into(), session: SESSION.into(), bearer: true, ..Default::default() };
        let mut by_stream = Vec::new();
        block_on(watch(self, &request, &self.stop, self.timing, &mut |note| {
            if note == IdleNote::Arrived {
                let stream = self.opened.borrow().len();
                by_stream.resize(by_stream.len().max(stream), 0);
                by_stream[stream - 1] += 1;
            }
        }));
        by_stream
    }
}

struct Chunks {
    clock: Rc<Cell<i64>>,
    withins: Rc<RefCell<Vec<u32>>>,
    then: Then,
    pace: i64,
    chunks: VecDeque<Vec<u8>>,
}

impl EventStream for Chunks {
    async fn next(&mut self, within: u32) -> Result<Option<Vec<u8>>, TransportError> {
        self.withins.borrow_mut().push(within);
        match self.chunks.pop_front() {
            Some(chunk) => {
                self.clock.set(self.clock.get() + self.pace);
                Ok(Some(chunk))
            }
            None if self.then == Then::Silent => {
                self.clock.set(self.clock.get() + i64::from(within));
                Err(TransportError::TimedOut)
            }
            None => Ok(None),
        }
    }
}

impl PushHost for Host {
    type Exchange = StandIn;
    type Stream = Chunks;

    fn exchange(&self) -> StandIn {
        self.server.clone()
    }

    async fn secret(&self) -> Option<String> {
        if let Some(known) = self.mints {
            self.minted.set(self.minted.get() + 1);
            let token = format!("minted-{}", self.minted.get());
            if known {
                self.server.with(|d| d.token = Some(token.clone()));
            }
            return Some(token);
        }
        let mut secrets = self.secrets.borrow_mut();
        if secrets.len() > 1 || self.run_out { secrets.pop_front() } else { secrets.front().cloned() }
    }

    async fn open(&self, request: &HttpRequest, within: u32) -> Result<(HttpResponse, Chunks), TransportError> {
        self.open_withins.borrow_mut().push(within);
        if let Some(changes) = self.changes.borrow_mut().pop_front() {
            self.server.with(|d| changes.iter().for_each(|types| d.announce(ACCOUNT, types)));
        }
        if let Some(Some(status)) = self.refusals.borrow_mut().pop_front() {
            self.server.with(|d| d.refuse_next_stream.push_back((status, None)));
        }
        self.opened.borrow_mut().push(request.clone());
        if self.stop_after.is_some_and(|most| self.opened.borrow().len() >= most) {
            self.stop.store(true, Ordering::Relaxed);
        }
        if self.unanswered.get() > 0 {
            self.unanswered.set(self.unanswered.get() - 1);
            self.clock.set(self.clock.get() + i64::from(within));
            return Err(TransportError::TimedOut);
        }
        let answer = self.server.exchange(request).await?;
        let mut head = HttpResponse::new(answer.status(), Vec::new());
        for (name, value) in [("Content-Type", answer.content_type()), ("Retry-After", answer.retry_after()), ("Location", answer.location())] {
            if let Some(value) = value {
                head.set_field(name, value);
            }
        }
        // In chunks of seven octets: an event, a line, even a line end, split anywhere.
        let chunks = answer.body().chunks(7).map(<[u8]>::to_vec).collect();
        Ok((head, Chunks { clock: self.clock.clone(), withins: self.withins.clone(), then: self.then, pace: self.pace, chunks }))
    }

    async fn pause(&self, seconds: u32) {
        self.paused.borrow_mut().push(seconds);
        self.clock.set(self.clock.get() + i64::from(seconds));
    }

    fn now(&self) -> i64 {
        self.clock.get()
    }
}

fn arrived(notes: &[IdleNote]) -> usize {
    notes.iter().filter(|n| **n == IdleNote::Arrived).count()
}

fn client(server: &StandIn) -> Client {
    let connection = block_on(Connection::connect(server.clone(), SESSION, Credentials::bearer(TOKEN).unwrap())).unwrap();
    connection.client().clone()
}

#[test]
fn the_request_asks_for_the_types_closeafter_no_and_a_ping_with_the_credential_in_the_header_alone() {
    let client = client(&StandIn::new());
    let request = client.event_source_request(&TYPES.join(","), false, 60).unwrap().unwrap();
    assert_eq!(request.method(), Method::Get);
    assert_eq!(request.kind(), RequestKind::EventSource);
    assert_eq!(
        request.url(),
        "https://jmap.standin.example/jmap/eventsource/?types=Mailbox%2CEmailDelivery%2CAddressBook%2CContactCard&closeafter=no&ping=60"
    );
    let fields: Vec<(&str, &str)> = request.fields().collect();
    assert!(fields.contains(&("Authorization", "Bearer standin-token")));
    assert!(fields.contains(&("Accept", "text/event-stream")));
    assert!(!request.url().contains(TOKEN), "never a token in the address");
    assert!(!format!("{request:?}").contains(TOKEN));
    assert_eq!(request.max_response_bytes(), crate::http::EVENT_SOURCE_RESPONSE_LIMIT);
    assert!(client.event_source_request("Mailbox", true, 0).unwrap().unwrap().url().ends_with("?types=Mailbox&closeafter=state&ping=0"));
}

/// A session at `https://jmap.example.com/jmap/session` whose event source is `event_source`.
fn session_with(event_source: Option<&str>) -> Session {
    let mut session = json!({
        "capabilities": {"urn:ietf:params:jmap:core": {}, "urn:ietf:params:jmap:mail": {}},
        "accounts": {"A1": {"name": "ada@example.org", "isPersonal": true, "accountCapabilities": {"urn:ietf:params:jmap:mail": {}}}},
        "primaryAccounts": {"urn:ietf:params:jmap:mail": "A1"},
        "apiUrl": "/jmap/api/",
        "downloadUrl": "/jmap/download/{accountId}/{blobId}/{name}",
        "uploadUrl": "/jmap/upload/{accountId}/",
        "state": "s1",
    });
    if let Some(template) = event_source {
        session["eventSourceUrl"] = json!(template);
    }
    Session::parse(session.to_string().as_bytes(), &Address::parse("https://jmap.example.com/jmap/session").unwrap()).unwrap()
}

#[test]
fn no_event_source_or_one_on_another_origin_is_no_push() {
    let credentials = || Credentials::bearer("token-for-the-test").unwrap();
    let client = |template: Option<&str>| Client::new(session_with(template), credentials()).unwrap();
    assert!(client(None).event_source_request("*", false, 60).unwrap().is_none());
    for elsewhere in [
        "https://push.example.net/es?types={types}&closeafter={closeafter}&ping={ping}",
        "https://jmap.example.com:8443/es?types={types}&closeafter={closeafter}&ping={ping}",
    ] {
        assert!(client(Some(elsewhere)).event_source_request("*", false, 60).unwrap().is_none(), "{elsewhere}");
    }
    let own = client(Some("/es/{types}/{closeafter}/{ping}"));
    assert_eq!(own.event_source_request("Mailbox", false, 60).unwrap().unwrap().url(), "https://jmap.example.com/es/Mailbox/no/60");
}

#[test]
fn the_opening_is_judged_by_its_status_and_content_type() {
    let client = client(&StandIn::new());
    let request = client.event_source_request("*", false, 60).unwrap().unwrap();
    let judge = |status: u16, content_type: &str| {
        let mut head = HttpResponse::new(status, Vec::new()).with_field("Content-Type", content_type);
        if status == 429 {
            head.set_field("Retry-After", "30");
        }
        judge_open(&request, &head, client.redactor())
    };
    assert_eq!(judge(200, "text/event-stream"), Ok(()));
    assert_eq!(judge(200, "Text/Event-Stream; charset=utf-8"), Ok(()));
    assert!(matches!(judge(200, "application/json"), Err(Error::Unusable(_))));
    assert!(matches!(judge(204, "text/event-stream"), Err(Error::Unusable(_))));
    assert_eq!(judge(401, "text/plain"), Err(Error::CredentialsRefused));
    assert!(matches!(judge(429, "text/plain"), Err(Error::Busy { retry_after: Some(_) })));
    assert_eq!(judge(404, "text/plain"), Err(Error::NotFound));
}

fn state(data: serde_json::Value) -> Event {
    Event { kind: "state".into(), data: data.to_string() }
}

#[test]
fn a_state_event_is_a_state_change_held_to_its_shape() {
    let change = json!({"@type": "StateChange", "changed": {"A1": {"Mailbox": "s9", "EmailDelivery": "s9"}}});
    let PushEvent::Changed(read) = read_event(&state(change)) else { panic!("a state change") };
    assert_eq!(read.changed["A1"]["Mailbox"], "s9");
    for bad in [
        json!({"changed": {"A1": {"Mailbox": "s9"}}}),
        json!({"@type": "Other", "changed": {"A1": {"Mailbox": "s9"}}}),
        json!({"@type": "StateChange", "changed": []}),
        json!({"@type": "StateChange", "changed": {"A1": {"Mailbox": 9}}}),
        json!({"@type": "StateChange", "changed": {"not an id!": {"Mailbox": "s9"}}}),
        json!({"@type": "StateChange", "changed": {"A1": {"Mailbox": "s".repeat(2000)}}}),
        json!([1, 2, 3]),
    ] {
        assert_eq!(read_event(&state(bad.clone())), PushEvent::Other, "{bad}");
    }
    assert_eq!(read_event(&Event { kind: "state".into(), data: "not json".into() }), PushEvent::Other);
    let many: serde_json::Map<String, serde_json::Value> = (0..300).map(|n| (format!("T{n}"), json!("s1"))).collect();
    assert_eq!(read_event(&state(json!({"@type": "StateChange", "changed": {"A1": many}}))), PushEvent::Other);
    // A message event carrying a state change is not a state event (RFC 8620 §7.3 names it `state`).
    let message = Event { kind: "message".into(), data: json!({"@type": "StateChange", "changed": {}}).to_string() };
    assert_eq!(read_event(&message), PushEvent::Other);
}

#[test]
fn a_ping_says_its_interval_when_it_can_be_used() {
    let ping = |data: &str| read_event(&Event { kind: "ping".into(), data: data.into() });
    assert_eq!(ping(r#"{"interval": 120}"#), PushEvent::Ping(Some(120)));
    for bad in [r#"{"interval": 0}"#, r#"{"interval": -5}"#, r#"{"interval": 99999}"#, r#"{}"#, "", "60"] {
        assert_eq!(ping(bad), PushEvent::Ping(None), "{bad}");
    }
    assert_eq!(silence_limit(60), 130);
    assert_eq!(silence_limit(u32::MAX), u32::MAX);
}

#[test]
fn a_change_concerns_the_run_when_it_is_of_the_accounts_mail_or_of_contacts() {
    let server = StandIn::new();
    server.with(|d| d.contacts.on = true);
    let with_contacts = client(&server);
    let change = |account: &str, types: &[&str]| StateChange {
        kind: "StateChange".into(),
        changed: [(account.to_string(), types.iter().map(|t| (t.to_string(), "s2".to_string())).collect())].into_iter().collect(),
    };
    assert!(concerns(&change(ACCOUNT, &["Mailbox"]), &with_contacts));
    assert!(concerns(&change(ACCOUNT, &["EmailDelivery"]), &with_contacts));
    assert!(concerns(&change(ACCOUNT, &["ContactCard"]), &with_contacts));
    assert!(!concerns(&change(ACCOUNT, &["Email", "Thread", "Identity"]), &with_contacts), "not asked for");
    assert!(!concerns(&change("A9", &["Mailbox", "AddressBook"]), &with_contacts), "an account the session doesn't list");
    let without_contacts = client(&StandIn::new());
    assert!(!concerns(&change(ACCOUNT, &["AddressBook"]), &without_contacts));
}

#[test]
fn the_wait_doubles_to_five_minutes_and_a_stream_that_lasted_starts_it_afresh() {
    let mut reopen = Reopen::new(Timing::default());
    let waits: Vec<u32> = (0..8).map(|_| reopen.ended(0, None)).collect();
    assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300]);
    assert_eq!(reopen.ended(300, None), 5);
    assert_eq!(reopen.ended(0, None), 10);
    // The stream's own reconnection time is waited when it is longer, to five minutes.
    let mut reopen = Reopen::new(Timing::default());
    assert_eq!(reopen.ended(0, Some(30_500)), 31);
    assert_eq!(reopen.ended(0, Some(3_600_000)), 300);
    assert_eq!(reopen.ended(0, Some(1)), 20);
}

#[test]
fn twelve_openings_that_didnt_last_in_an_hour_are_too_often() {
    let mut reopen = Reopen::new(Timing::default());
    let start = 1_000_000;
    for n in 0..12 {
        assert_eq!(reopen.attempt(start + n), None);
    }
    assert_eq!(reopen.attempt(start + 20), Some(IdleEnd::TooOften));
    // An hour after the first, there is room again.
    assert_eq!(reopen.attempt(start + 3600), None);
    // One that lasted is forgiven.
    let mut reopen = Reopen::new(Timing::default());
    for n in 0..30 {
        assert_eq!(reopen.attempt(start + n), None, "opening {n}");
        reopen.ended(300, None);
    }
}

#[test]
fn a_failed_opening_is_waited_out_or_ends_the_watch() {
    let now = 1_000_000;
    let mut reopen = Reopen::new(Timing::default());
    assert_eq!(reopen.failed(&Error::Transport(TransportError::Unreachable), now), Ok(5));
    assert_eq!(reopen.failed(&Error::Http { status: 502, detail: None }, now), Ok(10));
    let busy = |seconds: u64| Error::Busy { retry_after: Some(crate::RetryAfter::Delay(std::time::Duration::from_secs(seconds))) };
    assert_eq!(reopen.failed(&busy(120), now), Ok(120));
    assert_eq!(reopen.failed(&busy(1), now), Ok(40), "never less than the wait");
    assert_eq!(reopen.failed(&busy(100_000), now), Ok(3600), "an hour at most");
    assert_eq!(reopen.failed(&Error::Busy { retry_after: None }, now), Ok(160));
    assert_eq!(reopen.failed(&Error::CredentialsRefused, now), Err(IdleEnd::Refused));
    assert_eq!(reopen.failed(&Error::Transport(TransportError::Aborted), now), Err(IdleEnd::Stopped));
    for no_push in [
        Error::NotFound,
        Error::NoMailAccount,
        Error::Transport(TransportError::RedirectRefused),
        Error::Http { status: 418, detail: None },
        Error::Unusable(crate::Unusable::WrongContentType),
    ] {
        assert_eq!(reopen.failed(&no_push, now), Err(IdleEnd::NoIdle), "{no_push:?}");
    }
}

#[test]
fn new_mail_on_the_stream_says_arrived_and_a_dropped_stream_is_opened_again_with_a_catch_up() {
    let server = StandIn::new();
    // What happened before the watch: the first stream's first StateChange.
    server.with(|d| d.deliver("M1", b"Subject: one\r\n\r\nhello\r\n", &[], "2026-10-15T06:00:00Z"));
    let mut host = Host::new(&server);
    host.stop_after = Some(3);
    // On the second stream, mail delivered twice (each change split over many chunks).
    let mail: &'static [&'static str] = &["EmailDelivery", "Mailbox"];
    host.changes = RefCell::new(VecDeque::from([vec![], vec![mail, mail]]));
    let notes = host.watch();
    // Each stream its catch-up, the first the change before the watch, the second its two; then the
    // watch is stopped.
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::Stopped)));
    assert_eq!(arrived(&notes), 3 + 1 + 2);
    assert_eq!(*host.paused.borrow(), [5, 10], "the wait doubles");
    // Every stream the same request: the session's event source with the types, kept open, pinging.
    let opened = host.opened.borrow();
    assert_eq!(opened.len(), 3);
    for request in opened.iter() {
        assert!(request.url().ends_with("?types=Mailbox%2CEmailDelivery%2CAddressBook%2CContactCard&closeafter=no&ping=60"));
        assert!(!request.url().contains(TOKEN));
    }
    assert_eq!(server.with(|d| d.streams.len()), 3);
    // Before the server pings, silence is judged by the ping asked for.
    assert_eq!(host.withins.borrow().first(), Some(&130));
}

#[test]
fn the_servers_ping_interval_is_what_silence_is_judged_by() {
    let server = StandIn::new();
    let mut host = Host::new(&server);
    // Asked for every 400 seconds, the stand-in pings every 300.
    host.timing.ping = 400;
    host.stop_after = Some(2);
    host.then = Then::Silent;
    host.watch();
    let withins = host.withins.borrow();
    assert_eq!(withins.first(), Some(&810));
    assert_eq!(withins.last(), Some(&610), "{withins:?}");
    assert!(host.opened.borrow()[0].url().ends_with("&ping=400"));
}

#[test]
fn a_silent_stream_is_opened_again() {
    let server = StandIn::new();
    let mut host = Host::new(&server);
    host.then = Then::Silent;
    host.stop_after = Some(2);
    let notes = host.watch();
    assert_eq!(host.opened.borrow().len(), 2);
    assert_eq!(*host.paused.borrow(), [5]);
    assert_eq!(arrived(&notes), 2, "the catch-up of each opening");
}

#[test]
fn an_opening_whose_answer_never_comes_is_called_off_and_made_again() {
    let server = StandIn::new();
    let mut host = Host::new(&server);
    host.unanswered.set(1);
    host.stop_after = Some(2);
    let notes = host.watch();
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::Stopped)));
    // Each opening may wait for its answer as long as a stream may be silent, no longer.
    assert_eq!(*host.open_withins.borrow(), [silence_limit(60); 2]);
    assert_eq!(host.opened.borrow().len(), 2);
    assert_eq!(*host.paused.borrow(), [5], "the wait before the next opening, as after any failed one");
    assert_eq!(arrived(&notes), 1, "the catch-up of the opening that was answered");
}

#[test]
fn a_stream_that_keeps_dropping_ends_the_watch_as_too_often() {
    let server = StandIn::new();
    let host = Host::new(&server);
    let notes = host.watch();
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::TooOften)));
    assert_eq!(host.opened.borrow().len(), 12);
    assert_eq!(*host.paused.borrow(), [5, 10, 20, 40, 80, 160, 300, 300, 300, 300, 300, 300]);
}

#[test]
fn a_stream_that_lasted_is_opened_again_soon_and_for_as_long_as_it_lasts() {
    let server = StandIn::new();
    let mut host = Host::new(&server);
    // Each chunk takes a minute: a stream of the stand-in lasts well over five minutes.
    host.pace = 60;
    host.stop_after = Some(20);
    let notes = host.watch();
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::Stopped)));
    assert_eq!(host.paused.borrow().len(), 19);
    assert!(host.paused.borrow().iter().all(|w| *w == 5));
}

#[test]
fn a_credential_turned_down_is_asked_for_again_and_a_renewed_one_opens_the_stream() {
    let server = StandIn::new();
    server.with(|d| d.token = Some("renewed-token".into()));
    let mut host = Host::new(&server);
    host.secrets = RefCell::new(VecDeque::from([TOKEN.to_string(), "renewed-token".to_string()]));
    host.stop_after = Some(1);
    let notes = host.watch();
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::Stopped)));
    assert_eq!(host.opened.borrow().len(), 1);
    assert!(host.paused.borrow().is_empty(), "no wait before the renewed credential goes");
    assert!(host.opened.borrow()[0].fields().any(|f| f == ("Authorization", "Bearer renewed-token")));
}

#[test]
fn the_same_credential_turned_down_again_or_none_ends_the_watch_as_refused() {
    let server = StandIn::new();
    server.with(|d| d.token = Some("another".into()));
    let host = Host::new(&server);
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::Refused)]);
    assert!(host.opened.borrow().is_empty(), "the session was refused; no stream was asked for");
    // Nothing to sign in with.
    let host = Host::new(&StandIn::new());
    host.secrets.borrow_mut().clear();
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::Refused)]);
}

#[test]
fn an_event_source_that_alone_turns_the_credential_down_ends_the_watch_without_push_not_as_refused() {
    // The session and the API let the credential in; the event source turns it down every time.
    let server = StandIn::new();
    server.with(|d| d.refuse_event_source = true);
    let host = Host::new(&server);
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::NoIdle)], "the mail is still read with it: the account keeps to its timer");
    assert_eq!(host.opened.borrow().len(), 1, "the same credential is not sent to the event source again");
    assert!(host.paused.borrow().is_empty());
    // Turned down once and then the same credential again: the same.
    let server = StandIn::new();
    server.with(|d| d.refuse_next_stream.push_back((401, None)));
    let host = Host::new(&server);
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::NoIdle)]);
    assert_eq!(host.opened.borrow().len(), 1);
}

#[test]
fn a_credential_the_event_source_turned_down_is_asked_for_again_and_one_the_session_turns_down_is_refused() {
    // The event source turns the first credential down; the host hands over another, which the session
    // turns down: that is the owner's credential refused.
    let server = StandIn::new();
    server.with(|d| d.refuse_event_source = true);
    let mut host = Host::new(&server);
    host.secrets = RefCell::new(VecDeque::from([TOKEN.to_string(), "renewed-token".to_string()]));
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::Refused)]);
    assert_eq!(host.opened.borrow().len(), 1, "the renewed credential got no further than the session");
    assert!(host.paused.borrow().is_empty(), "no wait before the renewed credential goes");
}

#[test]
fn no_credential_or_an_unusable_one_after_the_event_source_alone_turned_it_down_ends_the_watch_without_push() {
    // The page's hook hands over the credential the session takes, and then nothing (it timed out while
    // the tab woke up), an empty one, or one that can't be sent: the event source's refusal still decides.
    for (secrets, run_out) in [(&[TOKEN][..], true), (&[TOKEN, ""], false), (&[TOKEN, "not a token"], false)] {
        let server = StandIn::new();
        server.with(|d| d.refuse_event_source = true);
        let mut host = Host::new(&server);
        host.secrets = RefCell::new(secrets.iter().map(ToString::to_string).collect());
        host.run_out = run_out;
        assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::NoIdle)], "{secrets:?}, then none: {run_out}");
        assert_eq!(host.opened.borrow().len(), 1);
        assert!(host.paused.borrow().is_empty());
    }
    // After the session turned the credential down, nothing more is refused, as before.
    let server = StandIn::new();
    server.with(|d| d.token = Some("another".into()));
    let mut host = Host::new(&server);
    host.run_out = true;
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::Refused)]);
    assert!(host.opened.borrow().is_empty());
}

#[test]
fn no_credential_after_a_stream_opened_ends_the_watch_without_push_not_as_refused() {
    // A stream opened and ended; asked again before the next opening, the page's hook hands over nothing
    // (its token refresh failed while the network was down), an empty one, or one that can't be sent.
    for (secrets, run_out) in [(&[TOKEN][..], true), (&[TOKEN, ""], false), (&[TOKEN, "not a token"], false)] {
        let mut host = Host::new(&StandIn::new());
        host.secrets = RefCell::new(secrets.iter().map(ToString::to_string).collect());
        host.run_out = run_out;
        let notes = host.watch();
        assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::NoIdle)), "{secrets:?}, then none: {run_out}");
        assert_eq!(host.opened.borrow().len(), 1);
        assert_eq!(host.paused.borrow().len(), 1, "the stream ended and was waited on before the ask");
    }
}

#[test]
fn a_new_credential_on_every_ask_is_asked_for_once_and_a_second_refusal_ends_the_watch() {
    // The event source turns down every credential the session lets in.
    let server = StandIn::new();
    server.with(|d| d.refuse_event_source = true);
    let mut host = Host::new(&server);
    host.mints = Some(true);
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::NoIdle)], "not twelve openings and TooOften");
    assert_eq!(host.minted.get(), 2);
    assert_eq!(host.opened.borrow().len(), 2);
    assert!(host.paused.borrow().is_empty());
    // The session turns every one down.
    let server = StandIn::new();
    let mut host = Host::new(&server);
    host.mints = Some(false);
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::Refused)]);
    assert_eq!(host.minted.get(), 2);
    assert!(host.opened.borrow().is_empty());
}

#[test]
fn a_busy_server_that_names_a_date_is_waited_out_until_then() {
    // Sun, 06 Nov 1994 08:49:37 GMT.
    let now = 784_111_777;
    let at = |date: &str| Error::Busy { retry_after: crate::RetryAfter::parse(date) };
    let mut reopen = Reopen::new(Timing::default());
    assert_eq!(reopen.failed(&at("Sun, 06 Nov 1994 08:51:37 GMT"), now), Ok(120));
    assert_eq!(reopen.failed(&at("Sun, 06 Nov 1994 08:49:00 GMT"), now), Ok(10), "a date gone by: the wait");
    assert_eq!(reopen.failed(&at("Mon, 07 Nov 1994 08:49:37 GMT"), now), Ok(3600), "an hour at most");
    assert_eq!(reopen.failed(&at("Sunday, 06-Nov-94 08:59:37 GMT"), now), Ok(600), "the RFC 850 form too");
}

#[test]
fn a_busy_server_is_waited_out_as_it_asks() {
    let server = StandIn::new();
    server.with(|d| d.refuse_next_stream.push_back((429, Some(120))));
    let mut host = Host::new(&server);
    host.stop_after = Some(2);
    let notes = host.watch();
    assert_eq!(host.paused.borrow().first(), Some(&120));
    assert_eq!(arrived(&notes), 1, "the catch-up of the one stream that opened");
}

#[test]
fn an_odd_answer_after_a_stream_has_opened_is_passing_but_before_one_has_it_is_no_push() {
    // #2426: once a stream has opened, a 404 (a proxy while the server restarts) doesn't turn push off.
    let server = StandIn::new();
    let mut host = Host::new(&server);
    host.refusals = RefCell::new(VecDeque::from([None, Some(404)]));
    host.stop_after = Some(3);
    let notes = host.watch();
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::Stopped)), "{notes:?}");
    assert_eq!(host.opened.borrow().len(), 3);
    assert_eq!(*host.paused.borrow(), [5, 10], "the wait doubles as after any failed opening");
    // The first opening answered so: the server has no push here.
    let server = StandIn::new();
    let host = Host::new(&server);
    host.refusals.borrow_mut().push_back(Some(404));
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::NoIdle)]);
    assert_eq!(host.opened.borrow().len(), 1);
}

#[test]
fn a_session_without_an_event_source_ends_the_watch_and_asks_for_no_stream() {
    let server = StandIn::new();
    server.with(|d| d.event_source = false);
    let host = Host::new(&server);
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::NoIdle)]);
    assert!(host.opened.borrow().is_empty());
}

#[test]
fn a_change_of_another_type_says_nothing() {
    let server = StandIn::new();
    let mut host = Host::new(&server);
    host.stop_after = Some(2);
    // A change of `Mailbox`, then one of `Identity`, `Email` and `Thread`: types not asked for, which the
    // stand-in leaves out, so no event at all.
    let (mailbox, others): (&'static [&'static str], &'static [&'static str]) = (&["Mailbox"], &["Identity", "Email", "Thread"]);
    host.changes = RefCell::new(VecDeque::from([vec![mailbox, others], vec![mailbox]]));
    assert_eq!(host.arrived_by_stream(), [2, 1], "the catch-up and the `Mailbox` change; the second stream is stopped as it opens");
}

#[test]
fn the_first_state_change_of_each_opening_is_heard_as_the_later_ones() {
    let server = StandIn::new();
    let mut host = Host::new(&server);
    // (The fourth stream is stopped as it opens: its catch-up is said, and nothing of it is read.)
    host.stop_after = Some(4);
    let mail: &'static [&'static str] = &["EmailDelivery", "Mailbox"];
    // The first stream: one change; the second and the third, opened again: two changes each.
    host.changes = RefCell::new(VecDeque::from([vec![mail], vec![mail, mail], vec![mail, mail], vec![]]));
    // The catch-up of each opening, and each change (whether the catch-up covers it is the window's to
    // know: it queues one run for all that is heard while that run waits).
    assert_eq!(host.arrived_by_stream(), [2, 3, 3, 1]);
}

#[test]
fn a_change_after_an_opening_with_nothing_missed_is_news() {
    let server = StandIn::new();
    let mut host = Host::new(&server);
    // The first stream: the server has missed nothing and sends no StateChange at all; the second: one
    // change, its first StateChange, which is news, not a baseline to pass over.
    let mail: &'static [&'static str] = &["EmailDelivery", "Mailbox"];
    // (The third stream is stopped as it opens.)
    host.stop_after = Some(3);
    host.changes = RefCell::new(VecDeque::from([vec![], vec![mail], vec![]]));
    assert_eq!(host.arrived_by_stream(), [1, 2, 1], "the catch-up of each opening, and the change");
}

#[test]
fn a_watch_stopped_before_it_begins_opens_nothing() {
    let host = Host::new(&StandIn::new());
    host.stop.store(true, Ordering::Relaxed);
    assert_eq!(host.watch(), [IdleNote::Ended(IdleEnd::Stopped)]);
    assert!(host.opened.borrow().is_empty() && host.server.seen().is_empty());
}

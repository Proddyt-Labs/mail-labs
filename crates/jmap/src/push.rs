// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! New mail the moment the server has it: the event source of a JMAP session (RFC 8620 §7.3), listened to
//! for as long as the program wants, with no I/O of its own. [`watch`] does what a watch does and the
//! program's [`PushHost`] does the I/O: a `GET` it reads as it comes, a wait, the clock, the credential.
//!
//! - **What is asked for.** The changes of `Mailbox`, `EmailDelivery` (RFC 8621 §1.5: new mail delivered),
//!   `AddressBook` and `ContactCard` ([`TYPES`]), the stream kept open (`closeafter=no`) with a ping every
//!   [`Timing::ping`] seconds. The address is the session's template filled in with those values, on the
//!   session's own origin or not at all ([`Client::event_source_request`]); the credentials go in the
//!   `Authorization` field, as for every other request, never in the address.
//! - **What is heard.** Each `state` event is a StateChange (§7.1); one that names the account's mail, or
//!   one of the session's accounts' contacts, says [`IdleNote::Arrived`], at most once a chunk, and the
//!   window queues the account's Send/Receive. Nothing of the change itself is passed on: the run reads
//!   what changed. Each `ping` event says how often the server pings ([`read_event`]).
//! - **The first StateChange of a stream** is heard as every other one. A server may send the changes a
//!   client missed as soon as the stream is open (§7.3, a SHOULD), and the catch-up run of the opening
//!   reads them; but one that has missed nothing sends nothing, and its first StateChange is then news
//!   that came after the catch-up. Which of the two it is, only the window knows: a StateChange heard
//!   while the account's catch-up run still waits in line queues nothing more (`idle_watch.rs` in the
//!   window's crate), and one heard once that run has begun queues the next.
//! - **Silence.** A stream that says nothing (not a ping, not a comment) for twice its ping interval and ten
//!   seconds more is taken for gone ([`silence_limit`]).
//! - **Reopened.** A stream that ends, goes silent or breaks a limit is opened again after a wait that
//!   doubles from five seconds to five minutes, or the longer reconnection time the stream asked for, five
//!   minutes at most too; one that had lasted five minutes starts the wait afresh. No more than
//!   [`Timing::attempts`] openings that didn't last go in an hour; then the watch gives up
//!   ([`IdleEnd::TooOften`]) and the window decides when to try again ([`Reopen`]). Every opening, the first
//!   too, says [`IdleNote::Arrived`] once it is open, so that what came while the stream was down, or before
//!   it was first opened, is read.
//! - **Refused.** When the server turns the credential down (401), the host is asked for the credential
//!   once more, so that a page that holds a renewed token hands it over, and the stream is opened again at
//!   once; the same credential, none, one that can't be sent, or a second refusal ends the watch (a host
//!   that hands over a new credential every time is asked once, as a run asks once). Turned down by the
//!   session, it ends as [`IdleEnd::Refused`]: the owner's credential is wrong, and the account waits for
//!   the owner. Turned down by the event source alone, when the session had just let the same credential
//!   in, it ends as [`IdleEnd::NoIdle`]: the mail is still read with it, and the account keeps to its
//!   timer, also when the host hands over nothing the second time. None at all is refused only before a
//!   stream has opened: once one has, the credential was let in, and a host that hands over nothing later
//!   (a page's hook that failed while the network was down) ends the watch as [`IdleEnd::NoIdle`]. A busy
//!   server (429, 503) is waited out as long as its `Retry-After` says, in seconds or as a date (an hour
//!   at most).
//! - **No push.** A session with no usable event source, one that answers with anything but an event
//!   stream, and a server that sends the request elsewhere end the watch ([`IdleEnd::NoIdle`]): the
//!   account keeps to its timer.
//!
//! What a server sends is hostile: the stream is read through the bounded [`EventParser`], no more than
//! [`EVENT_SOURCE_RESPONSE_LIMIT`] octets of one stream are read (it is then opened again), and a
//! StateChange is held to [`MAX_CHANGED_ACCOUNTS`] accounts and [`MAX_CHANGED_TYPES`] types each.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

use mailcraft_jmap_types::StateChange;
use mailcraft_model::sync::{IdleEnd, IdleNote, JmapMailRequest};
use serde_json::Value;

use crate::classify::{judge_response, media_type_is, parse_json};
use crate::client::Client;
use crate::connection::Connection;
use crate::credentials::Credentials;
use crate::error::{Error, Unusable};
use crate::http::{EVENT_SOURCE_RESPONSE_LIMIT, HttpExchange, HttpRequest, HttpResponse, TransportError};
use crate::id::Id;
use crate::mail::contacts::CAPABILITY_CONTACTS;
use crate::redact::Redactor;
use crate::retry::{MAX_RETRY_DELAY, UnixTime};
use crate::session::{MAX_ACCOUNTS, MAX_STATE_LEN};

pub mod events;

pub use events::{Event, EventParser, StreamError};

/// The types whose changes are asked for: the mailboxes (their counts change with what is read, moved or
/// deleted on another device), new mail delivered (RFC 8621 §1.5), and the address books and their cards
/// (RFC 9610).
pub const TYPES: [&str; 4] = ["Mailbox", "EmailDelivery", "AddressBook", "ContactCard"];
/// Of those, the ones of mail, which count for the account's mail account alone.
const MAIL_TYPES: [&str; 2] = ["Mailbox", "EmailDelivery"];
/// Of those, the ones of contacts, which count for any account of the session that offers contacts.
const CONTACT_TYPES: [&str; 2] = ["AddressBook", "ContactCard"];

/// The most accounts a StateChange may name.
pub const MAX_CHANGED_ACCOUNTS: usize = MAX_ACCOUNTS;
/// The most types a StateChange may name for one account.
pub const MAX_CHANGED_TYPES: usize = 256;
/// The longest type name kept.
const MAX_TYPE_NAME: usize = 256;
/// The longest ping interval a server may say it uses, in seconds.
const MAX_PING: u32 = 3600;

/// What one event of the stream says (RFC 8620 §7.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushEvent {
    /// A `state` event: the StateChange it carries.
    Changed(StateChange),
    /// A `ping` event: the interval the server pings at, in seconds, when it says one that can be used.
    Ping(Option<u32>),
    /// Anything else, or a `state` event whose data isn't a StateChange that can be used: nothing.
    Other,
}

/// What `event` says. A StateChange is held to its shape (§7.1: `@type` `StateChange`, `changed` an
/// object of accounts, each an object of type names and states) and to the limits of the module.
pub fn read_event(event: &Event) -> PushEvent {
    match event.kind.as_str() {
        "state" => read_change(&event.data).map_or(PushEvent::Other, PushEvent::Changed),
        "ping" => PushEvent::Ping(read_ping(&event.data)),
        _ => PushEvent::Other,
    }
}

fn read_change(data: &str) -> Option<StateChange> {
    let value = parse_json(data.as_bytes()).ok()?;
    let object = value.as_object()?;
    if object.get("@type").and_then(Value::as_str) != Some("StateChange") {
        return None;
    }
    let changed = object.get("changed")?.as_object()?;
    if changed.len() > MAX_CHANGED_ACCOUNTS {
        return None;
    }
    let mut change = StateChange { kind: "StateChange".to_owned(), changed: Default::default() };
    for (account, types) in changed {
        let types = types.as_object()?;
        if Id::new(account).is_err() || types.len() > MAX_CHANGED_TYPES {
            return None;
        }
        let mut states = std::collections::BTreeMap::new();
        for (name, state) in types {
            let state = state.as_str()?;
            if name.is_empty() || name.len() > MAX_TYPE_NAME || state.len() > MAX_STATE_LEN {
                return None;
            }
            states.insert(name.clone(), state.to_owned());
        }
        change.changed.insert(account.clone(), states);
    }
    Some(change)
}

fn read_ping(data: &str) -> Option<u32> {
    let value = parse_json(data.as_bytes()).ok()?;
    let interval = value.get("interval")?.as_u64()?;
    u32::try_from(interval).ok().filter(|interval| (1..=MAX_PING).contains(interval))
}

/// Whether `change` is news for the run of `client`'s account: a change of its mail account's mailboxes or
/// mail delivered, or of the address books or cards of an account of the session that offers contacts.
pub fn concerns(change: &StateChange, client: &Client) -> bool {
    let session = client.session();
    change.changed.iter().any(|(account, types)| {
        let names = |of: &[&str]| types.keys().any(|name| of.contains(&name.as_str()));
        let mail = account.as_str() == client.account_id().as_str() && names(&MAIL_TYPES);
        let contacts =
            names(&CONTACT_TYPES) && Id::new(account).ok().and_then(|id| session.account(&id)).is_some_and(|a| a.has_capability(CAPABILITY_CONTACTS));
        mail || contacts
    })
}

/// Judges the answer to [`Client::event_source_request`], given by its status and its header fields (the
/// body of an error is not read): `Ok` for `200` with `text/event-stream`, as the WHATWG HTML Standard
/// asks of an event source. A refusal is what [`judge_response`] makes of it; another success is a server
/// that has no event stream to give.
pub fn judge_open(request: &HttpRequest, head: &HttpResponse, redactor: &Redactor) -> Result<(), Error> {
    judge_response(request, head, redactor)?;
    if head.status() != 200 || !media_type_is(head.content_type(), "text/event-stream") {
        return Err(Error::Unusable(Unusable::Shape("the event source answered with something other than an event stream")));
    }
    Ok(())
}

/// How long a stream whose server pings every `ping` seconds may say nothing before it is taken for gone,
/// in seconds: twice that, and ten seconds more.
pub fn silence_limit(ping: u32) -> u32 {
    ping.saturating_mul(2).saturating_add(10)
}

/// The times and limits of a watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// The ping interval asked for, in seconds (RFC 8620 §7.3: a server may hold it to between 30 and 300).
    pub ping: u32,
    /// The wait before the first reopening, in seconds, doubling to `backoff_most`.
    pub backoff: u32,
    /// The longest wait between two openings, in seconds.
    pub backoff_most: u32,
    /// Most openings in an hour that didn't last.
    pub attempts: usize,
    /// A stream that lasted this long, in seconds, was no failure.
    pub lasting: u32,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing { ping: 60, backoff: 5, backoff_most: 5 * 60, attempts: 12, lasting: 5 * 60 }
    }
}

/// When a watch opens the stream again: the wait that doubles and the openings of the last hour.
#[derive(Clone, Debug)]
pub struct Reopen {
    timing: Timing,
    /// When (seconds) each opening of the last hour was made that hasn't been forgiven by lasting.
    tried: VecDeque<i64>,
    /// The next wait, in seconds.
    wait: u32,
}

impl Reopen {
    /// A watch that has opened nothing yet.
    pub fn new(timing: Timing) -> Reopen {
        Reopen { timing, tried: VecDeque::new(), wait: timing.backoff }
    }

    /// Before an opening, at `now` (seconds): `None` to go on with it, or the end of the watch when the
    /// hour's openings are spent.
    pub fn attempt(&mut self, now: i64) -> Option<IdleEnd> {
        while self.tried.front().is_some_and(|at| now.saturating_sub(*at) >= 3600) {
            self.tried.pop_front();
        }
        if self.tried.len() >= self.timing.attempts {
            return Some(IdleEnd::TooOften);
        }
        self.tried.push_back(now);
        None
    }

    /// The opening failed with `error` at `now` (seconds): how many seconds to wait before the next, or the
    /// end of the watch.
    pub fn failed(&mut self, error: &Error, now: i64) -> Result<u32, IdleEnd> {
        match error {
            Error::CredentialsRefused => Err(IdleEnd::Refused),
            Error::Busy { retry_after } => {
                let most = u32::try_from(MAX_RETRY_DELAY.as_secs()).unwrap_or(u32::MAX);
                let wait = self.next_wait();
                // A number of seconds, or a date: as long as from now until then.
                let now = UnixTime::from_secs(u64::try_from(now).unwrap_or(0));
                let asked = retry_after.map_or(0, |asked| u32::try_from(asked.delay_from(now).as_secs()).unwrap_or(u32::MAX));
                Ok(asked.max(wait).min(most))
            }
            Error::Transport(TransportError::Aborted) => Err(IdleEnd::Stopped),
            Error::Transport(TransportError::RedirectRefused) => Err(IdleEnd::NoIdle),
            Error::Transport(_) => Ok(self.next_wait()),
            Error::Http { status, .. } if *status >= 500 => Ok(self.next_wait()),
            // A server that has no event source here, or no mail, or answers with something else.
            _ => Err(IdleEnd::NoIdle),
        }
    }

    /// A stream that was open ended after `lasted` seconds (it ended, went silent or broke a limit), and
    /// asked for a reconnection time of `retry_ms`: how many seconds to wait before the next opening (the
    /// time asked for when it is longer, to [`Timing::backoff_most`]).
    pub fn ended(&mut self, lasted: i64, retry_ms: Option<u64>) -> u32 {
        if lasted >= i64::from(self.timing.lasting) {
            // It did its job: its opening doesn't count, and the wait starts afresh.
            self.tried.pop_back();
            self.wait = self.timing.backoff;
        }
        let asked = retry_ms.map_or(0, |ms| u32::try_from(ms.div_ceil(1000)).unwrap_or(u32::MAX)).min(self.timing.backoff_most);
        self.next_wait().max(asked)
    }

    fn next_wait(&mut self) -> u32 {
        let wait = self.wait;
        self.wait = wait.saturating_mul(2).min(self.timing.backoff_most);
        wait
    }
}

/// The body of an event stream, read as it comes.
pub trait EventStream {
    /// The next octets, `None` at the stream's end, and [`TransportError::TimedOut`] when nothing came in
    /// `within` seconds. The host also ends it ([`TransportError::Aborted`]) as soon as the watch's flag
    /// is set.
    fn next(&mut self, within: u32) -> impl Future<Output = Result<Option<Vec<u8>>, TransportError>>;
}

/// What the program does for a watch ([`watch`]).
pub trait PushHost {
    /// The exchange the session is fetched through.
    type Exchange: HttpExchange;
    /// The body of an open stream. Dropped, it is closed.
    type Stream: EventStream;

    /// An exchange for one fetch of the session, which stops once the watch's flag is set.
    fn exchange(&self) -> Self::Exchange;

    /// The credential to open the stream with now: asked for before each opening, so that a host that
    /// renews it (a page that holds a token) hands over the newest. `None` when there is none.
    fn secret(&self) -> impl Future<Output = Option<String>>;

    /// Send `request` as an [`HttpExchange`] sends one (no cookies, no redirect followed, no cache), and hand
    /// back the answer's status and the fields of [`HttpResponse::FIELDS_READ`], without a body, and the
    /// body to read as it comes. An answer whose head hasn't come within `within` seconds is called off
    /// ([`TransportError::TimedOut`]); the body, once there, has no time limit.
    fn open(&self, request: &HttpRequest, within: u32) -> impl Future<Output = Result<(HttpResponse, Self::Stream), TransportError>>;

    /// Wait `seconds`, or less once the watch's flag is set.
    fn pause(&self, seconds: u32) -> impl Future<Output = ()>;

    /// The time, in seconds.
    fn now(&self) -> i64;
}

/// Why one opening came to nothing.
enum Unopened {
    /// The session names no event source that can be used.
    NoPush,
    /// The session let the credential in and its event source turned it down: push alone is refused.
    EventsRefused,
    Failed(Error),
}

impl From<Error> for Unopened {
    fn from(error: Error) -> Unopened {
        Unopened::Failed(error)
    }
}

impl From<TransportError> for Unopened {
    fn from(error: TransportError) -> Unopened {
        Unopened::Failed(Error::Transport(error))
    }
}

/// Listen to the event source of `request`'s account until `stop` is set or the watch ends, telling `note`
/// what is heard; the last thing it tells is [`IdleNote::Ended`]. See the module documentation.
pub async fn watch<H: PushHost>(host: &H, request: &JmapMailRequest, stop: &AtomicBool, timing: Timing, note: &mut dyn FnMut(IdleNote)) {
    let end = watching(host, request, stop, timing, note).await;
    note(IdleNote::Ended(end));
}

async fn watching<H: PushHost>(host: &H, request: &JmapMailRequest, stop: &AtomicBool, timing: Timing, note: &mut dyn FnMut(IdleNote)) -> IdleEnd {
    let mut reopen = Reopen::new(timing);
    // The credential the server turned down last, and how the watch ends if the same comes again: as
    // refused when the session turned it down, without push when only the event source did. It is asked
    // for again once: a second refusal before a stream opens ends the watch, whatever the credential.
    let mut turned_down: Option<(String, IdleEnd)> = None;
    // Whether a stream has opened in this watch: the credential was let in, and none coming now (the
    // page's hook failed while the network was down) says nothing against it.
    let mut opened = false;
    let unanswered = |turned_down: Option<(String, IdleEnd)>, opened: bool| match turned_down {
        Some((_, end)) => end,
        None if opened => IdleEnd::NoIdle,
        None => IdleEnd::Refused,
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            return IdleEnd::Stopped;
        }
        if let Some(end) = reopen.attempt(host.now()) {
            return end;
        }
        // No credential, or one that can't be sent: the watch ends as the last refusal said; without push
        // when a stream has opened, as refused when nothing has been let in yet. A page's hook may hand over
        // nothing the second time (it timed out while the tab woke up, or the network is down), and that
        // says nothing new of a credential the server had just let in.
        let Some(secret) = host.secret().await.filter(|secret| !secret.is_empty()) else {
            return unanswered(turned_down, opened);
        };
        if stop.load(Ordering::Relaxed) {
            return IdleEnd::Stopped;
        }
        if let Some((_, end)) = turned_down.as_ref().filter(|(down, _)| *down == secret) {
            return *end;
        }
        let credentials = if request.bearer { Credentials::bearer(&secret) } else { Credentials::basic(&request.email, &secret) };
        let Ok(credentials) = credentials else { return unanswered(turned_down, opened) };
        let wait = match open(host, request, credentials, timing).await {
            Err(Unopened::NoPush) => return IdleEnd::NoIdle,
            Err(Unopened::Failed(Error::CredentialsRefused)) if turned_down.is_some() => return IdleEnd::Refused,
            Err(Unopened::EventsRefused) if turned_down.is_some() => return IdleEnd::NoIdle,
            Err(Unopened::Failed(Error::CredentialsRefused)) => {
                log::debug!("jmap push: the server turned the credential down; asking for it once more");
                turned_down = Some((secret, IdleEnd::Refused));
                continue;
            }
            Err(Unopened::EventsRefused) => {
                log::debug!("jmap push: the event source alone turned the credential down; asking for it once more");
                turned_down = Some((secret, IdleEnd::NoIdle));
                continue;
            }
            Err(Unopened::Failed(_)) if stop.load(Ordering::Relaxed) => return IdleEnd::Stopped,
            Err(Unopened::Failed(error)) => match reopen.failed(&error, host.now()) {
                Ok(wait) => wait,
                // Once a stream has opened here, the server has push: an answer that says otherwise
                // now (a proxy's page while the server restarts) is passing, tried again within the
                // hour's openings (#2426).
                Err(IdleEnd::NoIdle) if opened => reopen.next_wait(),
                Err(end) => return end,
            },
            Ok((client, stream)) => {
                turned_down = None;
                opened = true;
                // The catch-up run, for what came while the stream was closed.
                note(IdleNote::Arrived);
                let began = host.now();
                let retry = listen(&client, stream, stop, timing, note).await;
                if stop.load(Ordering::Relaxed) {
                    return IdleEnd::Stopped;
                }
                reopen.ended(host.now().saturating_sub(began), retry)
            }
        };
        log::debug!("jmap push: the event stream is closed; opening it again in {wait} seconds");
        host.pause(wait).await;
    }
}

/// Fetch the session and open its event stream: the client of the session, and the stream.
async fn open<H: PushHost>(host: &H, request: &JmapMailRequest, credentials: Credentials, timing: Timing) -> Result<(Client, H::Stream), Unopened> {
    let connection = Connection::connect(host.exchange(), &request.session, credentials).await?;
    let client = connection.client().clone();
    let Some(sent) = client.event_source_request(&TYPES.join(","), false, timing.ping)? else { return Err(Unopened::NoPush) };
    // A server that takes the request and withholds its answer is taken for gone, as a silent stream is.
    let (head, stream) = host.open(&sent, silence_limit(timing.ping)).await?;
    match judge_open(&sent, &head, client.redactor()) {
        Ok(()) => Ok((client, stream)),
        // The session was fetched with this credential just now: the mail can still be read with it.
        Err(Error::CredentialsRefused) => Err(Unopened::EventsRefused),
        Err(error) => Err(error.into()),
    }
}

/// Read an open stream until it ends, goes silent, breaks a limit or the watch is stopped: the reconnection
/// time it asked for.
async fn listen<S: EventStream>(client: &Client, mut stream: S, stop: &AtomicBool, timing: Timing, note: &mut dyn FnMut(IdleNote)) -> Option<u64> {
    let mut parser = EventParser::new();
    let mut ping = timing.ping;
    let mut read = 0usize;
    while !stop.load(Ordering::Relaxed) {
        let chunk = match stream.next(silence_limit(ping)).await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(TransportError::TimedOut) => {
                log::debug!("jmap push: the event stream went silent");
                break;
            }
            Err(_) => break,
        };
        read = read.saturating_add(chunk.len());
        if read > EVENT_SOURCE_RESPONSE_LIMIT {
            break;
        }
        let events = match parser.feed(&chunk) {
            Ok(events) => events,
            Err(error) => {
                log::warn!("jmap push: {error}; the stream is closed");
                break;
            }
        };
        let mut arrived = false;
        for event in &events {
            match read_event(event) {
                PushEvent::Changed(change) => arrived |= concerns(&change, client),
                PushEvent::Ping(Some(interval)) => ping = interval,
                PushEvent::Ping(None) | PushEvent::Other => {}
            }
        }
        if arrived {
            note(IdleNote::Arrived);
        }
    }
    parser.reconnection_ms()
}

#[cfg(test)]
mod tests;

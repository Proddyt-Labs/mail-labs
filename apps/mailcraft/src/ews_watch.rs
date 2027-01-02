// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! New mail the moment it arrives, on Exchange server accounts, as on IMAP ones
//! (`mailcraft_net::idle`): a subscription to the Inbox's new mail
//! ([`mailcraft_ews::events`]), kept by one thread an account, which says
//! [`IdleNote::Arrived`] when the server says there is mail. The window then runs the account's
//! Send/Receive, as it does for an IMAP account: nothing of a message passes through here.
//!
//! - **Streaming first.** `GetStreamingEvents` is one request the server answers little by little
//!   for up to half an hour; the server says `NewMailEvent` the moment mail comes. A server that
//!   has no streaming (Exchange before 2010 SP1) refuses the subscription, and the watch asks
//!   [`PULL`] instead: `GetEvents` every minute, an ordinary request that is cheap. A server that
//!   has neither ends the watch ([`IdleEnd::NoIdle`]) and the account keeps to its timer.
//! - **The same sign-in as a run** ([`Transport`]): Basic or NTLM as the server says, the
//!   certificate the account trusts, the password the window holds in memory. A server that
//!   turns the sign-in down ends the watch ([`IdleEnd::Refused`]). Refused while another run tries
//!   the same sign-in once more, it sends nothing, `Unsubscribe` included, before that is over
//!   ([`crate::ews_known_sign_in`]).
//! - **Bounded**: a connection that drops is made again after a wait that doubles from five
//!   seconds to five minutes, no more than [`Timing::attempts`] times an hour, after which the
//!   watch gives up ([`IdleEnd::TooOften`]) and the window decides when to try again. What the
//!   server sends is read as hostile ([`mailcraft_ews::events::StreamScan`]).
//!   A connection that has heard nothing for [`Timing::silence`] is taken for dead and made
//!   again; after a failure the subscription is asked for again before another is made.
//! - **Stopped** within a second by the flag; the subscription is then ended at the server
//!   (`Unsubscribe`, once, best effort), which counts the subscriptions of each user.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mailcraft_ews::events::{
    Events, GetEvents, GetStreamingEvents, Heard, STREAM_MINUTES, StreamScan, Subscribe, Subscription, Unsubscribe, is_gone,
};
use mailcraft_ews::{Client, Error, Reply, ResponseCode};
use mailcraft_model::sync::{IdleEnd, IdleNote, SyncRequest};

use crate::ews_runner::{Transport, client, ntlm_key};

/// The times and limits of a watch.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timing {
    /// How long a read waits for the server to speak before the flag is looked at.
    pub poll: Duration,
    /// How often a pull subscription is asked of.
    pub pull_every: Duration,
    /// The wait before the first new connection, doubling to `backoff_most`.
    pub backoff: Duration,
    pub backoff_most: Duration,
    /// Most connections made in an hour.
    pub attempts: usize,
    /// A streaming connection that the server ends sooner than this is a failure (it goes through
    /// the wait and the [`Timing::attempts`]); one that lasted this long is a healthy one and is asked
    /// for again at once. It is not how long a stream is kept: that is [`STREAM_MINUTES`].
    pub shortest: Duration,
    /// A streaming connection that has heard nothing for this long is taken for dead (a server
    /// says something every minute or so, "still here"; a network that dropped the connection
    /// without a word says nothing), and is made again.
    pub silence: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            poll: Duration::from_secs(1),
            pull_every: Duration::from_secs(60),
            backoff: Duration::from_secs(5),
            backoff_most: Duration::from_secs(5 * 60),
            attempts: 12,
            shortest: Duration::from_secs(60),
            silence: Duration::from_secs(4 * 60),
        }
    }
}

/// What a watch asks of the server. [`Live`] is the real one; the tests have their own.
pub(crate) trait Wire {
    /// Subscribe to the Inbox's new mail.
    fn subscribe(&mut self, kind: Subscribe) -> Result<Subscription, Error>;
    /// The streaming answer for `subscription`, until the server ends it or `on_heard` says `false`,
    /// or `stop` is true.
    fn stream(&mut self, subscription: &Subscription, stop: &dyn Fn() -> bool, on_heard: &mut dyn FnMut(Heard) -> bool) -> Result<(), Error>;
    /// What happened to a pull subscription since its watermark.
    fn events(&mut self, subscription: &Subscription) -> Result<Events, Error>;
    /// Tell the server it may forget `subscription` (once; whether it did is of no matter).
    fn unsubscribe(&mut self, subscription: &Subscription);
}

/// The real server.
struct Live {
    client: Client,
    transport: Transport,
    poll: Duration,
    silence: Duration,
}

impl Wire for Live {
    fn subscribe(&mut self, kind: Subscribe) -> Result<Subscription, Error> {
        let reply = crate::block_on::block_on(self.client.call(&self.transport, &kind.element()))?;
        kind.answer(&reply)
    }

    fn stream(&mut self, subscription: &Subscription, stop: &dyn Fn() -> bool, on_heard: &mut dyn FnMut(Heard) -> bool) -> Result<(), Error> {
        let request = self.client.request(&GetStreamingEvents::new(subscription).element())?;
        // The server ends its answer at its own time; a little more is given before it is called late.
        let total = Duration::from_secs(u64::from(STREAM_MINUTES).saturating_mul(60).saturating_add(90));
        let mut scan = StreamScan::new();
        let mut unreadable = false;
        // The wait ends when told to stop, and when the server has said nothing for too long.
        let last_heard = Cell::new(Instant::now());
        let silence = self.silence;
        let stopped_or_silent = || stop() || last_heard.get().elapsed() > silence;
        let response = self
            .transport
            .stream(&request, self.poll, total, &stopped_or_silent, &mut |bytes| {
                last_heard.set(Instant::now());
                // (A server that never leaves a read waiting long enough for `stop` to be looked at
                // between reads is asked here as well.)
                if stop() {
                    return false;
                }
                for heard in scan.push(bytes) {
                    // (What came before a message that can't be read has been told, as it should be.)
                    if heard == Heard::Garbled {
                        unreadable = true;
                        return false;
                    }
                    if !on_heard(heard) {
                        return false;
                    }
                }
                true
            })
            .map_err(Error::Transport)?;
        if unreadable {
            return Err(Error::Malformed);
        }
        if response.status() != 200 {
            // A status or a fault is the error it names.
            Reply::judge(&response, 64 * 1024)?;
            return Err(Error::Unexpected);
        }
        Ok(())
    }

    fn events(&mut self, subscription: &Subscription) -> Result<Events, Error> {
        let get = GetEvents::new(subscription);
        let reply = crate::block_on::block_on(self.client.call(&self.transport, &get.element()))?;
        get.answer(&reply)
    }

    fn unsubscribe(&mut self, subscription: &Subscription) {
        let end = Unsubscribe::new(subscription);
        if let Err(error) = crate::block_on::block_on(self.client.call(&self.transport, &end.element())) {
            log::debug!("exchange watch: the subscription was not ended ({}); the server lets it lapse", error.logged());
        }
    }
}

/// Watch the Inbox of `request`'s account until `stop` is set or the watch gives up, telling `note`
/// of what happens; the last thing it tells is [`IdleNote::Ended`]. Blocks.
pub(crate) fn watch(request: &SyncRequest, stop: &AtomicBool, note: &mut dyn FnMut(IdleNote)) {
    watch_timed(request, stop, Timing::default(), note);
}

/// [`watch`], with `timing`.
pub(crate) fn watch_timed(request: &SyncRequest, stop: &AtomicBool, timing: Timing, note: &mut dyn FnMut(IdleNote)) {
    let Some(server) = request.account.ews.as_ref() else {
        note(IdleNote::Ended(IdleEnd::Refused));
        return;
    };
    let email = request.account.email.as_str();
    let Ok(client) = client(&server.url, &server.username, email, &request.password) else {
        note(IdleNote::Ended(IdleEnd::Refused));
        return;
    };
    let transport = Transport::new(&server.trusted).of_account(request.account.id).with_ntlm(ntlm_key(&server.username, email, &request.password));
    let mut wire = Live { client, transport, poll: timing.poll, silence: timing.silence };
    let mut refused = false;
    watch_with(&mut wire, stop, timing, &mut |said| {
        refused |= said == IdleNote::Ended(IdleEnd::Refused);
        note(said);
    });
    // (The window asks for the password then, as after a run.)
    if refused {
        wire.transport.told();
    }
}

/// What ends a subscription's turn.
enum Turn {
    Stopped,
    /// The server has no such subscription, or the connection is to be made again: begin again.
    Again,
    /// A failure: wait, then begin again.
    Failed,
    /// The sign-in is turned down.
    Refused,
    /// The organisation doesn't let this user have Exchange Web Services: not the password's
    /// fault, so it is kept, and the account keeps to its timer.
    Barred,
}

/// [`watch`] over `wire`, with `timing`.
pub(crate) fn watch_with(wire: &mut dyn Wire, stop: &AtomicBool, timing: Timing, note: &mut dyn FnMut(IdleNote)) {
    let mut tried: VecDeque<Instant> = VecDeque::new();
    let mut wait = timing.backoff;
    let mut streaming = true;
    // The subscription a failed connection leaves: the next try asks for it again before making
    // another (a server counts them, and keeps one until it lapses).
    let mut kept: Option<Subscription> = None;
    let end = loop {
        if stop.load(Ordering::Relaxed) {
            break IdleEnd::Stopped;
        }
        let now = Instant::now();
        while tried.front().is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(3600)) {
            tried.pop_front();
        }
        if tried.len() >= timing.attempts {
            // (Giving up: the subscription a failed connection left is ended, not left for the server to keep.)
            if let Some(subscription) = kept.take() {
                wire.unsubscribe(&subscription);
            }
            break IdleEnd::TooOften;
        }
        tried.push_back(now);
        let mut subscription = match kept.take() {
            Some(subscription) => subscription,
            None => match wire.subscribe(if streaming { Subscribe::streaming() } else { Subscribe::pull() }) {
                Ok(subscription) => {
                    log::info!("exchange watch: listening for new mail ({})", if streaming { "streaming" } else { "asking now and then" });
                    subscription
                }
                Err(Error::Unauthorized) => break IdleEnd::Refused,
                Err(Error::Forbidden | Error::Blocked(_)) => break IdleEnd::NoIdle,
                // A server that doesn't know streaming says so as a refusal of the request; pull is the
                // way it has. One that knows neither has no notifications: the timer brings the mail.
                Err(Error::Server(code)) if not_supported(&code) => {
                    if streaming {
                        log::info!("exchange watch: the server has no streaming notifications; asking now and then instead");
                        streaming = false;
                        continue;
                    }
                    break IdleEnd::NoIdle;
                }
                Err(error) => {
                    log::debug!("exchange watch: no subscription ({}); trying again after a wait", error.logged());
                    if !sleep(wait, stop) {
                        break IdleEnd::Stopped;
                    }
                    wait = wait.saturating_mul(2).min(timing.backoff_most);
                    continue;
                }
            },
        };
        let began = Instant::now();
        let turn =
            if streaming { stream_turn(wire, &subscription, stop, timing, note) } else { pull_turn(wire, &mut subscription, stop, timing, note) };
        match turn {
            Turn::Stopped => {
                // (Once, and not waited for long: the watch is over, and the server would let it lapse.)
                wire.unsubscribe(&subscription);
                break IdleEnd::Stopped;
            }
            Turn::Refused => break IdleEnd::Refused,
            Turn::Barred => break IdleEnd::NoIdle,
            // The server has no such subscription any more: a new one is made.
            Turn::Again => {
                // A turn that lasted is a healthy connection: the wait starts over.
                if began.elapsed() >= timing.shortest {
                    wait = timing.backoff;
                }
            }
            Turn::Failed => {
                log::debug!("exchange watch: the connection is gone; trying again after a wait");
                kept = Some(subscription);
                if !sleep(wait, stop) {
                    // (Told to stop while waiting: the subscription is ended as well.)
                    if let Some(subscription) = kept.take() {
                        wire.unsubscribe(&subscription);
                    }
                    break IdleEnd::Stopped;
                }
                wait = wait.saturating_mul(2).min(timing.backoff_most);
            }
        }
    };
    note(IdleNote::Ended(end));
}

/// Whether a refusal of `Subscribe` says the server doesn't have what was asked for.
fn not_supported(code: &ResponseCode) -> bool {
    matches!(code, ResponseCode::InvalidRequest | ResponseCode::SchemaValidation | ResponseCode::InvalidServerVersion)
}

/// Listen to `subscription` over streaming answers, one after another, as long as the server
/// keeps it.
fn stream_turn(wire: &mut dyn Wire, subscription: &Subscription, stop: &AtomicBool, timing: Timing, note: &mut dyn FnMut(IdleNote)) -> Turn {
    loop {
        if stop.load(Ordering::Relaxed) {
            return Turn::Stopped;
        }
        let began = Instant::now();
        let mut outcome = None;
        let result = wire.stream(subscription, &|| stop.load(Ordering::Relaxed), &mut |heard| match heard {
            Heard::NewMail => {
                log::info!("exchange watch: the server says there is new mail");
                note(IdleNote::Arrived);
                true
            }
            Heard::Alive => true,
            // The server's time is up: the same subscription is asked for again.
            Heard::Over => false,
            Heard::Gone => {
                outcome = Some(Turn::Again);
                false
            }
            Heard::Refused(code) => {
                log::debug!("exchange watch: the server refused the stream ({})", code.logged());
                outcome = Some(Turn::Failed);
                false
            }
            // (The wire says it itself, as an error, and tells nothing after it.)
            Heard::Garbled => false,
        });
        if stop.load(Ordering::Relaxed) {
            return Turn::Stopped;
        }
        match result {
            Err(Error::Unauthorized) => return Turn::Refused,
            Err(Error::Forbidden | Error::Blocked(_)) => return Turn::Barred,
            // A server that says it as a fault (an HTTP error) and not in the stream: the same.
            Err(Error::Server(code)) if is_gone(&code) => return Turn::Again,
            Err(error) => {
                log::debug!("exchange watch: the stream ended with an error ({})", error.logged());
                return Turn::Failed;
            }
            Ok(()) => {}
        }
        if let Some(turn) = outcome {
            return turn;
        }
        // An answer the server ends at once is no stream: a failure, not to be asked again in a tight loop.
        if began.elapsed() < timing.shortest {
            return Turn::Failed;
        }
    }
}

/// Ask `subscription` for news every [`Timing::pull_every`], while the server has it.
fn pull_turn(wire: &mut dyn Wire, subscription: &mut Subscription, stop: &AtomicBool, timing: Timing, note: &mut dyn FnMut(IdleNote)) -> Turn {
    loop {
        if !sleep(timing.pull_every, stop) {
            return Turn::Stopped;
        }
        match wire.events(subscription) {
            Ok(events) => {
                if events.new_mail {
                    note(IdleNote::Arrived);
                }
                if !events.watermark.is_empty() {
                    subscription.watermark = events.watermark;
                }
            }
            Err(Error::Unauthorized) => return Turn::Refused,
            Err(Error::Forbidden | Error::Blocked(_)) => return Turn::Barred,
            Err(Error::Server(code)) if is_gone(&code) => return Turn::Again,
            Err(error) => {
                log::debug!("exchange watch: no answer to a look for news ({})", error.logged());
                return Turn::Failed;
            }
        }
    }
}

/// Wait `how_long` unless told to stop (looked at every tenth of a second): whether it was waited out.
fn sleep(how_long: Duration, stop: &AtomicBool) -> bool {
    let began = Instant::now();
    while let Some(left) = how_long.checked_sub(began.elapsed()).filter(|left| !left.is_zero()) {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100).min(left));
    }
    !stop.load(Ordering::Relaxed)
}

#[cfg(test)]
#[path = "ews_watch_tests.rs"]
mod tests;

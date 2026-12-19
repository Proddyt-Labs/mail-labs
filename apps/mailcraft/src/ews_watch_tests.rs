// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::collections::VecDeque;

use mailcraft_ews::TransportError;

use super::*;

/// What the scripted server does for one streaming request: says these things, then ends so.
struct Says(Vec<Heard>, Result<(), Error>);

#[derive(Default)]
struct Scripted {
    subscribes: VecDeque<Result<Subscription, Error>>,
    streams: VecDeque<Says>,
    events: VecDeque<Result<Events, Error>>,
    /// What was asked, in order.
    asked: Vec<String>,
}

impl Wire for Scripted {
    fn subscribe(&mut self, kind: Subscribe) -> Result<Subscription, Error> {
        self.asked.push(if kind == Subscribe::streaming() { "subscribe streaming" } else { "subscribe pull" }.into());
        self.subscribes.pop_front().unwrap_or(Err(Error::Transport(TransportError::Unreachable)))
    }

    fn stream(&mut self, _: &Subscription, stop: &dyn Fn() -> bool, on_heard: &mut dyn FnMut(Heard) -> bool) -> Result<(), Error> {
        self.asked.push("stream".into());
        let Some(Says(heard, end)) = self.streams.pop_front() else { return Err(Error::Transport(TransportError::Unreachable)) };
        for h in heard {
            if stop() || !on_heard(h) {
                return Ok(());
            }
        }
        end
    }

    fn events(&mut self, subscription: &Subscription) -> Result<Events, Error> {
        self.asked.push(format!("events from {}", subscription.watermark));
        self.events.pop_front().unwrap_or(Err(Error::Transport(TransportError::Unreachable)))
    }

    fn unsubscribe(&mut self, _: &Subscription) {
        self.asked.push("unsubscribe".into());
    }
}

fn sub(watermark: &str) -> Subscription {
    Subscription { id: "SUB".into(), watermark: watermark.into() }
}

fn quick() -> Timing {
    Timing {
        poll: Duration::from_millis(5),
        pull_every: Duration::from_millis(5),
        backoff: Duration::from_millis(1),
        backoff_most: Duration::from_millis(4),
        attempts: 12,
        shortest: Duration::ZERO,
        silence: Duration::from_secs(60),
    }
}

/// Runs a watch over `wire` that stops itself after `arrivals` pieces of news; what it said, in order.
fn run(wire: &mut Scripted, timing: Timing, arrivals: usize) -> Vec<IdleNote> {
    let stop = AtomicBool::new(false);
    let mut notes = Vec::new();
    let mut arrived = 0;
    watch_with(wire, &stop, timing, &mut |note| {
        if note == IdleNote::Arrived {
            arrived += 1;
            if arrived >= arrivals {
                stop.store(true, Ordering::Relaxed);
            }
        }
        notes.push(note);
    });
    notes
}

fn ended(end: IdleEnd) -> IdleNote {
    IdleNote::Ended(end)
}

#[test]
fn new_mail_in_the_stream_is_news_and_the_server_ending_it_is_asked_again() {
    let mut wire = Scripted::default();
    wire.subscribes.push_back(Ok(sub("")));
    wire.streams.push_back(Says(vec![Heard::Alive, Heard::NewMail, Heard::Over], Ok(())));
    wire.streams.push_back(Says(vec![Heard::Alive, Heard::NewMail], Ok(())));
    let notes = run(&mut wire, quick(), 2);
    assert_eq!(notes, vec![IdleNote::Arrived, IdleNote::Arrived, ended(IdleEnd::Stopped)]);
    // One subscription, asked of twice, and ended when the watch is told to stop.
    assert_eq!(wire.asked, ["subscribe streaming", "stream", "stream", "unsubscribe"]);
}

#[test]
fn a_subscription_the_server_forgot_is_made_again() {
    let mut wire = Scripted::default();
    wire.subscribes.extend([Ok(sub("")), Ok(sub(""))]);
    wire.streams.push_back(Says(vec![Heard::Gone], Ok(())));
    wire.streams.push_back(Says(vec![Heard::NewMail], Ok(())));
    let notes = run(&mut wire, quick(), 1);
    assert_eq!(notes, vec![IdleNote::Arrived, ended(IdleEnd::Stopped)]);
    // (Nothing to end of the one the server forgot; the second is ended at the stop.)
    assert_eq!(wire.asked, ["subscribe streaming", "stream", "subscribe streaming", "stream", "unsubscribe"]);
}

#[test]
fn a_subscription_the_server_forgot_is_made_again_when_it_says_so_as_a_fault_too() {
    let mut wire = Scripted::default();
    wire.subscribes.extend([Ok(sub("")), Ok(sub(""))]);
    wire.streams.push_back(Says(vec![], Err(Error::Server(ResponseCode::Other("ErrorInvalidSubscription".into())))));
    wire.streams.push_back(Says(vec![Heard::NewMail], Ok(())));
    let notes = run(&mut wire, quick(), 1);
    assert_eq!(notes, vec![IdleNote::Arrived, ended(IdleEnd::Stopped)]);
    assert_eq!(wire.asked, ["subscribe streaming", "stream", "subscribe streaming", "stream", "unsubscribe"]);
}

#[test]
fn a_failed_connection_asks_for_the_same_subscription_again_and_a_stop_while_waiting_ends_it() {
    let mut wire = Scripted::default();
    wire.subscribes.push_back(Ok(sub("")));
    wire.streams.push_back(Says(vec![], Err(Error::Transport(TransportError::Unreachable))));
    wire.streams.push_back(Says(vec![Heard::NewMail], Ok(())));
    let notes = run(&mut wire, quick(), 1);
    assert_eq!(notes, vec![IdleNote::Arrived, ended(IdleEnd::Stopped)]);
    // One subscription for both connections: no second one is made after the failure.
    assert_eq!(wire.asked, ["subscribe streaming", "stream", "stream", "unsubscribe"]);
}

#[test]
fn a_server_without_streaming_is_asked_now_and_then_from_the_watermark_it_gave() {
    let mut wire = Scripted::default();
    wire.subscribes.push_back(Err(Error::Server(ResponseCode::InvalidRequest)));
    wire.subscribes.push_back(Ok(sub("W1")));
    wire.events.push_back(Ok(Events { new_mail: false, watermark: "W2".into() }));
    wire.events.push_back(Ok(Events { new_mail: true, watermark: "W3".into() }));
    let notes = run(&mut wire, quick(), 1);
    assert_eq!(notes, vec![IdleNote::Arrived, ended(IdleEnd::Stopped)]);
    assert_eq!(wire.asked, ["subscribe streaming", "subscribe pull", "events from W1", "events from W2", "unsubscribe"]);
}

#[test]
fn a_pull_subscription_the_server_forgot_is_made_again() {
    let mut wire = Scripted::default();
    wire.subscribes.push_back(Err(Error::Server(ResponseCode::SchemaValidation)));
    wire.subscribes.extend([Ok(sub("W1")), Ok(sub("W9"))]);
    wire.events.push_back(Err(Error::Server(ResponseCode::Other("ErrorInvalidSubscription".into()))));
    wire.events.push_back(Ok(Events { new_mail: true, watermark: String::new() }));
    let notes = run(&mut wire, quick(), 1);
    assert_eq!(notes, vec![IdleNote::Arrived, ended(IdleEnd::Stopped)]);
    assert_eq!(wire.asked, ["subscribe streaming", "subscribe pull", "events from W1", "subscribe pull", "events from W9", "unsubscribe"]);
}

#[test]
fn a_server_with_neither_has_no_notifications() {
    let mut wire = Scripted::default();
    wire.subscribes.extend([Err(Error::Server(ResponseCode::InvalidRequest)), Err(Error::Server(ResponseCode::InvalidRequest))]);
    assert_eq!(run(&mut wire, quick(), 1), vec![ended(IdleEnd::NoIdle)]);
}

#[test]
fn a_sign_in_the_server_turns_down_ends_the_watch() {
    let mut wire = Scripted::default();
    wire.subscribes.push_back(Err(Error::Unauthorized));
    assert_eq!(run(&mut wire, quick(), 1), vec![ended(IdleEnd::Refused)]);
    let mut wire = Scripted::default();
    wire.subscribes.push_back(Ok(sub("")));
    wire.streams.push_back(Says(vec![], Err(Error::Unauthorized)));
    assert_eq!(run(&mut wire, quick(), 1), vec![ended(IdleEnd::Refused)]);
}

#[test]
fn ews_switched_off_for_the_user_is_no_notifications_not_a_wrong_password() {
    for refusal in [Error::Forbidden, Error::Blocked(mailcraft_ews::PolicyReason::Disabled)] {
        let mut wire = Scripted::default();
        wire.subscribes.push_back(Err(refusal.clone()));
        assert_eq!(run(&mut wire, quick(), 1), vec![ended(IdleEnd::NoIdle)]);
        let mut wire = Scripted::default();
        wire.subscribes.push_back(Ok(sub("")));
        wire.streams.push_back(Says(vec![], Err(refusal.clone())));
        assert_eq!(run(&mut wire, quick(), 1), vec![ended(IdleEnd::NoIdle)]);
    }
}

#[test]
fn a_connection_that_keeps_dropping_is_given_up_for_now() {
    let mut wire = Scripted::default();
    let timing = Timing { attempts: 3, ..quick() };
    assert_eq!(run(&mut wire, timing, 1), vec![ended(IdleEnd::TooOften)]);
    assert_eq!(wire.asked.len(), 3, "{:?}", wire.asked);
}

#[test]
fn a_stream_the_server_ends_at_once_is_no_stream() {
    let mut wire = Scripted::default();
    wire.subscribes.extend([Ok(sub("")), Ok(sub(""))]);
    wire.streams.extend([Says(vec![], Ok(())), Says(vec![], Ok(()))]);
    let timing = Timing { attempts: 2, shortest: Duration::from_secs(60), ..quick() };
    assert_eq!(run(&mut wire, timing, 1), vec![ended(IdleEnd::TooOften)]);
    assert_eq!(wire.asked.last().map(String::as_str), Some("unsubscribe"), "the subscription it kept is ended when it gives up: {:?}", wire.asked);
}

#[test]
fn a_stream_has_to_last_a_minute_to_be_a_healthy_one() {
    assert_eq!(Timing::default().shortest, Duration::from_secs(60));
}

#[test]
fn a_server_that_ends_each_stream_early_is_held_to_the_attempts_and_the_subscription_ended() {
    let mut wire = Scripted::default();
    wire.subscribes.push_back(Ok(sub("")));
    // Each stream is ended by the server (`Over`) well before a minute: not a rotation, a failure.
    wire.streams.extend((0..5).map(|_| Says(vec![Heard::Alive, Heard::Over], Ok(()))));
    let timing = Timing { attempts: 3, shortest: Duration::from_secs(60), ..quick() };
    assert_eq!(run(&mut wire, timing, 1), vec![ended(IdleEnd::TooOften)]);
    let streams = wire.asked.iter().filter(|a| a.as_str() == "stream").count();
    assert_eq!(streams, 3, "{:?}", wire.asked);
    assert_eq!(wire.asked.last().map(String::as_str), Some("unsubscribe"), "{:?}", wire.asked);
}

#[test]
fn a_refusal_in_the_stream_waits_and_begins_again() {
    let mut wire = Scripted::default();
    wire.subscribes.extend([Ok(sub("")), Ok(sub(""))]);
    wire.streams.push_back(Says(vec![Heard::Refused(ResponseCode::ServerBusy)], Ok(())));
    wire.streams.push_back(Says(vec![Heard::NewMail], Ok(())));
    let notes = run(&mut wire, quick(), 1);
    assert_eq!(notes, vec![IdleNote::Arrived, ended(IdleEnd::Stopped)]);
}

#[test]
fn the_flag_ends_a_wait_at_once() {
    let mut wire = Scripted::default();
    let stop = AtomicBool::new(true);
    let mut notes = Vec::new();
    watch_with(&mut wire, &stop, quick(), &mut |note| notes.push(note));
    assert_eq!(notes, vec![ended(IdleEnd::Stopped)]);
    assert!(wire.asked.is_empty(), "nothing is asked of a server once told to stop");
}

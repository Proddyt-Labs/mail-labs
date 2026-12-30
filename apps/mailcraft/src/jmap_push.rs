// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Push for JMAP accounts on the desktop (#2405): the host of [`mailcraft_jmap::push::watch`]
//! ([`Services::jmap_push`](mailcraft_ui_egui::Services)), one thread an account beside the JMAP
//! runner's. The window starts and stops the watches by its rules (`idle_watch.rs` in the window's
//! crate); what is decided about a stream (what is asked for, what a server's answer means, when it
//! is opened again) is the JMAP crate's, tested there. Here is the I/O alone, as the browser build
//! has it over `fetch` (`apps/mailcraft-web/src/push.rs`):
//!
//! - **The stream** is one `GET` of the session's event source with `mailcraft_net::https::listen`:
//!   TLS checked by the system's verifier, plain `http` only to this computer (for tests), no
//!   redirect followed, no cookie. The credential goes in its `Authorization` field, never in the
//!   address. The head of the answer has to come within the time the watch allows; its body has no
//!   time limit: it is read a chunk at a time until the server ends it, it says nothing for longer
//!   than the watch allows, or the watch is stopped (Stop, another mailbox, Send/Receive turned off),
//!   which is heard within a fraction of a second, also in the middle of a wait, a connection, a TLS handshake
//!   or the wait for a head.
//! - **The session** is fetched with the same call as the stream ([`Session`]), so a stop is heard in it too.
//! - **The credential** is the one the window hands over with the job, in memory for the length of
//!   the watch; the desktop holds none of its own, so a watch without one ends as refused.
//!
//! Nothing of what the server says is passed on but "there is news" ([`IdleNote::Arrived`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use std::future::{Future, ready};

use mailcraft_jmap::push::{EventStream, PushHost, Timing, watch};
use mailcraft_jmap::{HttpExchange, HttpRequest, HttpResponse, Method, RequestKind, TransportError};
use mailcraft_model::sync::{IdleNote, JmapMailRequest};
use mailcraft_ui_egui::IdleWatch;
use mailcraft_ui_egui::jmap_mail::JmapJob;

use crate::jmap_runner::{judged, now, patience, response};

/// How often a wait between two openings looks whether the watch is stopped.
const LOOK: Duration = Duration::from_millis(250);

/// Starts the watch of `job`'s account on a thread of its own: what it hears goes to the window, and
/// wakes it.
pub(crate) fn start(job: JmapJob, wake: &egui::Context) -> IdleWatch {
    let (tx, notes) = std::sync::mpsc::sync_channel(16);
    let stop = job.cancel.clone();
    let wake = wake.clone();
    let spawned = std::thread::Builder::new().name("jmap push".into()).spawn(move || {
        let JmapJob { request, secret, cancel } = job;
        listen_with(&request, secret.to_string(), &cancel, Timing::default(), &mut |note| {
            match note {
                // What matters is that there is news, not how often it was said.
                IdleNote::Arrived => {
                    let _ = tx.try_send(note);
                }
                IdleNote::Ended(_) => {
                    let _ = tx.send(note);
                }
            }
            wake.request_repaint();
        });
    });
    // A dropped sender reads as "ended without a word" in the window.
    if let Err(e) = spawned {
        log::error!("couldn't start the wait for new mail of a JMAP account: {e}");
    }
    IdleWatch { stop, notes }
}

/// [`start`] on this thread, until the watch ends: every note through `note`, [`IdleNote::Ended`] last.
pub(crate) fn listen_with(request: &JmapMailRequest, secret: String, cancel: &Arc<AtomicBool>, timing: Timing, note: &mut dyn FnMut(IdleNote)) {
    let host = Desktop { secret, cancel: cancel.clone() };
    crate::block_on::block_on(watch(&host, request, cancel, timing, note));
}

/// This computer, for one watch.
struct Desktop {
    /// The secret the window handed over: the password, or the token.
    secret: String,
    cancel: Arc<AtomicBool>,
}

impl Desktop {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Wait `seconds`, or less once the watch is stopped: it is looked at every [`LOOK`].
    fn wait(&self, seconds: u32) {
        let until = Instant::now() + Duration::from_secs(u64::from(seconds));
        while !self.stopped() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            std::thread::sleep(left.min(LOOK));
        }
    }

    fn open_now(&self, request: &HttpRequest, within: u32) -> Result<(HttpResponse, OpenStream), TransportError> {
        if self.stopped() {
            return Err(TransportError::Aborted);
        }
        let fields: Vec<(&str, &str)> = request.fields().collect();
        let stop = || self.stopped();
        let (head, body) = mailcraft_net::https::listen(
            &mailcraft_net::https::Request {
                method: request.method().as_str(),
                url: request.url(),
                fields: &fields,
                body: &[],
                max_response: 0,
                // No certificate the owner trusts beyond the system's: a JMAP account has none.
                trusted: "",
            },
            Duration::from_secs(u64::from(within)),
            &stop,
        )
        .map_err(|error| if self.stopped() || mailcraft_net::https::is_stopped(&error) { TransportError::Aborted } else { judged(&error) })?;
        // (The body of a refusal isn't read: the status and its fields say what a watch needs.)
        Ok((response(head, now()), OpenStream { body, cancel: self.cancel.clone() }))
    }
}

impl PushHost for Desktop {
    type Exchange = Session;
    type Stream = OpenStream;

    fn exchange(&self) -> Session {
        Session { cancel: self.cancel.clone(), until: Instant::now() + patience(RequestKind::Session) }
    }

    async fn secret(&self) -> Option<String> {
        Some(self.secret.clone())
    }

    async fn open(&self, request: &HttpRequest, within: u32) -> Result<(HttpResponse, OpenStream), TransportError> {
        // (The call blocks, on the watch's own thread.)
        self.open_now(request, within)
    }

    async fn pause(&self, seconds: u32) {
        // (The wait blocks, on the watch's own thread.)
        self.wait(seconds);
    }

    fn now(&self) -> i64 {
        i64::try_from(now().as_secs()).unwrap_or(i64::MAX)
    }
}

/// The fetch of the session, which is stopped as the stream's opening is: the same call, with the
/// watch's flag looked at while it connects, shakes hands, waits and reads, and one time for all of it.
struct Session {
    cancel: Arc<AtomicBool>,
    /// When all of it is to be over, the redirects it is sent on by included.
    until: Instant,
}

impl HttpExchange for Session {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        // (The call blocks, on the watch's own thread.)
        ready(self.get(request))
    }
}

impl Session {
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        // A session is read with a GET and nothing is sent with it.
        if request.method() != Method::Get || !request.body().is_empty() {
            return Err(TransportError::Other);
        }
        let stop = || self.cancel.load(Ordering::Relaxed);
        let fields: Vec<(&str, &str)> = request.fields().collect();
        let asked = mailcraft_net::https::Request {
            method: "GET",
            url: request.url(),
            fields: &fields,
            body: &[],
            max_response: 0,
            // No certificate the owner trusts beyond the system's: a JMAP account has none.
            trusted: "",
        };
        let over = || Instant::now() >= self.until;
        let ended = |error| {
            if stop() {
                TransportError::Aborted
            } else if over() {
                TransportError::TimedOut
            } else {
                judged(&error)
            }
        };
        let left = || self.until.saturating_duration_since(Instant::now());
        let (mut answer, mut stream) = mailcraft_net::https::listen(&asked, left(), &stop).map_err(ended)?;
        let most = request.max_response_bytes();
        // One that says it is too long is refused before any of it is waited for.
        if stream.length().is_some_and(|length| usize::try_from(length).map_or(true, |length| length > most)) {
            return Err(TransportError::BodyTooLarge);
        }
        let mut body = Vec::new();
        // (What is left is a silence's limit to `next`, begun again whenever something comes: the end of
        // the time is a stop to it.)
        while let Some(chunk) = stream.next(left(), &|| stop() || over()).map_err(ended)? {
            if body.len().saturating_add(chunk.len()) > most {
                return Err(TransportError::BodyTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        answer.body = body;
        Ok(response(answer, now()))
    }
}

/// The body of an open stream. Dropped, its connection is closed.
struct OpenStream {
    body: mailcraft_net::https::Listening,
    cancel: Arc<AtomicBool>,
}

impl EventStream for OpenStream {
    async fn next(&mut self, within: u32) -> Result<Option<Vec<u8>>, TransportError> {
        let cancel = self.cancel.clone();
        let stop = move || cancel.load(Ordering::Relaxed);
        self.body.next(Duration::from_secs(u64::from(within)), &stop).map_err(|error| {
            if mailcraft_net::https::is_stopped(&error) {
                TransportError::Aborted
            } else if mailcraft_net::https::is_silent(&error) {
                TransportError::TimedOut
            } else {
                judged(&error)
            }
        })
    }
}

#[cfg(test)]
#[path = "jmap_push_tests.rs"]
mod tests;

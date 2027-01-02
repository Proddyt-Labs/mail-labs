// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Push for JMAP accounts in the browser (#1522): the host of [`mailcraft_jmap::push::watch`]
//! ([`Services::jmap_push`]), each watch a task of its own on the page's thread. The window starts
//! and stops the watches by its rules (`idle_watch.rs` in the window's crate); what is decided about a
//! stream (what is asked for, what a server's answer means, when it is opened again) is the JMAP
//! crate's, tested there. Here is the I/O alone:
//!
//! - **The stream is read with `fetch`**, not with the browser's `EventSource`, which can send no
//!   `Authorization` field: a token in the address would end up in the server's logs and the
//!   browser's history. The request goes as [`Fetch`] sends one (no cookies, no `Referer`, nothing
//!   in the HTTP cache, no redirect followed), with the credential in its header field, and its body
//!   is read a chunk at a time as it comes. Its answer's head has to come within the time the watch
//!   allows; its body has no time limit: it lasts until the server ends it, it says nothing for longer
//!   than the watch allows, or the watch is stopped (Stop, another mailbox, Send/Receive turned off),
//!   which calls the request off at once.
//! - **The credential** is the one the window hands over with the job, or, for an account the page
//!   holds the credential of, the page's, asked for before each opening ([`asked`]), so that a token
//!   the page renewed goes the next time.
//! - **The waits** between two openings are the browser's timer, looked at a few times a second so
//!   that a stopped watch ends at once; the clock is the browser's (`mailcraft_time`).
//!
//! Nothing of what the server says is passed on but "there is news" ([`IdleNote::Arrived`]).

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use mailcraft_jmap::push::{EventStream, PushHost, Timing, watch};
use mailcraft_jmap::{HttpRequest, HttpResponse, TransportError};
use mailcraft_model::sync::IdleNote;
use mailcraft_ui_egui::jmap_mail::JmapJob;
use mailcraft_ui_egui::{IdleWatch, Services};
use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Headers, ReadableStreamDefaultReader, ReadableStreamReadResult, ReferrerPolicy, RequestCache, RequestCredentials, RequestInit, RequestMode,
    RequestRedirect, Response, ResponseType,
};

use crate::fetch::{Fetch, Watch, failure};
use crate::jmap::{Hook, asked};

/// How often a wait looks whether the watch is stopped, in milliseconds.
const LOOK_MS: f64 = 250.0;

/// The push host of the window.
pub(crate) fn install(services: &mut Services, ctx: &egui::Context, hook: Option<Rc<Hook>>) {
    let ctx = ctx.clone();
    services.jmap_push = Some(Box::new(move |job: JmapJob| {
        let (tx, notes) = std::sync::mpsc::channel();
        let stop = job.cancel.clone();
        wasm_bindgen_futures::spawn_local(listen(job, hook.clone(), ctx.clone(), tx));
        IdleWatch { stop, notes }
    }));
}

/// One watch, until it ends: what it hears goes to the window, and wakes it.
async fn listen(job: JmapJob, hook: Option<Rc<Hook>>, ctx: egui::Context, tx: Sender<IdleNote>) {
    let JmapJob { request, secret, cancel } = job;
    let host = Browser { email: request.email.clone(), session: request.session.clone(), typed: secret.to_string(), hook, cancel: cancel.clone() };
    let mut note = |note: IdleNote| {
        let _ = tx.send(note);
        ctx.request_repaint();
    };
    watch(&host, &request, &cancel, Timing::default(), &mut note).await;
}

/// The browser, for one watch.
struct Browser {
    email: String,
    session: String,
    /// The secret the owner typed; empty when the page holds it.
    typed: String,
    hook: Option<Rc<Hook>>,
    cancel: Arc<AtomicBool>,
}

impl PushHost for Browser {
    type Exchange = Fetch;
    type Stream = OpenStream;

    fn exchange(&self) -> Fetch {
        Fetch::new(self.cancel.clone())
    }

    async fn secret(&self) -> Option<String> {
        if self.typed.is_empty() { asked(self.hook.as_deref(), &self.email, &self.session).await } else { Some(self.typed.clone()) }
    }

    async fn open(&self, request: &HttpRequest, within: u32) -> Result<(HttpResponse, OpenStream), TransportError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(TransportError::Aborted);
        }
        let window = web_sys::window().ok_or(TransportError::Other)?;
        // For as long as the stream is read: dropped with it, which calls the request off.
        let watch = Watch::start(&window, self.cancel.clone(), None)?;
        let headers = Headers::new().map_err(|_| TransportError::Other)?;
        for (name, value) in request.fields() {
            headers.set(name, value).map_err(|_| TransportError::Other)?;
        }
        let init = RequestInit::new();
        init.set_method(request.method().as_str());
        init.set_headers(&headers);
        init.set_mode(RequestMode::Cors);
        init.set_credentials(RequestCredentials::Omit);
        init.set_cache(RequestCache::NoStore);
        init.set_redirect(RequestRedirect::Manual);
        init.set_referrer_policy(ReferrerPolicy::NoReferrer);
        init.set_signal(Some(&watch.controller.signal()));
        // The answer's head, or nothing (`undefined`) once `within` has passed without it: the request
        // is then called off as `watch` is dropped.
        let timer = Later::new(&window, within);
        let answer = js_sys::Promise::race(&js_sys::Array::of2(&window.fetch_with_str_and_init(request.url(), &init), &timer.promise));
        let answer = JsFuture::from(answer).await.map_err(|e| failure(&e));
        drop(timer);
        let answer = answer?;
        if !answer.is_object() {
            return Err(TransportError::TimedOut);
        }
        let response: Response = answer.dyn_into().map_err(|_| TransportError::Other)?;
        if response.type_() == ResponseType::Opaqueredirect {
            return Err(TransportError::RedirectRefused);
        }
        let mut head = HttpResponse::new(response.status(), Vec::new());
        let fields = response.headers();
        for name in HttpResponse::FIELDS_READ {
            if let Some(value) = fields.get(name).ok().flatten() {
                head.set_field(name, &value);
            }
        }
        // The body of a refusal isn't read: the status and its fields say what a watch needs.
        let reader = if (200..=299).contains(&response.status()) {
            response.body().and_then(|stream| stream.get_reader().dyn_into::<ReadableStreamDefaultReader>().ok())
        } else {
            None
        };
        Ok((head, OpenStream { reader, _watch: watch }))
    }

    async fn pause(&self, seconds: u32) {
        let until = js_sys::Date::now() + f64::from(seconds) * 1000.0;
        while !self.cancel.load(Ordering::Relaxed) {
            let left = until - js_sys::Date::now();
            if left <= 0.0 {
                return;
            }
            sleep(left.min(LOOK_MS)).await;
        }
    }

    fn now(&self) -> i64 {
        mailcraft_time::now()
    }
}

/// Wait `ms` milliseconds on the browser's timer.
async fn sleep(ms: f64) {
    let Some(window) = web_sys::window() else { return };
    // (At most LOOK_MS, or the stream's silence limit: well within an i32.)
    let ms = ms.clamp(0.0, f64::from(i32::MAX)) as i32;
    let timer = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
    });
    let _ = JsFuture::from(timer).await;
}

/// A promise that resolves to nothing (`undefined`) `seconds` from now, on the browser's timer, raced
/// against an answer, a chunk or the page's credential. Dropped, its timer is cleared: one whose race
/// the other side won does not stay with the browser for the rest of its time, a chunk after another.
pub(crate) struct Later {
    window: web_sys::Window,
    pub(crate) promise: js_sys::Promise,
    /// The browser's handle of the timer, when it was set.
    handle: Option<i32>,
}

impl Later {
    fn new(window: &web_sys::Window, seconds: u32) -> Later {
        Later::ms(window, i32::try_from(u64::from(seconds).saturating_mul(1000)).unwrap_or(i32::MAX))
    }

    /// The same, `ms` milliseconds from now.
    pub(crate) fn ms(window: &web_sys::Window, ms: i32) -> Later {
        let mut handle = None;
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            handle = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms).ok();
        });
        Later { window: window.clone(), promise, handle }
    }
}

impl Drop for Later {
    fn drop(&mut self) {
        // (A timer that has already gone off is cleared as nothing.)
        if let Some(handle) = self.handle {
            self.window.clear_timeout_with_handle(handle);
        }
    }
}

/// The body of an open stream. Dropped, it is no longer read and the request is called off.
struct OpenStream {
    reader: Option<ReadableStreamDefaultReader>,
    _watch: Watch,
}

impl EventStream for OpenStream {
    async fn next(&mut self, within: u32) -> Result<Option<Vec<u8>>, TransportError> {
        let Some(reader) = &self.reader else { return Ok(None) };
        let window = web_sys::window().ok_or(TransportError::Other)?;
        // The next chunk, or nothing (`undefined`) once `within` has passed without one.
        let timer = Later::new(&window, within);
        let first = js_sys::Promise::race(&js_sys::Array::of2(&reader.read(), &timer.promise));
        let value = JsFuture::from(first).await.map_err(|e| failure(&e));
        drop(timer);
        let value = value?;
        if !value.is_object() {
            return Err(TransportError::TimedOut);
        }
        let read: ReadableStreamReadResult = value.unchecked_into();
        if read.get_done().unwrap_or(true) {
            return Ok(None);
        }
        Ok(Some(js_sys::Uint8Array::new(&read.get_value()).to_vec()))
    }
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        if let Some(reader) = &self.reader {
            let _ = reader.cancel();
        }
    }
}

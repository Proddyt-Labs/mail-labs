// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One HTTPS exchange with an Exchange server (#252: Autodiscover and Exchange Web Services) or a
//! calendar and contacts server (#209: CalDAV and CardDAV, which use the methods `PROPFIND`,
//! `REPORT`, `PUT` and `DELETE`; the `DAV` and `ETag` headers of the answer are kept).
//!
//! The rules are those of every connection of this crate (TLS, or plain only to this machine;
//! no redirect followed, no cookie, nothing logged of the request, answers read within limits),
//! with one addition for the servers organisations run themselves, whose certificates the system
//! often doesn't know: [`Request::trusted`] may hold the SHA-256 fingerprint of the one
//! certificate the owner chose to trust for the account. The certificate is then accepted when
//! the system trusts it **or** when it is exactly that one, in date and for the server's name
//! ([`crate::pinned`]). It is never "ignore errors":
//!
//! - an expired, not-yet-valid or wrong-name certificate is refused whatever the fingerprint,
//!   and is not offered for trust ([`cert::CertificateProblem::Unacceptable`]);
//! - a certificate the system doesn't trust and the account doesn't know is refused with what
//!   setup shows the owner ([`cert::CertificateProblem::NotTrusted`]: fingerprint, subject, issuer,
//!   dates), before any request, so no password has gone;
//! - a different certificate than the trusted one is refused and asks again
//!   ([`cert::CertificateProblem::Changed`]).
//!
//! The call blocks; a host calls it on a background thread.
//!
//! [`send`] makes a connection for each exchange. NTLM (#252, E4) signs a **connection** in, in
//! three legs, so there is also a [`Connection`]: one TLS connection that carries several
//! requests one after another (keep-alive), under the same rules, and that says the hash of the
//! server's certificate for channel binding ([`Connection::end_point_hash`]). Mail, pictures and
//! everything else keep a connection for each exchange.

use std::time::Duration;

use crate::NetError;
use crate::cert;
use crate::http::{self, Request as HttpRequest, Url};

/// How long a request has to connect and to be answered.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// A request to an Exchange server.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    /// `GET` or `POST`; for a calendar server also `OPTIONS`, `PROPFIND`, `REPORT`, `PUT` or `DELETE`.
    pub method: &'a str,
    /// An `https://` address (`http://` only to this machine, for tests). No user name in it.
    pub url: &'a str,
    /// The header fields to send, `Authorization` among them. Sent exactly; nothing here logs them.
    pub fields: &'a [(&'a str, &'a str)],
    /// The body.
    pub body: &'a [u8],
    /// The most body octets to read of the answer.
    pub max_response: usize,
    /// The SHA-256 fingerprint (64 hexadecimal digits) of the one certificate the owner chose to
    /// trust for this account although the system doesn't; empty for none.
    pub trusted: &'a str,
}

impl std::fmt::Debug for Request<'_> {
    /// The method and the body's length: no address, no credential, no content.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request").field("method", &self.method).field("body_len", &self.body.len()).finish()
    }
}

/// An answer: the status, the few header fields that are read, and the body.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The body (within [`Request::max_response`]).
    pub body: Vec<u8>,
    /// `Location`, as written.
    pub location: Option<String>,
    /// Every `WWW-Authenticate`, in order (at most 16, each short).
    pub challenges: Vec<String>,
    /// `Retry-After`.
    pub retry_after: Option<String>,
    /// `X-EWS-Policy-Reason`.
    pub policy_reason: Option<String>,
    /// `Content-Type`; none when it is too long to be one.
    pub content_type: Option<String>,
    /// The compliance classes of every `DAV` header, in order (at most 64, each a token or a short
    /// `<URL>`): what a calendar or contacts server says it is (RFC 4918 §10.1). A host that
    /// builds a header from them joins them with `, `.
    pub dav: Vec<String>,
    /// `ETag`, as written; none when it was longer than a token should be.
    pub etag: Option<String>,
}

impl std::fmt::Debug for Response {
    /// Status and body length: the body may hold someone's mail.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response").field("status", &self.status).field("body_len", &self.body.len()).finish()
    }
}

/// Performs `request` and returns the answer, whatever its status.
///
/// An error is a [`NetError`]: [`NetError::Certificate`] when the server's certificate is not
/// accepted (nothing of the request went), [`NetError::Config`] for an address or a fingerprint
/// that is no such thing, and the usual connection and protocol errors otherwise.
pub fn send(request: &Request<'_>) -> Result<Response, NetError> {
    send_with(request, PATIENCE)
}

/// The longest a caller may give an exchange with [`send_with`].
pub const MOST_PATIENCE: Duration = Duration::from_secs(600);

/// [`send`], with `patience` (at most [`MOST_PATIENCE`]) for connecting and the whole answer in
/// place of the usual 30 seconds: for an answer that may be large, such as a message downloaded
/// whole.
pub fn send_with(request: &Request<'_>, patience: Duration) -> Result<Response, NetError> {
    send_told(request, patience, &mut |_, _| {})
}

/// [`send_with`], with `on_head` told the status once the head of the answer is here, before any of
/// its body, and the hash of the certificate the server showed, as [`Connection::end_point_hash`]
/// says it.
pub fn send_told(request: &Request<'_>, patience: Duration, on_head: &mut dyn FnMut(u16, Option<Vec<u8>>)) -> Result<Response, NetError> {
    let url = Url::parse(request.url)?;
    let pin = pin_of(request.trusted)?;
    let patience = patience.min(MOST_PATIENCE);
    let http_request =
        HttpRequest { method: request.method, headers: request.fields, body: Some(request.body), patience, max_body: request.max_response };
    sent(&url, pin, |tls| http::request_with(&url, &http_request, tls, &mut |status, der| on_head(status, hash_of(der))))
}

/// [`send_told`] for an answer whose caller may stop waiting for it (a message downloaded whole). While it is
/// waited for, `stop` is looked at a few times a second, and once it says so the call ends
/// ([`is_stopped`]) and the connection is closed, whatever of the answer had come. (Connecting and
/// the TLS handshake are not watched: a stop then is heard once they are over.)
///
/// `ready` is asked once, when the connection is made and before the request goes, and may wait there
/// (for its turn, when only so many such answers are to come at once): the time the answer has begins
/// after it. When it says no, nothing is sent and the call ends as one stopped.
pub fn send_heard(
    request: &Request<'_>,
    patience: Duration,
    ready: &dyn Fn() -> bool,
    stop: &dyn Fn() -> bool,
    on_head: &mut dyn FnMut(u16, Option<Vec<u8>>),
) -> Result<Response, NetError> {
    let url = Url::parse(request.url)?;
    let pin = pin_of(request.trusted)?;
    let patience = patience.min(MOST_PATIENCE);
    let http_request =
        HttpRequest { method: request.method, headers: request.fields, body: Some(request.body), patience, max_body: request.max_response };
    sent(&url, pin, |tls| http::request_heard(&url, &http_request, tls, ready, stop, &mut |status, der| on_head(status, hash_of(der))))
}

/// [`Connection::end_point_hash`] of the certificate `der`.
fn hash_of(der: Option<Vec<u8>>) -> Option<Vec<u8>> {
    der.and_then(|der| cert::end_point_hash(&der))
}

/// What `ask` answers, given the TLS settings for `url` with the certificate `pin` trusted (none for a
/// connection within this machine).
fn sent(
    url: &Url,
    pin: Option<[u8; 32]>,
    ask: impl FnOnce(Option<std::sync::Arc<rustls::ClientConfig>>) -> Result<http::Reply, NetError>,
) -> Result<Response, NetError> {
    if !url.secure {
        return ask(None).map(response);
    }
    let (config, verifier) = crate::tls::pinned_config(pin).map_err(|reason| NetError::Tls { host: url.host.clone(), reason: reason.into() })?;
    match ask(Some(config)) {
        Ok(reply) => Ok(response(reply)),
        // A handshake that stopped at the certificate says which, and why; any other failure is the usual one.
        Err(error @ NetError::Tls { .. }) => Err(verifier.take_problem().map_or(error, |problem| NetError::Certificate(Box::new(problem)))),
        Err(other) => Err(other),
    }
}

/// One connection to an Exchange server that carries several requests, one after another: the
/// three legs of an NTLM sign-in, and the requests after them, which the server ties to the
/// connection.
///
/// It is made as [`send`] makes its own (TLS, or plain only to this machine; the owner's trusted
/// certificate; no redirect followed), and the certificate is checked before the first request
/// goes. A request on it goes only to the server it was made for. It stays open as long as each
/// answer says where it ends and the server doesn't close; after an answer that doesn't allow
/// another request, [`Connection::is_open`] is false, [`Connection::send`] says the connection is
/// closed ([`is_closed`]), and the host makes a new one (and signs in again). A server may also
/// close an idle connection: the next request then fails the same way.
///
/// **Retrying.** A host that reconnects after a failure must retry only a request that is the same
/// however often it is made, or one for which nothing was written. A request whose answer was lost
/// after it went out (`CreateItem`, `SendItem`) may have happened: it is never sent again here.
pub struct Connection {
    stream: crate::transport::Stream<'static>,
    url: Url,
    open: bool,
}

impl std::fmt::Debug for Connection {
    /// Whether it is open and encrypted: no address, nothing of what went over it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").field("open", &self.open).field("secure", &self.url.secure).finish()
    }
}

/// The SHA-256 fingerprint `trusted` names, if any.
fn pin_of(trusted: &str) -> Result<Option<[u8; 32]>, NetError> {
    match trusted.trim() {
        "" => Ok(None),
        fingerprint => cert::parse_fingerprint(fingerprint)
            .map(Some)
            .ok_or_else(|| NetError::Config("the trusted certificate's fingerprint isn't a SHA-256 fingerprint".into())),
    }
}

impl Connection {
    /// Connects to `url`'s server (an `https://` address; `http://` only to this machine) and, for
    /// TLS, shakes hands: a certificate that isn't accepted is [`NetError::Certificate`], as for
    /// [`send`], before anything is sent. `trusted` is the fingerprint the owner chose to trust
    /// ([`Request::trusted`]), or empty.
    pub fn open(url: &str, trusted: &str) -> Result<Connection, NetError> {
        let url = Url::parse(url)?;
        let pin = pin_of(trusted)?;
        if !url.secure {
            return Ok(Connection { stream: http::connect(&url, PATIENCE)?, url, open: true });
        }
        let (config, verifier) = crate::tls::pinned_config(pin).map_err(|reason| NetError::Tls { host: url.host.clone(), reason: reason.into() })?;
        match http::connect_with(&url, PATIENCE, Some(config)) {
            Ok(stream) => Ok(Connection { stream, url, open: true }),
            Err(error @ NetError::Tls { .. }) => Err(verifier.take_problem().map_or(error, |problem| NetError::Certificate(Box::new(problem)))),
            Err(other) => Err(other),
        }
    }

    /// Whether the connection may carry another request.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The `tls-server-end-point` hash (RFC 5929) of the certificate the server showed, for
    /// channel binding; none on a connection that isn't TLS, or for a certificate signed in a way
    /// that names no hash (the host then sends no binding).
    pub fn end_point_hash(&self) -> Option<Vec<u8>> {
        cert::end_point_hash(&self.stream.server_certificate()?)
    }

    /// Sends `request` on this connection and returns the answer, whatever its status. The
    /// request's address must be this connection's server (its path is the request's own);
    /// [`Request::trusted`] is not used (the connection was made with it).
    pub fn send(&mut self, request: &Request<'_>) -> Result<Response, NetError> {
        self.send_told(request, &mut |_| {})
    }

    /// [`Connection::send`], with `on_head` told the status once the head of the answer is here,
    /// before any of its body.
    pub fn send_told(&mut self, request: &Request<'_>, on_head: &mut dyn FnMut(u16)) -> Result<Response, NetError> {
        self.asked(request, PATIENCE, |stream, url, request| http::exchange_told(stream, url, request, true, on_head))
    }

    /// [`Connection::send`], with `patience` (at most [`MOST_PATIENCE`]) for the whole answer in
    /// place of the usual 30 seconds, and `ready` and `stop` as [`send_heard`] has them, `on_head` as
    /// [`Connection::send_told`]. A server that says nothing for 30 seconds is still given up on. A connection stopped so is not open any more
    /// ([`Connection::is_open`]).
    pub fn send_heard(
        &mut self,
        request: &Request<'_>,
        patience: Duration,
        ready: &dyn Fn() -> bool,
        stop: &dyn Fn() -> bool,
        on_head: &mut dyn FnMut(u16),
    ) -> Result<Response, NetError> {
        let answer =
            self.asked(request, patience, |stream, url, request| http::exchange_heard(stream, url, request, true, PATIENCE, ready, stop, on_head));
        // (Any request after it waits as usual again.)
        if self.open {
            self.open = self.stream.wait_for(PATIENCE).is_ok();
        }
        answer
    }

    /// One request and its answer, as `exchange` makes them.
    fn asked(
        &mut self,
        request: &Request<'_>,
        patience: Duration,
        exchange: impl FnOnce(&mut crate::transport::Stream<'static>, &Url, &HttpRequest<'_>) -> Result<(http::Reply, bool), NetError>,
    ) -> Result<Response, NetError> {
        if !self.open {
            return Err(http::closed());
        }
        let url = Url::parse(request.url)?;
        if !url.same_server(&self.url) {
            return Err(NetError::Config("a held connection carries requests to its own server alone".into()));
        }
        let http_request = HttpRequest {
            method: request.method,
            headers: request.fields,
            body: Some(request.body),
            patience: patience.min(MOST_PATIENCE),
            max_body: request.max_response,
        };
        // Whatever goes wrong, the connection is not used again.
        self.open = false;
        let (reply, reusable) = exchange(&mut self.stream, &url, &http_request)?;
        self.open = reusable;
        Ok(response(reply))
    }

    /// [`Connection::send`] for an answer that goes on for a long time (Exchange's
    /// `GetStreamingEvents`, which says what happens as it happens): when it is a `200` in
    /// chunks, each chunk goes to `on_data` as it arrives (at most 64 KB each) until `on_data` says
    /// `false`, the server ends the answer, or `total` has gone by since the request. The wait for
    /// the server to speak is `poll` at a time; after each, and after each read that brings bytes,
    /// `stop` is looked at (`true` ends the
    /// wait: the call ends with an error that the caller, who set the flag, knows). Any other
    /// answer is whole, as `send` gives it. `on_head` is told the status as soon as it is known,
    /// before any of the body has come. The connection can't be used again.
    pub fn send_streaming(
        &mut self,
        request: &Request<'_>,
        poll: Duration,
        total: Duration,
        stop: &dyn Fn() -> bool,
        on_head: &mut dyn FnMut(u16),
        on_data: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<Response, NetError> {
        if !self.open {
            return Err(http::closed());
        }
        let url = Url::parse(request.url)?;
        if !url.same_server(&self.url) {
            return Err(NetError::Config("a held connection carries requests to its own server alone".into()));
        }
        let http_request = HttpRequest {
            method: request.method,
            headers: request.fields,
            body: Some(request.body),
            patience: PATIENCE,
            max_body: request.max_response,
        };
        self.open = false;
        // Reads give up after `poll` of silence, so that `stop` and the clock are looked at; the
        // connection is good for `total` after the request.
        self.stream.wait_for_news(poll, total).map_err(|e| NetError::Config(format!("the connection can't wait: {e}").into()))?;
        let started = std::time::Instant::now();
        let mut tick = || !stop() && started.elapsed() < total;
        let reply = http::exchange_streaming(&mut self.stream, &url, &http_request, total, &mut tick, on_head, on_data)?;
        Ok(response(reply))
    }
}

/// The body of an answer that has no end to wait for ([`listen`]): read a chunk at a time as it
/// comes. Dropped, the connection is closed.
pub struct Listening {
    flow: http::listen::Flow,
}

impl std::fmt::Debug for Listening {
    /// Nothing of what came over it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listening").finish_non_exhaustive()
    }
}

impl Listening {
    /// The next octets of the body as they come (at most 64 KB at a time), `None` once the server
    /// ends it. A body that says nothing for `within` is called off ([`is_silent`]), and so is one
    /// whose `stop` says so, within a fraction of a second ([`is_stopped`]); one cut off before
    /// the end it said it has is [`is_closed`].
    pub fn next(&mut self, within: Duration, stop: &dyn Fn() -> bool) -> Result<Option<Vec<u8>>, NetError> {
        self.flow.next(within, stop)
    }

    /// The octets of the body still to come, when the answer gave its `Content-Length`: for a caller
    /// with a limit to refuse a longer one before reading it.
    pub fn length(&self) -> Option<u64> {
        self.flow.length()
    }

    /// For a test: how long a line of the framing may take once it has begun.
    #[cfg(test)]
    pub(crate) fn set_line_patience(&mut self, patience: Duration) {
        self.flow.line_patience = patience;
    }
}

/// A `GET` whose answer goes on for as long as the server likes (an event stream, RFC 8620 §7.3): the
/// head of the answer, with no body, and the body to read as it comes ([`Listening::next`]). The rules
/// are [`send`]'s (TLS checked by the system's verifier or the owner's one certificate, plain `http`
/// only to this machine, no redirect followed: a `3xx` is given back as it is, no cookie), and
/// [`Request::method`] must be `GET`, with no body. Connecting, the handshake and the head of the answer have
/// `within` between them (at most [`MOST_PATIENCE`]); the body has no time limit but its silences. While it
/// waits, `stop` is looked at a few times a second, and once it says so the call ends ([`is_stopped`]).
pub fn listen(request: &Request<'_>, within: Duration, stop: &dyn Fn() -> bool) -> Result<(Response, Listening), NetError> {
    if request.method != "GET" || !request.body.is_empty() {
        return Err(NetError::Config("a stream is listened to with a GET alone".into()));
    }
    let url = Url::parse(request.url)?;
    let pin = pin_of(request.trusted)?;
    let within = within.min(MOST_PATIENCE);
    // One time for connecting, the handshake, the request and the head of the answer.
    let started = std::time::Instant::now();
    let until = started.checked_add(within).unwrap_or(started);
    if stop() {
        return Err(http::listen::stopped());
    }
    let mut stream = if url.secure {
        let (config, verifier) = crate::tls::pinned_config(pin).map_err(|reason| NetError::Tls { host: url.host.clone(), reason: reason.into() })?;
        match http::listen::connect(&url, Some(config), until, stop) {
            Ok(stream) => stream,
            Err(error @ NetError::Tls { .. }) => {
                return Err(verifier.take_problem().map_or(error, |problem| NetError::Certificate(Box::new(problem))));
            }
            Err(other) => return Err(other),
        }
    } else {
        http::listen::connect(&url, None, until, stop)?
    };
    // Reads and writes give up after a moment, so that `stop` and the clock are looked at; the
    // connection itself is good for as long as the stream goes on.
    let look = http::listen::LOOK;
    stream
        .wait_for_news(look, Duration::MAX)
        .and_then(|()| stream.wait_for(look))
        .map_err(|e| NetError::Config(format!("the connection can't wait: {e}").into()))?;
    // A stop heard as the connection came: the request doesn't go.
    if stop() {
        return Err(http::listen::stopped());
    }
    let (head, flow) = http::listen::open(stream, &url, request.fields, started, within, stop)?;
    Ok((response(head), Listening { flow }))
}

/// Whether an error of [`send_heard`], [`Connection::send_heard`], [`listen`] or [`Listening::next`]
/// says that its `stop` ended it.
pub fn is_stopped(error: &NetError) -> bool {
    http::listen::is_stopped(error)
}

/// Whether an error of [`Listening::next`] says that the body said nothing for as long as it was given.
pub fn is_silent(error: &NetError) -> bool {
    http::listen::is_silent(error)
}

/// Whether `error` says that the server closed the connection (or never took the request): a
/// held connection that did needs a new one.
pub fn is_closed(error: &NetError) -> bool {
    http::is_closed(error)
}

/// Whether an error of an exchange says that the answer is longer than was asked for.
pub fn is_too_long(error: &NetError) -> bool {
    http::is_too_long(error)
}

/// Eight random bytes from the system's generator: the client challenge of an NTLM sign-in.
pub fn client_challenge() -> Result<[u8; 8], NetError> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 8];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| NetError::Config("this computer couldn't make the random numbers a sign-in is protected with".into()))?;
    Ok(bytes)
}

fn response(reply: http::Reply) -> Response {
    Response {
        status: reply.status,
        body: reply.body,
        location: reply.location,
        challenges: reply.challenges,
        retry_after: reply.retry_after,
        policy_reason: reply.policy_reason,
        content_type: reply.content_type,
        dav: reply.dav,
        etag: reply.etag,
    }
}

/// The server and the path of an address: the server written one way whatever the address says of
/// it (`https://Mail.example.org` and `https://mail.example.org:443` are one), the path as it is.
/// None for an address no request goes to.
pub fn server_and_path(url: &str) -> Option<(String, String)> {
    let url = Url::parse(url).ok()?;
    let (secure, host, port) = url.server();
    Some((format!("{}://[{host}]:{port}", if secure { "https" } else { "http" }), url.path))
}

/// Whether an error of [`send`] says that the answer didn't come in the time it had.
pub fn is_too_slow(error: &NetError) -> bool {
    http::is_too_slow(error)
}

/// What a person is shown about a certificate (re-exported for hosts).
pub use crate::cert::CertificateInfo;

#[cfg(test)]
#[path = "https_tests.rs"]
mod https_tests;

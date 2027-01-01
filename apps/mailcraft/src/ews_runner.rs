// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host's side of an Exchange server account (#252, E6): `mailcraft-ews` runs its requests over
//! [`Transport`], which is one HTTPS exchange of `mailcraft_net::https` at a time, on a thread of
//! the run's own, and the pieces of the run reach the window through a channel.
//!
//! **The credential** is the account's user name (the settings', else its address) and the password
//! the window hands over with the job. It lives in memory for the length of the run, is not written
//! anywhere, and is in no log line.
//!
//! **Signing in** is chosen from what the server offers (`mailcraft_ews::auth::choose`, NTLM before
//! Basic). The first request of a run goes with no credential at all; the server's 401 says how to
//! sign in. Basic then sends the credential with each request, over TLS. NTLM (MS-NLMP) runs over
//! one held connection (`mailcraft_net::https::Connection`): the three legs, then the run's
//! requests on the same connection. A server that offers Kerberos (Negotiate) alone is told in
//! words ([`AuthProblem`]) and nothing is retried. A challenge the server sent is never shown or
//! logged.
//!
//! **A refusal** of a sign-in this server took before is tried once more on a new connection, before
//! the run says that the password was turned down ([`crate::ews_known_sign_in`], which says why
//! nobody is locked out by that, and what a run does that is refused while another one tries).
//!
//! **A connection that closes** is opened again and signed in again, but only for a request that
//! is the same however often it is made (a read, a set of a property): a request that makes or
//! sends something (`HttpRequest::is_repeatable` is false) whose answer was lost after it went out
//! is never sent again ([`TransportError::Lost`]): a send is held, and the rest is checked
//! against the server by the next run.
//!
//! **The certificate.** The system's trust first; a certificate the system doesn't trust is accepted
//! only when it is exactly the one the account trusts (its fingerprint). When it is not accepted the
//! first request does not go, so no password has gone either, and `mailcraft_net::NetError::Certificate`
//! comes out of `https::send`. It is *not* a plain TLS error here: the transport keeps what it says
//! ([`Transport::problem`]) and the run's last piece carries the question (`EwsMailResult::untrusted`
//! is the fingerprint of a certificate the owner may be asked to trust, or that has changed since
//! they did), so that the window stops and the account says it needs the certificate question. A
//! certificate nobody may trust (expired, for another name) is told in words and never offered.
//!
//! **Stopping.** A run called off is over at its next request, but for a message being downloaded
//! whole, whose answer may be large and slow: that one is given up on where it is
//! ([`Transport::with_stop`]), its connection is closed, and the message is left as not downloaded.
//!
//! **How many at a time.** A message is asked for whole only by a run that has one of the
//! [`Places`], taken once it is connected and signed in and given back when the message is decoded.
//!
//! **Waiting.** A busy server asks the run to wait; the thread sleeps in small steps, so that Cancel
//! is heard, and gives up only when the run is called off.
//!
//! **Timings** (#276, #748). Each piece carries the time since the piece before and the requests
//! made meanwhile, as the phase of what the piece brings (`phase_of`): Send/Receive Progress and
//! Help › Copy Diagnostics say how long an Exchange run took, as for a Microsoft account.

use std::future::{Future, ready};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailcraft_ews::oab::OabError;
use mailcraft_ews::{
    AuthError, Candidate, Client, HttpExchange, HttpRequest, HttpResponse, NtlmCredentials, RecipientKind, ResolveNames, Scheme, Secret,
    TransportError, auth, ntlm,
};
use mailcraft_model::auto_replies::EwsAutoRepliesRequest;
use mailcraft_model::sync::{
    DirectoryKind, DirectoryPerson, EwsDirectoryRequest, EwsDirectoryResult, EwsFetchRequest, EwsMailRequest, EwsMailResult, EwsResolveRequest,
    EwsResolveResult, EwsResolved, GraphFetchResult, MAX_RESOLVE_PEOPLE, MAX_RESOLVE_TEXTS, SyncPhase, Timings,
};
use mailcraft_net::https::Connection;
use mailcraft_net::{CertificateProblem, NetError};
use mailcraft_ui_egui::auto_replies::{AutoRepliesResult, EwsAutoRepliesJob};
use mailcraft_ui_egui::check_names::EwsResolveJob;
use mailcraft_ui_egui::ews_calendar::EwsCalendarJob;
use mailcraft_ui_egui::ews_mail::{EwsFetchJob, EwsJob};

use crate::download_places::{Place, Places};
use crate::ews_known_sign_in::{Asked, Next, Refusal, SignIns, Trial, Waiting};

/// What the run says when the secure connection could not be had for a reason the owner can't
/// answer (an expired certificate, one for another server): in words with nothing of the certificate.
/// The transport's own reason, when it has one, takes its place ([`Transport::tls_problem`]).
const NO_SECURE_LINE: &str = "Couldn't set up a secure connection with the server";

/// Why the sign-in could not be had, in words for the run's last line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthProblem {
    /// The server offers Kerberos (Negotiate) and nothing MailCraft speaks.
    NegotiateOnly,
    /// The server offers no way of signing in that MailCraft speaks.
    NothingSupported,
    /// The NTLM sign-in could not be completed (the server's challenge was not one, or the user
    /// name or the password cannot be sent that way).
    NtlmFailed,
}

impl AuthProblem {
    /// The line the run ends with. Names neither the server nor the user.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::NegotiateOnly => "The server only signs in with Kerberos (Negotiate), which MailCraft does not speak yet",
            Self::NothingSupported => "The server offers no way of signing in that MailCraft speaks (NTLM or Basic)",
            Self::NtlmFailed => "The NTLM sign-in with the server could not be completed",
        }
    }
}

/// How long one message may take to come whole: as a Microsoft account's (#3129). Every other
/// answer has 30 seconds.
const WHOLE_PATIENCE: Duration = Duration::from_secs(300);

/// How long `request` has: more when a message whole comes with it, however much room it has for one.
fn patience_for(request: &HttpRequest) -> Duration {
    if request.carries_whole_message() { WHOLE_PATIENCE } else { mailcraft_net::https::PATIENCE }
}

/// How the run signs in, once the server has said.
#[derive(Default)]
struct SignIn {
    scheme: Option<Scheme>,
    /// The held connection of an NTLM run, signed in.
    connection: Option<Connection>,
    /// The held connection is the first request's, which has not signed in yet: the NTLM sign-in
    /// goes on it, so that a run shakes hands with the server once, not twice.
    unsigned: bool,
    /// The held connection was opened for the one more try of a refused sign-in: no other takes its
    /// place, whose certificate nobody looked at.
    no_other: bool,
    /// The server took the sign-in of the request made last: the head of a 200 came, whatever became
    /// of its body, to a request that carried the sign-in itself. (One on a connection signed in
    /// before says nothing of the password now, and one that isn't 200 may not be the server's.)
    taken: bool,
    /// The certificate shown on the connection the sign-in last went out on ([`Transport::shown`]).
    certificate: Option<Vec<u8>>,
    /// The try that the request under way is, whose end others wait to hear: over as soon as the
    /// server took the sign-in ([`head_came`]), whenever the body comes.
    trial: Option<Trial>,
}

/// The head of an answer came to a request that carried the sign-in, on a connection that showed
/// `certificate`: whether the server took it (`took`) goes into `taken`, and ends `trial` if so.
fn head_came(took: bool, taken: &mut bool, trial: &mut Option<Trial>, certificate: Option<&[u8]>) {
    *taken = took;
    if let Some(trial) = trial.take_if(|_| took) {
        trial.taken(certificate);
    }
}

/// What the server said to a request called off in the middle of its answer, when that is that the
/// sign-in is refused (`status`, of the head): a refusal all the same. Lost with the rest, the
/// password would go out once more.
fn refused_all_the_same(answer: Result<mailcraft_net::https::Response, NetError>, status: u16) -> Result<mailcraft_net::https::Response, NetError> {
    match answer {
        Err(error) if status == 401 && mailcraft_net::https::is_stopped(&error) => {
            Ok(mailcraft_net::https::Response { status, ..Default::default() })
        }
        other => other,
    }
}

/// One HTTPS exchange after another with the server of one account.
pub(crate) struct Transport {
    /// The fingerprint of the certificate the account trusts besides the system's; empty for none.
    trusted: String,
    /// Why the server's certificate was not accepted, when that is what stopped an exchange.
    stopped_at: Mutex<Option<CertificateProblem>>,
    /// Why the secure connection could not be had, in the transport's words, when that is what
    /// stopped the run: a server whose suites are all ones MailCraft doesn't use says so (#977),
    /// and that line takes the place of [`NO_SECURE_LINE`]'s.
    tls_stopped: Mutex<Option<String>>,
    /// The key NTLM signs in with, when the user name and password can be sent that way.
    ntlm: Option<NtlmCredentials>,
    sign_in: Mutex<SignIn>,
    /// Why the sign-in could not be had, when that is what stopped the run.
    auth_problem: Mutex<Option<AuthProblem>>,
    /// How many EWS requests the run has made, for its timings ([`Transport::requests_asked`]).
    asked: AtomicU32,
    /// What calls the run off, looked at while a whole message comes ([`Transport::with_stop`]).
    stop: Option<Arc<AtomicBool>>,
    /// Where the run gets its place to download a message whole ([`Transport::with_places`]), and
    /// the one it has.
    places: Option<Places>,
    place: Mutex<Option<Place>>,
    /// What had happened to sign-ins when a run that waits for places began ([`SignIns::now`]).
    began: u64,
    /// The sign-ins servers took before.
    known: Arc<SignIns>,
    /// How the one more try ends that this run was refused beside, or made itself.
    waiting: Mutex<Waiting>,
    /// The certificates that connections show, one after another, the last one from then on: the
    /// loopback server has none.
    #[cfg(test)]
    shows: Mutex<Vec<Vec<u8>>>,
    /// Calls the run off once the head of a whole message's answer has been read.
    #[cfg(test)]
    stops_at_head: bool,
}

/// The host of an address (`mail.example.org` of `https://mail.example.org:444/EWS/…`), for the
/// target name of an NTLM sign-in.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    match authority.strip_prefix('[') {
        Some(inside) => inside.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    }
}

impl Transport {
    pub(crate) fn new(trusted: &str) -> Self {
        Self {
            trusted: trusted.trim().to_owned(),
            stopped_at: Mutex::new(None),
            tls_stopped: Mutex::new(None),
            ntlm: None,
            sign_in: Mutex::new(SignIn::default()),
            auth_problem: Mutex::new(None),
            asked: AtomicU32::new(0),
            stop: None,
            places: None,
            place: Mutex::new(None),
            began: 0,
            known: crate::ews_known_sign_in::of_this_run(),
            waiting: Mutex::default(),
            #[cfg(test)]
            shows: Mutex::default(),
            #[cfg(test)]
            stops_at_head: false,
        }
    }

    /// What stands for the certificate shown on a connection to `url`: its `hash`, nothing for a
    /// connection to this machine that has none, `None` for a certificate that can't be told by one.
    fn shown(&self, url: &str, hash: Option<Vec<u8>>) -> Option<Vec<u8>> {
        #[cfg(test)]
        {
            let mut shows = self.shows.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(first) = shows.first().cloned() {
                if shows.len() > 1 {
                    shows.remove(0);
                }
                return Some(first);
            }
        }
        if url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://")) { hash } else { Some(Vec::new()) }
    }

    /// [`Transport::shown`] of `connection`.
    fn certificate_of(&self, connection: &Connection, url: &str) -> Option<Vec<u8>> {
        self.shown(url, connection.end_point_hash())
    }

    /// For `account`: what a run of it waited to hear of its sign-in, its next one hears.
    #[must_use]
    pub(crate) fn of_account(mut self, account: mailcraft_model::Id) -> Self {
        self.waiting = Mutex::new(Waiting::of(account));
        self
    }

    /// With what calls the run off: once it is set, the answer that carries a whole message is given
    /// up on, wherever it is, and its connection closed ([`TransportError::Aborted`]). Any other
    /// request is waited for as ever, for 30 seconds at most.
    #[must_use]
    pub(crate) fn with_stop(mut self, stop: &Arc<AtomicBool>) -> Self {
        self.stop = Some(stop.clone());
        self
    }

    /// With the places a message is downloaded whole from: the request for one goes only once the run
    /// has a place, which it waits for connected and signed in, or until it is called off.
    #[must_use]
    pub(crate) fn with_places(mut self, places: &Places) -> Self {
        self.places = Some(places.clone());
        self.began = self.known.now();
        self
    }

    /// Takes the run's place, right before it asks for a whole message; false when it was called off
    /// before there was one. So it is when the password `request` goes with was turned down for good
    /// since the run began, whoever was told of that: waiting here, it would be sent once more. (Not
    /// called a refusal: the owner may have typed the same one again by now.)
    fn take_place(&self, request: &HttpRequest) -> bool {
        let Some(places) = &self.places else { return true };
        let asked = self.known.asking(request.url(), request.field("authorization").unwrap_or_default());
        let place = places.wait(&|| self.stopped()).filter(|_| !self.known.turned_down_since(&asked, self.began));
        let taken = place.is_some();
        *self.place.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = place;
        taken
    }

    /// Gives the run's place back, if it has one: before it connects again, which nothing can
    /// interrupt, and whenever it holds no message. (What the run keeps after its last message goes
    /// with the transport.)
    fn leave_place(&self) {
        drop(self.place.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take());
    }

    /// Whether the run was called off.
    fn stopped(&self) -> bool {
        self.stop.as_ref().is_some_and(|stop| stop.load(Ordering::Relaxed))
    }

    /// With the key NTLM signs in with, for a server that offers it.
    #[must_use]
    pub(crate) fn with_ntlm(mut self, credentials: Option<NtlmCredentials>) -> Self {
        self.ntlm = credentials;
        self
    }

    /// The head of a whole message's answer said `status`.
    fn head_said(&self, said: &mut u16, status: u16) {
        *said = status;
        #[cfg(test)]
        if let Some(stop) = self.stop.as_ref().filter(|_| self.stops_at_head) {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// What the certificate question is, when the run was stopped by one.
    pub(crate) fn problem(&self) -> Option<CertificateProblem> {
        self.stopped_at.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// Why the secure connection could not be had, in the transport's words, when that is what
    /// stopped the run: a server that offers only suites MailCraft doesn't use is told as such
    /// (#977), rather than as a certificate nobody trusts.
    pub(crate) fn tls_problem(&self) -> Option<String> {
        self.tls_stopped.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// How the run signed in, `basic` or `ntlm`, once the server has said; `None` before.
    pub(crate) fn scheme_name(&self) -> Option<&'static str> {
        match self.sign_in.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).scheme {
            Some(Scheme::Ntlm) => Some("ntlm"),
            Some(Scheme::Basic) => Some("basic"),
            None => None,
        }
    }

    /// How many EWS requests the run has made so far, held at `u32::MAX` as Graph's count is. One is
    /// counted for each request the run asks, not for each HTTP round trip: the legs a sign-in
    /// takes (Basic's first try without the password, NTLM's two on a new connection) are part of
    /// the request they sign in, so a run's number is how many things it asked the server.
    pub(crate) fn requests_asked(&self) -> u32 {
        self.asked.load(Ordering::Relaxed)
    }

    /// One more request asked ([`Transport::requests_asked`]).
    fn count_request(&self) {
        let _ = self.asked.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(n.saturating_add(1)));
    }

    /// The account's owner is told that the password was turned down, and asked for it.
    pub(crate) fn told(&self) {
        self.waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).told(&self.known);
    }

    /// Why the sign-in could not be had, when that stopped the run.
    pub(crate) fn auth_problem(&self) -> Option<AuthProblem> {
        *self.auth_problem.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn note(&self, problem: AuthProblem) {
        *self.auth_problem.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(problem);
    }

    /// The fields of `request` to send: its own, with the `Authorization` given (none: no credential).
    fn fields<'r>(request: &'r HttpRequest, authorization: Option<&'r str>) -> Vec<(&'r str, &'r str)> {
        let mut fields: Vec<(&str, &str)> = request.fields().filter(|(name, _)| !name.eq_ignore_ascii_case("authorization")).collect();
        if let Some(value) = authorization {
            fields.push(("Authorization", value));
        }
        fields
    }

    pub(crate) fn response(answer: mailcraft_net::https::Response) -> HttpResponse {
        let mut response = HttpResponse::new(answer.status, answer.body);
        if let Some(location) = &answer.location {
            response = response.with_field("Location", location);
        }
        for challenge in &answer.challenges {
            response = response.with_field("WWW-Authenticate", challenge);
        }
        if let Some(wait) = &answer.retry_after {
            response = response.with_field("Retry-After", wait);
        }
        if let Some(why) = &answer.policy_reason {
            response = response.with_field("X-EWS-Policy-Reason", why);
        }
        response
    }

    /// One request on a connection of its own (no sign-in held): with the request's own credential
    /// (Basic), or with none. `on_head` as [`mailcraft_net::https::send_heard`] has it.
    fn alone(
        &self,
        request: &HttpRequest,
        with_credential: bool,
        on_head: &mut dyn FnMut(u16, Option<Vec<u8>>),
    ) -> Result<mailcraft_net::https::Response, TransportError> {
        let authorization = with_credential.then(|| request.field("authorization")).flatten();
        let fields = Self::fields(request, authorization);
        let ask = mailcraft_net::https::Request {
            method: request.method().as_str(),
            url: request.url(),
            fields: &fields,
            body: request.body(),
            max_response: request.max_response_bytes(),
            trusted: &self.trusted,
        };
        let answer = if request.carries_whole_message() {
            let mut said = 0;
            let mut on_head = |status: u16, hash: Option<Vec<u8>>| {
                self.head_said(&mut said, status);
                on_head(status, hash);
            };
            let answer =
                mailcraft_net::https::send_heard(&ask, patience_for(request), &|| self.take_place(request), &|| self.stopped(), &mut on_head);
            refused_all_the_same(answer, said)
        } else {
            mailcraft_net::https::send_told(&ask, patience_for(request), on_head)
        };
        answer.map_err(|error| self.judged_for(error, request))
    }

    /// `ask`, which is `request` made ready, on `connection`: in its place and called off with the run
    /// when a whole message comes with it. `on_head` as [`Connection::send_told`] has it.
    fn on_connection(
        &self,
        connection: &mut Connection,
        ask: &mailcraft_net::https::Request<'_>,
        request: &HttpRequest,
        on_head: &mut dyn FnMut(u16),
    ) -> Result<mailcraft_net::https::Response, NetError> {
        if request.carries_whole_message() {
            let mut said = 0;
            let mut on_head = |status: u16| {
                self.head_said(&mut said, status);
                on_head(status);
            };
            let answer = connection.send_heard(ask, patience_for(request), &|| self.take_place(request), &|| self.stopped(), &mut on_head);
            refused_all_the_same(answer, said)
        } else {
            connection.send_told(ask, on_head)
        }
    }

    /// `request` signed in with Basic, on a connection of its own.
    fn over_basic(&self, state: &mut SignIn, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        state.certificate = None;
        self.alone(request, true, &mut |status, hash| {
            state.certificate = self.shown(request.url(), hash);
            head_came(status == 200, &mut state.taken, &mut state.trial, state.certificate.as_deref());
        })
        .map(Self::response)
    }

    /// One request, signed in. A refusal is tried once more when this server took the sign-in before.
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let mut state = self.sign_in.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let asked = self.known.asking(request.url(), request.field("authorization").unwrap_or_default());
        let settles = match self.next(&asked) {
            Next::Send => false,
            Next::Settle(trial) => {
                state.trial = Some(trial);
                true
            }
            Next::TurnedDown => return Ok(HttpResponse::new(401, Vec::new())),
            Next::Wait => return Err(TransportError::Unreachable),
        };
        let answer = self.send_once(&mut state, request);
        if settles {
            self.over(&mut state, &answer);
            return answer;
        }
        if let Some(certificate) = state.certificate.as_deref().filter(|_| state.taken) {
            self.known.taken(&asked, certificate);
        }
        let answer = answer?;
        if answer.status() != 401 {
            return Ok(answer);
        }
        let basic = state.scheme != Some(Scheme::Ntlm);
        let Some(trial) = self.one_more(&asked, state.certificate.as_deref(), basic)? else { return Ok(answer) };
        self.send_again(&mut state, request, trial, answer)
    }

    /// What goes for `asked`, before anything of it is sent.
    fn next(&self, asked: &Asked) -> Next {
        self.waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).next(&self.known, asked)
    }

    /// The try under way was answered with `answer`, which may say nothing of the password. (One the
    /// server took was over with the head of its answer.)
    fn over(&self, state: &mut SignIn, answer: &Result<HttpResponse, TransportError>) {
        let Some(trial) = state.trial.take() else { return };
        if self.auth_problem().is_none() && answer.as_ref().is_ok_and(|answer| answer.status() == 401) {
            trial.refused();
        }
    }

    /// The one more try of a request answered 401 on a connection that showed `certificate`, if it
    /// is to be had; `None` when the refusal counts. A refusal that says nothing (another run is
    /// trying the same sign-in) is no answer. Either way nothing more is sent before it is known how
    /// the try ended.
    fn one_more(&self, asked: &Asked, certificate: Option<&[u8]>, basic: bool) -> Result<Option<Trial>, TransportError> {
        if self.auth_problem().is_some() {
            return Ok(None);
        }
        let refusal = self.known.refused(asked, certificate, basic, Instant::now());
        if !matches!(refusal, Refusal::Counts) {
            self.waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).begin(&self.known, asked);
        }
        match refusal {
            Refusal::Counts => Ok(None),
            // (The server did nothing with the request.)
            Refusal::Unclear => Err(TransportError::Unreachable),
            Refusal::TryOnce(trial) => {
                log::info!("exchange: a sign-in this server took before was refused; it is tried once more on a new connection");
                Ok(Some(trial))
            }
        }
    }

    /// `request`, which the server answered with the 401 `refused` and so did nothing with, once more
    /// on a new connection, signed in anew. Nothing goes to a server that shows another certificate.
    fn send_again(&self, state: &mut SignIn, request: &HttpRequest, trial: Trial, refused: HttpResponse) -> Result<HttpResponse, TransportError> {
        state.connection = None;
        // (Its place goes back before it connects, as for any connection made again: with only so
        // many, waiting for one while holding one could be waiting for itself.)
        self.leave_place();
        if self.stopped() {
            return Err(TransportError::Aborted);
        }
        let mut connection = Connection::open(request.url(), &self.trusted).map_err(|error| self.judged_for(error, request))?;
        let certificate = self.certificate_of(&connection, request.url());
        if !trial.same_server(certificate.as_deref()) {
            trial.refused();
            return Ok(refused);
        }
        state.trial = Some(trial);
        let answer = if state.scheme == Some(Scheme::Ntlm) {
            // (As the first request's connection: not signed in yet.)
            state.connection = Some(connection);
            (state.unsigned, state.no_other) = (true, true);
            let answer = self.over_ntlm(state, request);
            state.no_other = false;
            answer
        } else {
            let fields = Self::fields(request, request.field("authorization"));
            let ask = mailcraft_net::https::Request {
                method: request.method().as_str(),
                url: request.url(),
                fields: &fields,
                body: request.body(),
                max_response: request.max_response_bytes(),
                trusted: &self.trusted,
            };
            let answer = self.on_connection(&mut connection, &ask, request, &mut |status| {
                head_came(status == 200, &mut state.taken, &mut state.trial, certificate.as_deref());
            });
            answer.map(Self::response).map_err(|error| self.judged_for(error, request))
        };
        self.over(state, &answer);
        answer
    }

    fn send_once(&self, state: &mut SignIn, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        state.taken = false;
        match state.scheme {
            Some(Scheme::Basic) => self.over_basic(state, request),
            Some(Scheme::Ntlm) => self.over_ntlm(state, request),
            None => {
                // The first request goes with no credential: the server says how to sign in. It goes
                // with no body (a message being sent is not uploaded to be turned away, and then
                // uploaded again): its answer is the probe's, and the request itself is made
                // only once the way to sign in is known.
                // (On a connection that is kept, for the NTLM sign-in that may follow: a handshake with
                // some servers takes seconds.)
                let mut probe = Connection::open(request.url(), &self.trusted).map_err(|error| self.judged_for(error, request))?;
                let fields = Self::fields(request, None);
                let ask = mailcraft_net::https::Request {
                    method: request.method().as_str(),
                    url: request.url(),
                    fields: &fields,
                    body: &[],
                    max_response: request.max_response_bytes(),
                    trusted: &self.trusted,
                };
                let answer = probe.send(&ask).map_err(|error| self.judged_for(error, request))?;
                if answer.status != 401 {
                    state.scheme = Some(Scheme::Basic);
                    return self.over_basic(state, request);
                }
                match auth::choose(&answer.challenges) {
                    Ok(Scheme::Basic) => {
                        state.scheme = Some(Scheme::Basic);
                        self.over_basic(state, request)
                    }
                    Ok(Scheme::Ntlm) => {
                        state.scheme = Some(Scheme::Ntlm);
                        state.connection = Some(probe);
                        state.unsigned = true;
                        self.over_ntlm(state, request)
                    }
                    Err(error) => {
                        self.note(match error {
                            AuthError::NegotiateOnly => AuthProblem::NegotiateOnly,
                            AuthError::NothingSupported => AuthProblem::NothingSupported,
                        });
                        // (Not a password the server turned down: no challenge goes with the answer.)
                        Ok(HttpResponse::new(401, Vec::new()))
                    }
                }
            }
        }
    }

    /// A connection signed in with NTLM (its three legs), and the third leg's credential, which
    /// the first request on it carries: `held`, the first request's connection when it is still open,
    /// or a new one. `Err(answer)` is what the run takes for the answer when the
    /// server said something else than a challenge, or the sign-in could not be completed. With
    /// `no_other`, a `held` connection that turns out to be closed is a failure.
    fn ntlm_open(
        &self,
        credentials: &NtlmCredentials,
        request: &HttpRequest,
        mut held: Option<Connection>,
        no_other: bool,
    ) -> Result<Result<(Connection, Secret), HttpResponse>, TransportError> {
        let (connection, signed) = loop {
            let reused = held.is_some();
            let mut connection = match held.take() {
                Some(connection) => connection,
                None => Connection::open(request.url(), &self.trusted).map_err(|e| self.judged_for(e, request))?,
            };
            // (Called off while it connected, which some servers take seconds over: no sign-in.)
            if self.stopped() {
                return Err(TransportError::Aborted);
            }
            let hash = connection.end_point_hash();
            let context = ntlm::Context {
                client_challenge: mailcraft_net::https::client_challenge().map_err(|_| TransportError::Other)?,
                unix_seconds: u64::try_from(mailcraft_time::now()).unwrap_or(0),
                host: host_of(request.url()),
                channel_binding: hash.as_deref(),
            };
            let signed = ntlm::sign_in(credentials, &context, |negotiate| {
                let fields = [("Authorization", negotiate.expose()), ("Content-Type", "text/xml; charset=utf-8")];
                let ask = mailcraft_net::https::Request {
                    method: "POST",
                    url: request.url(),
                    fields: &fields,
                    body: &[],
                    max_response: request.max_response_bytes().min(64 * 1024),
                    trusted: &self.trusted,
                };
                connection.send(&ask).map(|answer| ntlm::Leg { status: answer.status, challenges: answer.challenges })
            });
            // The first request's connection was closed by a server or proxy that said nothing of it
            // (no `Connection: close`): the sign-in legs have no body, so nothing of the request went
            // out, and a new connection signs in once more, whatever the request is.
            if reused && !no_other && matches!(&signed, Err(ntlm::SignInError::Exchange(error)) if mailcraft_net::https::is_closed(error)) {
                continue;
            }
            break (connection, signed);
        };
        match signed {
            Ok(secret) => Ok(Ok((connection, secret))),
            // (The connection failed before the request went: nothing was done.)
            Err(ntlm::SignInError::Exchange(error)) => Err(self.judged_for(error, request)),
            // The server answered something else than a challenge: that answer is the run's.
            Err(ntlm::SignInError::Unexpected(status)) => Ok(Err(HttpResponse::new(status, Vec::new()))),
            Err(ntlm::SignInError::Ntlm(_)) => {
                self.note(AuthProblem::NtlmFailed);
                Ok(Err(HttpResponse::new(401, Vec::new())))
            }
        }
    }

    /// A request whose answer comes little by little (Exchange's `GetStreamingEvents`), on a
    /// connection of its own, signed in the way the run's requests are (so a request must have been
    /// made before, to learn how: `TransportError::Other` if none was). Each piece of the answer goes
    /// to `on_data` as it comes; `stop` is looked at every `poll`; the answer is over at `total`
    /// at the latest. Any answer but a stream's `200` is whole, in the response.
    pub(crate) fn stream(
        &self,
        request: &HttpRequest,
        poll: Duration,
        total: Duration,
        stop: &dyn Fn() -> bool,
        on_data: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<HttpResponse, TransportError> {
        self.count_request();
        let asked = self.known.asking(request.url(), request.field("authorization").unwrap_or_default());
        match self.next(&asked) {
            Next::Send => {}
            Next::TurnedDown => return Ok(HttpResponse::new(401, Vec::new())),
            // (A stream is never the first request, which alone may settle it.)
            Next::Settle(_) | Next::Wait => return Err(TransportError::Unreachable),
        }
        // (Taken when the answer begins: it may go on for half an hour.)
        let mut taken = |certificate: Option<&[u8]>| {
            if let Some(certificate) = certificate {
                self.known.taken(&asked, certificate);
            }
        };
        let (answer, certificate) = self.stream_once(request, None, poll, total, stop, &mut taken, on_data)?;
        if answer.status() != 401 {
            return Ok(answer);
        }
        let basic = self.sign_in.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).scheme != Some(Scheme::Ntlm);
        let Some(trial) = self.one_more(&asked, certificate.as_deref(), basic)? else { return Ok(answer) };
        let connection = Connection::open(request.url(), &self.trusted).map_err(|error| self.judged_for(error, request))?;
        if !trial.same_server(self.certificate_of(&connection, request.url()).as_deref()) {
            trial.refused();
            return Ok(answer);
        }
        let mut trial = Some(trial);
        let mut taken = |certificate: Option<&[u8]>| {
            if let Some(trial) = trial.take() {
                trial.taken(certificate);
            }
        };
        let (again, _) = self.stream_once(request, Some(connection), poll, total, stop, &mut taken, on_data)?;
        if let Some(trial) = trial.filter(|_| again.status() == 401 && self.auth_problem().is_none()) {
            trial.refused();
        }
        Ok(again)
    }

    /// [`Transport::stream`], once: on `held`, a new connection not signed in yet, or one of its own.
    /// `taken` is told once that the server took the sign-in, as soon as the head of a `200` has come, with
    /// the certificate of the connection, which comes back beside the answer too.
    #[allow(clippy::too_many_arguments)]
    fn stream_once(
        &self,
        request: &HttpRequest,
        held: Option<Connection>,
        poll: Duration,
        total: Duration,
        stop: &dyn Fn() -> bool,
        taken: &mut dyn FnMut(Option<&[u8]>),
        on_data: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<(HttpResponse, Option<Vec<u8>>), TransportError> {
        let scheme = self.sign_in.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).scheme;
        let (mut connection, third) = match scheme {
            Some(Scheme::Basic) => match held {
                Some(connection) => (connection, None),
                None => (Connection::open(request.url(), &self.trusted).map_err(|e| self.judged_for(e, request))?, None),
            },
            Some(Scheme::Ntlm) => {
                let Some(credentials) = &self.ntlm else { return Err(TransportError::Other) };
                match self.ntlm_open(credentials, request, held, true)? {
                    Ok((connection, secret)) => (connection, Some(secret)),
                    Err(answer) => return Ok((answer, None)),
                }
            }
            None => return Err(TransportError::Other),
        };
        let certificate = self.certificate_of(&connection, request.url());
        let authorization = third.as_ref().map(Secret::expose).or_else(|| request.field("authorization"));
        let fields = Self::fields(request, authorization);
        let ask = mailcraft_net::https::Request {
            method: request.method().as_str(),
            url: request.url(),
            fields: &fields,
            body: request.body(),
            max_response: request.max_response_bytes(),
            trusted: &self.trusted,
        };
        // (Not with its first bytes: they may be long in coming, or never come.)
        let mut head = |status: u16| {
            if status == 200 {
                taken(certificate.as_deref());
            }
        };
        let answer = connection.send_streaming(&ask, poll, total, stop, &mut head, on_data).map(Self::response).map_err(|error| {
            // A wait that `stop` ended, or that ran out its time, is the caller's own doing: no word of the server's,
            // and nothing to warn of.
            if mailcraft_net::https::is_too_slow(&error) { TransportError::Other } else { self.judged_for(error, request) }
        })?;
        Ok((answer, certificate))
    }

    /// A request on the held connection, opened and signed in when there is none. A connection that
    /// has closed is opened again, for a request that may be made again; one whose request may have
    /// gone out and is not to be repeated is [`TransportError::Lost`]. A request the server turns
    /// down with 401 on a connection signed in earlier (a server that keeps a sign-in for one
    /// request only, #1085) is signed in again on a new connection and sent once more.
    fn over_ntlm(&self, state: &mut SignIn, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let Some(credentials) = &self.ntlm else {
            self.note(AuthProblem::NtlmFailed);
            return Ok(HttpResponse::new(401, Vec::new()));
        };
        for attempt in 0..2 {
            // (One that signs in again has no place meanwhile.)
            self.leave_place();
            let open = state.connection.as_ref().is_some_and(Connection::is_open);
            // (The first request's connection, if it is still open, signs in here: no new handshake.)
            let probe = state.unsigned && open;
            let fresh = probe || !open;
            let mut third: Option<Secret> = None;
            if fresh {
                (state.unsigned, state.certificate) = (false, None);
                let held = state.connection.take().filter(|_| probe);
                match self.ntlm_open(credentials, request, held, state.no_other)? {
                    Ok((connection, secret)) => {
                        third = Some(secret);
                        state.certificate = self.certificate_of(&connection, request.url());
                        state.connection = Some(connection);
                        // (Called off while it signed in: the message isn't asked for, whether or
                        // not the connection could still carry the request.)
                        if request.carries_whole_message() && self.stopped() {
                            return Err(TransportError::Aborted);
                        }
                    }
                    // That answer is the run's.
                    Err(answer) => return Ok(answer),
                }
            }
            let Some(connection) = state.connection.as_mut() else { return Err(TransportError::Other) };
            let fields = Self::fields(request, third.as_ref().map(Secret::expose));
            let ask = mailcraft_net::https::Request {
                method: request.method().as_str(),
                url: request.url(),
                fields: &fields,
                body: request.body(),
                max_response: request.max_response_bytes(),
                trusted: &self.trusted,
            };
            let answer = self.on_connection(connection, &ask, request, &mut |status| {
                head_came(third.is_some() && status == 200, &mut state.taken, &mut state.trial, state.certificate.as_deref());
            });
            match answer {
                // A server that keeps no sign-in past one request (IIS `Persistent-Auth: false`)
                // answers a request sent on a signed-in connection without credentials with 401:
                // the server did nothing with it, so sign in again on a new connection and send
                // the request with the third leg, once. A 401 to the third leg itself is a refused
                // sign-in, and goes back to the run as it always has.
                Ok(answer) if answer.status == 401 && third.is_none() && attempt == 0 => {
                    state.connection = None;
                }
                Ok(answer) => return Ok(Self::response(answer)),
                Err(error) if mailcraft_net::https::is_closed(&error) => {
                    state.connection = None;
                    if !request.is_repeatable() {
                        // (It may have gone out before the connection closed.)
                        return Err(TransportError::Lost);
                    }
                    if fresh || attempt > 0 {
                        return Err(TransportError::Unreachable);
                    }
                    // A connection the server closed while it was idle: a new one, signed in again.
                }
                Err(error) => {
                    state.connection = None;
                    return Err(self.judged_for(error, request));
                }
            }
        }
        Err(TransportError::Unreachable)
    }

    /// What a failed exchange is to the run, for `request`: a request that is never repeated and may
    /// have gone out is lost, not a failure to connect. Whatever went wrong with a whole message, a
    /// run called off meanwhile was called off, not failed by its server.
    fn judged_for(&self, error: NetError, request: &HttpRequest) -> TransportError {
        if request.carries_whole_message() && self.stopped() {
            return TransportError::Aborted;
        }
        // (Not reached the server, or not past the handshake: nothing of the request went out.)
        let after_write = !request.is_repeatable()
            && !matches!(error, NetError::Connect { .. } | NetError::Certificate(_) | NetError::Tls { .. } | NetError::Config(_));
        let judged = self.judged(error);
        if after_write { TransportError::Lost } else { judged }
    }

    /// What a failed exchange is to the run. A certificate that is not accepted is kept apart (never
    /// a plain TLS error to the run's machine: it ends the run at once and asks); the rest is
    /// told by its kind.
    fn judged(&self, error: NetError) -> TransportError {
        match error {
            NetError::Certificate(problem) => {
                *self.stopped_at.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(*problem);
                TransportError::Tls
            }
            // (The reason is kept: it may be a server with no suite in common, which is worth
            // saying in its own words, #977.)
            NetError::Tls { reason, .. } => {
                *self.tls_stopped.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(reason.to_string());
                TransportError::Tls
            }
            NetError::Connect { .. } => TransportError::Unreachable,
            // (One answer past the limit is that message's own fault, not the server being out of reach.)
            too_long if mailcraft_net::https::is_too_long(&too_long) => TransportError::BodyTooLarge,
            slow if mailcraft_net::https::is_too_slow(&slow) => TransportError::TimedOut,
            // (The owner's doing, or a message no longer waited for: no failure of the server's.)
            stopped if mailcraft_net::https::is_stopped(&stopped) => TransportError::Aborted,
            other => {
                log::warn!("ews transport: a failure of no known kind: {other}");
                TransportError::Other
            }
        }
    }
}

impl HttpExchange for Transport {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        // (The call blocks, on the run's own thread.)
        self.count_request();
        // (The message before this one is decoded by now: its place is another's while this one
        // connects.)
        self.leave_place();
        let answer = self.send(request);
        if answer.is_err() {
            self.leave_place();
        }
        ready(answer)
    }
}

/// The transport's own reason for a secure connection that failed, in the place of the words of a
/// line that only says it did, so that a server whose suites are all ones MailCraft doesn't use is
/// told as that (#977). Without such a line nothing is said: the request that failed was one the
/// run can do without, and it went on.
fn say_why(errors: &mut [String], tls: Option<&str>) {
    let Some(tls) = tls else { return };
    for line in errors {
        if let Some(before) = line.strip_suffix(NO_SECURE_LINE) {
            *line = format!("{before}{tls}");
        }
    }
}

/// The last piece of a run, with the certificate question in it when a certificate stopped the run:
/// the fingerprint of one the owner may be asked about, else the words that it can't be trusted. The
/// line the run wrote for the secure connection that failed is replaced, not added to.
pub(crate) fn settled(mut piece: EwsMailResult, problem: Option<&CertificateProblem>, tls: Option<&str>, auth: Option<AuthProblem>) -> EwsMailResult {
    // A sign-in that could not be had is told in words, and is no password to ask for again.
    if let Some(auth) = auth.filter(|_| !piece.partial) {
        piece.auth_refused = false;
        piece.whole = false;
        if !piece.errors.iter().any(|line| line == auth.words()) {
            piece.errors.insert(0, auth.words().to_owned());
            piece.errors.truncate(mailcraft_model::sync::MAX_EWS_ERRORS);
        }
        return piece;
    }
    let Some(problem) = problem.filter(|_| !piece.partial) else {
        if !piece.partial {
            say_why(&mut piece.errors, tls);
        }
        return piece;
    };
    piece.errors.retain(|line| line != NO_SECURE_LINE);
    piece.whole = false;
    if problem.can_be_trusted() {
        piece.untrusted = problem.info().fingerprint.clone();
    } else {
        piece.errors.insert(0, format!("{problem}"));
        piece.errors.truncate(mailcraft_model::sync::MAX_EWS_ERRORS);
    }
    piece
}

/// The same for a batch fetched: no question can be asked from there, so it is told in words.
pub(crate) fn settled_fetch(
    mut result: GraphFetchResult,
    problem: Option<&CertificateProblem>,
    tls: Option<&str>,
    auth: Option<AuthProblem>,
) -> GraphFetchResult {
    if let Some(auth) = auth {
        result.auth_refused = false;
        result.errors.insert(0, format!("Couldn't download the messages from the server: {}", auth.words()));
        return result;
    }
    if let Some(problem) = problem {
        result.errors.retain(|line| !line.ends_with(NO_SECURE_LINE));
        result.errors.insert(0, format!("Couldn't download the messages from the server: {problem}"));
    } else {
        say_why(&mut result.errors, tls);
    }
    result
}

/// The same for a read of the calendar alone (#1274): the certificate question as a run's last
/// piece has it, and a sign-in that could not be had in words.
pub(crate) fn settled_directory(
    mut result: EwsDirectoryResult,
    problem: Option<&CertificateProblem>,
    tls: Option<&str>,
    auth: Option<AuthProblem>,
) -> EwsDirectoryResult {
    if let Some(auth) = auth {
        result.auth_refused = false;
        if !result.errors.iter().any(|line| line == auth.words()) {
            result.errors.insert(0, auth.words().to_owned());
            // (The run's own lines are cut to what is taken in already: one more would have the
            // whole result refused, #2416.)
            result.errors.truncate(mailcraft_model::sync::MAX_EWS_ERRORS);
        }
        return result;
    }
    let Some(problem) = problem else {
        say_why(&mut result.errors, tls);
        return result;
    };
    result.errors.retain(|line| line != NO_SECURE_LINE);
    if problem.can_be_trusted() {
        result.untrusted = problem.info().fingerprint.clone();
    } else {
        result.errors.insert(0, format!("{problem}"));
        result.errors.truncate(mailcraft_model::sync::MAX_EWS_ERRORS);
    }
    result
}

/// The Basic credential of `username` (the address when it is empty) and `password`, as a client for
/// `url`. Why not: words that name neither.
pub(crate) fn client(url: &str, username: &str, email: &str, password: &str) -> Result<Client, &'static str> {
    // A mailbox file is hostile too: an account that names a Microsoft host is never signed in to
    // here, whatever the file says (its mailbox is a Microsoft account).
    if crate::ews_setup::on_microsoft(url) {
        return Err("This server is Microsoft's: add the mailbox as a Microsoft account instead");
    }
    let name = if username.trim().is_empty() { email.trim() } else { username.trim() };
    let secret = Secret::basic(name, password).map_err(|_| "The user name or the password can't be used to sign in")?;
    Client::new(url, secret).map_err(|_| "The server's address can't be used")
}

/// The NTLM key for the same user name and password, when they can be sent that way.
pub(crate) fn ntlm_key(username: &str, email: &str, password: &str) -> Option<NtlmCredentials> {
    let name = if username.trim().is_empty() { email.trim() } else { username.trim() };
    NtlmCredentials::new(name, password).ok()
}

/// Sleeps `ms` milliseconds in small steps; false when the run was called off meanwhile.
fn wait(cancel: &AtomicBool, ms: u32) -> bool {
    let mut left = u64::from(ms);
    while left > 0 {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let step = left.min(100);
        std::thread::sleep(Duration::from_millis(step));
        left = left.saturating_sub(step);
    }
    !cancel.load(Ordering::Relaxed)
}

/// Runs an Exchange run on a thread of its own, handing the pieces to the window as they come.
pub(crate) fn run_mail(job: EwsJob, wake: &egui::Context) -> Receiver<EwsMailResult> {
    // Through a channel short enough that a busy window holds the run back instead of piling pieces up.
    let (tx, rx) = sync_channel(8);
    let wake = wake.clone();
    let spawned = std::thread::Builder::new().name("exchange send/receive".into()).spawn(move || {
        let EwsJob { mut request, secret, cancel, on_screen } = job;
        // What is to go Digitally signed is signed first; what can't be is held (#30). Stopped
        // meanwhile, no more is signed: what is left waits in the Outbox for the next run.
        let held = crate::signing::sign_sends(&mut request.sends, &|| cancel.load(Ordering::Relaxed));
        if let Some(piece) = crate::signing::held_piece(request.account, request.email.clone(), held)
            && tx.send(piece).is_err()
        {
            return;
        }
        let follow = || mailcraft_ui_egui::ews_mail::on_screen_now(&on_screen);
        run_mail_following(&request, &secret, &cancel, &follow, &mut |piece| {
            // Nobody is listening any more (the window closed): stop.
            if tx.send(piece).is_err() {
                cancel.store(true, Ordering::Relaxed);
            }
            wake.request_repaint();
        });
    });
    // A dropped sender reads as "stopped unexpectedly" in the app.
    if let Err(e) = spawned {
        log::error!("couldn't start Send/Receive for an Exchange server account: {e}");
    }
    rx
}

/// What the time since the piece before went on, by what `piece` brings, as Send/Receive Progress
/// names its step: a folder's mail is new mail, the folder list is the folders, what was told to the
/// server is sending when mail went and the folders' part otherwise. A piece that brings none of
/// these (the last) ends the phase before it, `before`. The Inbox pass is the Inbox's, all of it.
fn phase_of(inbox_pass: bool, piece: &EwsMailResult, before: SyncPhase) -> SyncPhase {
    if inbox_pass {
        SyncPhase::Inbox
    } else if !piece.pages.is_empty() || piece.progress.is_some() {
        SyncPhase::NewMail
    } else if piece.folders.is_some() {
        SyncPhase::Folders
    } else if piece.directory.is_some() {
        SyncPhase::CalendarAndContacts
    } else if !piece.sent.is_empty() {
        SyncPhase::Sending
    } else if !(piece.changes.is_empty() && piece.messages.is_empty() && piece.drafts.is_empty() && piece.placed.is_empty()) {
        SyncPhase::Folders
    } else {
        before
    }
}

/// The time and requests since the last piece was handed on, for the run's timings.
struct Lap {
    from: Instant,
    requests: u32,
    phase: SyncPhase,
}

impl Lap {
    fn start(requests: u32) -> Lap {
        Lap { from: Instant::now(), requests, phase: SyncPhase::Folders }
    }

    /// What has gone since the last lap, as `phase`'s time, with `requests` asked in all so far; the
    /// next lap begins now.
    fn take(&mut self, phase: SyncPhase, requests: u32) -> Timings {
        let mut timings = Timings::default();
        timings.add_time(phase, self.from.elapsed(), requests.saturating_sub(self.requests));
        *self = Lap { from: Instant::now(), requests, phase };
        timings
    }
}

/// [`run_mail`] on this thread: every piece through `emit`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn run_mail_with(request: &EwsMailRequest, password: &str, cancel: &AtomicBool, emit: &mut dyn FnMut(EwsMailResult)) {
    run_mail_following(request, password, cancel, &|| None, emit);
}

/// [`run_mail_with`], with `on_screen` saying which folder is on screen now (its server id), read
/// next in a run of every folder ([`mailcraft_ews::sync_mail_following`]).
pub(crate) fn run_mail_following(
    request: &EwsMailRequest,
    password: &str,
    cancel: &AtomicBool,
    on_screen: &dyn Fn() -> Option<String>,
    emit: &mut dyn FnMut(EwsMailResult),
) {
    let client = match client(&request.url, &request.username, &request.email, password) {
        Ok(client) => client,
        Err(why) => return emit(mailcraft_ews::failed_run(request, why)),
    };
    let transport = Transport::new(&request.trusted).of_account(request.account).with_ntlm(ntlm_key(&request.username, &request.email, password));
    let mut pause = |ms: u32| wait(cancel, ms);
    let mut lap = Lap::start(transport.requests_asked());
    crate::block_on::block_on(mailcraft_ews::sync_mail_following(&client, &transport, request, cancel, &mut pause, on_screen, &mut |piece| {
        let mut piece = settled(piece, transport.problem().as_ref(), transport.tls_problem().as_deref(), transport.auth_problem());
        piece.timings = lap.take(phase_of(request.inbox_pass, &piece, lap.phase), transport.requests_asked());
        // How it signed in: File › Info says so.
        if let Some(scheme) = transport.scheme_name() {
            scheme.clone_into(&mut piece.signed_in_with);
        }
        if piece.auth_refused {
            transport.told();
        }
        emit(piece);
    }));
}

/// Fetches messages of an Exchange server account whole on a thread of its own, each once there is
/// a place for it among `places`.
pub(crate) fn run_fetch(job: EwsFetchJob, wake: &egui::Context, places: &Places) -> Receiver<GraphFetchResult> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (wake, places) = (wake.clone(), places.clone());
    let spawned = std::thread::Builder::new().name("exchange message download".into()).spawn(move || {
        let EwsFetchJob { request, secret, cancel } = job;
        let _ = tx.send(run_fetch_with(&request, &secret, &cancel, &places));
        wake.request_repaint();
    });
    if let Err(e) = spawned {
        log::error!("couldn't start a download for an Exchange server account: {e}");
    }
    rx
}

/// [`run_fetch`] on this thread.
pub(crate) fn run_fetch_with(request: &EwsFetchRequest, password: &str, cancel: &Arc<AtomicBool>, places: &Places) -> GraphFetchResult {
    let client = match client(&request.url, &request.username, &request.email, password) {
        Ok(client) => client,
        Err(why) => {
            return GraphFetchResult { account: request.account, email: request.email.clone(), errors: vec![why.to_owned()], ..Default::default() };
        }
    };
    let transport = Transport::new(&request.trusted)
        .of_account(request.account)
        .with_ntlm(ntlm_key(&request.username, &request.email, password))
        .with_stop(cancel)
        .with_places(places);
    // (A busy server is waited out without a place.)
    let mut pause = |ms: u32| {
        transport.leave_place();
        wait(cancel, ms)
    };
    let result = crate::block_on::block_on(mailcraft_ews::fetch_messages(&client, &transport, request, cancel, &mut pause));
    // (No [`Transport::told`] for a sign-in refused here. The window lets the password go and says
    // that a sign-in is needed (#3094), but several downloads may be under way with it: taken as
    // told, each would send the refused password again. The same password typed again is so turned
    // down once more by the account's next run, unsent, and sent after that.)
    settled_fetch(result, transport.problem().as_ref(), transport.tls_problem().as_deref(), transport.auth_problem())
}

/// Looks names up in the address list of an Exchange server account on a thread of its own
/// (#1262): `ResolveNames` for each name of the job, which reads and changes nothing.
pub(crate) fn run_resolve(job: EwsResolveJob, wake: &egui::Context) -> Receiver<EwsResolveResult> {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = wake.clone();
    let spawned = std::thread::Builder::new().name("exchange address list".into()).spawn(move || {
        let EwsResolveJob { request, secret, cancel } = job;
        let _ = tx.send(run_resolve_with(&request, &secret, &cancel));
        wake.request_repaint();
    });
    if let Err(e) = spawned {
        log::error!("couldn't start a look-up in an Exchange server account's address list: {e}");
    }
    rx
}

/// Reads the calendar of an Exchange server account for the days the owner went to (#1274), on a
/// thread of its own.
pub(crate) fn run_calendar(job: EwsCalendarJob, wake: &egui::Context) -> Receiver<EwsDirectoryResult> {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = wake.clone();
    let spawned = std::thread::Builder::new().name("exchange calendar".into()).spawn(move || {
        let EwsCalendarJob { request, secret, cancel } = job;
        let _ = tx.send(run_calendar_with(&request, &secret, &cancel));
        wake.request_repaint();
    });
    if let Err(e) = spawned {
        log::error!("couldn't start reading the calendar of an Exchange server account: {e}");
    }
    rx
}

/// Reads (and first changes, as the job says) an Exchange server account's automatic replies
/// (#2110) on a thread of its own: `mailcraft_ews::oof::automatic_replies`, at the account's own
/// server, with the same sign-in, certificate and caps as every other request of the account.
pub(crate) fn run_auto_replies(job: EwsAutoRepliesJob, wake: &egui::Context) -> Receiver<AutoRepliesResult> {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = wake.clone();
    let spawned = std::thread::Builder::new().name("exchange automatic replies".into()).spawn(move || {
        let EwsAutoRepliesJob { request, secret, cancel } = job;
        let _ = tx.send(run_auto_replies_with(&request, &secret, &cancel));
        wake.request_repaint();
    });
    if let Err(e) = spawned {
        log::error!("couldn't start reading an Exchange server account's automatic replies: {e}");
    }
    rx
}

/// [`run_auto_replies`] on this thread.
pub(crate) fn run_auto_replies_with(request: &EwsAutoRepliesRequest, password: &str, cancel: &Arc<AtomicBool>) -> AutoRepliesResult {
    let mut out = AutoRepliesResult { account: request.account, ..Default::default() };
    let line = if request.change.is_some() { REPLIES_CHANGE } else { REPLIES_READ };
    let client = match client(&request.url, &request.username, &request.email, password) {
        Ok(client) => client,
        Err(why) => {
            out.error = format!("{line}: {why}");
            return out;
        }
    };
    let transport = Transport::new(&request.trusted).of_account(request.account).with_ntlm(ntlm_key(&request.username, &request.email, password));
    let run = crate::block_on::block_on(mailcraft_ews::automatic_replies(
        &client,
        &transport,
        &request.email,
        request.change.as_ref(),
        cancel,
        &mut |ms| wait(cancel, ms.min(MOST_RESOLVE_WAIT_MS)),
    ));
    let out = auto_replies_result(out, request.change.is_some(), run, transport.problem().as_ref(), transport.auth_problem());
    if out.auth_refused {
        transport.told();
    }
    out
}

/// How a job of the automatic replies that failed begins its line: a change that never went, or
/// a read (one after a change that went counts as a read).
const REPLIES_READ: &str = "Couldn't read the automatic replies";
const REPLIES_CHANGE: &str = "Couldn't change the automatic replies";

/// What a job of `mailcraft_ews::automatic_replies` came to, for the window. A change the server
/// took is said as taken even when the read after it failed: that failure is a read's, as the
/// Microsoft host says it (#2255 review), never "couldn't change". A change refused before it
/// went says why.
pub(crate) fn auto_replies_result(
    mut out: AutoRepliesResult,
    changing: bool,
    run: mailcraft_ews::OofRun,
    problem: Option<&CertificateProblem>,
    auth: Option<AuthProblem>,
) -> AutoRepliesResult {
    let line = if changing && !run.changed { REPLIES_CHANGE } else { REPLIES_READ };
    out.setting = run.setting;
    out.changed = run.changed;
    out.write_denied = run.denied;
    if let Some(error) = run.error.filter(|_| !run.denied) {
        out.auth_refused = matches!(error, mailcraft_ews::Error::Unauthorized) && auth.is_none();
        let said = match error {
            mailcraft_ews::Error::TooLarge if run.refused => "a reply is too long for the server".to_string(),
            _ if run.refused => "the change can't be sent as it is".to_string(),
            error => server_words(&error, problem, auth),
        };
        out.error = format!("{line}: {said}");
    }
    out
}

/// How long a busy server is waited for before a name is asked again, at most.
const MOST_RESOLVE_WAIT_MS: u32 = 10_000;

/// [`run_resolve`] on this thread. A name the server can't answer ends the look-up there, with
/// what was found before it and the reason in words that name neither the server nor anybody.
pub(crate) fn run_resolve_with(request: &EwsResolveRequest, password: &str, cancel: &Arc<AtomicBool>) -> EwsResolveResult {
    let mut out = EwsResolveResult { account: request.account, ..Default::default() };
    if request.address_list {
        return run_address_list(request, password, cancel, out);
    }
    let client = match client(&request.url, &request.username, &request.email, password) {
        Ok(client) => client,
        Err(why) => {
            out.error = Some(why.to_owned());
            return out;
        }
    };
    let transport = Transport::new(&request.trusted).of_account(request.account).with_ntlm(ntlm_key(&request.username, &request.email, password));
    for text in request.texts.iter().take(MAX_RESOLVE_TEXTS) {
        let Some(lookup) = ResolveNames::new(text) else { continue };
        let mut tries = 0u8;
        let answer = loop {
            if cancel.load(Ordering::Relaxed) {
                return out;
            }
            tries = tries.saturating_add(1);
            match crate::block_on::block_on(client.resolve_names(&transport, &lookup)) {
                Err(mailcraft_ews::Error::Busy { back_off_ms }) if tries < 2 => {
                    if !wait(cancel, back_off_ms.min(MOST_RESOLVE_WAIT_MS)) {
                        return out;
                    }
                }
                answer => break answer,
            }
        };
        match answer {
            Ok(resolved) => out.found.push(EwsResolved {
                text: text.clone(),
                people: resolved.candidates.into_iter().filter_map(|c| directory_person(c).checked()).take(MAX_RESOLVE_PEOPLE).collect(),
                more: resolved.more,
            }),
            Err(error) => {
                out.auth_refused = matches!(error, mailcraft_ews::Error::Unauthorized) && transport.auth_problem().is_none();
                out.error = Some(resolve_words(&error, transport.problem().as_ref(), transport.auth_problem()));
                if out.auth_refused {
                    transport.told();
                }
                return out;
            }
        }
    }
    out
}

/// The whole address list of the account (#1393): its Offline Address Book, from its own server
/// (`mailcraft_ews::oab::fetch`: Autodiscover there, `oab.xml`, the full file), with the same
/// sign-in, certificate and caps as every other request of the account. Reads and changes nothing.
fn run_address_list(request: &EwsResolveRequest, password: &str, cancel: &Arc<AtomicBool>, mut out: EwsResolveResult) -> EwsResolveResult {
    const LINE: &str = "Couldn't download the organisation's address book";
    if cancel.load(Ordering::Relaxed) {
        return out;
    }
    let secret = match client(&request.url, &request.username, &request.email, password) {
        Ok(_) => {
            let name = if request.username.trim().is_empty() { request.email.trim() } else { request.username.trim() };
            match Secret::basic(name, password) {
                Ok(secret) => secret,
                Err(_) => {
                    out.error = Some(format!("{LINE}: the user name or the password can't be used to sign in"));
                    return out;
                }
            }
        }
        Err(why) => {
            out.error = Some(format!("{LINE}: {why}"));
            return out;
        }
    };
    let transport = Transport::new(&request.trusted).of_account(request.account).with_ntlm(ntlm_key(&request.username, &request.email, password));
    // Whether the account's own entry may still be looked up by its address, for its
    // organisation: when the address book was read without one (now, or the generation held,
    // which the server publishes still), or the server's own answer says it can't be had. Not
    // when the list held has it, nor after a failure to reach the server.
    let mut look_up_own = false;
    match crate::block_on::block_on(mailcraft_ews::oab::fetch(&transport, &request.url, &request.email, &secret, cancel, request.address_list_held)) {
        Ok(Some(list)) => {
            out.own_addresses.clone_from(&list.own_addresses);
            look_up_own = list.own_addresses.is_none();
            out.address_list = Some(list);
        }
        // The server publishes the generation held: nothing was downloaded.
        Ok(None) => {
            out.address_list_unchanged = true;
            look_up_own = request.own_not_held;
        }
        Err(OabError::Ews(error)) => {
            out.auth_refused = matches!(error, mailcraft_ews::Error::Unauthorized) && transport.auth_problem().is_none();
            let said = resolve_words(&error, transport.problem().as_ref(), transport.auth_problem());
            let why = said.split_once(": ").map_or(said.as_str(), |(_, why)| why);
            out.error = Some(format!("{LINE}: {why}"));
            // (Nobody is asked for the password after a download nobody asked for: the account's
            // next run still has to hear of it.)
            if out.auth_refused && !request.quiet {
                transport.told();
            }
        }
        // (The server's own answer: asked again a day later, not a minute later.)
        Err(OabError::NotPublished) => {
            out.error = Some(format!("{LINE}: the server publishes none for this account"));
            out.address_list_lasting = true;
            look_up_own = true;
        }
        // (The password was taken a request earlier: it is kept.)
        Err(OabError::Refused) => {
            let why = transport.auth_problem().map_or("the server doesn't let this account read it", AuthProblem::words);
            out.error = Some(format!("{LINE}: {why}"));
            out.address_list_lasting = true;
        }
        Err(OabError::TooLarge) => {
            out.error = Some(format!("{LINE}: it is larger than MailCraft downloads"));
            out.address_list_lasting = true;
            look_up_own = true;
        }
        Err(OabError::File(_)) => {
            out.error = Some(format!("{LINE}: the file the server sent can't be read"));
            out.address_list_lasting = true;
            look_up_own = true;
        }
        // Nobody waits for it: the mailbox was closed or replaced meanwhile.
        Err(OabError::Cancelled) => {}
    }
    if look_up_own && !cancel.load(Ordering::Relaxed) {
        match own_addresses_looked_up(request, password, &transport) {
            // (Fewer than the address list's entry gives: it never replaces what that said.)
            Ok(said) => {
                out.own_looked_up = said.is_some();
                out.own_addresses = said;
            }
            // Said, so that Read from server tells it; what the server said before is kept. (A
            // failure of the address book itself is said first.)
            Err(why) => {
                out.error.get_or_insert(why);
            }
        }
    }
    out
}

/// What the account's own entry in the organisation's address list says its mailbox takes mail
/// at besides its address, looked up by that address (`ResolveNames`, to the account's own server
/// alone): the addresses of the mailbox found with it, of which the schema gives three at most,
/// cleaned ([`mailcraft_model::organisation::clean_server_addresses`]). `None` when it finds no
/// mailbox with that address; why, in words for the owner, when the look-up fails.
fn own_addresses_looked_up(request: &EwsResolveRequest, password: &str, transport: &Transport) -> Result<Option<Vec<String>>, String> {
    const LINE: &str = "Couldn't ask the server which addresses your mailbox takes mail at";
    let email = request.email.trim();
    // (An address that can't be looked up has no entry to find.)
    let Some(lookup) = ResolveNames::new(email) else { return Ok(None) };
    let client = client(&request.url, &request.username, &request.email, password).map_err(|why| format!("{LINE}: {why}"))?;
    let found = crate::block_on::block_on(client.resolve_names(transport, &lookup))
        .map_err(|error| format!("{LINE}: {}", server_words(&error, transport.problem().as_ref(), transport.auth_problem())))?;
    let Some(own) = found
        .candidates
        .into_iter()
        .filter(|c| c.kind == RecipientKind::Mailbox)
        .find(|c| c.email.trim().eq_ignore_ascii_case(email) || c.addresses.iter().any(|a| a.trim().eq_ignore_ascii_case(email)))
    else {
        return Ok(None);
    };
    let said = std::iter::once(own.email.as_str()).chain(own.addresses.iter().map(String::as_str));
    Ok(Some(mailcraft_model::organisation::clean_server_addresses(email, said)))
}

/// The person a candidate of the address list is to the window.
fn directory_person(c: Candidate) -> DirectoryPerson {
    let kind = match c.kind {
        RecipientKind::Mailbox => DirectoryKind::Mailbox,
        RecipientKind::List => DirectoryKind::List,
        RecipientKind::Contact => DirectoryKind::Contact,
        RecipientKind::Group => DirectoryKind::Group,
        RecipientKind::PublicFolder => DirectoryKind::PublicFolder,
        _ => DirectoryKind::Other,
    };
    DirectoryPerson {
        name: c.name,
        email: c.email,
        kind,
        company: c.company,
        department: c.department,
        title: c.title,
        phone: c.phone,
        mobile: c.mobile,
        office: c.office,
        // (A look-up by name brings no certificates: the Offline Address Book does.)
        certificates: Vec::new(),
    }
}

/// Why a look-up stopped, in words for the owner.
fn resolve_words(error: &mailcraft_ews::Error, problem: Option<&CertificateProblem>, auth: Option<AuthProblem>) -> String {
    const LINE: &str = "Couldn't look the names up in the organisation's address list";
    format!("{LINE}: {}", server_words(error, problem, auth))
}

/// Why a request of an Exchange server account failed, in words that name neither the server nor
/// anybody.
fn server_words(error: &mailcraft_ews::Error, problem: Option<&CertificateProblem>, auth: Option<AuthProblem>) -> String {
    use mailcraft_ews::Error;
    if let Some(auth) = auth {
        return auth.words().to_string();
    }
    if let Some(problem) = problem {
        return problem.to_string();
    }
    let why = match error {
        Error::Unauthorized => "the server turned the password down",
        Error::Busy { .. } => "the server is busy; try again in a moment",
        Error::Blocked(_) | Error::Forbidden => "the server doesn't allow it",
        Error::Transport(TransportError::Unreachable) => "the server can't be reached",
        Error::Transport(_) => "the connection to the server failed",
        Error::Server(_) => "the server refused",
        _ => "the server's answer can't be read",
    };
    why.to_string()
}

/// [`run_calendar`] on this thread.
pub(crate) fn run_calendar_with(request: &EwsDirectoryRequest, password: &str, cancel: &AtomicBool) -> EwsDirectoryResult {
    let client = match client(&request.url, &request.username, &request.email, password) {
        Ok(client) => client,
        Err(why) => {
            return EwsDirectoryResult {
                account: request.account,
                email: request.email.clone(),
                url: request.url.clone(),
                username: request.username.clone(),
                errors: vec![why.to_owned()],
                ..Default::default()
            };
        }
    };
    let transport = Transport::new(&request.trusted).of_account(request.account).with_ntlm(ntlm_key(&request.username, &request.email, password));
    let mut pause = |ms: u32| wait(cancel, ms);
    let result = crate::block_on::block_on(mailcraft_ews::sync_directory(&client, &transport, request, cancel, &mut pause));
    let mut result = settled_directory(result, transport.problem().as_ref(), transport.tls_problem().as_deref(), transport.auth_problem());
    if let Some(scheme) = transport.scheme_name() {
        scheme.clone_into(&mut result.signed_in_with);
    }
    if result.auth_refused {
        transport.told();
    }
    result
}

#[cfg(test)]
#[path = "ews_runner_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ews_stray_refusal_tests.rs"]
mod stray_refusal_tests;

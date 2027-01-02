// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fake IMAP, SMTP and HTTP servers for the tests: plain TCP on a loopback port, speaking just
//! enough of each protocol, with state the tests set up and look at.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex, MutexGuard};
use std::time::Duration;

/// Stops a fake server's listening thread when the fake is dropped, so a test run doesn't keep
/// one thread per fake it ever started (FreeBSD allows a process 1,500).
struct Stop {
    port: u16,
    flag: Arc<AtomicBool>,
}

impl Stop {
    fn new(port: u16) -> (Stop, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        (Stop { port, flag: flag.clone() }, flag)
    }
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.flag.store(true, Ordering::SeqCst);
        // Wake the listener's `accept`, which then sees the flag and returns.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// A port of 127.0.0.1 that refuses every connection for as long as the returned sockets are
/// kept. The port is the near end of a connection the test holds: no socket listens on it, and
/// while it is in use no other program or test is given it. (A port that was free a moment ago
/// can be taken by anybody in between, and then answers.)
pub fn refusing_port() -> (u16, (TcpStream, TcpStream)) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (far, _) = listener.accept().unwrap();
    (near.local_addr().unwrap().port(), (near, far))
}

/// Two sockets that listen on one port of this machine, at 127.0.0.1 and at ::1, for a server that
/// is asked for as `localhost`: on Windows that name is ::1 first, and a port nobody listens on
/// there takes two seconds to say so, at every connection. (Where there is no IPv6, 127.0.0.1 alone.)
pub fn listen_as_localhost() -> (u16, Vec<TcpListener>) {
    for _ in 0..50 {
        let four = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = four.local_addr().unwrap().port();
        match TcpListener::bind(("::1", port)) {
            Ok(six) => return (port, vec![four, six]),
            // Somebody else's port at the other address: another one.
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {}
            Err(_) => return (port, vec![four]),
        }
    }
    panic!("no port is free at both addresses");
}

/// A fake web server (a token endpoint, a name server that answers over HTTP): each request is
/// answered with bytes of the test's choosing, and kept for the test to look at.
pub struct FakeHttp {
    pub port: u16,
    _stop: Stop,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeHttp {
    /// Answer request number `n` (from 0) with whatever `answer` makes of it. The request is the
    /// request line, the headers, an empty line and the body, as they came.
    pub fn start(answer: impl Fn(usize, &str) -> Vec<u8> + Send + 'static) -> FakeHttp {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = requests.clone();
        let (stop, halt) = Stop::new(port);
        std::thread::spawn(move || {
            for (n, mut stream) in listener.incoming().flatten().enumerate() {
                if halt.load(Ordering::SeqCst) {
                    return;
                }
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut request, mut length) = (String::new(), 0usize);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    request.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0u8; length];
                reader.read_exact(&mut body).unwrap();
                request.push_str(&String::from_utf8(body).unwrap());
                let answer = answer(n, &request);
                kept.lock().unwrap().push(request);
                let _ = stream.write_all(&answer);
            }
        });
        FakeHttp { port, _stop: stop, requests }
    }

    /// Answer every request with the same bytes.
    pub fn answering(answer: Vec<u8>) -> FakeHttp {
        FakeHttp::start(move |_, _| answer.clone())
    }

    /// `http://127.0.0.1:{port}{path}`.
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// How many requests have come.
    pub fn asked(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// Request number `n`.
    pub fn request(&self, n: usize) -> String {
        self.requests.lock().unwrap()[n].clone()
    }
}

/// What a [`FakeKeptHttp`] does with a request.
pub enum Kept {
    /// Write these bytes and wait for the next request on the same connection.
    Answer(Vec<u8>),
    /// Write these bytes and close the connection, saying nothing of it.
    AnswerAndClose(Vec<u8>),
    /// Close the connection without a word of an answer.
    Hang,
}

/// A fake web server that keeps its connections open: every connection has a thread of its
/// own and is read request after request. It counts the connections it took.
pub struct FakeKeptHttp {
    pub port: u16,
    _stop: Stop,
    connections: Arc<Mutex<usize>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeKeptHttp {
    /// Answer request number `n` (from 0, over all connections) as `answer` says, given the
    /// number of the connection it came on (from 0) and the request as it came.
    pub fn start(answer: impl Fn(usize, usize, &str) -> Kept + Send + Sync + 'static) -> FakeKeptHttp {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (connections, requests) = (Arc::new(Mutex::new(0usize)), Arc::new(Mutex::new(Vec::new())));
        let (counted, kept) = (connections.clone(), requests.clone());
        let answer = Arc::new(answer);
        let (stop, halt) = Stop::new(port);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                if halt.load(Ordering::SeqCst) {
                    return;
                }
                let connection = {
                    let mut count = counted.lock().unwrap();
                    *count += 1;
                    *count - 1
                };
                let (kept, answer) = (kept.clone(), answer.clone());
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let Some(request) = read_one(&mut reader) else { return };
                        let n = {
                            let mut all = kept.lock().unwrap();
                            all.push(request.clone());
                            all.len() - 1
                        };
                        match answer(n, connection, &request) {
                            Kept::Answer(bytes) => {
                                if stream.write_all(&bytes).is_err() {
                                    return;
                                }
                            }
                            Kept::AnswerAndClose(bytes) => {
                                let _ = stream.write_all(&bytes);
                                return;
                            }
                            Kept::Hang => return,
                        }
                    }
                });
            }
        });
        FakeKeptHttp { port, _stop: stop, connections, requests }
    }

    /// `http://127.0.0.1:{port}{path}`.
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// How many connections it took.
    pub fn connections(&self) -> usize {
        *self.connections.lock().unwrap()
    }

    /// How many requests have come.
    pub fn asked(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// Request number `n`.
    pub fn request(&self, n: usize) -> String {
        self.requests.lock().unwrap()[n].clone()
    }
}

/// One request off a connection: its head, an empty line and its body; `None` once the
/// client has gone.
fn read_one(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let (mut request, mut length) = (String::new(), 0usize);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        request.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    request.push_str(&String::from_utf8(body).unwrap());
    Some(request)
}

/// An HTTP answer with a JSON body and its length, that leaves the connection open.
pub fn kept_answer(status: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

/// An HTTP answer with a JSON body and its length.
pub fn json_answer(status: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        .into_bytes()
}

#[derive(Clone)]
pub struct FakeMessage {
    pub uid: u32,
    /// As the server writes them: `\Seen \Flagged`.
    pub flags: String,
    pub internal_date: String,
    pub body: Vec<u8>,
    /// The size to report instead of the true one.
    pub claimed_size: Option<u64>,
}

impl FakeMessage {
    /// A message of a server's mailbox, as its bytes.
    pub fn new(uid: u32, flags: &str, body: impl Into<Vec<u8>>) -> FakeMessage {
        FakeMessage { uid, flags: flags.into(), internal_date: " 1-Jul-2003 09:52:37 +0000".into(), body: body.into(), claimed_size: None }
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.split_whitespace().any(|f| f.eq_ignore_ascii_case(flag))
    }

    fn set(&mut self, flag: &str, on: bool) {
        let mut flags: Vec<&str> = self.flags.split_whitespace().filter(|f| !f.eq_ignore_ascii_case(flag)).collect();
        if on {
            flags.push(flag);
        }
        self.flags = flags.join(" ");
    }
}

pub struct FakeMailbox {
    pub raw: String,
    pub flags: String,
    pub uid_validity: u32,
    pub messages: Vec<FakeMessage>,
    /// Answer NO when it is opened.
    pub refuse_open: bool,
    /// The UID the next message gets; 0 for one above the highest there is.
    pub next_uid: u32,
}

impl FakeMailbox {
    pub fn new(raw: &str, flags: &str, uid_validity: u32, messages: Vec<FakeMessage>) -> FakeMailbox {
        FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity, messages, refuse_open: false, next_uid: 0 }
    }

    /// A UID no message of the mailbox ever had.
    fn take_uid(&mut self) -> u32 {
        self.remember_uids();
        let uid = self.next_uid;
        self.next_uid = uid + 1;
        uid
    }

    /// Note how far the UIDs have got, before messages leave: a UID is never given twice.
    fn remember_uids(&mut self) {
        self.next_uid = self.next_uid.max(self.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 1);
    }

    /// Take out the messages `gone` picks.
    fn remove(&mut self, gone: impl Fn(&FakeMessage) -> bool) {
        self.remember_uids();
        self.messages.retain(|m| !gone(m));
    }

    pub fn uids(&self) -> Vec<u32> {
        self.messages.iter().map(|m| m.uid).collect()
    }
}

/// A shared fake stream; TLS is supplied by a test closure, not a dependency of this fake.
pub trait MailIo: Read + Write {}
impl<T: Read + Write> MailIo for T {}
type StartTls = Arc<dyn Fn(Box<dyn MailIo>) -> Box<dyn MailIo> + Send + Sync>;
/// What another program does on the server while a client's session goes on.
type Meanwhile = Box<dyn FnOnce(&mut ImapWorld) + Send>;

#[derive(Default)]
pub struct ImapWorld {
    pub user: String,
    pub password: String,
    /// Scripted password-authentication verdicts; DROP closes the connection. `EARLY <verdict>`
    /// answers AUTHENTICATE PLAIN before any `+`, as a server without the command does.
    pub password_replies: Vec<String>,
    /// How many LOGINs `password` is taken for; after that it is refused, as if changed on the server.
    pub password_good_for: Option<usize>,
    /// Release later greetings explicitly, so cancellation tests need no timing assumption.
    pub greeting_barrier_after_first: Option<Arc<Barrier>>,
    /// PLAIN availability and LOGINDISABLED for the connection after a scripted password reply.
    pub password_methods_after_reply: Option<(bool, bool)>,
    /// The access token that signs `user` in (XOAUTH2); empty for a server that takes none.
    pub token: String,
    /// With `token`: take it with OAUTHBEARER (RFC 7628) too.
    pub oauthbearer: bool,
    /// With `oauthbearer`: refuse a token that isn't `token` saying it doesn't cover mail
    /// (`insufficient_scope`, RFC 7628 §3.2.2) rather than that it is no good.
    pub scope_missing: bool,
    /// With `token`: don't take it with XOAUTH2.
    pub no_xoauth2: bool,
    /// Say the token may come with the command (SASL-IR).
    pub sasl_ir: bool,
    /// Offer the password-based PLAIN mechanism.
    pub plain: bool,
    /// Say a password isn't taken on this connection (`LOGINDISABLED`, RFC 3501 §6.2.3).
    pub login_disabled: bool,
    /// A real TLS server for STARTTLS tests; none keeps the existing broken-handshake peer.
    pub starttls_upgrade: Option<StartTls>,
    pub mailboxes: Vec<FakeMailbox>,
    /// Say STARTTLS is on offer (it isn't: what follows the go-ahead is no handshake).
    pub offer_starttls: bool,
    /// How many STARTTLS commands are agreed to; after that each is answered NO.
    pub starttls_good_for: Option<usize>,
    /// Know UID MOVE (RFC 6851), and say so.
    pub can_move: bool,
    /// Keep the original in the source mailbox after a MOVE, as some servers do.
    pub move_keeps_source: bool,
    /// Refuse the next UID FETCH after a MOVE, once: the server won't say which messages stayed.
    pub refuse_fetch_after_move: bool,
    /// Refuse the next STATUS after a MOVE, once: the check after it can't be made either.
    pub refuse_status_after_move: bool,
    /// The one-shot refusals above, armed by a MOVE.
    pub fetch_after_move_pending: bool,
    pub status_after_move_pending: bool,
    /// Know UID EXPUNGE and tell where copied and appended messages went (RFC 4315), and say so.
    pub uidplus: bool,
    /// What separates the levels of a mailbox name; `/` when not set.
    pub delimiter: Option<char>,
    /// Give the special-use flags (RFC 6154: `\Sent`, `\Trash`, `\Junk`…) only to a LIST that
    /// asks for them (`RETURN (SPECIAL-USE)`), as the RFC lets a server do: a plain LIST shows
    /// the mailboxes without them.
    pub special_use_on_request: bool,
    /// Answer NO to the download of this UID.
    pub refuse_uid: Option<u32>,
    /// Hang up instead of answering the download of this UID.
    pub hang_up_at_uid: Option<u32>,
    /// Answer NO to every command, once signed in, whose line has one of these in it.
    pub refuse: Vec<String>,
    /// The code [`ImapWorld::refuse`] says NO with; `SERVERBUG` when empty.
    pub refuse_code: String,
    /// What a mailbox says it keeps with a message (`PERMANENTFLAGS`); nothing said when `None`.
    pub permanent_flags: Option<String>,
    /// Keep keywords in small letters, as a server may.
    pub small_keywords: bool,
    /// Say yes to these keywords and keep nothing.
    pub drops: Vec<String>,
    /// Say that a message is there, asked for its flags, and nothing of them.
    pub no_flags: bool,
    /// Answer this many more commands of signed-in sessions; then say NO `[LIMIT]` to one, and
    /// close every session at its next command, as a server that counts a user's commands does.
    pub commands_left: Option<usize>,
    /// Hang up instead of answering a command whose line has this in it.
    pub hang_up_on: Option<String>,
    /// Once, keep a message put in a mailbox by an APPEND whose line has this in it, and hang up
    /// instead of saying so.
    pub hang_up_after: Option<String>,
    /// Header fields (by name, any case) taken out of every message put in a mailbox by an
    /// APPEND, as a server that rewrites what it keeps would.
    pub strip_on_append: Vec<String>,
    /// Header fields (by name, any case) a search doesn't look at: it finds nothing by them and
    /// says OK, as a server that searches an index without them does.
    pub search_blind_to: Vec<String>,
    /// What is done on the server just before a command whose line has the text in it is
    /// answered: each once, and in this order (the next waits until the one before was done).
    pub meanwhile: Vec<(String, Meanwhile)>,
    /// Hang up half way through the download of any of these UIDs.
    pub cut_at_uids: Vec<u32>,
    /// Say nothing more, and keep the connection open, from a command whose line has this in it.
    pub stall_on: Option<String>,
    /// Answer a command whose line has this in it one byte at a time, with a pause after each.
    pub drip_on: Option<(String, Duration)>,
    /// What to say, once signed in, in place of the truth to a command whose line has the first
    /// text in it: the second, as it stands, but for `{tag}`, which is the command's tag.
    pub answers: Vec<(String, String)>,
    /// What to say in place of the truth about where copied messages went (the text of the `COPYUID` code).
    pub copyuid: Option<String>,
    /// Behave as Gmail does, and say so (`X-GM-EXT-1`): a mailbox is a label, and the `\All`
    /// mailbox has every message that is not in `\Trash`. A message is known by its bytes. A move
    /// to `\All` only takes the label away, and puts no second copy there; a move out of `\All`
    /// adds a label and leaves the message in it; a move to `\Trash` takes the message out of
    /// every other mailbox; and a message expunged from a label is still in `\All`.
    pub gmail: bool,
    /// Say it is Coremail's (`X-CM-EXT-1`), whose servers file what is sent through them themselves.
    pub coremail: bool,
    /// For a server that behaves as Gmail does: the mailbox, the UID and the word Gmail's search
    /// finds it by after `category:` (`social`) of each message that is in one of Gmail's
    /// categories other than Primary. Such a server answers `UID SEARCH UID <set> UNDELETED
    /// X-GM-RAW "category:…"` and gives each message an `X-GM-MSGID` (its UID plus [`GMAIL_IDS`]).
    pub gmail_categories: Vec<(String, u32, String)>,
    /// Gmail's search finds messages marked as deleted too, `UNDELETED` or not.
    pub gmail_finds_deleted: bool,
    /// For a server that behaves as Gmail does: the mailbox, the UID and what goes between the
    /// parentheses of `X-GM-LABELS (…)` for each message that has labels (#1153), as it stands, so
    /// that a test can write anything there; a message not named has `X-GM-LABELS ()`.
    pub gmail_labels: Vec<(String, u32, String)>,
    /// Don't know STATUS: answer BAD to it, as a very old server would.
    pub no_status: bool,
    /// Say nothing more, and keep the connection open, when more than this many STATUS commands
    /// come at once (#2160).
    pub stall_on_status_over: Option<usize>,
    /// Most connections open at once; one more is told BYE.
    pub max_sessions: Option<usize>,
    pub open_sessions: usize,
    /// The most STATUS commands that came at once (the one read and those waiting behind it).
    pub status_at_once: usize,
    /// Know IDLE (RFC 2177), and say so. While a client idles, every line in `idle_events` is
    /// sent to it, once, as the server's own news (`* 3 EXISTS`).
    pub idle: bool,
    pub idle_events: Vec<String>,
    /// Said, once, on the way into the next IDLE: before its go-ahead (`+ idling`).
    pub idle_begin_events: Vec<String>,
    /// Said, once, on the way out of the next IDLE the client ends: after its DONE and before the
    /// tagged OK.
    pub idle_done_events: Vec<String>,
    /// End the next IDLE the way a server may on its own (the tagged OK), after this many polls
    /// of 20 ms; `None` for never.
    pub idle_ends_after: Option<usize>,
    /// Hang up on an idling client, once, after this many polls of 20 ms.
    pub idle_hangs_up_after: Option<usize>,
    /// How many clients are idling now, and how many IDLE commands have been taken in all.
    pub idling: usize,
    pub idles: usize,
    /// The mailboxes subscribed to.
    pub subscribed: Vec<String>,
    /// Mailboxes the client makes are another person's, who alone has access to them: they go to
    /// [`ImapWorld::hidden`], and the client is told there are none such.
    pub hide_made: bool,
    /// The mailboxes that are there without the client having access to them.
    pub hidden: Vec<String>,
    /// Personal IMAP namespace `(prefix, delimiter)` to advertise via `NAMESPACE`.
    pub namespace: Option<(String, String)>,
    /// What follows the personal namespace in the `NAMESPACE` answer: the other users' and the
    /// shared namespaces as they stand (`(("shared/" "/")) NIL`); empty for `NIL NIL`.
    pub namespace_others: String,
    /// Offer QUOTA (RFC 9208) and answer GETQUOTAROOT with this storage, `used limit` in units of
    /// 1024 bytes; `NO` refuses it, `DROP` closes the connection, `TRICKLE` doesn't finish its answer. Empty: not offered.
    pub quota: String,
    /// What [`ImapWorld::quota`] is once messages have been expunged; empty: as before.
    pub quota_after: String,
    /// Every line received.
    pub log: Vec<String>,
    pub connections: usize,
}

impl ImapWorld {
    fn expunged(&mut self) {
        if !self.quota_after.is_empty() {
            self.quota = std::mem::take(&mut self.quota_after);
        }
    }

    /// What the server says it can do.
    fn capabilities(&self, secured: bool) -> String {
        let xoauth2 = match (self.token.is_empty(), self.oauthbearer, self.no_xoauth2) {
            (true, ..) => "",
            (false, true, true) => " AUTH=OAUTHBEARER",
            (false, true, false) => " AUTH=OAUTHBEARER AUTH=XOAUTH2",
            // (Neither offered: a server that takes no token at all, #1844 review.)
            (false, false, true) => "",
            (false, false, false) => " AUTH=XOAUTH2",
        };
        let sasl_ir = if self.sasl_ir { " SASL-IR" } else { "" };
        let plain = if self.plain && (!self.offer_starttls || secured) { " AUTH=PLAIN" } else { "" };
        let starttls = if self.offer_starttls { " STARTTLS" } else { "" };
        let can_move = if self.can_move { " MOVE" } else { "" };
        let uidplus = if self.uidplus { " UIDPLUS" } else { "" };
        let gmail = if self.gmail { " X-GM-EXT-1" } else { "" };
        let coremail = if self.coremail { " X-CM-EXT-1" } else { "" };
        let idle = if self.idle { " IDLE" } else { "" };
        let namespace = if self.namespace.is_some() { " NAMESPACE" } else { "" };
        let quota = if self.quota.is_empty() { "" } else { " QUOTA QUOTA=RES-STORAGE" };
        let no_login = if self.login_disabled { " LOGINDISABLED" } else { "" };
        format!("IMAP4rev1 SPECIAL-USE{xoauth2}{plain}{sasl_ir}{starttls}{can_move}{uidplus}{gmail}{coremail}{idle}{namespace}{quota}{no_login}")
    }

    pub fn mailbox(&mut self, raw: &str) -> &mut FakeMailbox {
        self.mailboxes.iter_mut().find(|m| m.raw == raw).unwrap()
    }

    /// How many commands had `text` in them.
    pub fn sent(&self, text: &str) -> usize {
        self.log.iter().filter(|line| line.contains(text)).count()
    }
}

/// A message the fake SMTP server accepted.
pub struct Delivery {
    pub from: String,
    pub recipients: Vec<String>,
    /// The message as it was before dot-stuffing.
    pub data: String,
}

#[derive(Default)]
pub struct SmtpWorld {
    pub user: String,
    pub password: String,
    /// Offer AUTH PLAIN and LOGIN, and insist on a sign-in before taking mail.
    pub auth: bool,
    /// With `auth`: offer a sign-in and take mail without one all the same (a relay).
    pub auth_optional: bool,
    /// The access token that signs `user` in (XOAUTH2, insisted on likewise); empty for a server that takes none.
    pub token: String,
    /// With `token`: take it with OAUTHBEARER (RFC 7628) too.
    pub oauthbearer: bool,
    /// With `oauthbearer`: refuse a token that isn't `token` saying it doesn't cover mail
    /// (`insufficient_scope`, RFC 7628 §3.2.2) rather than that it is no good.
    pub scope_missing: bool,
    /// With `token`: don't take it with XOAUTH2.
    pub no_xoauth2: bool,
    /// Say STARTTLS is on offer (without `starttls_upgrade` it isn't: what follows the go-ahead is no handshake).
    pub offer_starttls: bool,
    /// Say DSN is on offer (RFC 3461): the client may then ask for a delivery receipt.
    pub offer_dsn: bool,
    /// What to answer any EHLO or HELO that names a host rather than an address literal, in place
    /// of taking it (`550 Bad HELO`, #2632).
    pub refuse_named_hello: String,
    /// A real TLS server for STARTTLS tests; none keeps the broken-handshake peer.
    pub starttls_upgrade: Option<StartTls>,
    /// A real TLS server from the first byte (implicit TLS, as on port 465); none speaks plain.
    pub tls: Option<StartTls>,
    /// Recipients to answer 550 for.
    pub refuse: Vec<String>,
    /// With `auth` and `auth_optional`: take MAIL FROM, then refuse every recipient of a connection that hasn't
    /// signed in as a relay does ("Relay access denied").
    pub deny_relay: bool,
    /// What to answer once a message is in, instead of taking it: a refusal of it (`550 …`, `451 …`).
    pub after_data: String,
    /// Answer every sign-in with a temporary failure ("454 4.7.0"), whatever it carries.
    pub busy_sign_in: bool,
    /// What to answer an XOAUTH2 sign-in that isn't taken, in place of the usual `535 5.7.3`; and
    /// every sign-in with a password, right or not.
    pub refused_sign_in: String,
    /// What to say after `250 2.0.0 OK` once a message is taken (`<id> [Hostname=…]`, as Microsoft's
    /// servers name the Message-ID they gave it); nothing more when empty.
    pub queued_as: String,
    /// Take a message in, and hang up without answering: the client can't know whether it went.
    pub hang_up_after_data: bool,
    /// Hang up on MAIL FROM, before any of the message is asked for.
    pub hang_up_on_mail: bool,
    /// What to answer MAIL FROM before hanging up on the rest ("421 4.7.0 too many messages").
    pub turn_down_on_mail: String,
    /// Hang up when a recipient with this address is named, before the message is asked for.
    pub hang_up_on_recipient: String,
    pub delivered: Vec<Delivery>,
    /// Every line received (not the messages).
    pub log: Vec<String>,
    pub connections: usize,
    pub sign_ins: usize,
}

/// A fake server and its state.
pub struct Fake<W> {
    pub port: u16,
    _stop: Stop,
    world: Arc<Mutex<W>>,
}

pub type FakeImap = Fake<ImapWorld>;
pub type FakeSmtp = Fake<SmtpWorld>;

impl<W: Send + 'static> Fake<W> {
    /// Listen on a free loopback port and serve every connection on its own thread.
    fn start(world: W, serve: fn(TcpStream, Arc<Mutex<W>>)) -> Fake<W> {
        Fake::start_on(0, world, serve).unwrap()
    }

    /// [`start`](Self::start) on loopback `port` (0 for a free one).
    fn start_on(port: u16, world: W, serve: fn(TcpStream, Arc<Mutex<W>>)) -> std::io::Result<Fake<W>> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let port = listener.local_addr()?.port();
        let world = Arc::new(Mutex::new(world));
        let shared = world.clone();
        let (stop, halt) = Stop::new(port);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if halt.load(Ordering::SeqCst) {
                    return;
                }
                let shared = shared.clone();
                std::thread::spawn(move || serve(stream, shared));
            }
        });
        Ok(Fake { port, _stop: stop, world })
    }

    /// The state itself, for a thread of the test's own to change.
    pub fn world_handle(&self) -> Arc<Mutex<W>> {
        self.world.clone()
    }

    /// The server's state, to set up or to look at.
    pub fn world(&self) -> MutexGuard<'_, W> {
        self.world.lock().unwrap()
    }
}

impl Fake<ImapWorld> {
    pub fn imap(world: ImapWorld) -> FakeImap {
        Fake::start(world, serve_imap)
    }

    /// On a loopback port that is known beforehand (the phone's end-to-end run).
    pub fn imap_on(port: u16, world: ImapWorld) -> std::io::Result<FakeImap> {
        Fake::start_on(port, world, serve_imap)
    }
}

impl Fake<SmtpWorld> {
    pub fn smtp(world: SmtpWorld) -> FakeSmtp {
        Fake::start(world, serve_smtp)
    }

    /// On a loopback port that is known beforehand (the phone's end-to-end run).
    pub fn smtp_on(port: u16, world: SmtpWorld) -> std::io::Result<FakeSmtp> {
        Fake::start_on(port, world, serve_smtp)
    }
}

/// The next line without its line ending; `None` when the client is gone.
fn read_line<S: Read>(reader: &mut BufReader<S>) -> Option<String> {
    let mut line = Vec::new();
    match reader.read_until(b'\n', &mut line) {
        Ok(n) if n > 0 => Some(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string()),
        _ => None,
    }
}

/// What a server writes in place of its reasons for refusing a token: `{"status":"401"}`.
const REASONS: &str = "eyJzdGF0dXMiOiI0MDEifQ==";

/// What a server writes in place of its reasons for refusing an OAUTHBEARER token:
/// `{"status":"invalid_token","openid-configuration":"https://id.example.org/.well-known/openid-configuration"}`.
const BEARER_REASONS: &str = "eyJzdGF0dXMiOiJpbnZhbGlkX3Rva2VuIiwib3BlbmlkLWNvbmZpZ3VyYXRpb24iOiJodHRwczovL2lkLmV4YW1wbGUub3JnLy53ZWxsLWtub3duL29wZW5pZC1jb25maWd1cmF0aW9uIn0=";

/// What a server writes in place of its reasons for refusing an OAUTHBEARER token that doesn't
/// cover mail: `{"status":"insufficient_scope","scope":"mail"}`.
const SCOPE_REASONS: &str = "eyJzdGF0dXMiOiJpbnN1ZmZpY2llbnRfc2NvcGUiLCJzY29wZSI6Im1haWwifQ==";

/// The user, host, port and token of an OAUTHBEARER message (`n,a=…,^Ahost=…^Aport=…^Aauth=Bearer …^A^A`
/// in base64); empty when it isn't one.
pub fn oauthbearer_parts(payload: &str) -> (String, String, String, String) {
    let decoded = mailcraft_charset::base64::STANDARD.decode(payload).unwrap_or_default();
    let decoded = String::from_utf8_lossy(&decoded).into_owned();
    let mut fields = decoded.split('\u{1}');
    let Some(user) = fields.next().and_then(|h| h.strip_prefix("n,a=")).and_then(|h| h.strip_suffix(',')) else { return Default::default() };
    let (mut host, mut port, mut token) = (String::new(), String::new(), String::new());
    for field in fields {
        if let Some(v) = field.strip_prefix("host=") {
            host = v.into();
        } else if let Some(v) = field.strip_prefix("port=") {
            port = v.into();
        } else if let Some(v) = field.strip_prefix("auth=Bearer ") {
            token = v.into();
        }
    }
    (user.replace("=2C", ",").replace("=3D", "="), host, port, token)
}

/// The user and the token of an XOAUTH2 response (`user=…^Aauth=Bearer …^A^A` in base64); empty when it isn't one.
fn bearer(payload: &str) -> (String, String) {
    let decoded = mailcraft_charset::base64::STANDARD.decode(payload).unwrap_or_default();
    let decoded = String::from_utf8_lossy(&decoded).into_owned();
    let parts: Vec<&str> = decoded.split('\u{1}').collect();
    match parts.as_slice() {
        [user, auth, "", ""] => (user.strip_prefix("user=").unwrap_or("").into(), auth.strip_prefix("auth=Bearer ").unwrap_or("").into()),
        _ => Default::default(),
    }
}

/// The arguments of a command: quoted strings (with their escapes undone) and bare words.
fn words(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = args.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' => {}
            '"' => {
                let mut word = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        c => word.push(c),
                    }
                }
                out.push(word);
            }
            c => {
                let mut word = String::from(c);
                while let Some(c) = chars.next_if(|c| *c != ' ') {
                    word.push(c);
                }
                out.push(word);
            }
        }
    }
    out
}

/// Whether the header of `message` has a field `field` with `text` in it, whatever the case.
fn header_has(message: &[u8], field: &str, text: &str) -> bool {
    let message = String::from_utf8_lossy(message);
    let header = message.split("\r\n\r\n").next().unwrap_or_default().replace("\r\n ", " ").replace("\r\n\t", " ");
    header
        .split("\r\n")
        .filter_map(|line| line.split_once(':'))
        .any(|(name, value)| name.trim().eq_ignore_ascii_case(field) && value.to_ascii_lowercase().contains(&text.to_ascii_lowercase()))
}

/// Whether `uid` is in a set like `1:*` or `5,9,12:20`.
fn in_set(set: &str, uid: u32) -> bool {
    let number = |s: &str| if s == "*" { u32::MAX } else { s.parse().unwrap_or(0) };
    set.split(',').any(|range| {
        let (a, b) = range.split_once(':').unwrap_or((range, range));
        (number(a).min(number(b))..=number(a).max(number(b))).contains(&uid)
    })
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What a server that behaves as Gmail does adds to a message's UID for its `X-GM-MSGID`.
pub const GMAIL_IDS: u64 = 1_500_000_000_000_000_000;

/// Frees the session's place (see `max_sessions`) however the connection ends.
struct SessionEnd(Arc<Mutex<ImapWorld>>);

impl Drop for SessionEnd {
    fn drop(&mut self) {
        if let Ok(mut world) = self.0.lock() {
            world.open_sessions = world.open_sessions.saturating_sub(1);
        }
    }
}

fn serve_imap(stream: TcpStream, shared: Arc<Mutex<ImapWorld>>) {
    let socket = stream.try_clone().ok();
    // Big enough to hold a whole pipelined batch the client wrote at once (see the STATUS count below).
    let mut reader: BufReader<Box<dyn MailIo>> = BufReader::with_capacity(1 << 20, Box::new(stream));
    let mut secured = false;
    let (greeting, barrier) = {
        let mut world = shared.lock().unwrap();
        world.connections += 1;
        if world.max_sessions.is_some_and(|most| world.open_sessions >= most) {
            drop(world);
            let _ = reader.get_mut().write_all(b"* BYE too many sessions\r\n");
            return;
        }
        world.open_sessions += 1;
        // STARTTLS is only told to those who ask.
        let barrier = (world.connections > 1).then(|| world.greeting_barrier_after_first.clone()).flatten();
        (format!("* OK [CAPABILITY {}] fake ready\r\n", world.capabilities(false).replace(" STARTTLS", "")), barrier)
    };
    if let Some(barrier) = barrier {
        barrier.wait();
    }
    let _session = SessionEnd(shared.clone());
    let _ = reader.get_mut().write_all(greeting.as_bytes());
    let mut signed_in = false;
    let mut open: Option<usize> = None;
    // The open mailbox was opened to be looked at only (EXAMINE).
    let mut read_only = true;
    while let Some(line) = read_line(&mut reader) {
        let mut world = shared.lock().unwrap();
        world.log.push(line.clone());
        let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let (verb, args) = rest.split_once(' ').unwrap_or((rest, ""));
        let mut reply = Vec::new();
        if world.meanwhile.first().is_some_and(|(text, _)| line.contains(text.as_str())) {
            let (_, done) = world.meanwhile.remove(0);
            done(&mut world);
        }
        if world.hang_up_on.as_ref().is_some_and(|text| line.contains(text.as_str())) {
            return;
        }
        if verb.eq_ignore_ascii_case("STATUS") {
            // The client writes a batch in one piece and the buffer (see its size above) holds it
            // whole. No read timeouts to wait for the rest: a socket that timed out is not safe to
            // read on Windows.
            let waiting = String::from_utf8_lossy(reader.buffer())
                .lines()
                .filter(|l| l.split(' ').nth(1).is_some_and(|v| v.eq_ignore_ascii_case("STATUS")))
                .count();
            world.status_at_once = world.status_at_once.max(waiting + 1);
            if world.stall_on_status_over.is_some_and(|most| waiting + 1 > most) {
                drop(world);
                while read_line(&mut reader).is_some() {}
                return;
            }
        }
        if world.stall_on.as_ref().is_some_and(|text| line.contains(text.as_str())) {
            drop(world);
            // Not another word, for as long as the client keeps the connection.
            while read_line(&mut reader).is_some() {}
            return;
        }
        let drip = world.drip_on.as_ref().filter(|(text, _)| line.contains(text.as_str())).map(|(_, pause)| *pause);
        let scripted =
            world.answers.iter().find(|(text, _)| signed_in && line.contains(text.as_str())).map(|(_, answer)| answer.replace("{tag}", tag));
        if let Some(answer) = scripted {
            drop(world);
            if reader.get_mut().write_all(answer.as_bytes()).is_err() {
                return;
            }
            continue;
        }
        if signed_in && let Some(left) = world.commands_left {
            if left == 0 {
                return;
            }
            world.commands_left = Some(left - 1);
            if left == 1 {
                drop(world);
                let _ = reader.get_mut().write_all(format!("{tag} NO [LIMIT] Too many requests, retry in 46 seconds\r\n").as_bytes());
                continue;
            }
        }
        if signed_in && world.refuse.iter().any(|text| line.contains(text.as_str())) {
            let code = if world.refuse_code.is_empty() { "SERVERBUG" } else { &world.refuse_code };
            let no = format!("{tag} NO [{code}] that can't be done\r\n");
            drop(world);
            if reader.get_mut().write_all(no.as_bytes()).is_err() {
                return;
            }
            continue;
        }
        match verb.to_ascii_uppercase().as_str() {
            "CAPABILITY" => reply.extend(format!("* CAPABILITY {}\r\n{tag} OK done\r\n", world.capabilities(secured)).bytes()),
            "NAMESPACE" => {
                if let Some((prefix, delimiter)) = &world.namespace {
                    let others = if world.namespace_others.is_empty() { "NIL NIL" } else { world.namespace_others.as_str() };
                    reply.extend(format!("* NAMESPACE ((\"{prefix}\" \"{delimiter}\")) {others}\r\n{tag} OK done\r\n").bytes());
                } else {
                    reply.extend(format!("{tag} BAD not offered\r\n").bytes());
                }
            }
            "GETQUOTAROOT" => match world.quota.as_str() {
                "DROP" => return,
                // Goes on saying something and never finishes, for half a minute at most.
                "TRICKLE" => {
                    drop(world);
                    let _ = reader.get_mut().write_all(&reply);
                    for _ in 0..120 {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        if reader.get_mut().write_all(b"* OK still looking\r\n").is_err() {
                            return;
                        }
                    }
                    let _ = reader.get_mut().write_all(format!("{tag} NO no quota here\r\n").as_bytes());
                    continue;
                }
                "" => reply.extend(format!("{tag} BAD not offered\r\n").bytes()),
                "NO" => reply.extend(format!("{tag} NO no quota here\r\n").bytes()),
                storage => {
                    reply.extend(format!("* QUOTAROOT INBOX \"\"\r\n* QUOTA \"\" (STORAGE {storage})\r\n{tag} OK done\r\n").bytes());
                }
            },
            "STARTTLS" if world.offer_starttls && world.starttls_good_for == Some(0) => {
                reply.extend(format!("{tag} NO TLS not available\r\n").bytes())
            }
            "STARTTLS" if world.offer_starttls => {
                world.starttls_good_for = world.starttls_good_for.map(|n| n - 1);
                let upgrade = world.starttls_upgrade.clone();
                drop(world);
                let _ = reader.get_mut().write_all(format!("{tag} OK begin TLS now\r\n").as_bytes());
                if let Some(upgrade) = upgrade {
                    reader = BufReader::new(upgrade(reader.into_inner()));
                    secured = true;
                    continue;
                }
                let _ = reader.fill_buf();
                let _ = reader.get_mut().write_all(b"this is no handshake\r\n");
                return;
            }
            "LOGIN" => {
                if !world.password_replies.is_empty() {
                    let answer = world.password_replies.remove(0);
                    if let Some((plain, disabled)) = world.password_methods_after_reply.take() {
                        (world.plain, world.login_disabled) = (plain, disabled);
                    }
                    if answer == "DROP" {
                        return;
                    }
                    reply.extend(format!("{tag} {answer}\r\n").bytes());
                    drop(world);
                    let _ = reader.get_mut().write_all(&reply);
                    continue;
                }
                let given = words(args);
                let still_good = world.password_good_for != Some(0);
                if still_good && given == [world.user.clone(), world.password.clone()] {
                    world.password_good_for = world.password_good_for.map(|n| n - 1);
                    signed_in = true;
                    // The list restated in the OK, as a server whose list doesn't change may: the
                    // client need not ask again to know what is offered once signed in.
                    reply.extend(format!("{tag} OK [CAPABILITY {}] welcome\r\n", world.capabilities(secured)).bytes());
                } else {
                    // A careless server: it repeats the password it was sent.
                    let password = given.get(1).cloned().unwrap_or_default();
                    reply.extend(format!("{tag} NO [AUTHENTICATIONFAILED] no user with the password {password}\r\n").bytes());
                }
            }
            "AUTHENTICATE" => {
                let (mechanism, with_command) = args.split_once(' ').unwrap_or((args, ""));
                if world.plain && mechanism.eq_ignore_ascii_case("PLAIN") {
                    let (user, password) = (world.user.clone(), world.password.clone());
                    let scripted = (!world.password_replies.is_empty()).then(|| world.password_replies.remove(0));
                    let caps = world.capabilities(secured);
                    drop(world);
                    if let Some(early) = scripted.as_deref().and_then(|answer| answer.strip_prefix("EARLY ")) {
                        let _ = reader.get_mut().write_all(format!("{tag} {early}\r\n").as_bytes());
                        continue;
                    }
                    let payload = if with_command.is_empty() {
                        let _ = reader.get_mut().write_all(b"+ \r\n");
                        let Some(line) = read_line(&mut reader) else { return };
                        shared.lock().unwrap().log.push(line.clone());
                        line
                    } else {
                        with_command.to_string()
                    };
                    let expected = mailcraft_charset::base64::STANDARD.encode(format!("\0{user}\0{password}").as_bytes());
                    if let Some(answer) = scripted {
                        {
                            let mut world = shared.lock().unwrap();
                            if let Some((plain, disabled)) = world.password_methods_after_reply.take() {
                                (world.plain, world.login_disabled) = (plain, disabled);
                            }
                        }
                        if answer == "DROP" {
                            return;
                        }
                        let _ = reader.get_mut().write_all(format!("{tag} {answer}\r\n").as_bytes());
                        continue;
                    }
                    signed_in = payload == expected;
                    let verdict = if signed_in { format!("OK [CAPABILITY {caps}] welcome") } else { "NO [AUTHENTICATIONFAILED] refused".to_string() };
                    let _ = reader.get_mut().write_all(format!("{tag} {verdict}\r\n").as_bytes());
                    continue;
                }
                let bearer = mechanism.eq_ignore_ascii_case("OAUTHBEARER");
                let takes = if bearer { world.oauthbearer } else { mechanism.eq_ignore_ascii_case("XOAUTH2") && !world.no_xoauth2 };
                if world.token.is_empty() || !takes {
                    reply.extend(format!("{tag} NO [CANNOT] no such way to sign in\r\n").bytes());
                } else {
                    let (user, token, scope_missing) = (world.user.clone(), world.token.clone(), world.scope_missing);
                    let caps = world.capabilities(secured);
                    // The rest of the exchange is read without holding the state.
                    drop(world);
                    let payload = if with_command.is_empty() {
                        let _ = reader.get_mut().write_all(b"+ \r\n");
                        let Some(line) = read_line(&mut reader) else { return };
                        shared.lock().unwrap().log.push(line.clone());
                        line
                    } else {
                        with_command.to_string()
                    };
                    let (given_user, given_token) = if bearer {
                        let (u, _, _, t) = oauthbearer_parts(&payload);
                        (u, t)
                    } else {
                        self::bearer(&payload)
                    };
                    if (given_user, &given_token) == (user, &token) {
                        signed_in = true;
                        let _ = reader.get_mut().write_all(format!("{tag} OK [CAPABILITY {caps}] welcome\r\n").as_bytes());
                    } else {
                        // The reasons, and after the client's answer the verdict. A careless
                        // server: it repeats the token it was sent.
                        let reasons = match (bearer, scope_missing) {
                            (true, true) => SCOPE_REASONS,
                            (true, false) => BEARER_REASONS,
                            (false, _) => REASONS,
                        };
                        let _ = reader.get_mut().write_all(format!("+ {reasons}\r\n").as_bytes());
                        let Some(line) = read_line(&mut reader) else { return };
                        shared.lock().unwrap().log.push(line);
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} NO [AUTHENTICATIONFAILED] no user with the token {given_token}\r\n").as_bytes());
                    }
                    continue;
                }
            }
            "LOGOUT" => {
                let _ = reader.get_mut().write_all(format!("* BYE see you\r\n{tag} OK done\r\n").as_bytes());
                return;
            }
            _ if !signed_in => reply.extend(format!("{tag} BAD sign in first\r\n").bytes()),
            "LIST" => {
                let delimiter = world.delimiter.unwrap_or('/');
                let asked = args.to_ascii_uppercase().contains("RETURN (SPECIAL-USE)");
                for mailbox in &world.mailboxes {
                    let flags = if world.special_use_on_request && !asked {
                        let special = ["\\All", "\\Archive", "\\Drafts", "\\Flagged", "\\Junk", "\\Sent", "\\Trash"];
                        mailbox.flags.split_whitespace().filter(|f| !special.iter().any(|s| f.eq_ignore_ascii_case(s))).collect::<Vec<_>>().join(" ")
                    } else {
                        mailbox.flags.clone()
                    };
                    reply.extend(format!("* LIST ({flags}) \"{delimiter}\" {}\r\n", quote(&mailbox.raw)).bytes());
                }
                reply.extend(format!("{tag} OK done\r\n").bytes());
            }
            "EXAMINE" | "SELECT" => {
                let name = words(args).into_iter().next().unwrap_or_default();
                open = world.mailboxes.iter().position(|m| m.raw == name && !m.refuse_open && !m.flags.contains("\\Noselect"));
                read_only = verb.eq_ignore_ascii_case("EXAMINE");
                match open.and_then(|i| world.mailboxes.get(i)) {
                    Some(mailbox) => {
                        let next = mailbox.next_uid.max(mailbox.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 1);
                        reply.extend(
                            format!(
                                "* {} EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n",
                                mailbox.messages.len()
                            )
                            .bytes(),
                        );
                        if let Some(kept) = &world.permanent_flags {
                            reply.extend(format!("* OK [PERMANENTFLAGS ({kept})] kept\r\n").bytes());
                        }
                        reply.extend(format!("* OK [UIDVALIDITY {}] UIDs valid\r\n* OK [UIDNEXT {next}] next\r\n", mailbox.uid_validity).bytes());
                        reply.extend(format!("{tag} OK [{}] done\r\n", if read_only { "READ-ONLY" } else { "READ-WRITE" }).bytes());
                    }
                    None => reply.extend(format!("{tag} NO [NONEXISTENT] no such mailbox\r\n").bytes()),
                }
            }
            // The server tells of changes until the client says DONE (RFC 2177).
            "IDLE" if world.idle && open.is_some() => {
                world.idles += 1;
                world.idling += 1;
                let mut go_ahead: String = std::mem::take(&mut world.idle_begin_events).into_iter().map(|line| format!("{line}\r\n")).collect();
                go_ahead.push_str("+ idling\r\n");
                drop(world);
                if reader.get_mut().write_all(go_ahead.as_bytes()).is_err() {
                    return;
                }
                if let Some(socket) = &socket {
                    let _ = socket.set_read_timeout(Some(Duration::from_millis(20)));
                }
                let mut polls = 0usize;
                // Whether the client ended it (DONE), rather than the server by itself.
                let by_the_client = loop {
                    let news: Vec<String> = std::mem::take(&mut shared.lock().unwrap().idle_events);
                    for line in news {
                        if reader.get_mut().write_all(format!("{line}\r\n").as_bytes()).is_err() {
                            shared.lock().unwrap().idling -= 1;
                            return;
                        }
                    }
                    polls += 1;
                    if shared.lock().unwrap().idle_hangs_up_after.is_some_and(|after| polls > after) {
                        let mut world = shared.lock().unwrap();
                        world.idle_hangs_up_after = None;
                        world.idling -= 1;
                        return;
                    }
                    if shared.lock().unwrap().idle_ends_after.is_some_and(|after| polls > after) {
                        shared.lock().unwrap().idle_ends_after = None;
                        break false;
                    }
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            shared.lock().unwrap().idling -= 1;
                            return;
                        }
                        Ok(_) => {
                            shared.lock().unwrap().log.push(line.trim_end().to_string());
                            if line.trim().eq_ignore_ascii_case("DONE") {
                                break true;
                            }
                        }
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(_) => {
                            shared.lock().unwrap().idling -= 1;
                            return;
                        }
                    }
                };
                if let Some(socket) = &socket {
                    let _ = socket.set_read_timeout(None);
                }
                let mut world = shared.lock().unwrap();
                world.idling -= 1;
                let mut ending: String = if by_the_client {
                    std::mem::take(&mut world.idle_done_events).into_iter().map(|line| format!("{line}\r\n")).collect()
                } else {
                    String::new()
                };
                drop(world);
                ending.push_str(&format!("{tag} OK IDLE terminated\r\n"));
                if reader.get_mut().write_all(ending.as_bytes()).is_err() {
                    return;
                }
                continue;
            }
            // What a mailbox holds, without opening it (RFC 3501 §6.3.10).
            "STATUS" if !world.no_status => {
                if world.refuse_status_after_move && world.status_after_move_pending {
                    world.status_after_move_pending = false;
                    reply.extend(format!("{tag} NO [UNAVAILABLE] not now\r\n").bytes());
                } else {
                    let name = words(args).into_iter().next().unwrap_or_default();
                    match world.mailboxes.iter().find(|m| m.raw == name && !m.flags.contains("\\Noselect")) {
                        Some(mailbox) => {
                            let next = mailbox.next_uid.max(mailbox.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 1);
                            let unseen = mailbox.messages.iter().filter(|m| !m.has("\\Seen")).count();
                            reply.extend(
                                format!(
                                    "* STATUS {} (MESSAGES {} UIDNEXT {next} UIDVALIDITY {} UNSEEN {unseen})\r\n{tag} OK done\r\n",
                                    quote(&mailbox.raw),
                                    mailbox.messages.len(),
                                    mailbox.uid_validity
                                )
                                .bytes(),
                            );
                        }
                        None => reply.extend(format!("{tag} NO [NONEXISTENT] no such mailbox\r\n").bytes()),
                    }
                }
            }
            "CREATE" => {
                let name = words(args).into_iter().next().unwrap_or_default();
                if name.is_empty() || world.mailboxes.iter().any(|m| m.raw.eq_ignore_ascii_case(&name)) {
                    reply.extend(format!("{tag} NO [ALREADYEXISTS] there is such a mailbox\r\n").bytes());
                } else if world.hidden.contains(&name) {
                    reply.extend(format!("{tag} NO [CONTACTADMIN] that key is taken\r\n").bytes());
                } else if world.hide_made {
                    world.hidden.push(name);
                    reply.extend(format!("{tag} OK made\r\n").bytes());
                } else {
                    let uid_validity = 900 + world.mailboxes.len() as u32;
                    world.mailboxes.push(FakeMailbox {
                        raw: name,
                        flags: "\\HasNoChildren".into(),
                        uid_validity,
                        messages: Vec::new(),
                        refuse_open: false,
                        next_uid: 0,
                    });
                    reply.extend(format!("{tag} OK made\r\n").bytes());
                }
            }
            "SUBSCRIBE" => {
                let name = words(args).into_iter().next().unwrap_or_default();
                if world.hidden.contains(&name) {
                    reply.extend(format!("{tag} NO [NONEXISTENT] no such mailbox\r\n").bytes());
                } else {
                    world.subscribed.push(name);
                    reply.extend(format!("{tag} OK done\r\n").bytes());
                }
            }
            "APPEND" => {
                // `"name" (flags) "date" {size}`, flags and date as the client likes: the message
                // follows the go-ahead.
                let name = words(args).into_iter().next().unwrap_or_default();
                let flags = args.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map_or("", |(flags, _)| flags).to_string();
                let before_size = args.rsplit_once('{').map_or(args, |(head, _)| head);
                let date = words(before_size).into_iter().skip(1).find(|w| w.len() == 26 && w.contains(':'));
                let internal_date = date.unwrap_or_else(|| " 1-Jul-2003 09:52:37 +0000".to_string());
                let size: usize = args.rsplit_once('{').and_then(|(_, n)| n.trim_end_matches('}').parse().ok()).unwrap_or(0);
                if !world.mailboxes.iter().any(|m| m.raw == name) {
                    reply.extend(format!("{tag} NO [TRYCREATE] no such mailbox\r\n").bytes());
                } else {
                    let uidplus = world.uidplus;
                    // The message is read without holding the state.
                    drop(world);
                    let _ = reader.get_mut().write_all(b"+ go ahead\r\n");
                    let mut body = vec![0u8; size];
                    if reader.read_exact(&mut body).is_err() || read_line(&mut reader).is_none() {
                        return;
                    }
                    let mut world = shared.lock().unwrap();
                    if !world.strip_on_append.is_empty() {
                        body = strip_fields(&body, &world.strip_on_append);
                    }
                    let mailbox = world.mailbox(&name);
                    let uid = mailbox.take_uid();
                    let code = if uidplus { format!("[APPENDUID {} {uid}] ", mailbox.uid_validity) } else { String::new() };
                    mailbox.messages.push(FakeMessage { uid, flags, internal_date, body, claimed_size: None });
                    if world.hang_up_after.as_ref().is_some_and(|text| line.contains(text.as_str())) {
                        world.hang_up_after = None;
                        return;
                    }
                    drop(world);
                    let _ = reader.get_mut().write_all(format!("{tag} OK {code}kept\r\n").as_bytes());
                    continue;
                }
            }
            // The one that takes every message marked as deleted, whoever marked it.
            "EXPUNGE" => match open.filter(|_| !read_only).and_then(|i| world.mailboxes.get_mut(i)) {
                Some(mailbox) => {
                    mailbox.remove(|m| m.has("\\Deleted"));
                    world.expunged();
                    reply.extend(format!("{tag} OK gone\r\n").bytes());
                }
                None => reply.extend(format!("{tag} NO [READ-ONLY] nothing is open to be changed\r\n").bytes()),
            },
            // `FETCH <n>:* (UID FLAGS BODY.PEEK[HEADER.FIELDS (...)])`: messages by their place, each
            // with those lines of its header.
            "FETCH" if args.contains("BODY.PEEK[HEADER.FIELDS (") => {
                let (set, items) = args.split_once(' ').unwrap_or((args, ""));
                let names = items.split_once("FIELDS (").and_then(|(_, rest)| rest.split_once(')')).map_or("", |(names, _)| names);
                let messages = open.and_then(|i| world.mailboxes.get(i)).map_or(&[][..], |m| &m.messages[..]);
                for (seq, message) in (1..).zip(messages).filter(|(seq, _)| in_set(set, *seq)) {
                    let head = String::from_utf8_lossy(&message.body);
                    let (mut fields, mut asked) = (String::new(), false);
                    for line in head.split("\r\n").take_while(|line| !line.is_empty()) {
                        // (A line that starts with a space goes on with the field before it.)
                        if !line.starts_with([' ', '\t']) {
                            asked = line.split_once(':').is_some_and(|(name, _)| names.split(' ').any(|n| n.eq_ignore_ascii_case(name)));
                        }
                        if asked {
                            fields.extend([line, "\r\n"]);
                        }
                    }
                    fields.push_str("\r\n");
                    let (uid, flags, length) = (message.uid, &message.flags, fields.len());
                    reply.extend(
                        format!("* {seq} FETCH (UID {uid} FLAGS ({flags}) BODY[HEADER.FIELDS ({names})] {{{length}}}\r\n{fields})\r\n").bytes(),
                    );
                }
                reply.extend(format!("{tag} OK done\r\n").bytes());
            }
            // `UID SEARCH UNDELETED HEADER <field> <text>`, and Gmail's `UID SEARCH UID <set>
            // UNDELETED X-GM-RAW "category:…"`: the searches asked of a server.
            "UID" if args.to_ascii_uppercase().starts_with("SEARCH ") => {
                let said = words(args);
                let asked = |at: usize, word: &str| said.get(at).is_some_and(|w| w.eq_ignore_ascii_case(word));
                let gmail_raw = said.len() == 6 && asked(1, "UID") && asked(3, "UNDELETED") && asked(4, "X-GM-RAW");
                match open.and_then(|i| world.mailboxes.get(i)) {
                    _ if gmail_raw && !world.gmail => reply.extend(format!("{tag} BAD what\r\n").bytes()),
                    Some(mailbox) if gmail_raw => match said[5].to_ascii_lowercase().strip_prefix("category:") {
                        Some(wanted) => {
                            let found: String = mailbox
                                .messages
                                .iter()
                                .filter(|m| (world.gmail_finds_deleted || !m.has("\\Deleted")) && in_set(&said[2], m.uid))
                                .filter(|m| world.gmail_categories.iter().any(|(at, uid, c)| *at == mailbox.raw && *uid == m.uid && *c == wanted))
                                .map(|m| format!(" {}", m.uid))
                                .collect();
                            reply.extend(format!("* SEARCH{found}\r\n{tag} OK found\r\n").bytes());
                        }
                        None => reply.extend(format!("{tag} BAD what\r\n").bytes()),
                    },
                    _ if said.len() != 5 || !asked(1, "UNDELETED") || !asked(2, "HEADER") => reply.extend(format!("{tag} BAD what\r\n").bytes()),
                    None => reply.extend(format!("{tag} NO nothing is open\r\n").bytes()),
                    Some(mailbox) => {
                        let found: String = mailbox
                            .messages
                            .iter()
                            .filter(|_| !world.search_blind_to.iter().any(|field| field.eq_ignore_ascii_case(&said[3])))
                            .filter(|m| !m.has("\\Deleted") && header_has(&m.body, &said[3], &said[4]))
                            .map(|m| format!(" {}", m.uid))
                            .collect();
                        reply.extend(format!("* SEARCH{found}\r\n{tag} OK found\r\n").bytes());
                    }
                }
            }
            "UID" if !args.to_ascii_uppercase().starts_with("FETCH ") => {
                let mut parts = args.splitn(3, ' ');
                let (what, set, rest) = (parts.next().unwrap_or("").to_ascii_uppercase(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let (can_move, uidplus, copyuid) = (world.can_move, world.uidplus, world.copyuid.clone());
                let move_keeps_source = world.move_keeps_source;
                let known = matches!(what.as_str(), "STORE" | "COPY") || (what == "MOVE" && can_move) || (what == "EXPUNGE" && uidplus);
                let changes = what != "COPY";
                match open.filter(|_| known) {
                    None if !known => reply.extend(format!("{tag} BAD what\r\n").bytes()),
                    None => reply.extend(format!("{tag} NO nothing is open\r\n").bytes()),
                    Some(_) if changes && read_only => {
                        reply.extend(format!("{tag} NO [READ-ONLY] the mailbox was opened to be looked at\r\n").bytes())
                    }
                    Some(at) if what == "STORE" => {
                        // `+FLAGS.SILENT (\Seen \Flagged)`
                        let on = rest.starts_with('+');
                        let mut flags = rest.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map_or("", |(flags, _)| flags).to_string();
                        if world.small_keywords && !flags.contains('\\') {
                            flags.make_ascii_lowercase();
                        }
                        if world.drops.contains(&flags) {
                            flags.clear();
                        }
                        for message in world.mailboxes[at].messages.iter_mut().filter(|m| in_set(set, m.uid)) {
                            for flag in flags.split_whitespace() {
                                message.set(flag, on);
                            }
                        }
                        reply.extend(format!("{tag} OK stored\r\n").bytes());
                    }
                    Some(at) if what == "EXPUNGE" => {
                        world.mailboxes[at].remove(|m| m.has("\\Deleted") && in_set(set, m.uid));
                        world.expunged();
                        reply.extend(format!("{tag} OK gone\r\n").bytes());
                    }
                    Some(at) => {
                        let name = words(rest).into_iter().next().unwrap_or_default();
                        match world.mailboxes.iter().position(|m| m.raw == name) {
                            None => reply.extend(format!("{tag} NO [TRYCREATE] no such mailbox\r\n").bytes()),
                            Some(to) => {
                                let taken: Vec<FakeMessage> = world.mailboxes[at].messages.iter().filter(|m| in_set(set, m.uid)).cloned().collect();
                                let role = |m: &FakeMailbox, flag: &str| world.gmail && m.flags.split_whitespace().any(|f| f == flag);
                                let (to_all, to_trash, from_all) =
                                    (role(&world.mailboxes[to], "\\All"), role(&world.mailboxes[to], "\\Trash"), role(&world.mailboxes[at], "\\All"));
                                let (mut from_uids, mut to_uids) = (Vec::new(), Vec::new());
                                for mut message in taken {
                                    from_uids.push(message.uid.to_string());
                                    // Gmail: all mail has it already.
                                    if let Some(there) = world.mailboxes[to].messages.iter().find(|m| to_all && m.body == message.body) {
                                        to_uids.push(there.uid.to_string());
                                        continue;
                                    }
                                    // Gmail: in the trash, and nowhere else.
                                    if to_trash && what == "MOVE" {
                                        for (i, other) in world.mailboxes.iter_mut().enumerate() {
                                            if i != to && i != at {
                                                other.remove(|m| m.body == message.body);
                                            }
                                        }
                                    }
                                    message.uid = world.mailboxes[to].take_uid();
                                    to_uids.push(message.uid.to_string());
                                    world.mailboxes[to].messages.push(message);
                                }
                                let truth = format!("{} {} {}", world.mailboxes[to].uid_validity, from_uids.join(","), to_uids.join(","));
                                let code = match (uidplus && !from_uids.is_empty(), copyuid) {
                                    (_, Some(lie)) => format!("[COPYUID {lie}] "),
                                    (true, None) => format!("[COPYUID {truth}] "),
                                    (false, None) => String::new(),
                                };
                                if what == "MOVE" {
                                    world.fetch_after_move_pending = true;
                                    world.status_after_move_pending = true;
                                    // As RFC 6851 has it: where they went, then that they left.
                                    if !code.is_empty() {
                                        reply.extend(format!("* OK {code}moved\r\n").bytes());
                                    }
                                    // Gmail: a label is added, and the message stays in all mail.
                                    // A server that says MOVE but only copies the message keeps
                                    // the original, so the client has to mark it deleted itself.
                                    if (!from_all || to_trash) && !move_keeps_source {
                                        world.mailboxes[at].remove(|m| in_set(set, m.uid));
                                        reply.extend("* 1 EXPUNGE\r\n".repeat(from_uids.len()).bytes());
                                    }
                                    reply.extend(format!("{tag} OK done\r\n").bytes());
                                } else {
                                    reply.extend(format!("{tag} OK {code}copied\r\n").bytes());
                                }
                            }
                        }
                    }
                }
            }
            "UID" => {
                let mut parts = args.splitn(3, ' ');
                let (fetch, set, items) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                // The first bytes only (`BODY.PEEK[]<0.n>`), as a server answers it: `BODY[]<0>`.
                let start: Option<usize> =
                    items.split_once("BODY.PEEK[]<0.").and_then(|(_, rest)| rest.split_once('>')).and_then(|(n, _)| n.parse().ok());
                let (whole, header) = (items.contains("BODY.PEEK[]") && start.is_none(), items.contains("BODY.PEEK[HEADER]"));
                let after_move = world.refuse_fetch_after_move && world.fetch_after_move_pending;
                if after_move {
                    world.fetch_after_move_pending = false;
                }
                let mut refused = !fetch.eq_ignore_ascii_case("FETCH") || after_move;
                let messages: &[FakeMessage] =
                    if after_move { &[] } else { open.and_then(|i| world.mailboxes.get(i)).map_or(&[], |m| &m.messages[..]) };
                let open_raw = open.and_then(|i| world.mailboxes.get(i)).map_or("", |m| m.raw.as_str());
                for (index, message) in messages.iter().enumerate().filter(|(_, m)| in_set(set, m.uid)) {
                    let (seq, uid, flags) = (index + 1, message.uid, &message.flags);
                    if whole && world.hang_up_at_uid == Some(uid) {
                        return;
                    }
                    if whole && world.cut_at_uids.contains(&uid) {
                        reply.extend(format!("* {seq} FETCH (UID {uid} FLAGS ({flags}) BODY[] {{{}}}\r\n", message.body.len()).bytes());
                        reply.extend(&message.body[..message.body.len() / 2]);
                        let _ = reader.get_mut().write_all(&reply);
                        return;
                    }
                    if whole && world.refuse_uid == Some(uid) {
                        refused = true;
                    } else if whole {
                        let date = &message.internal_date;
                        reply.extend(
                            format!("* {seq} FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \"{date}\" BODY[] {{{}}}\r\n", message.body.len()).bytes(),
                        );
                        reply.extend(&message.body);
                        reply.extend(b")\r\n");
                    } else if let Some(n) = start {
                        let part = &message.body[..n.min(message.body.len())];
                        let date = &message.internal_date;
                        reply.extend(
                            format!("* {seq} FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \"{date}\" BODY[]<0> {{{}}}\r\n", part.len()).bytes(),
                        );
                        reply.extend(part);
                        reply.extend(b")\r\n");
                    } else if header {
                        // Up to and with the empty line that ends it.
                        let end = message.body.windows(4).position(|w| w == b"\r\n\r\n").map_or(message.body.len(), |at| at + 4);
                        let date = &message.internal_date;
                        reply.extend(format!("* {seq} FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \"{date}\" BODY[HEADER] {{{end}}}\r\n").bytes());
                        reply.extend(&message.body[..end]);
                        reply.extend(b")\r\n");
                    } else if items.contains("RFC822.SIZE") {
                        let size = message.claimed_size.unwrap_or(message.body.len() as u64);
                        if items.contains("INTERNALDATE") {
                            let date = &message.internal_date;
                            reply.extend(format!("* {seq} FETCH (UID {uid} RFC822.SIZE {size} INTERNALDATE \"{date}\")\r\n").bytes());
                        } else {
                            reply.extend(format!("* {seq} FETCH (UID {uid} RFC822.SIZE {size})\r\n").bytes());
                        }
                    } else if world.gmail && (items.contains("X-GM-MSGID") || items.contains("X-GM-LABELS")) {
                        let id = if items.contains("X-GM-MSGID") { format!(" X-GM-MSGID {}", GMAIL_IDS + u64::from(uid)) } else { String::new() };
                        let labels = if items.contains("X-GM-LABELS") {
                            let said = world.gmail_labels.iter().find(|(at, u, _)| at == open_raw && *u == uid).map_or("", |(_, _, l)| l.as_str());
                            format!(" X-GM-LABELS ({said})")
                        } else {
                            String::new()
                        };
                        reply.extend(format!("* {seq} FETCH (FLAGS ({flags}) UID {uid}{id}{labels})\r\n").bytes());
                    } else {
                        let flags = if world.no_flags { String::new() } else { format!("FLAGS ({flags}) ") };
                        reply.extend(format!("* {seq} FETCH ({flags}UID {uid})\r\n").bytes());
                    }
                }
                let end = if refused { "NO [SERVERBUG] that can't be done" } else { "OK done" };
                reply.extend(format!("{tag} {end}\r\n").bytes());
            }
            _ => reply.extend(format!("{tag} BAD what\r\n").bytes()),
        }
        drop(world);
        let written = match drip {
            Some(pause) => reply.iter().try_for_each(|byte| {
                std::thread::sleep(pause);
                reader.get_mut().write_all(&[*byte])
            }),
            None => reader.get_mut().write_all(&reply),
        };
        if written.is_err() {
            return;
        }
    }
}

/// The address between `<` and `>`.
fn path(line: &str) -> String {
    line.split_once('<').and_then(|(_, rest)| rest.split_once('>')).map(|(address, _)| address.to_string()).unwrap_or_default()
}

/// The lines of a message up to the closing dot, with the dot-stuffing undone; `None` when the client hung up.
fn read_data<S: Read>(reader: &mut BufReader<S>) -> Option<String> {
    let mut data = String::new();
    loop {
        let line = read_line(reader)?;
        if line == "." {
            return Some(data);
        }
        data.push_str(line.strip_prefix('.').unwrap_or(&line));
        data.push_str("\r\n");
    }
}

fn serve_smtp(stream: TcpStream, shared: Arc<Mutex<SmtpWorld>>) {
    let tls = {
        let mut world = shared.lock().unwrap();
        world.connections += 1;
        world.tls.clone()
    };
    // Encrypted from the first byte, or (with STARTTLS) once the client asks.
    let mut secured = tls.is_some();
    let stream: Box<dyn MailIo> = Box::new(stream);
    let mut reader = BufReader::new(match tls {
        Some(wrap) => wrap(stream),
        None => stream,
    });
    let _ = reader.get_mut().write_all(b"220 fake.example.org ESMTP\r\n");
    let mut signed_in = false;
    let (mut from, mut recipients) = (String::new(), Vec::new());
    while let Some(line) = read_line(&mut reader) {
        let upper = line.to_ascii_uppercase();
        let mut world = shared.lock().unwrap();
        world.log.push(line.clone());
        let greeting = upper.strip_prefix("EHLO ").or_else(|| upper.strip_prefix("HELO "));
        let reply = if !world.refuse_named_hello.is_empty() && greeting.is_some_and(|name| !name.starts_with('[')) {
            world.refuse_named_hello.clone()
        } else if upper.starts_with("EHLO") {
            let mut mechanisms: Vec<&str> = Vec::new();
            if world.auth {
                mechanisms.extend(["PLAIN", "LOGIN"]);
            }
            if !world.token.is_empty() && !world.no_xoauth2 {
                mechanisms.push("XOAUTH2");
            }
            if !world.token.is_empty() && world.oauthbearer {
                mechanisms.push("OAUTHBEARER");
            }
            let auth = if mechanisms.is_empty() { String::new() } else { format!("250-AUTH {}\r\n", mechanisms.join(" ")) };
            let starttls = if world.offer_starttls && !secured { "250-STARTTLS\r\n" } else { "" };
            let dsn = if world.offer_dsn { "250-DSN\r\n" } else { "" };
            format!("250-fake.example.org\r\n250-8BITMIME\r\n250-SIZE 10485760\r\n{auth}{starttls}{dsn}250 HELP")
        } else if upper == "STARTTLS" && world.offer_starttls && !secured {
            let upgrade = world.starttls_upgrade.clone();
            drop(world);
            let _ = reader.get_mut().write_all(b"220 go ahead\r\n");
            let Some(upgrade) = upgrade else {
                // Agree, then answer the client's handshake with something that isn't one.
                let _ = reader.fill_buf();
                let _ = reader.get_mut().write_all(b"this is no handshake\r\n");
                return;
            };
            reader = BufReader::new(upgrade(reader.into_inner()));
            secured = true;
            // The client starts over with EHLO, and nothing said before counts (RFC 3207 §4.2).
            (signed_in, from) = (false, String::new());
            recipients.clear();
            continue;
        } else if world.busy_sign_in && upper.starts_with("AUTH ") {
            "454 4.7.0 Temporary authentication failure".to_string()
        } else if world.refused_sign_in == "DROP" && upper.starts_with("AUTH PLAIN ") {
            return;
        } else if !world.refused_sign_in.is_empty() && upper.starts_with("AUTH PLAIN ") {
            world.refused_sign_in.clone()
        } else if let Some(payload) = line.strip_prefix("AUTH PLAIN ") {
            let decoded = mailcraft_charset::base64::STANDARD.decode(payload).unwrap_or_default();
            let decoded = String::from_utf8_lossy(&decoded).into_owned();
            let parts: Vec<&str> = decoded.split('\0').collect();
            if parts == ["", world.user.as_str(), world.password.as_str()] {
                signed_in = true;
                world.sign_ins += 1;
                "235 2.7.0 welcome".to_string()
            } else {
                // A careless server: it repeats the password it was sent.
                format!("535 5.7.8 no user with the password {}", parts.get(2).copied().unwrap_or(""))
            }
        } else if upper == "AUTH OAUTHBEARER" || upper.starts_with("AUTH OAUTHBEARER ") {
            if world.token.is_empty() || !world.oauthbearer {
                "504 5.5.4 no such way to sign in".to_string()
            } else {
                let (user, token, scope_missing) = (world.user.clone(), world.token.clone(), world.scope_missing);
                drop(world);
                let with_command = line.get("AUTH OAUTHBEARER ".len()..).unwrap_or("");
                let payload = if with_command.is_empty() {
                    let _ = reader.get_mut().write_all(b"334 \r\n");
                    let Some(line) = read_line(&mut reader) else { return };
                    shared.lock().unwrap().log.push(line.clone());
                    line
                } else {
                    with_command.to_string()
                };
                let (given_user, _, _, given_token) = oauthbearer_parts(&payload);
                if (given_user, &given_token) == (user, &token) {
                    signed_in = true;
                    shared.lock().unwrap().sign_ins += 1;
                    let _ = reader.get_mut().write_all(b"235 2.7.0 welcome\r\n");
                } else {
                    let reasons = if scope_missing { SCOPE_REASONS } else { BEARER_REASONS };
                    let _ = reader.get_mut().write_all(format!("334 {reasons}\r\n").as_bytes());
                    let Some(line) = read_line(&mut reader) else { return };
                    shared.lock().unwrap().log.push(line);
                    let _ = reader.get_mut().write_all(b"535 5.7.8 refused\r\n");
                }
                continue;
            }
        } else if upper == "AUTH XOAUTH2" || upper.starts_with("AUTH XOAUTH2 ") {
            if world.token.is_empty() || world.no_xoauth2 {
                "504 5.5.4 no such way to sign in".to_string()
            } else {
                let (user, token) = (world.user.clone(), world.token.clone());
                // The rest of the exchange is read without holding the state.
                drop(world);
                let with_command = line.get("AUTH XOAUTH2 ".len()..).unwrap_or("");
                let payload = if with_command.is_empty() {
                    let _ = reader.get_mut().write_all(b"334 \r\n");
                    let Some(line) = read_line(&mut reader) else { return };
                    shared.lock().unwrap().log.push(line.clone());
                    line
                } else {
                    with_command.to_string()
                };
                let (given_user, given_token) = bearer(&payload);
                if (given_user, &given_token) == (user, &token) {
                    signed_in = true;
                    shared.lock().unwrap().sign_ins += 1;
                    let _ = reader.get_mut().write_all(b"235 2.7.0 welcome\r\n");
                } else {
                    // The reasons, and after the client's empty line the verdict. A careless
                    // server: it repeats the token it was sent.
                    let _ = reader.get_mut().write_all(format!("334 {REASONS}\r\n").as_bytes());
                    let Some(line) = read_line(&mut reader) else { return };
                    shared.lock().unwrap().log.push(line);
                    let verdict = match shared.lock().unwrap().refused_sign_in.clone() {
                        said if said.is_empty() => format!("535 5.7.3 no user with the token {given_token}"),
                        said => said,
                    };
                    let _ = reader.get_mut().write_all(format!("{verdict}\r\n").as_bytes());
                }
                continue;
            }
        } else if upper.starts_with("MAIL FROM:") {
            if world.hang_up_on_mail {
                return;
            }
            if !world.turn_down_on_mail.is_empty() {
                let _ = reader.get_mut().write_all(format!("{}\r\n", world.turn_down_on_mail).as_bytes());
                return;
            }
            if ((world.auth && !world.auth_optional) || !world.token.is_empty()) && !signed_in {
                "530 5.7.0 sign in first".to_string()
            } else {
                from = path(&line);
                recipients.clear();
                "250 ok".to_string()
            }
        } else if upper.starts_with("RCPT TO:") {
            let address = path(&line);
            if !address.is_empty() && address == world.hang_up_on_recipient {
                return;
            }
            if world.deny_relay && !signed_in {
                "554 5.7.1 <Relay access denied>".to_string()
            } else if world.refuse.contains(&address) {
                "550 5.1.1 no such user".to_string()
            } else {
                recipients.push(address);
                "250 ok".to_string()
            }
        } else if upper == "DATA" && recipients.is_empty() {
            "554 5.5.1 no recipients".to_string()
        } else if upper == "DATA" {
            // The message is read without holding the state.
            drop(world);
            let _ = reader.get_mut().write_all(b"354 go ahead\r\n");
            let Some(data) = read_data(&mut reader) else { return };
            let delivery = Delivery { from: std::mem::take(&mut from), recipients: std::mem::take(&mut recipients), data };
            let mut world = shared.lock().unwrap();
            if world.hang_up_after_data {
                world.delivered.push(delivery);
                return;
            }
            if world.after_data.is_empty() {
                world.delivered.push(delivery);
                let taken =
                    if world.queued_as.is_empty() { "250 2.0.0 queued\r\n".to_string() } else { format!("250 2.0.0 OK {}\r\n", world.queued_as) };
                drop(world);
                let _ = reader.get_mut().write_all(taken.as_bytes());
            } else {
                let refusal = format!("{}\r\n", world.after_data);
                drop(world);
                let _ = reader.get_mut().write_all(refusal.as_bytes());
            }
            continue;
        } else if upper == "RSET" {
            from.clear();
            recipients.clear();
            "250 ok".to_string()
        } else if upper == "QUIT" {
            let _ = reader.get_mut().write_all(b"221 bye\r\n");
            return;
        } else {
            "500 what".to_string()
        };
        drop(world);
        if reader.get_mut().write_all(format!("{reply}\r\n").as_bytes()).is_err() {
            return;
        }
    }
}

/// `message` without the header fields named in `names` (any case), folded lines and all.
fn strip_fields(message: &[u8], names: &[String]) -> Vec<u8> {
    let text = String::from_utf8_lossy(message);
    let (head, rest) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut kept = Vec::new();
    let mut dropping = false;
    for line in head.split("\r\n") {
        if !line.starts_with([' ', '\t']) {
            let name = line.split(':').next().unwrap_or_default();
            dropping = names.iter().any(|n| n.eq_ignore_ascii_case(name));
        }
        if !dropping {
            kept.push(line);
        }
    }
    format!("{}\r\n\r\n{rest}", kept.join("\r\n")).into_bytes()
}

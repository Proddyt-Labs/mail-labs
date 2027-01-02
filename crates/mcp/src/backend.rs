// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where MCP tool calls end up: a control-channel method call.

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

use mailcraft_engine::agent::Unanswered;
use serde_json::{Value, json};

/// Something that answers control-channel methods (`engine.execute`, `mailbox.inspect`,
/// `ui.click`, `ui.screenshot`, …). See `mailcraft_ui_egui::control` for the full list.
pub trait Backend {
    /// Call one method. `Ok` carries the `result`, `Err` the error message.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
    /// Why the last call failed, when it was never answered with what came of it: the error is no
    /// refusal then.
    fn unanswered(&self) -> Option<Unanswered> {
        None
    }
    /// True when a real UI is attached (`ui.screenshot`, `ui.click`, dialogs… work).
    fn has_ui(&self) -> bool;
    /// Short human description ("headless", "connected to 127.0.0.1:7981").
    fn describe(&self) -> String;
}

/// The longest line read from a program that has not proved it holds the control key (the
/// answer to the challenge, and every answer when the key is not sent): 1 MiB, as the app's own
/// control port reads requests.
const MAX_LINE: usize = 1 << 20;

/// The longest answer read from the app once it has proved it holds the key: room for what it
/// hands over as base64 `data` (attachments up to 64 MB, a screenshot of the window, a message's
/// source), and a bound all the same.
const MAX_REPLY: usize = 256 << 20;

/// Looks up the control key for an address (`HOST:PORT`).
type KeyFinder = Box<dyn Fn(&str) -> Result<String, String> + Send>;

/// A running MailCraft app, reached through its loopback control port.
pub struct Remote {
    addr: String,
    conn: Option<(BufReader<TcpStream>, TcpStream)>,
    next_id: u64,
    /// The connection leads to a loopback address: requests carry the control key.
    send_key: bool,
    /// The control key, looked up once per connection (the app picks a new one at every start).
    key: Option<String>,
    /// The app at the other end has proved it holds the key (`auth.challenge`): until it has,
    /// neither the key nor a request is sent.
    verified: bool,
    /// A request with the key was accepted on this connection: the app reads a line longer than
    /// [`MAX_LINE`] only then.
    authorised: bool,
    find_key: KeyFinder,
    /// What the owner allowed the agent in advance (`--allow`). Every request carries it in its
    /// `agent` field, set here and never from a tool's arguments: the app knows the request is
    /// an agent's, and asks the owner about the rest.
    allow: Vec<mailcraft_engine::agent::Class>,
    /// See [`Backend::unanswered`].
    unanswered: Option<Unanswered>,
}

/// The control key: `env` (`MAILCRAFT_CONTROL_KEY`) when set, else the app's key file for
/// `port` in `settings`. The error says where it looked.
fn lookup_key(env: Option<String>, settings: Option<&Path>, port: Option<u16>) -> Result<String, String> {
    if let Some(k) = env.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        return Ok(k);
    }
    let (Some(settings), Some(port)) = (settings, port) else {
        return Err("no control key: set MAILCRAFT_CONTROL_KEY (no settings folder or port to find the key file)".to_string());
    };
    let path = mailcraft_control_key::key_path(settings, port);
    match std::fs::read_to_string(&path).map(|k| k.trim().to_string()) {
        Ok(k) if !k.is_empty() => Ok(k),
        _ => Err(format!("no control key: set MAILCRAFT_CONTROL_KEY, or start the app with --control {port} (it writes {})", path.display())),
    }
}

/// The key for the app at `addr`, from the environment or the app's key file.
fn find_key(addr: &str) -> Result<String, String> {
    let port = addr.rsplit_once(':').and_then(|(_, p)| p.parse().ok());
    lookup_key(std::env::var("MAILCRAFT_CONTROL_KEY").ok(), mailcraft_control_key::settings_dir().as_deref(), port)
}

/// Whether `addr` (`HOST:PORT`, as given to `--connect`) names a loopback address: 127.0.0.0/8,
/// ::1 or `localhost`. Other host names are not resolved: they never count.
fn is_loopback_addr(addr: &str) -> bool {
    let loopback = |ip: IpAddr| ip.to_canonical().is_loopback();
    if let Ok(sa) = addr.parse::<SocketAddr>() {
        return loopback(sa.ip());
    }
    if let Ok(ip) = addr.parse::<IpAddr>() {
        return loopback(ip);
    }
    let host = addr.rsplit_once(':').map_or(addr, |(h, _)| h);
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    host.parse::<IpAddr>().map_or_else(|_| host.eq_ignore_ascii_case("localhost"), loopback)
}

/// The key goes only to a loopback `--connect` address, and only when the connection really
/// leads to one (`peer`, so a `localhost` that resolves elsewhere gets no key either).
fn may_send_key(addr: &str, peer: Option<SocketAddr>) -> bool {
    is_loopback_addr(addr) && peer.is_some_and(|p| p.ip().to_canonical().is_loopback())
}

/// How long the app has to take a request in, and then to answer it, each as a whole. (The app
/// answers within 60 s, its own timeout.)
const ANSWER: Duration = Duration::from_secs(90);
/// The same for what the app answers by itself at once, however busy its window is: a challenge,
/// the key alone. Also how long the bridge goes on trying when the app closes the connection
/// before it read the challenge: others may be crowding its port.
const AT_ONCE: Duration = Duration::from_secs(5);

/// What is left until `until`, for a read's or a write's own timeout.
fn left(until: Instant) -> std::io::Result<Duration> {
    until.checked_duration_since(Instant::now()).filter(|l| !l.is_zero()).ok_or_else(|| std::io::ErrorKind::TimedOut.into())
}

/// Why a request's answer did not come.
enum Trip {
    /// The request line was not written: nothing reached the app, and it may be sent again.
    NotSent(std::io::Error),
    /// The request line was written, and no answer came: the app may have run it.
    Lost(std::io::Error),
    /// The answer was longer than its bound: the connection is dropped.
    TooLong,
}

/// Whether a connection the app may have closed since its last answer (it quit or restarted) is
/// still open: it is when nothing is waiting to be read and the other end hasn't closed it.
/// Looked at before a request is written, so that a stale connection is replaced without anything
/// being sent on it.
fn still_open(reader: &BufReader<TcpStream>, stream: &TcpStream) -> bool {
    if !reader.buffer().is_empty() || stream.set_nonblocking(true).is_err() {
        return false;
    }
    let peeked = stream.peek(&mut [0u8; 1]);
    let blocking = stream.set_nonblocking(false).is_ok();
    blocking && matches!(peeked, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
}

/// All of `line`, until `until`.
fn write_request(mut writer: &TcpStream, mut line: &[u8], until: Instant) -> std::io::Result<()> {
    while !line.is_empty() {
        writer.set_write_timeout(Some(left(until)?))?;
        match writer.write(line) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => line = line.get(n..).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// One line from `reader`, of at most `max` bytes and all of it until `until`: what is read is
/// bounded, never a line of whatever length the other end sends, nor one that never ends.
fn read_reply(reader: &mut BufReader<TcpStream>, max: usize, until: Instant) -> Result<String, Trip> {
    let mut buf = Vec::new();
    while buf.last() != Some(&b'\n') {
        left(until).and_then(|left| reader.get_ref().set_read_timeout(Some(left))).map_err(Trip::Lost)?;
        let read = match reader.fill_buf() {
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Trip::Lost(e)),
        };
        if read.is_empty() {
            break;
        }
        let line = read.split_inclusive(|b| *b == b'\n').next().unwrap_or_default();
        buf.extend_from_slice(line);
        let used = line.len();
        reader.consume(used);
        if buf.len() > max {
            return Err(Trip::TooLong);
        }
    }
    if buf.is_empty() {
        return Err(Trip::Lost(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "control channel closed")));
    }
    String::from_utf8(buf).map_err(|_| Trip::Lost(std::io::Error::new(std::io::ErrorKind::InvalidData, "the answer is not UTF-8")))
}

/// Why the app could not be made to prove itself.
enum Auth {
    /// The connection failed: tried again on a new one.
    Io(std::io::Error),
    /// It answered, wrongly, or the key could not be read: nothing was sent.
    Refused(String),
}

impl Remote {
    /// Connect to `addr` (`127.0.0.1:7981`), failing fast when nothing is listening.
    pub fn connect(addr: &str) -> std::io::Result<Self> {
        Self::connect_with(addr, Box::new(find_key))
    }

    fn connect_with(addr: &str, find_key: KeyFinder) -> std::io::Result<Self> {
        let mut r = Self {
            addr: addr.to_string(),
            conn: None,
            next_id: 1,
            send_key: false,
            key: None,
            verified: false,
            authorised: false,
            find_key,
            allow: Vec::new(),
            unanswered: None,
        };
        r.reconnect()?;
        if let Some(w) = r.key_warning() {
            log::warn!("{w}");
        }
        Ok(r)
    }

    /// As [`Remote::connect`], with the control key given instead of looked up (for tests of the
    /// bridge from outside the crate).
    #[doc(hidden)]
    pub fn connect_with_key(addr: &str, key: &str) -> std::io::Result<Self> {
        let key = key.to_string();
        Self::connect_with(addr, Box::new(move |_| Ok(key.clone())))
    }

    /// What the owner allows the agent without being asked (`--allow`).
    pub fn with_allow(mut self, allow: Vec<mailcraft_engine::agent::Class>) -> Self {
        self.allow = allow;
        self
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// Why requests go without the control key (the address is not loopback), if they do.
    pub fn key_warning(&self) -> Option<String> {
        (!self.send_key).then(|| {
            format!(
                "{} is not a loopback address, so the control key is not sent (it only goes to 127.0.0.0/8, ::1 and localhost) and the app refuses requests; {}",
                self.addr,
                self.on_its_own_computer()
            )
        })
    }

    fn reconnect(&mut self) -> std::io::Result<()> {
        self.conn = None;
        self.key = None;
        self.verified = false;
        self.authorised = false;
        let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("cannot resolve {}", self.addr));
        for sa in self.addr.to_socket_addrs()? {
            match TcpStream::connect_timeout(&sa, Duration::from_millis(800)) {
                Ok(s) => {
                    s.set_nodelay(true).ok();
                    self.send_key = may_send_key(&self.addr, s.peer_addr().ok());
                    let read = s.try_clone()?;
                    self.conn = Some((BufReader::new(read), s));
                    return Ok(());
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Make the program at the other end prove it holds the control key, before the key or any
    /// request is sent to it: it must answer HMAC-SHA256 over a fresh nonce and both ends of this
    /// connection, keyed with the key read from the environment or the key file
    /// (`mailcraft_control_key::proof`). Anything else that listens on the port, started before
    /// the app or instead of it, cannot; nor can a program on another address that passes the
    /// challenge on to the app, since the app's answer names the connection it came on. A stale key
    /// (the app restarted on this port) is read again once, on a new connection.
    fn authenticate(&mut self) -> Result<(), Auth> {
        // Whether the last answer had the form of an earlier MailCraft's (a proof without
        // `version`): only for a clearer error, never taken as a proof.
        let (mut older, mut at) = (false, None);
        for attempt in 0..2 {
            let key = (self.find_key)(&self.addr).map_err(Auth::Refused)?;
            let nonce = mailcraft_control_key::proof::new_nonce().ok_or_else(|| Auth::Refused("no random bytes for the challenge".to_string()))?;
            // This connection's ends, ours first: the app sees them the other way round.
            let Some((bridge, app)) = self.conn.as_ref().and_then(|(_, s)| s.local_addr().ok().zip(s.peer_addr().ok())) else {
                self.conn = None;
                return Err(Auth::Refused(self.not_proved(false, None)));
            };
            // The same the other way round shows the app that this bridge has the key, without the
            // key: the app keeps its connection from here on, however many others come. It is no
            // answer to the challenge.
            let mark = mailcraft_control_key::proof::proof(&key, &nonce, app, bridge);
            let line = json!({"id": 0, "method": "auth.challenge", "params": {"nonce": nonce, "mark": mark}}).to_string();
            let reply = match self.roundtrip(&line, MAX_LINE, AT_ONCE) {
                Ok(reply) => reply,
                Err(Trip::NotSent(e) | Trip::Lost(e)) => return Err(Auth::Io(e)),
                // A proof is a short line: one this long is no proof, and that program is not
                // asked again.
                Err(Trip::TooLong) => {
                    self.conn = None;
                    return Err(Auth::Refused(self.not_proved(false, Some(app))));
                }
            };
            let v: Value = serde_json::from_str(reply.trim()).unwrap_or(Value::Null);
            let proof = v.pointer("/result/proof").and_then(Value::as_str).unwrap_or("");
            let ok = v.get("ok").and_then(Value::as_bool) == Some(true);
            if ok && mailcraft_control_key::proof::proof_ok(&key, &nonce, bridge, app, proof) {
                self.key = Some(key);
                self.verified = true;
                return Ok(());
            }
            at = Some(app);
            if v.get("error").and_then(Value::as_str) == Some("too many connections") {
                self.conn = None;
                return Err(Auth::Refused(format!(
                    "the MailCraft app at {} has as many connections open as it takes, so nothing was sent to it: close an MCP client or a script that uses it, and try again",
                    self.addr
                )));
            }
            older = ok && !proof.is_empty() && v.pointer("/result/version").is_none();
            if attempt == 0 {
                self.reconnect().map_err(Auth::Io)?;
            }
        }
        self.conn = None;
        Err(Auth::Refused(self.not_proved(older, at)))
    }

    /// How to reach an app on another computer: from there, since its proof names the connection's
    /// two ends and so holds through nothing that passes a connection on.
    fn on_its_own_computer(&self) -> String {
        let port = self.addr.rsplit_once(':').map_or("PORT", |(_, port)| port);
        format!("to use an app on another computer, run the bridge there: `ssh HOST mailcraft-cli mcp --connect 127.0.0.1:{port}`")
    }

    /// Why nothing was sent; `at` is the address the connection reached.
    fn not_proved(&self, older: bool, at: Option<SocketAddr>) -> String {
        let why = if older {
            "its answer has the form of an earlier MailCraft's, whose proof does not name the connection: run the app and mailcraft-cli of the same release, or it is another program on that port"
        } else {
            "an older MailCraft that cannot answer the challenge, another program on that port, or one that passes the connection on to the app, as an SSH tunnel does"
        };
        let listens = at.filter(|at| at.ip().to_canonical() != IpAddr::from([127, 0, 0, 1]));
        let try_this = listens.map(|at| format!("the app listens on 127.0.0.1 alone: use `--connect 127.0.0.1:{}`; ", at.port())).unwrap_or_default();
        format!(
            "the program at {} did not prove it is the MailCraft app that wrote the control key, so neither the key nor any request was sent to it ({why}); {try_this}{}",
            self.addr,
            self.on_its_own_computer()
        )
    }

    /// The request line; it carries the key when this connection may (the app has proved it holds
    /// it: [`Remote::authenticate`]).
    fn request_line(&mut self, id: u64, method: &str, params: &Value) -> Result<String, String> {
        // Marked as an agent's (`docs/control-protocol.md`, Agents).
        let allow: Vec<&str> = self.allow.iter().map(|c| c.as_str()).collect();
        let mut req = json!({"id": id, "method": method, "params": params, "agent": {"allow": allow}});
        if self.send_key {
            let Some(key) = &self.key else { return Err("the control key was not read".to_string()) };
            req["key"] = json!(key);
        }
        Ok(req.to_string())
    }

    /// Before a `line` longer than the app reads from a connection it doesn't know (one with a
    /// file in it, #2862): a request that only shows the key. The app's answer when it refused it.
    fn authorise_for(&mut self, line: &str) -> std::io::Result<Option<Value>> {
        if line.len() < MAX_LINE || self.authorised || !self.verified {
            return Ok(None);
        }
        let Some(key) = &self.key else { return Ok(None) };
        let auth = json!({"id": 0, "method": "auth", "key": key}).to_string();
        let reply = match self.roundtrip(&auth, MAX_LINE, AT_ONCE) {
            Ok(reply) => reply,
            Err(Trip::NotSent(e) | Trip::Lost(e)) => return Err(e),
            Err(Trip::TooLong) => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "too long an answer")),
        };
        let v: Value = serde_json::from_str(reply.trim()).unwrap_or(Value::Null);
        self.authorised = v.get("ok").and_then(Value::as_bool) == Some(true);
        Ok((!self.authorised).then_some(v))
    }

    /// Write one line and read its answer, of at most `max` bytes (over that, the connection is
    /// dropped), each `within` that time.
    fn roundtrip(&mut self, line: &str, max: usize, within: Duration) -> Result<String, Trip> {
        let Some((reader, writer)) = self.conn.as_mut() else {
            return Err(Trip::NotSent(std::io::Error::new(std::io::ErrorKind::NotConnected, "not connected")));
        };
        // One write of the whole line: when it fails, the line's end never left, and the app
        // runs no request without it.
        let mut out = Vec::with_capacity(line.len().saturating_add(1));
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
        write_request(writer, &out, Instant::now() + within).map_err(Trip::NotSent)?;
        let reply = read_reply(reader, max, Instant::now() + within);
        if reply.is_err() {
            self.conn = None;
        }
        reply
    }

    /// One request and its reply. It is sent again, once, on a new connection only when it
    /// demonstrably did not reach the app: the connection could not be made, the challenge failed
    /// on the connection, or the request line could not be written (the app may have restarted; a
    /// new connection also reads the key again). A connection the app closes before it answered the
    /// challenge is made again for up to [`AT_ONCE`]: the request hasn't been sent on any. A
    /// connection the app closed since its last answer is replaced before anything is written on it.
    /// Once the line is written, no answer is an error: the app may have run the request, so it is
    /// never sent twice.
    fn exchange(&mut self, id: u64, method: &str, params: &Value) -> Result<Value, String> {
        let unreachable = |addr: &str, e: std::io::Error| format!("MailCraft app at {addr} is not reachable: {e}");
        let mut first = true;
        let crowded_until = Instant::now() + AT_ONCE;
        let reply = loop {
            if self.conn.as_ref().is_some_and(|(reader, stream)| !still_open(reader, stream)) {
                self.conn = None;
            }
            let tried = if self.conn.is_some() { Ok(()) } else { self.reconnect() };
            let tried = match tried {
                Ok(()) if self.send_key && !self.verified => match self.authenticate() {
                    Ok(()) => Ok(()),
                    // The app closed the connection before it had read the challenge: nothing was
                    // asked of it yet, and the next connection may find a place.
                    Err(Auth::Io(_)) if Instant::now() < crowded_until => {
                        self.conn = None;
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    Err(Auth::Io(e)) => Err(e),
                    Err(Auth::Refused(why)) => {
                        self.unanswered = Some(Unanswered::NotTakenIn);
                        return Err(why);
                    }
                },
                other => other,
            };
            let result = match tried {
                Ok(()) => {
                    let line = self.request_line(id, method, params)?;
                    let max = if self.verified { MAX_REPLY } else { MAX_LINE };
                    match self.authorise_for(&line) {
                        Ok(None) => self.roundtrip(&line, max, ANSWER),
                        // Refused: said as a request's own refusal is (a key gone stale is read again).
                        Ok(Some(refusal)) => return Ok(refusal),
                        // The request itself never left.
                        Err(e) => Err(Trip::NotSent(e)),
                    }
                }
                Err(e) => Err(Trip::NotSent(e)),
            };
            match result {
                Ok(r) => break r,
                Err(Trip::NotSent(e)) => {
                    self.conn = None;
                    if !first {
                        self.unanswered = Some(Unanswered::NotTakenIn);
                        return Err(unreachable(&self.addr, e));
                    }
                    first = false;
                }
                Err(Trip::Lost(e)) => {
                    self.conn = None;
                    self.unanswered = Some(Unanswered::MaybeDone);
                    return Err(format!(
                        "the MailCraft app at {} did not answer ({e}): it may have run the request, so it was not sent again; look at the app before trying again",
                        self.addr
                    ));
                }
                Err(Trip::TooLong) => {
                    self.conn = None;
                    return Err(format!("the answer of the MailCraft app at {} was too long, so the connection was dropped", self.addr));
                }
            }
        };
        serde_json::from_str(reply.trim()).map_err(|e| format!("bad reply from app: {e}"))
    }
}

impl Backend for Remote {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.unanswered = None;
        let unauthorized = |v: &Value| v.get("error").and_then(Value::as_str) == Some("unauthorized");
        let mut v = self.exchange(id, method, &params)?;
        if unauthorized(&v) && self.send_key {
            // A stale key (the app restarted on this port): the app closed the connection; a new
            // one reads the key again. Once.
            self.conn = None;
            v = self.exchange(id, method, &params)?;
        }
        if v.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else if unauthorized(&v) {
            self.conn = None;
            Err(self.key_warning().map_or_else(
                || {
                    format!(
                        "unauthorized: the MailCraft app at {} refused the control key (from MAILCRAFT_CONTROL_KEY or the app's key file)",
                        self.addr
                    )
                },
                |w| format!("unauthorized: {w}"),
            ))
        } else {
            self.unanswered = v.get("reason").and_then(Value::as_str).and_then(Unanswered::parse);
            Err(v.get("error").and_then(Value::as_str).unwrap_or("unknown error").to_string())
        }
    }

    fn unanswered(&self) -> Option<Unanswered> {
        self.unanswered
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("connected to the MailCraft app at {}", self.addr)
    }
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod backend_tests;

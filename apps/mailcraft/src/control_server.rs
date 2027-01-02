// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Loopback JSON-lines control server: one request per line, one reply per line.
//! This is the transport the MCP server (`mailcraft-cli mcp --connect`) wraps.
//!
//! Every request needs the window's key (`docs/control-protocol.md`, Keys): once the port is
//! bound, the app writes a random key to `<settings>/control-key.<instance>` (mode 0600) and
//! removes the file when the window closes.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use mailcraft_engine::agent::Unanswered;
use mailcraft_ui_egui::ControlRequest;
use mailcraft_ui_egui::control::{Ticket, unanswered};
use serde_json::{Value, json};

use crate::loopback::{Conn, Opening, listen};

/// How long the window's answer to a request is waited for, before the connection is told that none
/// came ([`unanswered`]) and its next request is read.
const ANSWER_WAIT: Duration = Duration::from_secs(60);

/// Longer request lines are refused (and the connection closed) until a request with the key has
/// been accepted on the connection.
const MAX_LINE: usize = 1 << 20;

/// The longest request line after that: room for the largest file the MCP bridge reads for an
/// agent (64 MiB, a third more as base64) and its params.
const MAX_LARGE_LINE: usize = 96 << 20;

/// The most that lines over [`MAX_LINE`] take together, of all connections: two of the longest.
const MAX_HELD: usize = 2 * MAX_LARGE_LINE;

/// A line over [`MAX_LINE`] is all here in this time, or its connection is closed.
const LARGE_LINE: Duration = Duration::from_secs(300);

/// A connection that sends no authorised request in this time is closed.
const FIRST_REQUEST: Duration = Duration::from_secs(30);

/// Why a connection with the key has no place (the MCP bridge goes by these words).
const TOO_MANY: &str = "too many connections";

/// The key file of a running control server; [`KeyFile::remove`] it when the window closes.
pub struct KeyFile(PathBuf);

impl KeyFile {
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn remove(&self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Bind `127.0.0.1:port`, write the key file into `settings` and serve. `None` when the port
/// cannot be bound or there is no random key (the control channel is off); the key file is
/// `None` when it could not be written (requests are then refused). `agents_only`
/// (`--control-agents-only`): every request is an agent's, allowed nothing in advance.
pub fn start(port: u16, ctx: egui::Context, settings: Option<&Path>, agents_only: bool) -> Option<(Receiver<ControlRequest>, Option<KeyFile>)> {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            log::error!("control server failed to bind 127.0.0.1:{port}: {e}");
            return None;
        }
    };
    let key = match random_key() {
        Ok(k) => k,
        Err(e) => {
            log::error!("control server off: no random key ({e})");
            return None;
        }
    };
    let key_file = match settings {
        Some(dir) => {
            let p = mailcraft_control_key::key_path(dir, port);
            match write_key_file(&p, &key) {
                Ok(()) => Some(KeyFile(p)),
                Err(e) => {
                    log::error!("control key file not written ({e}): requests will be refused");
                    None
                }
            }
        }
        None => {
            log::error!("no settings folder for the control key file: requests will be refused");
            None
        }
    };
    match &key_file {
        Some(f) => log::info!("control server listening on 127.0.0.1:{port}, key in {}", f.path().display()),
        None => log::info!("control server listening on 127.0.0.1:{port}"),
    }
    Some((serve_on(listener, ctx, key, FIRST_REQUEST, agents_only), key_file))
}

/// A new key: 32 random bytes from the operating system, as hex.
pub(crate) fn random_key() -> Result<String, String> {
    let mut b = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).map_err(|_| "the operating system gave no random bytes".to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Write the key file: a stale one (from a run that did not exit cleanly) is replaced; on Unix
/// the new file is created with mode 0600.
pub(crate) fn write_key_file(p: &Path, key: &str) -> Result<(), String> {
    if let Some(d) = p.parent() {
        mailcraft_engine::store::create_private_dir_all(d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
    }
    let _ = std::fs::remove_file(p);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut f = open.open(p).map_err(|e| format!("cannot create {}: {e}", p.display()))?;
    f.write_all(key.as_bytes()).map_err(|e| format!("cannot write {}: {e}", p.display()))
}

/// Compare a key with the window's in time that does not depend on where they differ. An
/// empty key never matches.
pub(crate) fn keys_match(given: &str, key: &str) -> bool {
    let (a, b) = (given.as_bytes(), key.as_bytes());
    !b.is_empty() && a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(crate) fn serve_on(listener: TcpListener, ctx: egui::Context, key: String, first: Duration, agents_only: bool) -> Receiver<ControlRequest> {
    serve_waiting(listener, ctx, key, Waits { first, answer: ANSWER_WAIT }, agents_only)
}

/// How long the server waits: for a connection's first authorised request, and for the window's
/// answer to a request.
#[derive(Clone, Copy)]
pub(crate) struct Waits {
    pub first: Duration,
    pub answer: Duration,
}

pub(crate) fn serve_waiting(listener: TcpListener, ctx: egui::Context, key: String, waits: Waits, agents_only: bool) -> Receiver<ControlRequest> {
    let (tx, rx) = channel::<ControlRequest>();
    let total = Arc::new(AtomicUsize::new(0));
    if let Err(e) = listen(listener, waits.first, move |conn| serve(&conn, &tx, &ctx, &key, waits.answer, agents_only, &total)) {
        log::error!("control server off: no thread to listen on ({e})");
    }
    rx
}

/// What one request over [`MAX_LINE`] counts for in the total of all connections ([`MAX_HELD`]),
/// given back when this is dropped.
struct Held {
    total: Arc<AtomicUsize>,
    bytes: usize,
}

impl Held {
    fn new(total: &Arc<AtomicUsize>) -> Self {
        Self { total: total.clone(), bytes: 0 }
    }

    /// Count `n` more bytes; `false` when that is over the most.
    fn take(&mut self, n: usize) -> bool {
        let fits = self.total.try_update(Ordering::Relaxed, Ordering::Relaxed, |t| t.checked_add(n).filter(|t| *t <= MAX_HELD)).is_ok();
        if fits {
            self.bytes = self.bytes.saturating_add(n);
        }
        fits
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.total.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// Why a line is not taken.
#[derive(Debug)]
enum BadLine {
    NotUtf8,
    /// Too much of it; its rest is still to be read.
    TooLong(String),
}

/// The next line, `None` at the end of the stream or after a read error. A line the stream ends
/// in the middle of is never run: the client couldn't finish writing it, and may send it again on
/// a new connection (`mailcraft-mcp`'s bridge does). Over [`MAX_LINE`] it is read on only when the
/// connection is `authorised`, 1 MiB at a time, each counted in `held`, and within `large`.
fn read_line(r: &mut BufReader<&Conn>, authorised: bool, held: &mut Held, large: Duration) -> Option<Result<String, BadLine>> {
    let mut buf = Vec::new();
    let n = r.by_ref().take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf).ok()?;
    if n == 0 {
        return None;
    }
    if buf.len() > MAX_LINE {
        let most = MAX_LARGE_LINE >> 20;
        if !authorised {
            let first = MAX_LINE >> 20;
            return Some(Err(BadLine::TooLong(format!(
                "line too long: at most {first} MiB until a request with the key was accepted on the connection, {most} MiB after that"
            ))));
        }
        let crowded = || Some(Err(BadLine::TooLong(format!("too many large requests at once (at most {} MiB together): try again", MAX_HELD >> 20))));
        if !held.take(buf.len()) {
            return crowded();
        }
        r.get_ref().set_deadline(Some(large));
        while buf.last() != Some(&b'\n') {
            let n = r.by_ref().take(MAX_LINE as u64).read_until(b'\n', &mut buf).ok()?;
            if n == 0 {
                return None;
            }
            if buf.len() > MAX_LARGE_LINE {
                return Some(Err(BadLine::TooLong(format!("line too long: at most {most} MiB"))));
            }
            if !held.take(n) {
                return crowded();
            }
        }
        r.get_ref().set_deadline(None);
    }
    if buf.last() != Some(&b'\n') {
        return None;
    }
    Some(String::from_utf8(buf).map_err(|_| BadLine::NotUtf8))
}

/// A large request whose answer is waited for no more: where that would come, and what it held.
type LeftWithWindow = (Receiver<Value>, Held);

/// A thread that counts a large request until the window is done with it, should its answer not come
/// in time ([`answer`]). Had before the window gets the request: without one, what the window still
/// has would be counted no more. (Nothing sent to it, it ends.)
fn keeper() -> std::io::Result<Sender<LeftWithWindow>> {
    let (tx, rx) = channel::<LeftWithWindow>();
    std::thread::Builder::new().spawn(move || {
        if let Ok((answer, held)) = rx.recv() {
            let _ = answer.recv();
            drop(held);
        }
    })?;
    Ok(tx)
}

/// The window's answer to a request, or that none came ([`unanswered`]) after `wait`. The window
/// may still have the request then, so what it `held` counts until the window is done with it: that
/// is for the `keeper`, which a large one has.
fn answer(rrx: Receiver<Value>, ticket: &Ticket, held: Held, keeper: Option<Sender<LeftWithWindow>>, wait: Duration) -> Value {
    rrx.recv_timeout(wait).unwrap_or_else(|why| {
        let said = unanswered(ticket, why == RecvTimeoutError::Disconnected);
        if let Some(keeper) = keeper {
            let _ = keeper.send((rrx, held));
        }
        said
    })
}

/// Read and drop the rest of an oversize line, so closing the socket does not reset the
/// connection before the client has read the error. At most [`MAX_LARGE_LINE`], within 2 s.
fn discard_rest_of_line(r: &mut BufReader<&Conn>) {
    r.get_ref().set_deadline(Some(Duration::from_secs(2)));
    let _ = r.by_ref().take(MAX_LARGE_LINE as u64).skip_until(b'\n');
}

/// One connection: it has one deadline from when it was taken to its first authorised request, and
/// none after that (but for a large line, [`read_line`]). `wait`: how long the window's answer is
/// waited for; `total`: what the large lines of all connections hold.
fn serve(conn: &Conn, tx: &Sender<ControlRequest>, ctx: &egui::Context, key: &str, wait: Duration, agents_only: bool, total: &Arc<AtomicUsize>) {
    // Both ends of this connection, as the bridge sees them the other way round: the proof names
    // them, so it is no proof on any other connection (one a relay opened to pass a challenge on).
    let ends = conn.ends();
    let mut reader = BufReader::new(conn);
    let mut authorised = false;
    // The key an `auth` request gave this connection.
    let mut conn_key: Option<String> = None;
    loop {
        let mut held = Held::new(total);
        let line = match read_line(&mut reader, authorised, &mut held, LARGE_LINE) {
            Some(Ok(l)) => l,
            Some(Err(BadLine::NotUtf8)) => {
                let _ = conn.say(&json!({"ok": false, "error": "not UTF-8"}));
                break;
            }
            Some(Err(BadLine::TooLong(e))) => {
                drop(held);
                let _ = conn.say(&json!({"ok": false, "error": e}));
                discard_rest_of_line(&mut reader);
                break;
            }
            None => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        // Only what shows the key, until it has been.
        let opening = match Opening::read(line.trim()) {
            Ok(o) => o,
            // Close on a line that isn't JSON: an HTTP request (say, a web page's `fetch` to this
            // port) starts with a request line that never parses, so it can't carry a command in
            // its body, even before the key is checked.
            Err(e) => {
                let _ = conn.say(&json!({"ok": false, "error": format!("bad JSON: {e}; closing the connection")}));
                break;
            }
        };
        let method = opening.method();
        // The top-level `key`; `auth` may carry it in its params. For other methods `params.key`
        // is an ordinary parameter (`ui.key {"key": "Enter"}`).
        let given = opening.key().or_else(|| opening.params().filter(|_| method == "auth").and_then(Opening::key));
        let reply_to = |id: &Value, mut v: Value| -> bool {
            if let Some(o) = v.as_object_mut() {
                o.insert("id".into(), id.clone());
            }
            conn.say(&v).is_ok()
        };
        let reply = |v: Value| reply_to(&opening.id, v);
        // The bridge asks the app to prove it holds the key before it sends the key (or anything
        // else): HMAC over the bridge's nonce and this connection's two ends. It needs no key
        // itself and does not authorise the connection; the deadline for a first authorised
        // request still runs. With the bridge's own mark, the same with the ends the other way
        // round, it has shown that it holds the key, and keeps its place from this line on.
        if method == "auth.challenge" {
            let nonce = opening.params().and_then(Opening::nonce);
            let Some((bridge, app)) = ends else {
                let _ = reply(json!({"ok": false, "error": "the connection's addresses are unknown, so nothing can be proved on it"}));
                break;
            };
            if let (Some(n), Some(mark)) = (nonce, opening.params().and_then(Opening::mark)) {
                let refused = if !mailcraft_control_key::proof::proof_ok(key, n, app, bridge, mark) {
                    Some("unauthorized")
                } else {
                    (!conn.keyed()).then_some(TOO_MANY)
                };
                if let Some(why) = refused {
                    let _ = reply(json!({"ok": false, "error": why}));
                    break;
                }
            }
            let proof = |n: &str| json!({"ok": true, "result": {"proof": mailcraft_control_key::proof::proof(key, n, bridge, app), "version": 2}});
            match nonce.map(|n| reply(proof(n))) {
                Some(true) => continue,
                Some(false) => break,
                None => {
                    let _ = reply(json!({"ok": false, "error": "`nonce` is 16 to 128 hex digits"}));
                    break;
                }
            }
        }
        // Checked on every request.
        let k = given.or(conn_key.as_deref()).unwrap_or("");
        if !keys_match(k, key) {
            let _ = reply(json!({"ok": false, "error": "unauthorized"}));
            break;
        }
        if !authorised {
            // From here on its place is its own, for as long as it stays.
            if !conn.keyed() {
                let _ = reply(json!({"ok": false, "error": TOO_MANY}));
                break;
            }
            authorised = true;
            conn.set_deadline(None);
        }
        if method == "auth" {
            conn_key = Some(k.to_string());
            if !reply(json!({"ok": true, "result": {}})) {
                break;
            }
            continue;
        }
        let mut msg = match serde_json::from_str::<Value>(line.trim()) {
            Ok(m) => m,
            Err(e) => {
                let _ = reply(json!({"ok": false, "error": format!("bad JSON: {e}; closing the connection")}));
                break;
            }
        };
        // A file in it is kept once, in the params.
        drop(line);
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let reply = |v: Value| reply_to(&id, v);
        let params = msg.get_mut("params").map_or_else(|| json!({}), Value::take);
        let keeper = match (held.bytes > 0).then(keeper).transpose() {
            Ok(keeper) => keeper,
            Err(e) => {
                let why = format!("MailCraft can't take in a request this large now ({e}): it was not carried out. Try again");
                if !reply(json!({"ok": false, "error": why, "reason": Unanswered::NotTakenIn.as_str()})) {
                    break;
                }
                continue;
            }
        };
        let (req, rrx) = ControlRequest::new(msg.get("method").and_then(Value::as_str).unwrap_or("").to_string(), params);
        // Marked by the MCP bridge (`agent`): the window's gate for agents decides, and asks the
        // owner about what needs them. A request without it is the owner's own script, unless
        // the window was started with `--control-agents-only`: then every request is an agent's
        // and allowed nothing in advance, whatever it claims, since anything that read the key
        // could claim it.
        let req = match msg.get("agent") {
            _ if agents_only => req.from_agent(Vec::new()),
            Some(a) => req.from_agent(mailcraft_ui_egui::control::agent_allow(a)),
            None => req,
        };
        let ticket = req.ticket().clone();
        if tx.send(req).is_err() {
            let _ = reply(unanswered(&ticket, true));
            break;
        }
        ctx.request_repaint();
        if !reply(answer(rrx, &ticket, held, keeper, wait)) {
            break;
        }
    }
}

#[cfg(test)]
#[path = "control_server_large_tests.rs"]
mod control_server_large_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::time::Instant;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn boot_with(first: Duration) -> (u16, Receiver<ControlRequest>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        (port, serve_on(listener, egui::Context::default(), KEY.to_string(), first, false))
    }

    fn boot_agents_only() -> (u16, Receiver<ControlRequest>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        (port, serve_on(listener, egui::Context::default(), KEY.to_string(), FIRST_REQUEST, true))
    }

    fn boot() -> (u16, Receiver<ControlRequest>) {
        boot_with(FIRST_REQUEST)
    }

    /// Answer the next request that reaches the UI with `ok`, and return it.
    fn answer(rx: &Receiver<ControlRequest>) -> ControlRequest {
        let req = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let _ = req.reply.send(json!({"ok": true, "result": {}}));
        req
    }

    /// One connection, several lines.
    struct Conn(BufReader<TcpStream>, TcpStream);

    impl Conn {
        fn open(port: u16) -> Self {
            let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            Self(BufReader::new(s.try_clone().unwrap()), s)
        }
        fn send(&mut self, line: &str) {
            writeln!(self.1, "{line}").unwrap();
        }
        fn recv(&mut self) -> Value {
            let mut r = String::new();
            let _ = self.0.read_line(&mut r);
            serde_json::from_str(&r).unwrap_or_default()
        }
        fn call(&mut self, line: &str) -> Value {
            self.send(line);
            self.recv()
        }
        /// The server closed the connection.
        fn closed(&mut self) -> bool {
            let mut r = String::new();
            matches!(self.0.read_line(&mut r), Ok(0))
        }
    }

    #[test]
    fn a_request_without_the_key_is_refused_and_closed() {
        let (port, rx) = boot();
        let mut c = Conn::open(port);
        let r = c.call(r#"{"id":1,"method":"mailbox.inspect"}"#);
        assert_eq!((r["ok"].clone(), r["error"].clone(), r["id"].clone()), (json!(false), json!("unauthorized"), json!(1)));
        assert!(c.closed());
        assert!(rx.try_recv().is_err(), "nothing reached the UI");
    }

    #[test]
    fn a_wrong_key_is_refused_and_closed() {
        let (port, rx) = boot();
        for key in ["nope", &KEY[..63], &format!("{KEY}0"), &KEY.to_uppercase()] {
            let mut c = Conn::open(port);
            assert_eq!(c.call(&format!(r#"{{"id":1,"key":"{key}","method":"mailbox.inspect"}}"#))["error"], "unauthorized", "{key}");
            assert!(c.closed());
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn the_key_on_each_request() {
        let (port, rx) = boot();
        let mut c = Conn::open(port);
        c.send(&format!(r#"{{"id":7,"key":"{KEY}","method":"mailbox.inspect","params":{{"text":true}}}}"#));
        let req = answer(&rx);
        assert_eq!((req.method.as_str(), &req.params), ("mailbox.inspect", &json!({"text": true})));
        let r = c.recv();
        assert_eq!((r["ok"].clone(), r["id"].clone()), (json!(true), json!(7)));
        // Every request needs it: one without the key is refused, also after good ones.
        assert_eq!(c.call(r#"{"id":8,"method":"mailbox.inspect"}"#)["error"], "unauthorized");
        assert!(c.closed());
    }

    #[test]
    fn auth_once_per_connection() {
        let (port, rx) = boot();
        let mut c = Conn::open(port);
        assert_eq!(c.call(&format!(r#"{{"id":1,"method":"auth","key":"{KEY}"}}"#))["ok"], true);
        for id in 2..4 {
            c.send(&format!(r#"{{"id":{id},"method":"mailbox.inspect"}}"#));
            answer(&rx);
            assert_eq!(c.recv()["ok"], true);
        }
        // `params.key` works for `auth` too.
        let mut c = Conn::open(port);
        assert_eq!(c.call(&format!(r#"{{"id":1,"method":"auth","params":{{"key":"{KEY}"}}}}"#))["ok"], true);
        // A wrong key on an authenticated connection is still refused, and closes it.
        assert_eq!(c.call(r#"{"id":2,"key":"nope","method":"mailbox.inspect"}"#)["error"], "unauthorized");
        assert!(c.closed());
        // A failed auth closes the connection.
        let mut c = Conn::open(port);
        assert_eq!(c.call(r#"{"id":1,"method":"auth","key":"nope"}"#)["error"], "unauthorized");
        assert!(c.closed());
    }

    #[test]
    fn requests_marked_as_an_agents_reach_the_gate_as_such() {
        let (port, rx) = boot();
        let mut c = Conn::open(port);
        c.send(&format!(r#"{{"id":1,"key":"{KEY}","agent":{{"allow":["input","bogus"]}},"method":"mail.flag","params":{{"agent":null}}}}"#));
        let req = answer(&rx);
        assert_eq!(req.agent, Some(vec![mailcraft_engine::agent::Class::Input]));
        assert_eq!(c.recv()["ok"], true);
        // Any `agent` field at all marks it, allowing nothing it doesn't name.
        c.send(&format!(r#"{{"id":2,"key":"{KEY}","agent":true,"method":"mail.flag"}}"#));
        assert_eq!(answer(&rx).agent, Some(vec![]));
        assert_eq!(c.recv()["ok"], true);
        // Without it, the owner's own script, as before; a param can't mark or unmark it.
        c.send(&format!(r#"{{"id":3,"key":"{KEY}","method":"mail.flag","params":{{"agent":{{"allow":["send"]}}}}}}"#));
        assert_eq!(answer(&rx).agent, None);
        assert_eq!(c.recv()["ok"], true);
    }

    #[test]
    fn with_agents_only_every_request_is_an_agents_allowed_nothing() {
        let (port, rx) = boot_agents_only();
        let mut c = Conn::open(port);
        // Unmarked: still an agent's.
        c.send(&format!(r#"{{"id":1,"key":"{KEY}","method":"mail.flag"}}"#));
        assert_eq!(answer(&rx).agent, Some(vec![]));
        assert_eq!(c.recv()["ok"], true);
        // What it claims to be allowed is ignored: anything that read the key could claim it.
        c.send(&format!(r#"{{"id":2,"key":"{KEY}","agent":{{"allow":["send","input"]}},"method":"mail.flag"}}"#));
        assert_eq!(answer(&rx).agent, Some(vec![]));
        assert_eq!(c.recv()["ok"], true);
    }

    #[test]
    fn params_key_is_only_a_secret_for_auth() {
        let (port, rx) = boot();
        // `params.key` does not authenticate other methods.
        let mut c = Conn::open(port);
        assert_eq!(c.call(&format!(r#"{{"id":1,"method":"mailbox.inspect","params":{{"key":"{KEY}"}}}}"#))["error"], "unauthorized");
        // It is an ordinary parameter for them (`ui.key` presses a key).
        let mut c = Conn::open(port);
        c.send(&format!(r#"{{"id":1,"key":"{KEY}","method":"ui.key","params":{{"key":"Enter"}}}}"#));
        let req = answer(&rx);
        assert_eq!((req.method.as_str(), &req.params), ("ui.key", &json!({"key": "Enter"})));
        assert_eq!(c.recv()["ok"], true);
    }

    #[test]
    fn a_line_the_connection_ends_in_is_never_run() {
        let (port, rx) = boot();
        let mut c = Conn::open(port);
        write!(c.1, r#"{{"id":1,"key":"{KEY}","method":"mailbox.inspect"}}"#).unwrap();
        c.1.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(c.closed());
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn a_line_over_1_mib_is_refused_and_closed() {
        let (port, rx) = boot();
        let mut c = Conn::open(port);
        let big = format!(r#"{{"id":1,"key":"{KEY}","method":"mailbox.inspect","pad":"{}"}}"#, "x".repeat(MAX_LINE));
        let e = c.call(&big)["error"].to_string();
        assert!(e.contains("line too long: at most 1 MiB until"), "{e}");
        assert!(c.closed());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_silent_connection_is_closed() {
        let (port, rx) = boot_with(Duration::from_millis(300));
        let mut quiet = Conn::open(port);
        let t0 = Instant::now();
        assert!(quiet.closed());
        assert!(t0.elapsed() < Duration::from_secs(3));
        // After an authorised request the connection may stay idle.
        let mut busy = Conn::open(port);
        assert_eq!(busy.call(&format!(r#"{{"id":1,"method":"auth","key":"{KEY}"}}"#))["ok"], true);
        std::thread::sleep(Duration::from_millis(600));
        busy.send(r#"{"id":2,"method":"mailbox.inspect"}"#);
        answer(&rx);
        assert_eq!(busy.recv()["ok"], true);
    }

    #[test]
    fn the_first_request_limit_is_one_overall_deadline() {
        // Blank lines and bad JSON do not keep a connection without the key open.
        let (port, _rx) = boot_with(Duration::from_millis(300));
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut w = s.try_clone().unwrap();
        let feeder = std::thread::spawn(move || {
            for i in 0..40 {
                if w.write_all(if i % 2 == 0 { b"\n" } else { b"not json\n" }).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let t0 = Instant::now();
        let mut r = BufReader::new(s);
        r.get_ref().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut line = String::new();
        loop {
            line.clear();
            if matches!(r.read_line(&mut line), Ok(0) | Err(_)) {
                break;
            }
            assert!(line.contains("bad JSON"), "{line}");
        }
        let _ = feeder.join();
        assert!(t0.elapsed() < Duration::from_millis(1500), "{:?}", t0.elapsed());
    }

    #[test]
    fn bad_json_closes_the_connection() {
        let (port, rx) = boot();
        let mut c = Conn::open(port);
        assert_eq!(c.call("not json")["ok"], false);
        assert!(c.closed());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn http_request_cannot_smuggle_a_command() {
        // What a web page's `fetch("http://127.0.0.1:<port>/", {method: "POST", body})` sends,
        // even with the key in the body.
        let (port, rx) = boot();
        let body = format!("\n{{\"key\":\"{KEY}\",\"method\":\"file.saveAs\",\"params\":{{\"path\":\"/tmp/x.mailcraft\"}}}}\n");
        let req = format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:7981\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let mut c = Conn::open(port);
        c.1.write_all(req.as_bytes()).unwrap();
        let _ = c.recv();
        assert!(c.closed());
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn keys_compare_whole() {
        assert!(keys_match(KEY, KEY));
        assert!(!keys_match(KEY, &KEY[..63]));
        assert!(!keys_match(&KEY[..63], KEY));
        assert!(!keys_match(KEY, &KEY.replace('f', "e")));
        assert!(!keys_match("", ""), "an empty key never matches");
    }

    #[test]
    fn random_keys_are_256_bits() {
        let (a, b) = (random_key().unwrap(), random_key().unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mailcraft-control-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_key_file_is_written_after_the_bind_and_removed_on_exit() {
        let dir = temp_dir("life");
        // The port is taken: no key file.
        let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        assert!(start(port, egui::Context::default(), Some(&dir), false).is_none());
        assert!(!dir.exists() || std::fs::read_dir(&dir).unwrap().next().is_none(), "no key file after a failed bind");
        drop(taken);
        // Bound: the key file holds the key that opens the port.
        let (rx, key_file) = start(port, egui::Context::default(), Some(&dir), false).unwrap();
        let key_file = key_file.unwrap();
        assert_eq!(key_file.path(), mailcraft_control_key::key_path(&dir, port));
        let key = std::fs::read_to_string(key_file.path()).unwrap();
        assert_eq!(key.len(), 64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(key_file.path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let mut c = Conn::open(port);
        c.send(&format!(r#"{{"id":1,"key":"{key}","method":"mailbox.inspect"}}"#));
        answer(&rx);
        assert_eq!(c.recv()["ok"], true);
        key_file.remove();
        assert!(!key_file.path().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_key_file_is_replaced() {
        let dir = temp_dir("stale");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("control-key.test");
        std::fs::write(&p, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        write_key_file(&p, KEY).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), KEY);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

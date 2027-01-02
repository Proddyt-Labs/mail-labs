// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The bridge to a running window: what it sends, to whom, and what it refuses.

use super::*;
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};

#[test]
fn key_from_env_then_key_file() {
    let dir = std::env::temp_dir().join(format!("mailcraft-mcp-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = mailcraft_control_key::key_path(&dir, 7981);
    // Neither: the error names the variable and the file it looked for.
    let e = lookup_key(None, Some(&dir), Some(7981)).unwrap_err();
    assert!(e.contains("MAILCRAFT_CONTROL_KEY") && e.contains(&path.display().to_string()), "{e}");
    // The key file, trimmed; an empty variable does not count.
    std::fs::write(&path, "  file-key\n").unwrap();
    assert_eq!(lookup_key(None, Some(&dir), Some(7981)).unwrap(), "file-key");
    assert_eq!(lookup_key(Some(" ".into()), Some(&dir), Some(7981)).unwrap(), "file-key");
    // The variable wins.
    assert_eq!(lookup_key(Some(" env-key ".into()), Some(&dir), Some(7981)).unwrap(), "env-key");
    assert_eq!(lookup_key(Some("env-key".into()), None, None).unwrap(), "env-key");
    // Read again every time: the app writes a new key at every start.
    std::fs::write(&path, "new-key").unwrap();
    assert_eq!(lookup_key(None, Some(&dir), Some(7981)).unwrap(), "new-key");
    // Another port, another file.
    assert!(lookup_key(None, Some(&dir), Some(7982)).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn key_only_for_loopback_addresses() {
    let peer = |s: &str| s.parse::<SocketAddr>().ok();
    for (addr, at) in [
        ("127.0.0.1:7981", "127.0.0.1:7981"),
        ("127.0.0.2:7981", "127.0.0.2:7981"),
        ("[::1]:7981", "[::1]:7981"),
        ("[::ffff:127.0.0.1]:7981", "[::ffff:127.0.0.1]:7981"),
        ("localhost:7981", "127.0.0.1:7981"),
        ("localhost:7981", "[::1]:7981"),
        ("LocalHost:7981", "127.0.0.1:7981"),
    ] {
        assert!(may_send_key(addr, peer(at)), "{addr} at {at}");
    }
    for (addr, at) in [
        ("192.0.2.20:7981", "192.0.2.20:7981"),
        ("10.0.0.7:7981", "10.0.0.7:7981"),
        ("[fe80::1]:7981", "[fe80::1]:7981"),
        ("0.0.0.0:7981", "127.0.0.1:7981"),
        // Host names other than localhost: even when they lead to this machine.
        ("workstation:7981", "127.0.1.1:7981"),
        ("example.org:7981", "93.184.215.14:7981"),
        ("localhost.example.org:7981", "127.0.0.1:7981"),
        // `localhost` that does not lead to a loopback address.
        ("localhost:7981", "192.0.2.20:7981"),
    ] {
        assert!(!may_send_key(addr, peer(at)), "{addr} at {at}");
    }
    // No peer address: no key.
    assert!(!may_send_key("127.0.0.1:7981", None));
}

/// A stand-in for the app on 127.0.0.1: every request line goes to the returned channel and
/// gets `answer(request)`: a reply and whether to close the connection after it, or `None`
/// to close it without a reply (the app quit).
fn fake_app(answer: impl Fn(&Value) -> Option<(Value, bool)> + Send + Sync + 'static) -> (u16, Receiver<Value>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = channel();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (tx, answer) = (tx.clone(), answer.clone());
            std::thread::spawn(move || {
                let ends = json!([stream.peer_addr().unwrap().to_string(), stream.local_addr().unwrap().to_string()]);
                let mut out = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines() {
                    let Ok(mut req) = serde_json::from_str::<Value>(&line.unwrap_or_default()) else { return };
                    // The challenge is the bridge's own; the tests look at the requests.
                    if req["method"] != "auth.challenge" {
                        let _ = tx.send(req.clone());
                    } else {
                        // For `prove`: the connection's ends, the bridge's first.
                        req["ends"] = ends.clone();
                    }
                    let Some((mut reply, close)) = answer(&req) else { return };
                    reply["id"] = req["id"].clone();
                    if writeln!(out, "{reply}").is_err() || close {
                        return;
                    }
                }
            });
        }
    });
    (port, rx)
}

/// What the real app answers to a challenge, holding `key`, on the connection `fake_app` names
/// in `ends`.
fn prove(req: &Value, key: &str) -> Value {
    let end = |i: usize| req["ends"][i].as_str().unwrap().parse::<SocketAddr>().unwrap();
    let nonce = req["params"]["nonce"].as_str().unwrap_or("");
    json!({"ok": true, "result": {"proof": mailcraft_control_key::proof::proof(key, nonce, end(0), end(1)), "version": 2}})
}

fn fixed_key(key: &'static str) -> KeyFinder {
    Box::new(move |_| Ok(key.to_string()))
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn sends_the_key_to_loopback() {
    let (port, seen) =
        fake_app(|req| Some(if req["method"] == "auth.challenge" { (prove(req, "k1"), false) } else { (json!({"ok": true, "result": 7}), false) }));
    for host in ["127.0.0.1", "localhost"] {
        let mut r = Remote::connect_with(&format!("{host}:{port}"), fixed_key("k1")).unwrap();
        assert!(r.key_warning().is_none(), "{host}");
        assert_eq!(r.call("mailbox.inspect", json!({})).unwrap(), json!(7));
        assert_eq!(seen.recv_timeout(WAIT).unwrap()["key"], "k1", "{host}");
    }
}

#[test]
fn every_request_is_marked_as_an_agents() {
    let (port, seen) =
        fake_app(|req| Some(if req["method"] == "auth.challenge" { (prove(req, "k1"), false) } else { (json!({"ok": true, "result": 1}), false) }));
    let mut r = Remote::connect_with(&format!("127.0.0.1:{port}"), fixed_key("k1")).unwrap().with_allow(vec![mailcraft_engine::agent::Class::Input]);
    // Whatever the params say.
    r.call("engine.execute", json!({"command": "mail.flag", "agent": null, "params": {"agent": false}})).unwrap();
    let req = seen.recv_timeout(WAIT).unwrap();
    assert_eq!(req["agent"], json!({"allow": ["input"]}));
}

#[test]
fn shows_the_key_before_a_line_with_a_file_in_it() {
    // The app has a new key when the file is sent: the first try is refused, the second goes.
    let asked = AtomicUsize::new(0);
    let (port, seen) = fake_app(move |req| {
        Some(match req["method"].as_str() {
            Some("auth.challenge") => (prove(req, "k1"), false),
            Some("auth") if asked.fetch_add(1, Ordering::SeqCst) == 0 => (json!({"ok": false, "error": "unauthorized"}), true),
            _ => (json!({"ok": true, "result": 1}), false),
        })
    });
    let mut r = Remote::connect_with(&format!("127.0.0.1:{port}"), fixed_key("k1")).unwrap();
    let methods = |n: usize| -> Vec<String> { (0..n).map(|_| seen.recv_timeout(WAIT).unwrap()["method"].as_str().unwrap().into()).collect() };
    let file = json!({"command": "compose.attach", "params": {"data": "x".repeat(MAX_LINE)}});
    r.call("mailbox.inspect", json!({})).unwrap();
    assert_eq!(methods(1), ["mailbox.inspect"], "an ordinary request needs nothing before it");
    r.call("engine.execute", file.clone()).unwrap();
    assert_eq!(methods(3), ["auth", "auth", "engine.execute"]);
    // Once a connection.
    r.call("engine.execute", file).unwrap();
    assert_eq!(methods(1), ["engine.execute"]);
}

#[test]
fn reads_the_key_again_on_a_new_connection() {
    // The app restarted with a new key: the old key is refused (and the connection closed).
    let (port, seen) = fake_app(|req| {
        Some(if req["method"] == "auth.challenge" {
            (prove(req, "new"), false)
        } else if req["key"] == "new" {
            (json!({"ok": true, "result": 1}), false)
        } else {
            (json!({"ok": false, "error": "unauthorized"}), true)
        })
    });
    let reads = Arc::new(AtomicUsize::new(0));
    let n = reads.clone();
    let finder: KeyFinder = Box::new(move |_| Ok(if n.fetch_add(1, Ordering::SeqCst) == 0 { "old" } else { "new" }.to_string()));
    let mut r = Remote::connect_with(&format!("127.0.0.1:{port}"), finder).unwrap();
    assert_eq!(r.call("mailbox.inspect", json!({})).unwrap(), json!(1));
    // The stale key is never sent: the app cannot prove it holds it.
    assert_eq!(seen.recv_timeout(WAIT).unwrap()["key"], "new");
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    // The new key is kept for the next requests on the same connection.
    assert_eq!(r.call("mailbox.inspect", json!({})).unwrap(), json!(1));
    assert_eq!(reads.load(Ordering::SeqCst), 2);

    // The app quits after an answer (the connection is closed): the next request goes on a new
    // connection, which reads the key again; nothing was sent on the closed one.
    let challenges = Arc::new(AtomicUsize::new(0));
    let c = challenges.clone();
    let (port, seen) = fake_app(move |req| {
        if req["method"] == "auth.challenge" {
            return Some((prove(req, &format!("key-{}", c.fetch_add(1, Ordering::SeqCst))), false));
        }
        Some((json!({"ok": true, "result": 1}), req["id"] == 1))
    });
    let reads = Arc::new(AtomicUsize::new(0));
    let n = reads.clone();
    let finder: KeyFinder = Box::new(move |_| Ok(format!("key-{}", n.fetch_add(1, Ordering::SeqCst))));
    let mut r = Remote::connect_with(&format!("127.0.0.1:{port}"), finder).unwrap();
    r.call("mailbox.inspect", json!({})).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.call("mailbox.inspect", json!({})).unwrap(), json!(1));
    let sent: Vec<Value> = seen.try_iter().collect();
    let keys: Vec<&Value> = sent.iter().map(|v| &v["key"]).collect();
    assert_eq!(keys, [&json!("key-0"), &json!("key-1")], "{sent:?}");
}

/// A request the app read and then went away from (no answer, the connection closed) may have
/// run: it is not sent again, and the error says so (AU3-R2).
#[test]
fn a_request_without_an_answer_is_never_sent_twice() {
    let (port, seen) = fake_app(|req| if req["method"] == "auth.challenge" { Some((prove(req, "k1"), false)) } else { None });
    let mut r = Remote::connect_with(&format!("127.0.0.1:{port}"), fixed_key("k1")).unwrap();
    let e = r.call("engine.execute", json!({"command": "mail.delete", "params": {"id": 7}})).unwrap_err();
    assert!(e.contains("may have run") && e.contains("not sent again"), "{e}");
    assert_eq!(r.unanswered(), Some(mailcraft_engine::agent::Unanswered::MaybeDone));
    std::thread::sleep(Duration::from_millis(200));
    let sent: Vec<Value> = seen.try_iter().collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["method"], "engine.execute");
    // The next request goes on a new connection, as ever.
    r.call("mailbox.inspect", json!({})).unwrap_err();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(seen.try_iter().count(), 1);
}

#[test]
fn no_key_for_other_hosts_and_a_clear_error() {
    // There is no LAN address to test with here: same stand-in, with the decision a LAN
    // address gets.
    let (port, seen) = fake_app(|req| {
        Some(if req.get("key").is_some() { (json!({"ok": true, "result": 1}), false) } else { (json!({"ok": false, "error": "unauthorized"}), true) })
    });
    let finder: KeyFinder = Box::new(|_| Err("the key must not be read for another host".to_string()));
    let mut r = Remote::connect_with(&format!("127.0.0.1:{port}"), finder).unwrap();
    r.send_key = false;
    assert!(r.key_warning().is_some_and(|w| w.contains("not a loopback address")));
    let e = r.call("mailbox.inspect", json!({})).unwrap_err();
    assert!(e.contains("not a loopback address") && e.contains("not sent"), "{e}");
    assert!(seen.recv_timeout(WAIT).unwrap().get("key").is_none());
}

/// An answer is read within a bound (AU3-R3): from a program that has not proved it holds the
/// key, 1 MiB. Over it the connection is dropped, the error says why, and the request is not sent
/// again.
#[test]
fn an_overlong_answer_drops_the_connection() {
    let (port, seen) = fake_app(|_| Some((json!({"ok": true, "result": "x".repeat(2 << 20)}), false)));
    let mut r = Remote::connect_with(&format!("127.0.0.1:{port}"), fixed_key("k1")).unwrap();
    r.send_key = false;
    let e = r.call("mailbox.inspect", json!({})).unwrap_err();
    assert!(e.contains("too long"), "{e}");
    assert!(r.conn.is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(seen.try_iter().count(), 1);
    // Within the bound, as ever.
    assert_eq!(read_line_within(&"x".repeat(1000)), Some(1001));
}

/// The length of what `read_reply` takes from a peer that sends `line`, when it takes it.
fn read_line_within(line: &str) -> Option<usize> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let line = format!("{line}\n");
    std::thread::spawn(move || {
        if let Some(Ok(mut s)) = listener.incoming().next() {
            let _ = s.write_all(line.as_bytes());
        }
    });
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    read_reply(&mut BufReader::new(stream), MAX_LINE, Instant::now() + ANSWER).ok().map(|r| r.len())
}

/// A bridge whose connection is gone by the time it sends the message, to an app that fails every
/// connection (while the flag is set) for as long as the bridge tries to send it.
struct Cut(Remote, Arc<AtomicBool>);

impl Backend for Cut {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let send = params["command"] == "compose.send";
        if send {
            self.0.conn = None;
            self.1.store(true, Ordering::SeqCst);
        }
        let said = self.0.call(method, params);
        if send {
            self.1.store(false, Ordering::SeqCst);
        }
        said
    }
    fn unanswered(&self) -> Option<Unanswered> {
        self.0.unanswered()
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        self.0.describe()
    }
}

/// The app takes in the message and then can't be reached: the send never got to it, so the
/// message goes to Drafts once the app answers again, rather than being closed.
#[test]
fn a_send_that_never_reached_the_app_is_not_carried_out_and_the_message_goes_to_drafts() {
    // How the app fails the connections made for the send: it goes, or it proves nothing.
    for gone in [true, false] {
        let failing = Arc::new(AtomicBool::new(false));
        let left = failing.clone();
        let (port, seen) = fake_app(move |req| {
            if req["method"] == "auth.challenge" {
                return match (left.load(Ordering::SeqCst), gone) {
                    (true, true) => None,
                    (true, false) => Some((prove(req, "another"), false)),
                    (false, _) => Some((prove(req, "k1"), false)),
                };
            }
            Some((json!({"ok": true, "result": {"compose": 1}}), false))
        });
        let mut r = Cut(Remote::connect_with(&format!("127.0.0.1:{port}"), fixed_key("k1")).unwrap(), failing);
        let message = json!({"to": "ines@example.org", "subject": "Half past two", "body": "At the usual place."});
        let answer = crate::tools::call_tool(&mut r, &crate::tools::Policy::default(), "send_message", &message);
        let said = answer.content[0]["text"].as_str().unwrap().to_string();
        let commands: Vec<Value> = seen.try_iter().map(|req| req["params"]["command"].clone()).collect();
        assert_eq!(commands, ["mail.new", "compose.saveDraft", "compose.close"], "gone: {gone}: {said}");
        assert!(answer.is_error && said.contains("in Drafts"), "gone: {gone}: {said}");
        // The send asked for again by itself: the caller is told the same by the code.
        assert!(r.call("engine.execute", json!({"command": "compose.send"})).is_err());
        assert_eq!(r.unanswered(), Some(Unanswered::NotTakenIn), "gone: {gone}");
    }
}

/// An answer has one limit for the whole of it: a listener that sends it a byte at a time does not
/// hold the agent's call.
#[test]
fn a_challenge_answered_byte_by_byte_is_given_up() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                while stream.write_all(b" ").is_ok() {
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
    });
    let (said, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = Remote::connect_with_key(&format!("127.0.0.1:{port}"), "k").unwrap();
        let _ = said.send((r.call("mailbox.inspect", json!({})).unwrap_err(), r.unanswered()));
    });
    let (e, unanswered) = rx.recv_timeout(Duration::from_secs(40)).expect("the call is still waiting");
    assert!(e.contains("not reachable"), "{e}");
    assert_eq!(unanswered, Some(Unanswered::NotTakenIn), "nothing was sent that could have run");
}

/// What to do instead is said where it goes wrong: an SSH tunnel, or an address the app isn't on.
#[test]
fn an_app_that_did_not_prove_itself_is_told_what_to_try() {
    let listener = TcpListener::bind(("127.0.0.2", 0));
    // (macOS and the BSDs have 127.0.0.1 alone.)
    let Ok(listener) = listener else { return };
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = BufReader::new(stream.try_clone().unwrap()).read_line(&mut String::new());
            let _ = writeln!(stream, "{}", json!({"ok": false}));
        }
    });
    let mut r = Remote::connect_with_key(&format!("127.0.0.2:{port}"), "k").unwrap();
    let e = r.call("mailbox.inspect", json!({})).unwrap_err();
    assert!(e.contains("SSH tunnel") && e.contains("ssh HOST mailcraft-cli mcp --connect 127.0.0.1:"), "{e}");
    assert!(e.contains(&format!("--connect 127.0.0.1:{port}")), "{e}");
}

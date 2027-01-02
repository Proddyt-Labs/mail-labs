// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Requests longer than 1 MiB (#2862): a file an agent names, all the way through the MCP bridge
//! and the control port, and the bounds on what is taken.

use std::path::PathBuf;

use mailcraft_engine::Session;
use mailcraft_mcp::Remote;
use mailcraft_mcp::files::{FilesDir, MAX_READ};
use mailcraft_mcp::tools::{Policy, exec};
use std::net::TcpStream;
use std::time::Instant;

use super::*;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn boot() -> (u16, Receiver<ControlRequest>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    (port, serve_on(listener, egui::Context::default(), KEY.to_string(), FIRST_REQUEST, false))
}

fn folder(name: &str) -> (PathBuf, Policy) {
    let dir = std::env::temp_dir().join(format!("mailcraft-control-large-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files = Some(FilesDir::new(&dir).unwrap());
    (dir, Policy { files, allow: Vec::new() })
}

fn bridge(port: u16) -> Remote {
    Remote::connect_with_key(&format!("127.0.0.1:{port}"), KEY).unwrap()
}

#[test]
fn an_agent_imports_the_mbox_it_exported_and_attaches_it() {
    let (dir, pol) = folder("import");
    let (port, rx) = boot();
    // The window's part: the command run on a mailbox.
    std::thread::spawn(move || {
        let mut s = Session::new(mailcraft_engine::sample::mailbox(1_791_993_600, 0));
        for req in rx {
            let (id, params) = (req.params["command"].as_str().unwrap_or_default(), &req.params["params"]);
            let _ = req.reply.send(match s.run(id, params) {
                Ok(result) => json!({"ok": true, "result": result}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            });
        }
    });
    let mut b = bridge(port);
    let text = format!("{}\r\n", "x".repeat(900)).repeat(1200);
    let big: String = (0..3)
        .map(|n| format!("From a@example.org Thu Oct 15 10:00:00 2026\r\nFrom: a@example.org\r\nMessage-ID: <{n}@example.org>\r\nSubject: {n}\r\n\r\n{text}\r\n"))
        .collect();
    std::fs::write(dir.join("big.mbox"), big).unwrap();
    exec(&mut b, &pol, "folder.new", json!({"name": "Kept"})).unwrap();
    let r = exec(&mut b, &pol, "file.import", json!({"path": "big.mbox"})).unwrap();
    assert_eq!(r["messages"], 3);
    // Out and in again, as the report has it.
    exec(&mut b, &pol, "file.exportFolder", json!({"path": "out.mbox"})).unwrap();
    assert!(std::fs::metadata(dir.join("out.mbox")).unwrap().len() > 3 << 20);
    assert!(exec(&mut b, &pol, "file.import", json!({"path": "out.mbox"})).unwrap()["messages"].as_u64() >= Some(3));
    exec(&mut b, &pol, "mail.new", json!({})).unwrap();
    assert_eq!(exec(&mut b, &pol, "compose.attach", json!({"path": "out.mbox"})).unwrap()["attachments"], 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A connection that has shown the key.
fn authorised(port: u16) -> (BufReader<TcpStream>, TcpStream) {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut c = (BufReader::new(s.try_clone().unwrap()), s);
    writeln!(c.1, r#"{{"method":"auth","key":"{KEY}"}}"#).unwrap();
    assert_eq!(recv(&mut c.0)["ok"], true);
    c
}

/// A connection that has sent a challenge with the mark that `key` makes.
fn challenged(port: u16, key: &str) -> (BufReader<TcpStream>, TcpStream) {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let nonce = "00112233445566778899aabbccddeeff";
    let mark = mailcraft_control_key::proof::proof(key, nonce, s.peer_addr().unwrap(), s.local_addr().unwrap());
    let mut c = (BufReader::new(s.try_clone().unwrap()), s);
    writeln!(c.1, "{}", json!({"method": "auth.challenge", "params": {"nonce": nonce, "mark": mark}})).unwrap();
    c
}

/// A mark that the key didn't make is no challenge to answer: nothing is proved to who sent it.
#[test]
fn a_challenge_with_a_wrong_mark_is_refused_and_closed() {
    let (port, rx) = boot();
    let mut c = challenged(port, "another key");
    let answer = recv(&mut c.0);
    assert_eq!((&answer["ok"], &answer["error"], &answer["result"]), (&json!(false), &json!("unauthorized"), &Value::Null));
    assert!(closed(&mut c.0));
    assert!(rx.try_recv().is_err());
}

fn recv(r: &mut BufReader<TcpStream>) -> Value {
    let mut line = String::new();
    let _ = r.read_line(&mut line);
    serde_json::from_str(&line).unwrap_or_default()
}

fn closed(r: &mut BufReader<TcpStream>) -> bool {
    matches!(r.read_line(&mut String::new()), Ok(0))
}

#[test]
fn the_largest_file_read_for_an_agent_fits_and_a_larger_one_is_refused_with_the_most() {
    let (dir, pol) = folder("largest");
    let (port, rx) = boot();
    let window = std::thread::spawn(move || {
        let req = rx.recv().unwrap();
        let _ = req.reply.send(json!({"ok": true, "result": {}}));
        (req.params["params"]["data"].as_str().map(str::len), rx)
    });
    // (Sparse files: nothing is written.)
    std::fs::File::create(dir.join("most.mbox")).unwrap().set_len(MAX_READ).unwrap();
    std::fs::File::create(dir.join("over.mbox")).unwrap().set_len(MAX_READ + 1).unwrap();
    let mut b = bridge(port);
    exec(&mut b, &pol, "file.import", json!({"path": "most.mbox"})).unwrap();
    let (data, rx) = window.join().unwrap();
    assert_eq!(data, usize::try_from(MAX_READ).ok().map(|n| n.div_ceil(3) * 4));
    for command in ["file.import", "compose.attach", "insert.picture"] {
        let e = exec(&mut b, &pol, command, json!({"path": "over.mbox"})).unwrap_err();
        assert!(e.contains("larger than 64 MB"), "{command}: {e}");
    }
    assert!(rx.try_recv().is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_large_line_needs_the_key_before_it() {
    let (port, rx) = boot();
    let big = format!(r#"{{"key":"{KEY}","method":"engine.execute","params":{{"data":"{}"}}}}"#, "x".repeat(3 << 20));
    // Neither the key in the line itself nor a challenge answered is enough.
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut c = (BufReader::new(s.try_clone().unwrap()), s);
    writeln!(c.1, r#"{{"method":"auth.challenge","params":{{"nonce":"00112233445566778899aabbccddeeff"}}}}"#).unwrap();
    assert_eq!(recv(&mut c.0)["ok"], true);
    writeln!(c.1, "{big}").unwrap();
    let e = recv(&mut c.0)["error"].to_string();
    assert!(e.contains("at most 1 MiB until a request with the key") && e.contains("96 MiB after"), "{e}");
    assert!(closed(&mut c.0));
    // Nor is the mark of the key in the challenge, which keeps the connection its place.
    let mut c = challenged(port, KEY);
    assert_eq!(recv(&mut c.0)["ok"], true);
    writeln!(c.1, "{big}").unwrap();
    let e = recv(&mut c.0)["error"].to_string();
    assert!(e.contains("at most 1 MiB until a request with the key"), "{e}");
    assert!(closed(&mut c.0));
    // The key is still checked on every line, however long.
    let mut c = authorised(port);
    writeln!(c.1, "{}", big.replace(KEY, "nope")).unwrap();
    assert_eq!(recv(&mut c.0)["error"], "unauthorized");
    assert!(closed(&mut c.0));
    assert!(rx.try_recv().is_err());
}

#[test]
fn large_requests_are_bounded_each_and_together() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let total = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = channel();
    let counted = total.clone();
    listen(listener, FIRST_REQUEST, move |conn| serve(&conn, &tx, &egui::Context::default(), KEY, ANSWER_WAIT, false, &counted)).unwrap();
    let part = "x".repeat(90 << 20);
    let mut two = [authorised(port), authorised(port)];
    for c in &mut two {
        write!(c.1, r#"{{"method":"engine.execute","params":{{"data":"{part}"#).unwrap();
    }
    // (Counted a whole MiB at a time.)
    let t0 = Instant::now();
    while total.load(Ordering::Relaxed) < 2 * (89 << 20) {
        assert!(t0.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    // Two of them are being sent: a third isn't kept, and says why.
    let mut third = authorised(port);
    writeln!(third.1, "{part}").unwrap();
    let e = recv(&mut third.0)["error"].to_string();
    assert!(e.contains("too many large requests at once (at most 192 MiB together)"), "{e}");
    assert!(closed(&mut third.0));
    // One goes over the most for a line, the other ends within it.
    writeln!(two[0].1, "{}", "x".repeat(7 << 20)).unwrap();
    assert_eq!(recv(&mut two[0].0)["error"], "line too long: at most 96 MiB");
    writeln!(two[1].1, r#""}}}}"#).unwrap();
    let req = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(req.params["data"].as_str().map(str::len), Some(part.len()));
    let _ = req.reply.send(json!({"ok": true}));
    assert_eq!(recv(&mut two[1].0)["ok"], true);
    // Both are given back.
    let mut c = authorised(port);
    writeln!(c.1, r#"{{"method":"engine.execute","params":{{"data":"{part}"}}}}"#).unwrap();
    let _ = rx.recv_timeout(Duration::from_secs(20)).unwrap().reply.send(json!({"ok": true}));
    assert_eq!(recv(&mut c.0)["ok"], true);
    assert_eq!(total.load(Ordering::Relaxed), 0);
}

#[test]
fn a_large_line_that_stalls_is_dropped() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let conn = crate::loopback::Conn::new(listener.accept().unwrap().0, FIRST_REQUEST);
    conn.set_deadline(None);
    let mut reader = BufReader::new(&conn);
    let sender = std::thread::spawn(move || {
        client.write_all("x".repeat(3 << 20).as_bytes()).unwrap();
        client
    });
    let total = Arc::new(AtomicUsize::new(0));
    let mut held = Held::new(&total);
    let t0 = Instant::now();
    assert!(read_line(&mut reader, true, &mut held, Duration::from_millis(500)).is_none());
    assert!(t0.elapsed() < Duration::from_secs(10));
    drop(held);
    assert_eq!(total.load(Ordering::Relaxed), 0);
    let _ = sender.join();
}

#[test]
fn a_large_request_counts_until_the_window_is_done_with_it() {
    let total = Arc::new(AtomicUsize::new(0));
    let mut held = Held::new(&total);
    assert!(held.take(MAX_HELD));
    assert!(!Held::new(&total).take(1));
    let (tx, rx) = channel();
    // No answer in time: the window still has it.
    let said = answer(rx, &Ticket::default(), held, Some(keeper().unwrap()), Duration::from_millis(20));
    assert!(said["error"].as_str().unwrap().starts_with("timeout"), "{said}");
    assert_eq!(total.load(Ordering::Relaxed), MAX_HELD);
    drop(tx);
    let t0 = Instant::now();
    while total.load(Ordering::Relaxed) != 0 {
        assert!(t0.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

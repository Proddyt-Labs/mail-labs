// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Loopback clients without the key cannot occupy an unbounded number of workers, nor keep the
//! owner's own connections out: the real control port and the real hand-over.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mailcraft_mcp::Backend as _;
use serde_json::{Value, json};

use crate::control_server::serve_on;
use crate::single_instance::{Guard, Start, start, start_within};

/// More idle connections than a listener has places.
const IDLE: usize = 40;
const KEY: &str = "synthetic-key";

fn connect(port: u16) -> TcpStream {
    let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    client
}

fn closed_by_server(client: &mut TcpStream) -> bool {
    match client.read(&mut [0; 64]) {
        Ok(0) => true,
        Err(error) => matches!(error.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted),
        // (A refusal, and then the end.)
        Ok(_) => closed_by_server(client),
    }
}

fn control() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = serve_on(listener, egui::Context::default(), KEY.into(), Duration::from_secs(30), false);
    std::thread::spawn(move || {
        for request in requests {
            let _ = request.reply.send(json!({"ok": true, "result": {}}));
        }
    });
    port
}

fn ask(client: &mut TcpStream) -> Value {
    writeln!(client, "{}", json!({"id": 1, "key": KEY, "method": "mailbox.inspect"})).unwrap();
    let mut answer = String::new();
    let _ = BufReader::new(client).read_line(&mut answer);
    serde_json::from_str(&answer).unwrap_or_default()
}

/// A window on a mailbox of its own, and the port it listens on.
fn window(name: &str) -> (PathBuf, Guard, u16) {
    let folder = std::env::temp_dir().join(format!("mailcraft-loopback-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let mailbox = folder.join("synthetic.mailcraft");
    let Start::First(guard, _) = start(&mailbox, &[]) else { panic!("could not start the synthetic mailbox instance") };
    let port = told_port(&mailbox);
    (mailbox, guard, port)
}

fn told_port(mailbox: &Path) -> u16 {
    let info: Value = serde_json::from_slice(&std::fs::read(mailbox.with_file_name("synthetic.mailcraft.instance")).unwrap()).unwrap();
    u16::try_from(info["port"].as_u64().unwrap()).unwrap()
}

#[test]
fn the_control_port_sends_the_longest_idle_away_and_serves_the_owner() {
    let port = control();
    // The owner's own, which has shown the key: it keeps its place whatever comes after it.
    let mut owner = connect(port);
    assert_eq!(ask(&mut owner)["ok"], true);
    let mut idle: Vec<_> = (0..IDLE).map(|_| connect(port)).collect();
    assert!(closed_by_server(&mut idle[0]), "the longest idle one stayed");
    assert_eq!(ask(&mut connect(port))["ok"], true, "a new connection with the key is served");
    assert_eq!(ask(&mut owner)["ok"], true, "the owner's first connection is still there");
}

/// Somebody without the key who holds more connections than there are places, and opens one again
/// whenever one is closed.
struct Crowd(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);

impl Crowd {
    fn around(port: u16) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let crowd = std::thread::spawn(move || {
            let mut idle: Vec<TcpStream> = Vec::new();
            while !stopped.load(Ordering::Relaxed) {
                idle.retain(|c| {
                    let _ = c.set_nonblocking(true);
                    let mut c = c;
                    matches!(c.read(&mut [0; 64]), Err(e) if e.kind() == ErrorKind::WouldBlock)
                });
                while idle.len() < IDLE {
                    idle.push(TcpStream::connect(("127.0.0.1", port)).unwrap());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        Self(stop, Some(crowd))
    }
}

impl Drop for Crowd {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
        if let Some(crowd) = self.1.take() {
            let _ = crowd.join();
        }
    }
}

/// The real MCP bridge, connecting again for every request while a crowd does the same.
#[test]
fn the_bridge_gets_through_connections_that_keep_coming_back() {
    let port = control();
    let _crowd = Crowd::around(port);
    for n in 0..60 {
        let mut bridge = loop {
            // (The crowd can fill what waits to be accepted: that is no answer of the window's.)
            if let Ok(bridge) = mailcraft_mcp::Remote::connect_with_key(&format!("127.0.0.1:{port}"), KEY) {
                break bridge;
            }
        };
        let said = bridge.call("mailbox.inspect", json!({}));
        assert!(said.is_ok(), "request {n}: {said:?} ({:?})", bridge.unanswered());
    }
}

/// Set in the process of its own that measures itself.
#[cfg(target_os = "linux")]
const MEASURED: &str = "MAILCRAFT_TEST_BEFORE_THE_KEY";

/// What comes before the key is looked at is not made into anything larger than itself: lines of
/// as much as is read, on every place of both ports, each many times its size once parsed.
#[cfg(target_os = "linux")]
#[test]
fn what_comes_before_the_key_takes_little_memory() {
    if std::env::var_os(MEASURED).is_none() {
        // Alone in a process: the most memory it had is this test's.
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "loopback_limit_tests::what_comes_before_the_key_takes_little_memory", "--nocapture"])
            .env(MEASURED, "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        return;
    }
    let most = || -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap();
        line.trim().trim_end_matches("kB").trim().parse::<usize>().unwrap() >> 10
    };
    let (mailbox, guard, hand_over) = window("memory");
    let many = vec![r#"{"":0}"#; (1 << 20) / 7 - 20].join(",");
    let line = format!(r#"{{"id":1,"method":"auth","x":[{many}]}}"#);
    assert!(line.len() < 1 << 20);
    let before = most();
    for port in [control(), hand_over] {
        let mut clients: Vec<_> = (0..16).map(|_| connect(port)).collect();
        for client in &mut clients {
            client.write_all(line.as_bytes()).unwrap();
        }
        for client in &mut clients {
            client.write_all(b"\n").unwrap();
        }
        for client in &mut clients {
            let mut answer = String::new();
            BufReader::new(client).read_line(&mut answer).unwrap();
            assert!(answer.contains("false"), "read and refused: {answer}");
        }
    }
    let took = most().saturating_sub(before);
    guard.close();
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
    // (16 lines of 1 MiB a port, in buffers that grow by doubling.)
    assert!(took < 100, "{took} MiB");
}

#[test]
fn a_later_start_gets_through_idle_connections_that_keep_coming_back() {
    let (mailbox, guard, port) = window("idle");
    let crowd = Crowd::around(port);
    let link = "mailto:maya@lumen.example";
    let started = start_within(&mailbox, &[link.into()], Duration::from_secs(4));
    drop(crowd);
    assert!(matches!(started, Start::Handed), "the later start did not get through");
    assert_eq!(guard.handed_over().map(|h| h.open), Some(vec![link.to_string()]));
    guard.close();
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

/// The time for a later start's line is for all of it, not for each byte.
#[test]
fn a_line_that_comes_byte_by_byte_does_not_keep_its_place() {
    let (mailbox, guard, port) = window("drip");
    let mut slow = connect(port);
    let began = Instant::now();
    while slow.write_all(b" ").is_ok() && began.elapsed() < Duration::from_secs(12) {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(began.elapsed() < Duration::from_secs(8), "still open after {:?}", began.elapsed());
    guard.close();
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

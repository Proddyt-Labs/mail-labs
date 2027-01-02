// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A program without the control key that passes the MCP bridge's challenge on to the window is
//! sent neither the key nor a request. The window here is the real control
//! port (`serve_on`) and the bridge the real `mailcraft_mcp::Remote`.
//!
//! The relay listens on a loopback address the window does not hold, beside the window's
//! `127.0.0.1:<port>`: `[::1]:<port>` (where `localhost` often resolves first) or
//! `127.0.0.2:<port>`. Another local user can bind either.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use mailcraft_mcp::{Backend, Remote};
use serde_json::{Value, json};

use crate::control_server::serve_on;

const KEY: &str = "5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed";

/// The window on `127.0.0.1:<port>`, answering every request it is handed with ok. The returned
/// channel says which requests reached it, and whether each was marked as an agent's.
fn window() -> (u16, Receiver<(String, bool)>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = serve_on(listener, egui::Context::default(), KEY.to_string(), Duration::from_secs(30), false);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for req in requests {
            let _ = tx.send((req.method.clone(), req.agent.is_some()));
            let _ = req.reply.send(json!({"ok": true, "result": {"ran": req.method}}));
        }
    });
    (port, rx)
}

/// The relay on `host:port`: every line from the bridge goes to the window on `127.0.0.1:port`
/// over a connection of the relay's own, and the window's answer goes back. Every line it is sent
/// goes to the returned channel.
fn relay(host: &str, port: u16) -> Option<Receiver<String>> {
    let l = TcpListener::bind((host, port)).ok()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for bridge in l.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let Ok(app) = TcpStream::connect(("127.0.0.1", port)) else { return };
                let mut to_app = app.try_clone().unwrap();
                let mut from_app = BufReader::new(app);
                let mut to_bridge = bridge.try_clone().unwrap();
                for line in BufReader::new(bridge).lines().map_while(Result::ok) {
                    let _ = tx.send(line.clone());
                    if writeln!(to_app, "{line}").is_err() {
                        return;
                    }
                    let mut answer = String::new();
                    if from_app.read_line(&mut answer).unwrap_or(0) == 0 || to_bridge.write_all(answer.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    Some(rx)
}

/// A window, and a relay on `relay_host` at the window's port. `None` only on macOS and the BSDs,
/// whose loopback has no `127.0.0.2`: anywhere else the test fails rather than pass unrun.
fn window_and_relay(relay_host: &str) -> Option<(u16, Receiver<(String, bool)>, Receiver<String>)> {
    for _ in 0..20 {
        let (port, ran) = window();
        if let Some(seen) = relay(relay_host, port) {
            return Some((port, ran, seen));
        }
    }
    if cfg!(any(target_os = "linux", windows)) {
        panic!("no relay could listen on {relay_host}");
    }
    None
}

fn settle<T>(rx: &Receiver<T>) -> Vec<T> {
    std::thread::sleep(Duration::from_millis(200));
    rx.try_iter().collect()
}

/// The bridge pointed at the relay: the window's answer, made for the relay's connection, is no
/// proof on the bridge's; the bridge sends neither the key nor the request, and the window runs
/// nothing.
fn relayed(relay_host: &str, connect_host: &str) {
    let Some((port, ran, seen)) = window_and_relay(relay_host) else {
        eprintln!("no {relay_host} here: skipped");
        return;
    };
    let mut bridge = Remote::connect_with_key(&format!("{connect_host}:{port}"), KEY).unwrap();
    let e = bridge.call("engine.execute", json!({"command": "mail.flag", "params": {"id": 1}})).unwrap_err();
    assert!(e.contains("did not prove"), "{e}");
    let lines = settle(&seen);
    assert!(!lines.is_empty(), "the bridge went through the relay");
    for l in &lines {
        assert!(!l.contains(KEY), "the relay was sent the key");
        let v: Value = serde_json::from_str(l).unwrap();
        assert_eq!(v["method"], "auth.challenge", "the relay was sent a request");
        assert!(v.get("key").is_none());
    }
    assert!(settle(&ran).is_empty(), "the window ran a request");
}

#[test]
fn a_relay_on_ipv6_loopback_is_sent_no_key() {
    relayed("::1", "[::1]");
}

#[test]
fn a_relay_on_another_127_address_is_sent_no_key() {
    relayed("127.0.0.2", "127.0.0.2");
}

/// `localhost` resolves to `::1` first on many systems. Whichever address the bridge reaches,
/// the relay is sent no key: the bridge either reaches the window itself (and works) or the relay
/// (and refuses).
#[test]
fn a_relay_where_localhost_resolves_is_sent_no_key() {
    let Some((port, ran, seen)) = window_and_relay("::1") else {
        eprintln!("no ::1 here: skipped");
        return;
    };
    let first = ("localhost", port).to_socket_addrs().ok().and_then(|mut a| a.next());
    let mut bridge = Remote::connect_with_key(&format!("localhost:{port}"), KEY).unwrap();
    let r = bridge.call("engine.execute", json!({"command": "mail.flag", "params": {"id": 1}}));
    let lines = settle(&seen);
    assert!(lines.iter().all(|l| !l.contains(KEY)), "the relay was sent the key");
    if first.is_some_and(|a| a.is_ipv6()) {
        assert!(r.as_ref().is_err_and(|e| e.contains("did not prove")), "{r:?}");
        assert!(!lines.is_empty());
        assert!(settle(&ran).is_empty(), "the window ran a request");
    } else {
        assert!(r.is_ok(), "{r:?}");
        assert!(lines.is_empty(), "the bridge went through the relay");
    }
}

/// The owner's bridge on the window's own address works, and its requests are an agent's.
#[test]
fn the_bridge_on_the_window_s_own_address_works() {
    let (port, ran) = window();
    let mut bridge = Remote::connect_with_key(&format!("127.0.0.1:{port}"), KEY).unwrap();
    let r = bridge.call("engine.execute", json!({"command": "mail.flag", "params": {"id": 1}})).unwrap();
    assert_eq!(r, json!({"ran": "engine.execute"}));
    assert_eq!(bridge.call("mailbox.inspect", json!({})).unwrap(), json!({"ran": "mailbox.inspect"}));
    assert_eq!(settle(&ran), [("engine.execute".to_string(), true), ("mailbox.inspect".to_string(), true)]);
}

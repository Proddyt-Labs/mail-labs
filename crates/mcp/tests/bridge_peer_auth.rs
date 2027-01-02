// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The bridge makes the program on the control port prove it holds the key before it sends the
//! key or any request (AU2-V6): a listener that only took the port gets neither.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use mailcraft_mcp::{Backend, Remote};
use serde_json::{Value, json};

const KEY: &str = "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface";

/// A connection's ends as the listener sees them: the bridge's (its peer), then its own.
type Ends = (SocketAddr, SocketAddr);

/// What the real app answers to a challenge on a connection with `ends`, holding `key`.
fn prove(key: &str, n: &str, (bridge, app): Ends) -> Value {
    json!({"ok": true, "result": {"proof": mailcraft_control_key::proof::proof(key, n, bridge, app), "version": 2}})
}

/// A listener on a loopback port. Every line it receives goes to the channel; it answers a
/// challenge with `proof(nonce, ends)` and everything else with ok.
fn listener(proof: impl Fn(&str, Ends) -> Value + Send + 'static) -> (u16, Receiver<String>) {
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in l.incoming().flatten() {
            let ends = (stream.peer_addr().unwrap(), stream.local_addr().unwrap());
            let mut out = stream.try_clone().unwrap();
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let _ = tx.send(line.clone());
                let req: Value = serde_json::from_str(&line).unwrap_or_default();
                let reply = if req["method"] == "auth.challenge" {
                    proof(req["params"]["nonce"].as_str().unwrap_or(""), ends)
                } else {
                    json!({"ok": true, "result": "done"})
                };
                let mut reply = reply;
                reply["id"] = req["id"].clone();
                if writeln!(out, "{reply}").is_err() {
                    return;
                }
            }
        }
    });
    (port, rx)
}

fn seen(rx: &Receiver<String>) -> Vec<String> {
    std::thread::sleep(Duration::from_millis(200));
    rx.try_iter().collect()
}

fn refuses_and_sends_nothing(proof: impl Fn(&str, Ends) -> Value + Send + 'static) {
    let (port, rx) = listener(proof);
    let mut r = Remote::connect_with_key(&format!("127.0.0.1:{port}"), KEY).unwrap();
    let e = r.call("engine.execute", json!({"command": "mail.flag"})).unwrap_err();
    assert!(e.contains("did not prove"), "{e}");
    let lines = seen(&rx);
    assert!(!lines.is_empty() && lines.iter().all(|l| l.contains("auth.challenge")), "{lines:?}");
    assert!(lines.iter().all(|l| !l.contains(KEY) && !l.contains("engine.execute")), "{lines:?}");
}

#[test]
fn a_listener_that_cannot_prove_the_key_gets_no_key_and_no_request() {
    // Says ok with a made-up proof.
    refuses_and_sends_nothing(|_, _| json!({"ok": true, "result": {"proof": "00".repeat(32)}}));
    // Proves with some other key (another run's, or a guess).
    refuses_and_sends_nothing(|n, ends| prove("another-key", n, ends));
    // Proves the key for another connection (one it opened to the app to pass the challenge on).
    refuses_and_sends_nothing(|n, (bridge, app)| prove(KEY, n, (SocketAddr::new(bridge.ip(), bridge.port().wrapping_add(1)), app)));
    // Does not know the method.
    refuses_and_sends_nothing(|_, _| json!({"ok": false, "error": "unauthorized"}));
    // Says ok and nothing else.
    refuses_and_sends_nothing(|_, _| json!({"ok": true, "result": {}}));
}

#[test]
fn the_app_that_proves_the_key_is_sent_the_key_and_the_request() {
    let (port, rx) = listener(|n, ends| prove(KEY, n, ends));
    let mut r = Remote::connect_with_key(&format!("127.0.0.1:{port}"), KEY).unwrap();
    assert_eq!(r.call("mailbox.inspect", json!({})).unwrap(), json!("done"));
    let lines = seen(&rx);
    assert!(lines[0].contains("auth.challenge") && !lines[0].contains(KEY), "{lines:?}");
    let second: Value = serde_json::from_str(&lines[1]).unwrap();
    assert_eq!((second["method"].as_str(), second["key"].as_str()), (Some("mailbox.inspect"), Some(KEY)));
}

/// What the bridge reads from a program that has not proved itself is bounded (AU3-R3): an
/// answer to the challenge longer than 1 MiB is no proof, even with the right proof in it. That
/// program gets no key and no request, and is not asked again.
#[test]
fn an_overlong_answer_to_the_challenge_is_no_proof() {
    let (port, rx) = listener(|n, ends| {
        let mut v = prove(KEY, n, ends);
        v["result"]["pad"] = json!("x".repeat(2 << 20));
        v
    });
    let mut r = Remote::connect_with_key(&format!("127.0.0.1:{port}"), KEY).unwrap();
    let e = r.call("engine.execute", json!({"command": "mail.flag"})).unwrap_err();
    assert!(e.contains("did not prove"), "{e}");
    let lines = seen(&rx);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("auth.challenge") && !lines[0].contains(KEY), "{lines:?}");
}

/// An app of an earlier release answers with a proof over the nonce alone, and no `version`:
/// that is no proof, nothing is sent, and the error says to run the app and the bridge of the same
/// release.
#[test]
fn an_earlier_app_s_proof_is_refused_with_a_clear_error() {
    let (port, rx) = listener(|_, _| json!({"ok": true, "result": {"proof": "ab".repeat(32)}}));
    let mut r = Remote::connect_with_key(&format!("127.0.0.1:{port}"), KEY).unwrap();
    let e = r.call("engine.execute", json!({"command": "mail.flag"})).unwrap_err();
    assert!(e.contains("did not prove") && e.contains("same release"), "{e}");
    let lines = seen(&rx);
    assert!(lines.iter().all(|l| l.contains("auth.challenge") && !l.contains(KEY)), "{lines:?}");
}

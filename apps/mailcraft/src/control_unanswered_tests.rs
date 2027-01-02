// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A request the window doesn't answer: its caller is told whether it was carried out, or may have
//! been, and one it was told wasn't is never carried out after.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use mailcraft_ui_egui::ControlRequest;
use serde_json::Value;

use crate::control_server::{Waits, serve_waiting};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn boot(answer: Duration) -> (TcpStream, Receiver<ControlRequest>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let waits = Waits { first: Duration::from_secs(30), answer };
    let rx = serve_waiting(listener, egui::Context::default(), KEY.to_string(), waits, false);
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    writeln!(stream, r#"{{"id":1,"key":"{KEY}","method":"engine.execute","params":{{"command":"compose.send"}}}}"#).unwrap();
    (stream, rx)
}

/// The error a request was answered, and the code it gives for why (`reason`).
fn error(stream: &TcpStream) -> (String, String) {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!((&v["ok"], &v["id"]), (&Value::Bool(false), &Value::from(1)), "{v}");
    let text = |key: &str| v[key].as_str().unwrap_or_else(|| panic!("{key}: {v}")).to_string();
    (text("error"), text("reason"))
}

#[test]
fn a_request_the_window_never_took_in_was_not_carried_out_and_never_is() {
    let (stream, rx) = boot(Duration::from_millis(200));
    let (said, reason) = error(&stream);
    assert!(said.starts_with("timeout") && said.contains("It was not carried out"), "{said}");
    assert_eq!(reason, "notTakenIn");
    // The window comes to it now, too late.
    assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap().ticket().take());
}

#[test]
fn a_request_the_window_took_in_may_have_been_carried_out() {
    let (stream, rx) = boot(Duration::from_secs(2));
    let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(request.ticket().take());
    let (said, reason) = error(&stream);
    assert!(said.starts_with("timeout") && said.contains("It may have been carried out"), "{said}");
    assert_eq!(reason, "maybeDone");
}

#[test]
fn a_window_that_closed_says_what_became_of_it() {
    for taken in [false, true] {
        let (stream, rx) = boot(Duration::from_secs(60));
        let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        if taken {
            assert!(request.ticket().take());
        }
        drop((request, rx));
        let (said, reason) = error(&stream);
        assert!(said.starts_with("MailCraft closed before"), "{said}");
        assert_eq!(reason, if taken { "maybeDone" } else { "notTakenIn" });
        assert_eq!((said.contains("it was not carried out"), said.contains("may have been carried out")), (!taken, taken), "{said}");
    }
}

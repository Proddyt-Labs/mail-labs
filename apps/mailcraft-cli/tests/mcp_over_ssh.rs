// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `ssh HOST mailcraft-cli mcp --connect 127.0.0.1:PORT`, the way to an app on another computer
//! (`docs/control-protocol.md`, Keys): the bridge as SSH starts it, with the user's home folder and
//! nothing of the desktop's session, finds the app's key and speaks MCP over its two pipes alone.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};

use mailcraft_control_key::proof::proof;
use serde_json::{Value, json};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn the_bridge_needs_only_the_home_folder_and_two_pipes() {
    // The app's side: it proves that it holds the key, and answers one request that carries it.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (bridge, app) = (stream.peer_addr().unwrap(), stream.local_addr().unwrap());
            for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok) {
                let asked: Value = serde_json::from_str(&line).unwrap();
                let answer = match asked["params"]["nonce"].as_str() {
                    Some(nonce) => json!({"ok": true, "result": {"proof": proof(KEY, nonce, bridge, app), "version": 2}}),
                    None if asked["key"] == KEY => json!({"ok": true, "result": {"said": "by the app over there"}}),
                    None => json!({"ok": false, "error": "unauthorized"}),
                };
                writeln!(stream, "{answer}").unwrap();
            }
        }
    });
    let home = std::env::temp_dir().join(format!("mailcraft-cli-over-ssh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let settings = home.join(if cfg!(target_os = "macos") { "Library/Application Support/MailCraft" } else { ".config/mailcraft" });
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(mailcraft_control_key::key_path(&settings, port), KEY).unwrap();

    let mut bridge = Command::new(env!("CARGO_BIN_EXE_mailcraft-cli"))
        .args(["mcp", "--connect", &format!("127.0.0.1:{port}")])
        .env_clear()
        .env("HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut client = bridge.stdin.take().unwrap();
    for (id, method, params) in [
        (1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}})),
        (2, "tools/call", json!({"name": "inspect_mailbox", "arguments": {}})),
    ] {
        writeln!(client, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
    }
    drop(client);
    let out = bridge.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("by the app over there"), "{said}");
    let _ = std::fs::remove_dir_all(&home);
}

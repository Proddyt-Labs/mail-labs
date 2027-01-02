// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stdio stream is read within bounds (AU3-R4): a line over 1 MiB is answered with an error
//! that carries the request's own `id` (#1436), its rest is read past, and the next line is
//! served; what an error gives back of the client's own words is short.

use std::io::{BufRead, BufReader, Cursor};

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::server::MAX_LINE;
use crate::{Headless, Server};

fn replies_from(input: impl BufRead) -> Vec<Value> {
    let mut s = Server::new(Box::new(Headless::default()));
    let mut out = Vec::new();
    s.serve(input, &mut out).unwrap();
    String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn replies(input: Vec<u8>) -> Vec<Value> {
    replies_from(Cursor::new(input))
}

/// A request whose params take it past the bound: `{"jsonrpc":"2.0","method":"ping",<before>"params":{"pad":"x…"}<after>}`.
fn padded(before: &str, after: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","method":"ping",{before}"params":{{"pad":"{}"}}{after}}}"#, "x".repeat(MAX_LINE + 1000))
}

/// The `id` the refusal of `line` (over the bound) carries; the line after it is served as ever.
/// Read whole and three bytes at a time, so that what is looked for falls across reads.
fn id_of_refusal(line: &str) -> Value {
    let mut input = line.as_bytes().to_vec();
    input.extend_from_slice(b"\n{\"jsonrpc\":\"2.0\",\"id\":\"next\",\"method\":\"ping\"}\n");
    let whole = replies(input.clone());
    assert_eq!(whole.len(), 2, "{whole:?}");
    assert_eq!(whole[0]["error"]["code"], -32600);
    assert!(whole[0].to_string().len() < 400, "{}", whole[0]);
    assert_eq!(whole[1], json!({"jsonrpc": "2.0", "id": "next", "result": {}}));
    assert_eq!(replies_from(BufReader::with_capacity(3, Cursor::new(input))), whole);
    whole[0]["id"].clone()
}

#[test]
fn an_overlong_line_is_answered_and_the_next_one_served() {
    let big = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"ping","params":{{"pad":"{}"}}}}"#, "x".repeat(2 << 20));
    let mut input = big.into_bytes();
    input.push(b'\n');
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#);
    input.push(b'\n');
    let r = replies(input);
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!(r[0]["error"]["code"], -32600);
    // Its own id, so that the client can tell which request was refused (#1436).
    assert_eq!(r[0]["id"], 1);
    assert!(r[0]["error"]["message"].as_str().unwrap().contains("line too long"));
    assert!(r[0].to_string().len() < 300);
    assert_eq!(r[1], json!({"jsonrpc": "2.0", "id": 2, "result": {}}));
}

#[test]
fn a_line_at_the_bound_is_served_and_one_past_it_is_not() {
    let line = |pad: usize| {
        let head = r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"pad":""#;
        let tail = r#""}}"#;
        let mut l = format!("{head}{}{tail}", "x".repeat(pad - head.len() - tail.len()));
        l.push('\n');
        l.into_bytes()
    };
    // The newline counts: `MAX_LINE` bytes with it.
    let r = replies(line(MAX_LINE - 1));
    assert_eq!(r[0]["result"], json!({}), "{}", r[0]);
    let mut input = line(MAX_LINE + 1);
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n");
    let r = replies(input);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0]["error"]["code"], -32600);
    assert_eq!(r[0]["id"], 1);
    assert_eq!(r[1]["id"], 2);
    // A last line without its newline, too long: answered, and the stream ends.
    let r = replies(vec![b'x'; 3 << 20]);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["error"]["code"], -32600);
    assert_eq!(r[0]["id"], Value::Null);
    let r = replies(padded("", r#","id":3"#).into_bytes());
    assert_eq!(r.len(), 1);
    assert_eq!((&r[0]["id"], &r[0]["error"]["code"]), (&json!(3), &json!(-32600)));
}

/// A request over the bound is refused with its own `id`, wherever the line has it, so that the
/// client's call fails at once instead of waiting for an answer that never comes (#1436).
#[test]
fn an_overlong_line_is_refused_with_its_own_id() {
    // Before the params (in what is kept of the line) and after them (in what is read past).
    assert_eq!(id_of_refusal(&padded(r#""id":1,"#, "")), json!(1));
    assert_eq!(id_of_refusal(&padded("", r#","id":7"#)), json!(7));
    assert_eq!(id_of_refusal(&padded("", r#" , "id" : "call-7" "#)), json!("call-7"));
    assert_eq!(id_of_refusal(&padded(r#""id":-12.5e1,"#, "")), json!(-125.0));
    // A string id comes back as the client wrote it, escapes and all.
    assert_eq!(id_of_refusal(&padded("", r#","id":"a\"b\\c\u00e9}""#)), json!("a\"b\\cé}"));
    // The member's name is read as JSON reads it.
    assert_eq!(id_of_refusal(&padded("", r#","\u0069d":8"#)), json!(8));
    // Only the request's own: not an `id` in its params, nor one written inside a string.
    let line = format!(
        r#"{{"jsonrpc":"2.0","method":"tools/call","params":{{"id":99,"list":[{{"id":98}}],"pad":"{}\",\"id\":5"}},"id":7}}"#,
        "x".repeat(MAX_LINE + 1000)
    );
    assert_eq!(id_of_refusal(&line), json!(7));
    // Given twice: the last, as a line within the bound is read.
    assert_eq!(id_of_refusal(&padded(r#""id":1,"#, r#","id":2"#)), json!(2));
}

/// What can't be given back stays `null`, as JSON-RPC asks when the id can't be told.
#[test]
fn an_overlong_line_without_an_id_to_give_back_is_refused_with_null() {
    let long = format!(r#","id":"{}""#, "z".repeat(1000));
    let digits = format!(r#","id":{}"#, "1".repeat(1000));
    for (before, after) in [
        ("", ""),
        (r#""id":null,"#, ""),
        (r#""id":true,"#, ""),
        ("", r#","id":{"n":1}"#),
        ("", r#","id":[1]"#),
        // Longer than an error gives back of the client's words.
        ("", long.as_str()),
        ("", digits.as_str()),
        // A valid id, and then another that is not: the last counts.
        (r#""id":1,"#, r#","id":null"#),
    ] {
        assert_eq!(id_of_refusal(&padded(before, after)), Value::Null, "{before} … {}", after.get(..40).unwrap_or(after));
    }
    // An `id` only in the params, or only inside a string.
    let line = format!(r#"{{"jsonrpc":"2.0","method":"ping","params":{{"id":4,"pad":"{}"}}}}"#, "x".repeat(MAX_LINE + 1000));
    assert_eq!(id_of_refusal(&line), Value::Null);
    let line = format!(r#"{{"jsonrpc":"2.0","method":"ping","params":{{"pad":"{}\",\"id\":5"}}}}"#, "x".repeat(MAX_LINE + 1000));
    assert_eq!(id_of_refusal(&line), Value::Null);
    // A batch, and a line that isn't JSON.
    let batch = format!(r#"[{{"jsonrpc":"2.0","id":1,"method":"ping","params":{{"pad":"{}"}}}}]"#, "x".repeat(MAX_LINE + 1000));
    assert_eq!(id_of_refusal(&batch), Value::Null);
    assert_eq!(id_of_refusal(&format!(r#"x{}"id":6"#, "x".repeat(MAX_LINE + 1000))), Value::Null);
    // After the object has ended.
    assert_eq!(id_of_refusal(&padded("", r#"}, "id":6, {"#)), Value::Null);
}

/// An id is given back up to 200 bytes as written, a string's quotes included, and no further:
/// where it is in the line makes no difference.
#[test]
fn an_overlong_lines_id_is_given_back_up_to_200_bytes_as_written() {
    let refused = |id: &str| {
        let before = id_of_refusal(&padded(&format!(r#""id":{id},"#), ""));
        let after = id_of_refusal(&padded("", &format!(r#","id":{id}"#)));
        assert_eq!(before, after, "{id}");
        before
    };
    // A string of 198 characters is 200 bytes with its quotes; one more is too long.
    let s = "z".repeat(198);
    assert_eq!(refused(&json!(s).to_string()), json!(s));
    assert_eq!(refused(&json!(format!("{s}z")).to_string()), Value::Null);
    // Bytes, not characters: 99 "é" are 200 bytes with the quotes, 100 are 202.
    let s = "é".repeat(99);
    assert_eq!(refused(&json!(s).to_string()), json!(s));
    assert_eq!(refused(&json!(format!("{s}é")).to_string()), Value::Null);
    // A number of 200 digits, and of 201.
    let n = "1".repeat(200);
    let id = refused(&n);
    assert!(id.is_number(), "{id}");
    assert_eq!(id, serde_json::from_str::<Value>(&n).unwrap());
    assert_eq!(refused(&format!("{n}1")), Value::Null);
}

/// A member's name: `id` often, and names with quotes and backslashes in them.
fn any_name() -> impl Strategy<Value = String> {
    prop_oneof![Just("id".to_string()), r#"[a-z"\\]{0,3}"#]
}

/// Any JSON value, with members named `id` and strings that look like JSON to hide an id in.
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        r#"[a-z"\\:,{}\[\] é]{0,12}"#.prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            proptest::collection::vec((any_name(), inner), 0..4).prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Whatever the request's members are, and wherever its id is among them, a line over the
    /// bound is refused with the id the same request is answered with within it.
    #[test]
    fn an_overlong_line_is_refused_with_the_id_it_would_be_answered_with(
        members in proptest::collection::vec((any_name(), any_json()), 0..5),
        at in any::<proptest::sample::Index>(),
        spaced in any::<bool>(),
    ) {
        let sep = if spaced { " " } else { "" };
        let mut short = vec![r#""jsonrpc":"2.0""#.to_string(), r#""method":"ping""#.to_string()];
        short.extend(members.iter().map(|(name, value)| format!("{}{sep}:{sep}{value}", json!(name))));
        let line = |members: &[String]| format!("{{{sep}{}{sep}}}", members.join(&format!("{sep},{sep}")));
        let mut s = Server::new(Box::new(Headless::default()));
        let answered = s.handle_line(&line(&short)).map_or(Value::Null, |r| serde_json::from_str::<Value>(&r).unwrap()["id"].clone());
        let mut long = short;
        long.insert(at.index(long.len() + 1), format!(r#""pad":"{}""#, "x".repeat(MAX_LINE)));
        prop_assert_eq!(id_of_refusal(&line(&long)), answered);
    }
}

#[test]
fn a_line_that_is_not_utf8_is_answered_and_serving_goes_on() {
    let mut input = b"\xff\xfe\n".to_vec();
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n");
    let r = replies(input);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0]["error"]["code"], -32700);
    assert_eq!(r[1]["id"], 2);
}

#[test]
fn errors_give_back_little_of_the_clients_words() {
    let mut s = Server::new(Box::new(Headless::default()));
    let long = "m".repeat(100_000);
    for (method, params) in [(long.as_str(), json!({})), ("resources/read", json!({"uri": long}))] {
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
        let r: Value = serde_json::from_str(&s.handle_line(&line).unwrap()).unwrap();
        let message = r["error"]["message"].as_str().unwrap();
        assert!(message.chars().count() < 260, "{} characters", message.len());
    }
    // A tool's name and a command's id, too.
    for (name, args) in [(long.as_str(), json!({})), ("execute", json!({"command": long}))] {
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}).to_string();
        let r: Value = serde_json::from_str(&s.handle_line(&line).unwrap()).unwrap();
        // (Framed, as every error an agent is given is.)
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        let frame = crate::tools::UNTRUSTED_OPEN.len() + crate::tools::UNTRUSTED_CLOSE.len();
        assert!(text.chars().count() < 260 + frame, "{} characters", text.len());
    }
    assert_eq!(crate::server::clip("short"), "short");
    assert_eq!(crate::server::clip(&"é".repeat(300)).chars().count(), 201);
}

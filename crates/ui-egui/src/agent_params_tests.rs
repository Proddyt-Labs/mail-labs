// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window's own commands, whose documentation the engine doesn't have: a question about one
//! shows every param it names, as the engine's are held to (`said_tests.rs` there).

use mailcraft_engine::Session;
use mailcraft_engine::agent;
use serde_json::{Map, Value, json};

/// The params a documentation names: each `"key":` and `"key"?:` in it.
fn documented(text: &str) -> Vec<&str> {
    let parts: Vec<&str> = text.split('"').collect();
    (1..parts.len())
        .step_by(2)
        .filter(|i| parts.get(i + 1).is_some_and(|next| next.starts_with(':') || next.starts_with("?:")))
        .map(|i| parts[i])
        .collect()
}

#[test]
fn a_question_about_a_window_command_shows_every_param() {
    let s = Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0);
    let text = "qzx-abcdefg";
    let mut seen = 0;
    for (id, _, _, doc) in crate::UI_COMMANDS.iter().filter(|(id, ..)| agent::bind::object(id).is_some()) {
        for key in documented(doc).into_iter().filter(|key| !agent::in_words(id, key)) {
            let secret = ["password", "secret", "token"].iter().any(|name| key.to_lowercase().ends_with(name));
            let mut params = Map::new();
            params.insert(key.to_string(), json!(text));
            let what = agent::describe(&s, id, &Value::Object(params));
            let right = if secret { what.contains("(not shown)") && !what.contains(text) } else { what.contains(text) };
            assert!(right, "{id} doesn't show `{key}`: {what}");
            seen += 1;
        }
    }
    assert!(seen > 20, "{seen}");
}

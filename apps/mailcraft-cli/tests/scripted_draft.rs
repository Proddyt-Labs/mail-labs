// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A forward the CLI starts is a draft a script started (#1584): opening it later leaves the
//! original. Nothing here leaves this machine; the sample mailbox is invented.

use std::process::Command;

use mailcraft_engine::store;

fn cli() -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_mailcraft-cli"));
    cli.env("MAILCRAFT_NO_PREFS", "1");
    cli
}

#[test]
fn a_cli_forward_saved_as_a_draft_is_marked_as_started_by_a_script() {
    let dir = std::env::temp_dir().join(format!("mailcraft-cli-scripted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sample.mailcraft");
    let saved = cli().args(["run", "--sample", "--save", path.to_str().unwrap()]).output().unwrap();
    assert!(saved.status.success(), "{}", String::from_utf8_lossy(&saved.stderr));

    let opened = store::open(&path).unwrap();
    let id = opened.mailbox.messages.values().find(|m| m.body.html.as_deref().is_some_and(|h| h.contains("84.00"))).map(|m| m.id).unwrap();
    let forward = format!("mail.forward={{\"id\":{id}}}");
    let ran = cli()
        .args([
            "run",
            "--file",
            path.to_str().unwrap(),
            "--cmd",
            &forward,
            "--cmd",
            "compose.set={\"to\":\"maya@lumen.example\"}",
            "--cmd",
            "compose.saveDraft",
            "--cmd",
            "compose.close",
            "--save",
            path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));

    let opened = store::open(&path).unwrap();
    let draft = opened.mailbox.messages.values().find(|m| m.draft && m.subject.starts_with("FW:") && m.agent_started);
    assert!(draft.is_some(), "the CLI forward was saved as a draft a script started");
    let _ = std::fs::remove_dir_all(&dir);
}

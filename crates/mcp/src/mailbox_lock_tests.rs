// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The lock of the mailbox file a headless session is open from (`mcp --file`, #2184) as the
//! session moves to another mailbox, and what an agent that opens a file by its name can do to
//! that file (#2432). Every name is invented.

use std::path::{Path, PathBuf};

use mailcraft_engine::Session;
use mailcraft_engine::agent::Class;
use mailcraft_engine::mailbox_lock::{Taken, lock};
use serde_json::json;

use crate::Headless;
use crate::files::FilesDir;
use crate::tools::{Policy, call_tool};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mailcraft-mcp-lock-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sample() -> Session {
    Session::new(mailcraft_engine::sample::mailbox(1_791_993_600, 0))
}

/// A session open from the mailbox file `path`, as `mcp --file` opens one.
fn opened(path: &Path) -> Session {
    let mut s = sample();
    s.run("file.save", &json!({"path": path})).unwrap();
    assert_eq!(s.path.as_deref(), Some(path));
    s
}

/// The tool's error text, or `None` when it worked.
fn err(b: &mut Headless, pol: &Policy, name: &str, args: serde_json::Value) -> Option<String> {
    let r = call_tool(b, pol, name, &args);
    r.is_error.then(|| r.content[0]["text"].as_str().unwrap_or("").to_string())
}

/// The lock is held while the session is on the file, and goes once it opens another mailbox: the
/// session never writes the file again, and the window may have it.
#[test]
fn the_lock_goes_once_the_session_leaves_the_file() {
    let d = temp("leaves");
    let a = d.join("a.mailcraft");
    let mut b = Headless::new(opened(&a), vec![Class::Mailbox]).holding(lock(&a).unwrap());
    let pol = Policy { files: None, allow: vec![Class::Mailbox] };
    assert_eq!(lock(&a).unwrap_err(), Taken);
    // (Saving it, and a call that fails, leave the session on it.)
    assert_eq!(err(&mut b, &pol, "save_mailbox", json!({})), None);
    assert!(err(&mut b, &pol, "save_mailbox", json!({"path": a})).is_some());
    assert_eq!(lock(&a).unwrap_err(), Taken);
    assert_eq!(err(&mut b, &pol, "open_mailbox", json!({"sample": true})), None);
    assert_eq!(b.session.path, None);
    assert!(lock(&a).unwrap().is_some(), "let go of");
    let _ = std::fs::remove_dir_all(&d);
}

/// An agent can't have a copy of the mailbox written, whole or not, so none of its batches goes on
/// from a copy with something missing: the batch ends at the copy, with what comes after it not done.
#[test]
fn a_batch_ends_at_a_copy_an_agent_asks_for() {
    let d = temp("batch-copy");
    let mut b = Headless::new(sample(), Class::ALL.to_vec());
    let pol = Policy { files: Some(FilesDir::new(&d).unwrap()), allow: Class::ALL.to_vec() };
    let id = *b.session.mailbox.messages.keys().next().unwrap();
    for copy in [json!({"path": "backup.mailcraft"}), json!({})] {
        let commands = json!([{"command": "file.saveAs", "params": copy}, {"command": "mail.deletePermanently", "params": {"id": id}}]);
        assert!(err(&mut b, &pol, "batch", json!({"commands": commands})).is_some(), "{copy}");
        assert!(b.session.mailbox.message(id).is_some(), "{copy}");
    }
    // (On Windows the folder holds an empty file of MailCraft's own while it is in use: `mailcraft_engine::within`.)
    drop(pol);
    let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(left.is_empty(), "{left:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A mailbox an agent opens by name is read in as bytes: saving it then writes no file, that one
/// included, and a save to it by name is refused. (So the session holds no file but the one it
/// was started on.)
#[test]
fn a_mailbox_an_agent_opens_by_name_is_never_written() {
    let d = temp("by-name");
    let x = d.join("x.mailcraft");
    // (One self-contained file, the form that can be read in as bytes.)
    let mut owner = sample();
    owner.run("file.saveAs", &json!({"path": x})).unwrap();
    let before = std::fs::read(&x).unwrap();
    let mut b = Headless::new(sample(), vec![Class::Mailbox]);
    let pol = Policy { files: Some(FilesDir::new(&d).unwrap()), allow: vec![Class::Mailbox] };
    assert_eq!(err(&mut b, &pol, "open_mailbox", json!({"path": "x.mailcraft"})), None);
    assert_eq!(b.session.path, None);
    b.session.mailbox.accounts[0].name = "Edited by the agent".into();
    b.session.mailbox_changed();
    assert_eq!(err(&mut b, &pol, "save_mailbox", json!({})), None);
    let why = err(&mut b, &pol, "save_mailbox", json!({"path": "x.mailcraft"})).unwrap_or_default();
    assert!(why.contains("the owner's to open and save"), "{why}");
    assert_eq!(std::fs::read(&x).unwrap(), before);
    let _ = std::fs::remove_dir_all(&d);
}

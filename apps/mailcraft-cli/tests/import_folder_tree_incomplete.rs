// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `mailcraft-cli run` with `file.importFolderTree` (#3368): a tree that came in whole exits with 0;
//! one that something was left out of (here a folder nested too deeply) says so on the error stream
//! and exits with an error, though what could come in did, so that a script never takes it for
//! complete. Synthetic mail at `example.org`.
#![cfg(not(target_arch = "wasm32"))]

use std::path::PathBuf;
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mailcraft-cli-tree-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const MBOX: &str = "From a@example.org Mon Oct 12 10:00:00 2026\nFrom: a@example.org\nTo: b@example.org\nSubject: Hello\nMessage-ID: <hello@example.org>\nDate: Mon, 12 Oct 2026 10:00:00 +0000\n\nBody\n";

fn run(root: &std::path::Path) -> std::process::Output {
    let cmd = format!("file.importFolderTree={{\"path\":{}}}", serde_json::to_string(&root.to_string_lossy()).unwrap());
    Command::new(env!("CARGO_BIN_EXE_mailcraft-cli"))
        .env("MAILCRAFT_NO_PREFS", "1")
        .args(["run", "--sample", "--cmd", &cmd, "--print"])
        .output()
        .unwrap()
}

/// What the command printed, with the white space of its layout taken out.
fn squeezed(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).split_whitespace().collect()
}

#[test]
fn an_incomplete_tree_exits_with_an_error_and_a_whole_one_with_none() {
    let dir = scratch("exit");
    let root = dir.join("Mail");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("Inbox"), MBOX).unwrap();
    let whole = run(&root);
    assert!(whole.status.success(), "{}", String::from_utf8_lossy(&whole.stderr));
    assert!(squeezed(&whole).contains("\"stopped\":false"));

    let deep = root.join("a/b/c/d/e/f/g/h/i/j/k/l/m/n");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("Lost"), MBOX).unwrap();
    let part = run(&root);
    assert!(!part.status.success(), "an incomplete import must not exit with 0");
    let said = String::from_utf8_lossy(&part.stderr);
    assert!(said.contains("not all of the folder was imported"), "{said}");
    assert!(squeezed(&part).contains("\"stopped\":true"));
    // Only looked at, it says the same and is no failure.
    let cmd = format!("file.importFolderTree={{\"path\":{},\"dryRun\":true}}", serde_json::to_string(&root.to_string_lossy()).unwrap());
    let look = Command::new(env!("CARGO_BIN_EXE_mailcraft-cli"))
        .env("MAILCRAFT_NO_PREFS", "1")
        .args(["run", "--sample", "--cmd", &cmd, "--print"])
        .output()
        .unwrap();
    assert!(look.status.success() && squeezed(&look).contains("\"stopped\":true"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The content folder of a mailbox whose file isn't there now (moved aside, say) is not a failed
/// import's to clear away.
#[test]
fn a_failed_import_leaves_the_content_of_a_mailbox_file_moved_aside() {
    let dir = scratch("aside");
    let (file, aside) = (dir.join("m.mailcraft"), dir.join("aside"));
    let mail = dir.join("one.mbox");
    std::fs::write(&mail, MBOX.replace("Body", &"A line of the letter.\n".repeat(400))).unwrap();
    let import = |from: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_mailcraft-cli")).env("MAILCRAFT_NO_PREFS", "1").arg("import").arg(&file).arg(from).output().unwrap()
    };
    assert!(import(&mail).status.success());
    std::fs::rename(&file, &aside).unwrap();
    assert!(!import(&dir.join("gone.mbox")).status.success());
    std::fs::rename(&aside, &file).unwrap();
    let open = mailcraft_engine::io::open_path(&file).unwrap();
    assert!(open.messages.values().next().unwrap().body.text.contains("A line of the letter."), "its content is there");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An Encrypted message too large to be kept as it came could never be opened: it is left out, and
/// the exit code says so (#3366), for `import`, `convert` and a folder alike.
#[test]
fn an_encrypted_message_with_no_room_is_left_out_and_is_an_error() {
    let dir = scratch("sealed");
    let root = dir.join("Mail");
    std::fs::create_dir_all(&root).unwrap();
    let line = format!("{}\n", "A".repeat(76));
    let sealed = format!(
        "From a@example.org Mon Oct 12 10:00:00 2026\nFrom: a@example.org\nSubject: Sealed\nMIME-Version: 1.0\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"e\"\n\n--e\nContent-Type: application/pgp-encrypted\n\nVersion: 1\n--e\nContent-Type: application/octet-stream\n\n-----BEGIN PGP MESSAGE-----\n\n{}-----END PGP MESSAGE-----\n--e--\n\n",
        line.repeat((64 << 20) / line.len() + 1)
    );
    let mail = root.join("old.mbox");
    std::fs::write(&mail, format!("{MBOX}\n{sealed}")).unwrap();
    let (file, copy) = (dir.join("m.mailcraft"), dir.join("copy.mbox"));
    for (command, args) in [("import", [&file, &mail]), ("convert", [&mail, &copy])] {
        let out = Command::new(env!("CARGO_BIN_EXE_mailcraft-cli")).env("MAILCRAFT_NO_PREFS", "1").arg(command).args(args).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains("1 encrypted message(s) left out"), "{command}: {said}");
    }
    assert_eq!(mailcraft_engine::io::open_path(&file).unwrap().messages.len(), 1, "the other one is in");
    assert!(std::fs::read_to_string(&copy).unwrap().contains("Subject: Hello"));
    let tree = run(&root);
    let said = String::from_utf8_lossy(&tree.stderr);
    assert!(!tree.status.success() && said.contains("1 encrypted message(s) left out"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

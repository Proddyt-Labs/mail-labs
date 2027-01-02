// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every command that saves over a mailbox file takes its lock first, as the window and
//! `mcp --file` do (#2184, #2432): while the window holds the file, each is refused before it reads
//! anything, and the file stays as the window saved it.

use std::process::Command;

fn cli() -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_mailcraft-cli"));
    cli.env("MAILCRAFT_NO_PREFS", "1");
    cli
}

const HELD: &str = "open in MailCraft or in another MCP server";

#[test]
fn commands_that_save_over_a_held_mailbox_are_refused() {
    let dir = std::env::temp_dir().join(format!("mailcraft-saves-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.mailcraft");
    let f = file.to_str().unwrap();
    let other = dir.join("o.mailcraft");
    let o = other.to_str().unwrap();
    // (No accounts but the local one: `sync` asks nothing of any server, whatever it does.)
    assert!(cli().args(["run", "--save", f]).output().unwrap().status.success());
    assert!(cli().args(["run", "--save", o]).output().unwrap().status.success());
    let before = std::fs::read(&file).unwrap();
    // (The window, holding the file.)
    let held = mailcraft_engine::mailbox_lock::lock(&file).unwrap();
    assert!(held.is_some());

    let named = serde_json::to_string(f).unwrap();
    let save_as = format!("file.saveAs={{\"path\":{named}}}");
    let open = format!("file.open={{\"path\":{named}}}");
    let dotted = dir.join("sub/../m.mailcraft");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    // (An import of an mbox file or a folder of them writes content beside the open mailbox.)
    let mail = dir.join("Mail");
    std::fs::create_dir_all(&mail).unwrap();
    std::fs::write(mail.join("Inbox"), "From a@example.org Mon Oct 12 10:00:00 2026\nSubject: Hello\n\nBody\n").unwrap();
    let import = format!("file.import={{\"path\":{}}}", serde_json::to_string(&mail.join("Inbox")).unwrap());
    let tree = format!("file.importFolderTree={{\"path\":{}}}", serde_json::to_string(&mail).unwrap());
    let look = tree.replace('}', ",\"dryRun\":true}");
    // (Any file by its path: what it is goes by the name the command is given too, and an earlier
    // command may write it.)
    std::fs::copy(mail.join("Inbox"), dir.join("archive.eml")).unwrap();
    let called = format!("file.import={{\"path\":{},\"name\":\"archive.mbox\"}}", serde_json::to_string(&dir.join("archive.eml")).unwrap());
    let later = serde_json::to_string(&dir.join("later")).unwrap();
    let (export, import_later) = (format!("file.exportFolder={{\"path\":{later}}}"), format!("file.import={{\"path\":{later}}}"));
    let message = format!("file.import={{\"path\":{}}}", serde_json::to_string(&dir.join("archive.eml")).unwrap());
    let refused: Vec<Vec<&str>> = vec![
        vec!["run", "--file", f, "--cmd", &called],
        vec!["run", "--file", f, "--cmd", &message],
        vec!["run", "--file", f, "--cmd", &export, "--cmd", &import_later],
        vec!["run", "--file", f, "--cmd", &import],
        vec!["run", "--file", f, "--cmd", &tree, "--save", o],
        vec!["sync", f],
        vec!["import", f, "one.eml"],
        vec!["import-pst", f, "old.pst"],
        // The steps in #2432.
        vec!["run", "--file", f, "--cmd", "mail.markAllRead", "--cmd", "file.save"],
        vec!["run", "--sample", "--cmd", &save_as],
        vec!["run", "--file", o, "--cmd", &open, "--cmd", "mail.markAllRead", "--cmd", "file.save"],
        vec!["run", "--file", f, "--save", f],
        vec!["run", "--file", o, "--save", dotted.to_str().unwrap()],
    ];
    for args in &refused {
        let out = cli().args(args).output().unwrap();
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && why.contains(HELD), "{args:?}: {why}");
    }
    assert_eq!(std::fs::read(&file).unwrap(), before, "as the window saved it");

    // What only reads it, or saves somewhere else, isn't in the way. (The `.pst` isn't there:
    // only counting it, the import fails for that alone.)
    for args in [
        vec!["run", "--file", f, "--cmd", "file.info"],
        vec!["run", "--file", f, "--cmd", &look],
        vec!["run", "--sample", "--cmd", &import],
        vec!["run", "--file", f, "--save", o],
        vec!["run", "--file", f, "--cmd", "file.saveAs={\"path\":\"elsewhere.mailcraft\"}"],
        vec!["import-pst", "--dry-run", f, "old.pst"],
    ] {
        let out = cli().current_dir(&dir).args(&args).output().unwrap();
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(!why.contains(HELD) && (out.status.success() || args[0] == "import-pst"), "{args:?}: {why}");
    }
    assert_eq!(std::fs::read(&file).unwrap(), before);

    drop(held);
    assert!(cli().args(["run", "--file", f, "--cmd", "file.save"]).output().unwrap().status.success(), "let go of");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run that saves one file under two spellings takes its lock once: a second lock of the same
/// file would be refused, and the run with it. (Where names ignore case, as on macOS and Windows
/// as they come, `A.mailcraft` and `a.mailcraft` are one file; elsewhere they are two, each with
/// its own lock, and the run goes through as well. CodeRabbit on #2445.)
#[test]
fn a_file_saved_under_two_spellings_is_locked_once() {
    let dir = std::env::temp_dir().join(format!("mailcraft-saves-lock-twice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let file = dir.join("A.mailcraft");
    let f = file.to_str().unwrap();
    assert!(cli().args(["run", "--save", f]).output().unwrap().status.success());
    for other in [dir.join("a.mailcraft"), dir.join("sub/../A.mailcraft")] {
        let args = ["run", "--file", f, "--cmd", "file.save", "--save", other.to_str().unwrap()];
        let out = cli().args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

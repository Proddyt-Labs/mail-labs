// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `mcp --file` takes the mailbox's lock for as long as it serves (#2184): a second one, or a
//! `run --save` over the same file, is refused at once; the lock goes when the client hangs up.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn cli() -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_mailcraft-cli"));
    cli.env("MAILCRAFT_NO_PREFS", "1");
    cli
}

#[test]
fn a_second_mcp_on_a_held_file_is_refused_and_the_lock_goes_with_the_first() {
    let dir = std::env::temp_dir().join(format!("mailcraft-mcp-lock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.mailcraft");
    let file_arg = file.to_str().unwrap();
    assert!(cli().args(["run", "--sample", "--save", file_arg]).output().unwrap().status.success());

    let mut first = cli().args(["mcp", "--file", file_arg]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = first.stdin.take().unwrap();
    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n").unwrap();
    stdin.flush().unwrap();
    // An answer says the server is up, and so holds the lock.
    let mut line = String::new();
    BufReader::new(first.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert!(line.contains("\"id\":1"), "{line}");

    let second = cli().args(["mcp", "--file", file_arg]).stdin(Stdio::null()).output().unwrap();
    assert!(!second.status.success());
    let why = String::from_utf8_lossy(&second.stderr);
    assert!(why.contains("open in MailCraft or in another MCP server") && why.contains("--connect"), "{why}");
    let saved = cli().args(["run", "--file", file_arg, "--save", file_arg]).output().unwrap();
    assert!(!saved.status.success(), "run over the held file is refused too");
    let dotted = dir.join("sub/../m.mailcraft");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    assert!(
        !cli().args(["run", "--file", file_arg, "--save", dotted.to_str().unwrap()]).output().unwrap().status.success(),
        "another spelling of the file"
    );
    // Another file, and a run that saves elsewhere, are not in the way.
    let other = dir.join("o.mailcraft");
    assert!(cli().args(["run", "--file", file_arg, "--save", other.to_str().unwrap()]).output().unwrap().status.success());

    drop(stdin); // the client hangs up
    assert!(first.wait().unwrap().success());
    assert!(cli().args(["mcp", "--file", file_arg]).stdin(Stdio::null()).output().unwrap().status.success(), "lock released");
    let _ = std::fs::remove_dir_all(&dir);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An encrypted mailbox opens with `--recovery-key-file`, from a file or standard input, stays
//! encrypted when it is saved, and without the key is refused with nothing written.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use mailcraft_engine::store::convert::{ConvertProgress, encrypt};
use mailcraft_engine::store::seal::{MailboxId, MailboxKey};

fn cli(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mailcraft-cli"))
        .env("MAILCRAFT_NO_PREFS", "1")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // (One that is refused may be gone before it reads.)
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn an_encrypted_mailbox_opens_with_its_recovery_key_and_not_without() {
    let dir = std::env::temp_dir().join(format!("mailcraft-cli-encrypted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let mut mb = mailcraft_model::Mailbox::with_local_account("Avery Quinn", "avery@example.org");
    let folder = mb.inbox().unwrap();
    mb.add_message(mailcraft_model::Message { folder, subject: "Harbour plans".into(), ..Default::default() }).unwrap();
    mailcraft_engine::store::save(&file, &mb).unwrap();
    let key = MailboxKey::random().unwrap();
    encrypt(&file, MailboxId::random().unwrap(), &key, &Default::default(), &ConvertProgress::default()).unwrap();
    let before = std::fs::read(&file).unwrap();
    let path = file.to_str().unwrap();
    let recovery = key.recovery();

    for args in [
        &["list", path][..],
        &["run", "--file", path, "--cmd", "mail.markAllRead", "--save", path],
        &["mcp", "--file", path],
        &["import", path, path],
    ] {
        let out = cli(args, "");
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && why.contains("--recovery-key-file"), "{args:?}: {why}");
    }
    let wrong = MailboxKey::random().unwrap().recovery();
    let out = cli(&["list", path, "--recovery-key-file", "-"], &wrong);
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && why.contains("isn't the key") && !why.contains(wrong.as_str()), "{why}");
    let out = cli(&["list", path, "--recovery-key-file", "-"], &recovery[..40]);
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && !why.contains(&recovery[..4]), "{why}");
    assert!(!cli(&["mcp", "--file", path, "--recovery-key-file", "-"], &recovery).status.success());
    assert_eq!(std::fs::read(&file).unwrap(), before);

    let out = cli(&["list", path, "--recovery-key-file", "-"], &format!("{}\n", *recovery));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Harbour plans"), "{}", String::from_utf8_lossy(&out.stderr));
    // Saved over itself it stays encrypted; what is exported is in the clear.
    let key_file = dir.join("key.txt");
    std::fs::write(&key_file, recovery.as_bytes()).unwrap();
    let key_file = key_file.to_str().unwrap();
    let out = cli(&["--recovery-key-file", key_file, "run", "--file", path, "--cmd", "mail.markAllRead", "--save", path], "");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let after = std::fs::read(&file).unwrap();
    assert!(after != before && after.starts_with(b"MailCraft sealed"));
    let plain = dir.join("plain.mailcraft");
    let plain = plain.to_str().unwrap();
    assert!(cli(&["convert", path, plain, "--recovery-key-file", key_file], "").status.success());
    assert!(String::from_utf8_lossy(&cli(&["list", plain], "").stdout).contains("Harbour plans"));
    let _ = std::fs::remove_dir_all(&dir);
}

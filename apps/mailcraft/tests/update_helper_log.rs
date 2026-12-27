// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The copy of the program that installs an update keeps its own log (#3045): it ends before the
//! program's own log file would be opened, and has no window or terminal to say anything in.

use std::process::Command;

#[test]
fn a_restart_that_fails_after_an_update_is_in_the_helpers_log() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let settings = if cfg!(target_os = "macos") { root.join("Library/Application Support/MailCraft") } else { root.join("mailcraft") };
    std::fs::create_dir_all(settings.join("logs")).unwrap();
    std::fs::write(settings.join("logs/mailcraft.log"), "the program's own").unwrap();
    // No such installer, and no such program to start after it.
    let status = Command::new(env!("CARGO_BIN_EXE_mailcraft"))
        .args(["--finish-update".into(), root.join("gone.msi").into_os_string()])
        .args([&"0".repeat(64), "0.4.3", "0.5.0", "forward"])
        .arg(root.join("gone-program"))
        .envs(["HOME", "XDG_CONFIG_HOME", "APPDATA"].map(|name| (name, root)))
        .env_remove("MAILCRAFT_NO_PREFS")
        .env_remove("RUST_LOG")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    let log = std::fs::read_to_string(settings.join("update-helper/mailcraft.log")).unwrap();
    assert!(log.contains("the installer wasn't run"), "{log}");
    assert!(log.contains("couldn't be started again after the update") && log.contains("OS error 2"), "{log}");
    assert_eq!(std::fs::read_to_string(settings.join("logs/mailcraft.log")).unwrap(), "the program's own");
}

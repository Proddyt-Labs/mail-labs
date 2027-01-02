// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `mailcraft-cli convert` says which events of a calendar file it couldn't keep whole.

use std::process::Command;

#[test]
fn a_rule_that_is_lost_in_a_conversion_is_said() {
    let dir = std::env::temp_dir().join(format!("mailcraft-cli-convert-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let said = |rule: &str| {
        let (from, to) = (dir.join("from.ics"), dir.join("to.ics"));
        let event =
            format!("BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261113T100000Z\r\nDTEND:20261113T110000Z\r\nRRULE:{rule}\r\nSUMMARY:Club\r\nEND:VEVENT");
        std::fs::write(&from, format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{event}\r\nEND:VCALENDAR\r\n")).unwrap();
        let out =
            Command::new(env!("CARGO_BIN_EXE_mailcraft-cli")).env("MAILCRAFT_NO_PREFS", "1").arg("convert").args([&from, &to]).output().unwrap();
        assert!(out.status.success() && to.exists(), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    let lost = said("FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13");
    assert!(lost.contains("Club: shown on the first day only."), "{lost}");
    let kept = said("FREQ=MONTHLY");
    assert!(!kept.contains("Club") && kept.contains("wrote "), "{kept}");
    let _ = std::fs::remove_dir_all(&dir);
}

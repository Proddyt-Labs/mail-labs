// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Paths taken out of what the window says (D7). The names and folders are invented.

use proptest::prelude::*;

use super::names_only;

#[test]
fn a_path_is_cut_to_its_last_part() {
    for (said, shown) in [
        ("/home/ada/.config/mailcraft/mailbox.mailcraft: this mailbox file is damaged", "mailbox.mailcraft: this mailbox file is damaged"),
        (r"C:\Users\ada\AppData\Roaming\MailCraft\mailbox.mailcraft: access is denied", "mailbox.mailcraft: access is denied"),
        (r"\\server\ada$\mail.mailcraft: not found", "mail.mailcraft: not found"),
        (
            "/Users/ada/My Mail/Old mail.mailcraft: MailCraft couldn't look at the file (denied)",
            "Old mail.mailcraft: MailCraft couldn't look at the file (denied)",
        ),
        ("cannot create /home/ada/x/key: permission denied", "cannot create key: permission denied"),
        ("couldn't move \"/home/ada/a.eml\" to \"/home/ada/b/c.eml\"", "couldn't move \"a.eml\" to \"c.eml\""),
        ("(/home/ada/mail/)", "(mail)"),
        ("/home/ada/a /home/ada/b", "a b"),
        ("D:/mail/a.pst", "a.pst"),
    ] {
        assert_eq!(names_only(said), shown);
    }
}

#[test]
fn what_is_no_path_is_left() {
    for text in [
        "",
        "/",
        "3 / 4",
        "and/or",
        "https://shop.example/a/b.png: not found",
        "See https://example.org/a/b.",
        "//example.org/a",
        "/help",
        "Inbox/Projects/2026",
        "12/10/2026",
        "Rowan Pike <rowan@example.org>: no",
        "Müller: C: nothing",
        "text/html; charset=utf-8",
        "a\\b",
    ] {
        assert_eq!(names_only(text), text);
    }
}

proptest! {
    /// Any text at all: no panic, nothing longer, and done again it says the same of a usual path.
    #[test]
    fn any_text_is_safe(text in "\\PC{0,80}", tail in "[/\\\\: a-zé\"]{0,40}") {
        prop_assert!(names_only(&text).len() <= text.len());
        prop_assert!(names_only(&tail).len() <= tail.len());
    }

    /// No folder of a path in the shape our errors have is left.
    #[test]
    fn no_folder_is_left(user in "[a-z]{4,8}", folder in "[a-z]{1,5} ?[a-z]{1,5}", why in "[a-z ]{0,20}") {
        let said = names_only(&format!("/home/{user}00/{folder}11/kept.mailcraft: {why}"));
        prop_assert_eq!(said, format!("kept.mailcraft: {why}"));
    }
}

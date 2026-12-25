// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which mailboxes the server itself says are for a standard job ([`designated`]).

use super::*;

fn mailbox(name: &str, flags: &[&str]) -> Mailbox {
    Mailbox { name: name.into(), raw: name.into(), delimiter: Some('/'), flags: flags.iter().map(|f| f.to_string()).collect() }
}

#[test]
fn only_the_inbox_and_a_flagged_mailbox_are_the_servers_word_for_a_job() {
    let list = [
        mailbox("INBOX", &[]),
        mailbox("Spam", &["\\HasNoChildren", "\\Junk"]),
        mailbox("Sent", &[]),
        mailbox("Ablage", &["\\ARCHIVE"]),
        mailbox("Projects", &[]),
    ];
    let theirs: Vec<(&str, bool)> = plan(&list, &[]).into_iter().map(|(m, kind)| (m.name.as_str(), designated(m, kind))).collect();
    assert_eq!(theirs, [("INBOX", true), ("Spam", true), ("Sent", false), ("Ablage", true), ("Projects", false)]);
    // A flag for another job than the one the plan gave isn't it either.
    assert!(!designated(&mailbox("Spam", &["\\Junk"]), FolderKind::Archive));
    assert!(!designated(&mailbox("Spam", &["\\Junk"]), FolderKind::Custom));
}

/// #1700: the junk flag of servers older than RFC 6154 (`\Spam`) marks the junk folder too, and
/// beats a folder merely named so.
#[test]
fn the_older_spam_flag_marks_the_junk_folder() {
    let list = [mailbox("Junk E-mail", &[]), mailbox("Bulk", &["\\Spam"])];
    let kinds: Vec<(&str, FolderKind)> = plan(&list, &[]).into_iter().map(|(m, kind)| (m.name.as_str(), kind)).collect();
    assert_eq!(kinds, [("Bulk", FolderKind::Junk), ("Junk E-mail", FolderKind::Custom)]);
    assert!(designated(&list[1], FolderKind::Junk));
}

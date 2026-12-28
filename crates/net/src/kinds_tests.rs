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

fn planned_names(list: &[Mailbox], tied: &[(&str, FolderKind)], others: &Others) -> Vec<(String, FolderKind)> {
    plan_for(list, tied, others).into_iter().map(|(m, kind)| (m.name.clone(), kind)).collect()
}

/// #2854: a view an ordinary folder here follows is still planned, as an ordinary folder: not
/// given a job by its flags or its name. The flags are matched in any case.
#[test]
fn a_followed_view_stays_planned_as_an_ordinary_folder() {
    let list = [
        mailbox("Archive", &["\\aLL"]),
        mailbox("Sent", &["\\flagged", "\\Sent"]),
        mailbox("Junk", &["\\IMPORTANT"]),
        mailbox("Unfollowed", &["\\All"]),
    ];
    let tied = [("Archive", FolderKind::Custom), ("Sent", FolderKind::Custom), ("Junk", FolderKind::Custom)];
    assert_eq!(
        planned_names(&list, &tied, &Others::default()),
        [("Archive", FolderKind::Custom), ("Sent", FolderKind::Custom), ("Junk", FolderKind::Custom)].map(|(n, k)| (n.to_string(), k))
    );
}

/// #2854: Gmail's All Mail, followed by the Archive folder here, is left out as before: the
/// same for every standard job. Where two folders here follow a view, the first says which.
#[test]
fn a_view_a_standard_folder_follows_is_left_out() {
    let list = [mailbox("[Gmail]/All Mail", &["\\All"])];
    for kind in FolderKind::STANDARD {
        let tied = [("[Gmail]/All Mail", kind), ("[Gmail]/All Mail", FolderKind::Custom)];
        assert_eq!(planned_names(&list, &tied, &Others::default()), [], "{kind:?}");
    }
}

/// #2854: a view in another's namespace is left out even when a folder here has its path, such
/// as the one that only holds the folders under it.
#[test]
fn a_view_of_anothers_is_left_out() {
    let list = [mailbox("shared/All", &["\\All"]), mailbox("shared/All/Old", &[])];
    let others = Others { prefixes: vec![("shared/".to_string(), Some('/'))] };
    assert_eq!(planned_names(&list, &[("shared/All", FolderKind::Custom)], &others), [("shared/All/Old".to_string(), FolderKind::Custom)]);
}

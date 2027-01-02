// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1700: the account's Sent, Deleted and Junk folders are the server's own, as it marks them
//! (RFC 6154), also on a server that marks them only when asked (`RETURN (SPECIAL-USE)`), and
//! never a second set made beside them.

use super::*;
use mailcraft_model::sync::ImapPlace;

/// The local Sent and Junk folders of [`local_folders`] (Deleted is [`DELETED`]).
const SENT: Id = 102;
const JUNK: Id = 105;

/// A server whose own folders have other names than the ones another program made beside them
/// (listed first), and that marks its own only for a LIST that asks.
fn marked_when_asked() -> ImapWorld {
    let mut world = imap_world();
    world.mailboxes = vec![
        mailbox("INBOX", "\\HasNoChildren", 11, vec![message(1, "", "One"), message(2, "", "Two")]),
        mailbox("Sent Items", "\\HasNoChildren", 21, Vec::new()),
        mailbox("Junk E-mail", "\\HasNoChildren", 22, Vec::new()),
        mailbox("Gesendet", "\\HasNoChildren \\Sent", 31, Vec::new()),
        mailbox("Papierkorb", "\\HasNoChildren \\Trash", 32, Vec::new()),
        mailbox("Spam", "\\HasNoChildren \\Junk", 33, Vec::new()),
    ];
    (world.can_move, world.uidplus, world.special_use_on_request) = (true, true, true);
    world
}

fn remote_of(folders: &[FolderState], id: Id) -> &str {
    folders.iter().find(|f| f.id == id).map_or("", |f| f.remote.as_str())
}

/// A move into local folder `to_folder` as the engine words it: to the mailbox it follows, or,
/// when it follows none, made under its own name at the top.
fn into(folders: &[FolderState], uid: u32, to_folder: Id, name: &str) -> RemoteOp {
    let remote = remote_of(folders, to_folder);
    let create = if remote.is_empty() { vec![name.to_string()] } else { Vec::new() };
    RemoteOp::Move { message: 900 + u64::from(uid), from: "INBOX".into(), uid, to: remote.into(), to_folder, create, message_id: String::new() }
}

#[test]
fn the_folders_a_server_marks_only_when_asked_are_the_accounts() {
    let imap = Fake::imap(marked_when_asked());
    let first = sync(&request(account(Some(&imap), None), local_folders()));
    assert_eq!(first.errors, Vec::<String>::new());
    let folders = applied(&local_folders(), &first);
    assert_eq!(
        [remote_of(&folders, SENT), remote_of(&folders, DELETED), remote_of(&folders, JUNK)],
        ["Gesendet", "Papierkorb", "Spam"],
        "the server's own folders, not the ones named alike, and none left without its folder"
    );
    // The other program's folders are still there, as ordinary ones.
    assert!(first.listed.iter().any(|f| f.remote == "Sent Items" && f.kind == FolderKind::Custom));
    assert!(first.listed.iter().any(|f| f.remote == "Junk E-mail" && f.kind == FolderKind::Custom));

    // Deleting and junking a message go into those folders: nothing is made beside them.
    let folders = without(folders, "INBOX", &[1, 2]);
    let ops = vec![into(&folders, 1, DELETED, "Deleted Items"), into(&folders, 2, JUNK, "Junk Email")];
    let result = sync(&pushing(&imap, &folders, ops));
    assert_eq!(result.errors, Vec::<String>::new());
    assert_eq!(sent(&imap, "CREATE"), 0);
    assert_eq!((server_uids(&imap, "Papierkorb"), server_uids(&imap, "Spam")), (vec![1], vec![1]));
}

#[test]
fn a_server_that_wont_be_asked_is_listed_as_before() {
    let mut world = marked_when_asked();
    world.answers = vec![("RETURN (SPECIAL-USE)".into(), "{tag} BAD unknown LIST option\r\n".into())];
    let imap = Fake::imap(world);
    let first = sync(&request(account(Some(&imap), None), local_folders()));
    assert_eq!(first.errors, Vec::<String>::new());
    let folders = applied(&local_folders(), &first);
    // Without the marks, the well-known names say it, the first listed of each kind.
    assert_eq!([remote_of(&folders, SENT), remote_of(&folders, JUNK)], ["Sent Items", "Junk E-mail"]);
}

#[test]
fn an_account_keeps_the_folders_it_already_follows() {
    // Set up before the server's marks were asked for: Sent and Junk follow the folders named alike.
    let imap = Fake::imap(marked_when_asked());
    let mut folders = local_folders();
    for (id, remote) in [(SENT, "Sent Items"), (JUNK, "Junk E-mail")] {
        folders.iter_mut().find(|f| f.id == id).unwrap().remote = remote.into();
    }
    let result = sync(&request(account(Some(&imap), None), folders.clone()));
    assert_eq!(result.errors, Vec::<String>::new());
    let after = applied(&folders, &result);
    // Nothing changes job, and nothing moves; the folder that followed nothing gets the server's own.
    assert_eq!([remote_of(&after, SENT), remote_of(&after, JUNK), remote_of(&after, DELETED)], ["Sent Items", "Junk E-mail", "Papierkorb"]);
    assert!(result.listed.iter().any(|f| f.remote == "Gesendet" && f.kind == FolderKind::Custom));
    assert_eq!(changes(&imap), Vec::<String>::new());
}

#[test]
fn a_standard_folder_that_follows_nothing_yet_never_makes_a_second_one() {
    // The server had no trash when the account was set up; another program has made one since,
    // which the server marks by its name only. A deletion made here meanwhile goes into it, and
    // no "Deleted Items" is made beside it.
    let mut world = marked_when_asked();
    world.special_use_on_request = false;
    world.mailboxes.retain(|m| m.raw != "Papierkorb");
    let imap = Fake::imap(world);
    let first = sync(&request(account(Some(&imap), None), local_folders()));
    let folders = without(applied(&local_folders(), &first), "INBOX", &[1]);
    assert_eq!(remote_of(&folders, DELETED), "");
    imap.world().mailboxes.push(mailbox("Trash", "\\HasNoChildren", 34, Vec::new()));
    let ops = vec![into(&folders, 1, DELETED, "Deleted Items")];
    let result = sync(&pushing(&imap, &folders, ops));
    assert_eq!(result.errors, Vec::<String>::new());
    assert_eq!(sent(&imap, "CREATE"), 0);
    assert_eq!(server_uids(&imap, "Trash"), [1]);
    assert_eq!(result.created, [Created { folder: DELETED, remote: "Trash".into() }]);
}

#[test]
fn a_folder_made_for_the_job_by_a_run_cut_off_keeps_its_mail() {
    // A run cut off on an older version made "Deleted Items" for the Deleted folder, which followed
    // nothing, and moved a message there; its answer was never kept. The server has a trash of
    // its own by now. The Deleted folder follows "Deleted Items", where its mail is, not the trash.
    let mut world = marked_when_asked();
    world.special_use_on_request = false;
    world.mailboxes.retain(|m| m.raw != "Papierkorb");
    let imap = Fake::imap(world);
    let first = sync(&request(account(Some(&imap), None), local_folders()));
    let folders = without(applied(&local_folders(), &first), "INBOX", &[1]);
    assert_eq!(remote_of(&folders, DELETED), "");
    {
        let mut world = imap.world();
        let moved = world.mailbox("INBOX").messages.remove(0);
        // The trash listed first: by name, the job is its.
        world.mailboxes.push(mailbox("Trash", "\\HasNoChildren", 34, Vec::new()));
        world.mailboxes.push(mailbox("Deleted Items", "\\HasNoChildren", 35, vec![FakeMessage { uid: 1, ..moved }]));
    }
    let mut op = into(&folders, 1, DELETED, "Deleted Items");
    if let RemoteOp::Move { message_id, .. } = &mut op {
        *message_id = "one@example.org".into();
    }
    let result = sync(&pushing(&imap, &folders, vec![op]));
    assert_eq!(result.errors, Vec::<String>::new());
    assert_eq!(result.created, [Created { folder: DELETED, remote: "Deleted Items".into() }]);
    assert_eq!((server_uids(&imap, "Deleted Items"), server_uids(&imap, "Trash")), (vec![1], vec![]));
    assert_eq!(sent(&imap, "CREATE"), 0);
}

#[test]
fn the_jobs_mailbox_stays_with_an_ordinary_folder_whose_mail_it_holds() {
    // An ordinary folder "Spam" made here, with a message put into it, and a run cut off after it
    // made "Spam" on the server and put the copy there; the server has since marked "Spam" as its
    // junk. The Junk folder, which follows nothing yet, doesn't take it from the folder whose mail
    // it holds.
    let mut world = marked_when_asked();
    world.special_use_on_request = false;
    world.mailboxes.retain(|m| m.raw != "Spam" && m.raw != "Junk E-mail");
    let imap = Fake::imap(world);
    let first = sync(&request(account(Some(&imap), None), local_folders()));
    let mut folders = without(applied(&local_folders(), &first), "INBOX", &[2]);
    assert_eq!(remote_of(&folders, JUNK), "");
    const MINE: Id = 2_000;
    folders.push(FolderState { id: MINE, ..Default::default() });
    let mut copy = message(1, "", "Kept");
    copy.body = [b"X-MailCraft-Place: m4rk-3r\r\n".as_slice(), &copy.body].concat();
    imap.world().mailboxes.push(mailbox("Spam", "\\HasNoChildren \\Junk", 36, vec![copy]));
    let place = ImapPlace {
        message: Message { id: 4_242, subject: "Kept".into(), ..Default::default() },
        to: String::new(),
        to_folder: MINE,
        create: vec!["Spam".into()],
        marker: "m4rk-3r".into(),
        ..Default::default()
    };
    let request = SyncRequest { places: vec![place], ..pushing(&imap, &folders, vec![into(&folders, 2, JUNK, "Junk Email")]) };
    let result = sync(&request);
    assert!(result.created.contains(&Created { folder: MINE, remote: "Spam".into() }), "{:?}", result.created);
    assert!(!result.created.contains(&Created { folder: JUNK, remote: "Spam".into() }), "{:?}", result.created);
    assert_eq!(server_uids(&imap, "Spam"), [1], "the copy isn't put there twice, nor junk with it");
}

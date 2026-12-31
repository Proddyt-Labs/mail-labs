// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #3250: a grouping folder (`holds_only`) made to stand in for the account's own view, such as
//! Gmail's All Mail with a label under it, must not take a standard folder's job away. If Archive
//! follows All Mail and All Mail is listed only as a holder, the hand-off would leave Archive an
//! ordinary follower of the view, and (Archive having mail) not a holder, so the next run would
//! pull the view down. A standard folder tied to another person's mailbox listed only as a holder
//! must still give its job up (#1863), and a standard folder must never be marked a holder. The same
//! on Gmail in a run without the server's namespaces (#3485).

use mailcraft_model::sync::{ListedFolder, NamespacePrefix, RemoteFlags, ServerNamespaces, SyncResult};
use mailcraft_model::{FolderKind, Id, Mailbox, Message};
use serde_json::json;

use crate::Session;

const NOW: i64 = 1_800_000_000;

fn session() -> (Session, Id) {
    session_on("imap.gmail.com")
}

fn session_on(host: &str) -> (Session, Id) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let account = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": host}})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let f = s.mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.whole) = ("INBOX".into(), Some(true));
    (s, account)
}

/// Make a standard folder of `account` follow `remote`, the account's own.
fn follows(s: &mut Session, account: Id, kind: FolderKind, remote: &str) -> Id {
    let id = s.mailbox.folder_of_kind(account, kind).unwrap();
    let f = s.mailbox.folder_mut(id).unwrap();
    (f.remote, f.whole, f.theirs) = (remote.into(), Some(true), Some(false));
    id
}

fn cached_mail(s: &mut Session, account: Id, folder: Id, uid: u32) {
    let mut m = Message {
        account,
        folder,
        uid,
        date: NOW - 1000,
        subject: format!("msg {uid}"),
        message_id: format!("<{uid}@example.org>"),
        ..Default::default()
    };
    m.synced = Some(RemoteFlags::of(&m, uid));
    s.mailbox.add_message(m).unwrap();
}

/// A listing: the Inbox, a holder for `view` (holds_only), a label under it, and whatever `change`
/// adds. `own` sets the server's personal namespace to take every name in (Gmail); with an others'
/// namespace prefix the view is another person's.
fn apply_listing(s: &mut Session, account: Id, view: &str, others_prefix: Option<&str>, change: impl FnOnce(&mut Vec<ListedFolder>)) {
    let namespaces = ServerNamespaces {
        personal: vec![NamespacePrefix { prefix: String::new(), delimiter: Some('/') }],
        others: others_prefix.map(|p| NamespacePrefix { prefix: p.into(), delimiter: Some('/') }).into_iter().collect(),
    };
    apply_listing_with(s, account, view, Some(namespaces), change);
}

/// [`apply_listing`] with the server's `namespaces`, or none (it refused to say them).
fn apply_listing_with(s: &mut Session, account: Id, view: &str, namespaces: Option<ServerNamespaces>, change: impl FnOnce(&mut Vec<ListedFolder>)) {
    let mut listed = vec![
        ListedFolder { remote: "INBOX".into(), name: "INBOX".into(), kind: FolderKind::Inbox, ..Default::default() },
        ListedFolder { remote: view.into(), name: view.into(), kind: FolderKind::Custom, holds_only: true, theirs: true, ..Default::default() },
        ListedFolder { remote: format!("{view}/2023"), name: "2023".into(), kind: FolderKind::Custom, parent: view.into(), ..Default::default() },
    ];
    change(&mut listed);
    let result =
        SyncResult { account, email: "ada@mail.example".into(), listed, listed_all: true, read_through: true, namespaces, ..Default::default() };
    super::account::apply_sync(s, result).unwrap();
}

#[test]
fn a_view_held_only_by_a_grouping_folder_does_not_take_archives_job() {
    let (mut s, account) = session();
    let archive = follows(&mut s, account, FolderKind::Archive, "[Gmail]/All Mail");
    cached_mail(&mut s, account, archive, 1);
    apply_listing(&mut s, account, "[Gmail]/All Mail", None, |_| {});
    let f = s.mailbox.folder(archive).unwrap();
    assert_eq!(f.kind, FolderKind::Archive, "Archive keeps its job: the view's own holder is not a follower");
    assert_eq!(f.remote, "[Gmail]/All Mail", "Archive still follows the view");
    assert!(!f.holds_only, "Archive with mail is not a holder");
}

#[test]
fn an_empty_standard_folder_following_a_held_view_is_never_a_holder() {
    let (mut s, account) = session();
    let archive = follows(&mut s, account, FolderKind::Archive, "[Gmail]/All Mail");
    apply_listing(&mut s, account, "[Gmail]/All Mail", None, |_| {});
    let f = s.mailbox.folder(archive).unwrap();
    assert_eq!(f.kind, FolderKind::Archive, "an empty Archive keeps its job");
    assert!(!f.holds_only, "a standard folder is never marked a holder");
}

#[test]
fn a_standard_folder_on_anothers_held_mailbox_still_gives_its_job_up() {
    // #1863: Archive tied to another person's mailbox, listed only as a holder, must hand its job
    // over. The view's own-holder guard must not keep this one.
    let (mut s, account) = session();
    let archive = follows(&mut s, account, FolderKind::Archive, "Other Users/bob/Archive");
    apply_listing(&mut s, account, "Other Users/bob/Archive", Some("Other Users/"), |_| {});
    let f = s.mailbox.folder(archive).unwrap();
    assert_eq!(f.kind, FolderKind::Custom, "the job is given up: another's mailbox gets no standard job here");
}

/// #3485: Gmail refused to say its namespaces, or left some out. Archive must keep its job then too,
/// or the next request names All Mail as an ordinary folder's, and the view is read again.
#[test]
fn archive_keeps_its_job_on_gmail_without_namespaces() {
    let (mut s, account) = session();
    let archive = follows(&mut s, account, FolderKind::Archive, "[Gmail]/All Mail");
    cached_mail(&mut s, account, archive, 1);
    apply_listing_with(&mut s, account, "[Gmail]/All Mail", None, |_| {});
    let f = s.mailbox.folder(archive).unwrap();
    assert_eq!((f.kind, f.remote.as_str()), (FolderKind::Archive, "[Gmail]/All Mail"));
    let request = super::account::sync_request(&s, account).unwrap();
    let all_mail: Vec<FolderKind> = request.folders.iter().filter(|f| f.remote == "[Gmail]/All Mail").map(|f| f.kind).collect();
    assert_eq!(all_mail, [FolderKind::Archive], "no ordinary folder follows the view");
}

/// #1863 is as it was where the server isn't Gmail: without namespaces, a holder may be another
/// person's, and the job is given up.
#[test]
fn a_holder_elsewhere_without_namespaces_may_be_anothers() {
    let (mut s, account) = session_on("imap.example.org");
    let archive = follows(&mut s, account, FolderKind::Archive, "Other Users/bob/Archive");
    apply_listing_with(&mut s, account, "Other Users/bob/Archive", None, |_| {});
    assert_eq!(s.mailbox.folder(archive).unwrap().kind, FolderKind::Custom);
}

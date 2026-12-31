// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Gmail's inbox categories read with Gmail's own search (#911), against the fake server.

use mailcraft_model::GmailCategory;
use mailcraft_model::sync::{GmailMove, GmailSorted, MAX_GMAIL_MOVES};

use super::*;
use crate::fake::GMAIL_IDS;

/// A server that behaves as Gmail does, its Inbox's message 2 in Social and 5 in Promotions.
fn gmail_world() -> ImapWorld {
    let categories = [("INBOX", 2, "social"), ("INBOX", 5, "promotions"), ("Projects", 1, "forums")];
    ImapWorld { gmail: true, gmail_categories: categories.iter().map(|(at, uid, c)| (at.to_string(), *uid, c.to_string())).collect(), ..imap_world() }
}

fn gmail() -> Host {
    Host { files_sent: true, gmail: true, ..Default::default() }
}

fn searches(imap: &FakeImap) -> Vec<String> {
    imap.world()
        .log
        .iter()
        .filter(|line| line.contains("X-GM-RAW"))
        .map(|line| line.split_once(' ').map_or("", |(_, rest)| rest).to_string())
        .collect()
}

fn sorted(uid: u32, category: GmailCategory) -> GmailSorted {
    GmailSorted { uid, category, id: GMAIL_IDS + u64::from(uid) }
}

#[test]
fn gmail_labels_are_nested_under_missing_parents() {
    let mut world = gmail_world();
    world.mailboxes.extend([
        mailbox("Home/Finances", "\\HasChildren", 71, Vec::new()),
        mailbox("Home/Finances/Bank", "\\HasNoChildren", 72, Vec::new()),
        mailbox("Home/Shops/Cars", "\\HasNoChildren", 73, Vec::new()),
        mailbox("Home/Shops/Bikes", "\\HasNoChildren", 74, Vec::new()),
        mailbox("OUTBOX/Travel", "\\HasNoChildren", 75, Vec::new()),
        mailbox("[Gmail]/Sent Mail", "\\Sent", 76, Vec::new()),
    ]);
    let imap = Fake::imap(world);
    let listed = || {
        let result = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.listed
    };
    let first = listed();
    assert_eq!(first.iter().filter(|f| f.remote == "Home/Shops").count(), 1);
    for (remote, parent, name, holder) in [
        ("Home", "", "Home", true),
        ("Home/Finances", "Home", "Finances", false),
        ("Home/Finances/Bank", "Home/Finances", "Bank", false),
        ("Home/Shops", "Home", "Shops", true),
        ("Home/Shops/Cars", "Home/Shops", "Cars", false),
        ("Home/Shops/Bikes", "Home/Shops", "Bikes", false),
        ("OUTBOX", "", "OUTBOX", true),
        ("OUTBOX/Travel", "OUTBOX", "Travel", false),
    ] {
        let row = first.iter().find(|f| f.remote == remote).map(|f| (f.parent.as_str(), f.name.as_str(), f.holds_only));
        assert_eq!(row, Some((parent, name, holder)), "{remote}");
    }
    assert!(!first.iter().any(|f| f.remote == "[Gmail]"), "the system folder needs no grouping label");

    imap.world().mailboxes.push(mailbox("Home/Shops", "\\HasChildren", 77, Vec::new()));
    let again = listed();
    assert_eq!(again.iter().filter(|f| f.remote == "Home/Shops").count(), 1);
    let shops = again.iter().find(|f| f.remote == "Home/Shops").unwrap();
    assert_eq!((shops.parent.as_str(), shops.name.as_str(), shops.holds_only), ("Home", "Shops", false));
}

/// #3250: a grouping folder made to stand in for a view (`hold`, `holds_only`) must not, on a
/// later run, be read as a folder that follows the view and pull its every message down again.
/// Two runs: the first lists All Mail as a holder; the second, built from the first's stored
/// folders, must leave it a holder and still not read it. Removing the `holds_only` filter at
/// `sync.rs` (where `tied` is built) makes run two read All Mail, and this fails.
#[test]
fn a_view_held_only_by_its_grouping_folder_is_not_pulled_down_on_the_next_run() {
    let mut world = gmail_world();
    // All Mail (a `\All` view, already in the world with its own message) now has a label under it.
    world.mailboxes.push(mailbox("[Gmail]/All Mail/2023", "\\HasNoChildren", 82, vec![message(1, "", "Label")]));
    let imap = Fake::imap(world);

    // Build the next run's folders as the engine would: one per listed folder (its remote, kind and
    // holds_only), with the UID state of any that was read.
    let next_folders = |first: &SyncResult| -> Vec<FolderState> {
        first
            .listed
            .iter()
            .zip(200..)
            .map(|(row, id)| {
                let read = first.folders.iter().find(|d| d.remote == row.remote);
                FolderState {
                    id,
                    remote: row.remote.clone(),
                    kind: row.kind,
                    holds_only: row.holds_only,
                    uid_validity: read.map_or(0, |d| d.uid_validity),
                    uid_seen: read.map_or(0, |d| d.uid_seen),
                    uid_from: read.map_or(0, |d| d.uid_from),
                    known_uids: read.map(|d| uids(&d.new)).unwrap_or_default(),
                    ..Default::default()
                }
            })
            .collect()
    };

    // Run one: hold() makes a holder for All Mail; the view is not read; the label is.
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    assert!(first.errors.is_empty(), "run 1: {:?}", first.errors);
    let holder = first.listed.iter().find(|f| f.remote == "[Gmail]/All Mail").unwrap_or_else(|| panic!("All Mail was not held"));
    assert!(holder.holds_only, "run 1: All Mail is a holder");
    assert!(!first.folders.iter().any(|f| f.remote == "[Gmail]/All Mail"), "run 1: the view is not read");
    let label = first.folders.iter().find(|f| f.remote == "[Gmail]/All Mail/2023").unwrap_or_else(|| panic!("the label was not synced"));
    assert_eq!(uids(&label.new), [1], "run 1: the label's own mail");

    // Run two: its folders carry the holder, with holds_only kept.
    let folders = next_folders(&first);
    assert!(folders.iter().any(|f| f.remote == "[Gmail]/All Mail" && f.holds_only), "the holder is carried into run 2");
    let second = whole(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail());
    assert!(second.errors.is_empty(), "run 2: {:?}", second.errors);
    assert!(!second.folders.iter().any(|f| f.remote == "[Gmail]/All Mail"), "run 2: the view is still not read, so nothing comes down twice");
    let holder = second.listed.iter().find(|f| f.remote == "[Gmail]/All Mail").unwrap_or_else(|| panic!("run 2: All Mail stopped being a holder"));
    assert!(holder.holds_only, "run 2: All Mail is still a holder");
    assert!(second.listed.iter().any(|f| f.remote == "[Gmail]/All Mail/2023"), "run 2: the label is still there");
}

#[test]
fn an_inbox_on_gmail_comes_with_its_categories() {
    let imap = Fake::imap(gmail_world());
    let result = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    assert_eq!(result.errors, Vec::<String>::new());
    let inbox = delta(&result, "INBOX");
    // Each new message with its own, and Gmail's id of it; Primary is what no search found.
    let got: Vec<(u32, Option<GmailCategory>, u64)> = inbox.new.iter().map(|m| (m.uid, m.gmail_category, m.gmail_id)).collect();
    assert_eq!(
        got,
        [
            (1, Some(GmailCategory::Primary), GMAIL_IDS + 1),
            (2, Some(GmailCategory::Social), GMAIL_IDS + 2),
            (5, Some(GmailCategory::Promotions), GMAIL_IDS + 5)
        ]
    );
    // And every message of the Inbox's in the combined result.
    assert_eq!(inbox.gmail, [sorted(1, GmailCategory::Primary), sorted(2, GmailCategory::Social), sorted(5, GmailCategory::Promotions)]);
    // Four searches of the Inbox, over the messages it lists (6 is marked as deleted, and not
    // asked about); no other folder is asked.
    assert_eq!(
        searches(&imap),
        [
            "UID SEARCH UID 1:6 UNDELETED X-GM-RAW \"category:social\"",
            "UID SEARCH UID 1:6 UNDELETED X-GM-RAW \"category:promotions\"",
            "UID SEARCH UID 1:6 UNDELETED X-GM-RAW \"category:updates\"",
            "UID SEARCH UID 1:6 UNDELETED X-GM-RAW \"category:forums\""
        ]
    );
    let projects = delta(&result, "Projects");
    assert!(projects.gmail.is_empty() && projects.new.iter().all(|m| m.gmail_category.is_none() && m.gmail_id == 0));
    // The Inbox's listing asks for Gmail's ids and labels with the flags, every other folder's for
    // its labels alone (#1153), each in the one command.
    let log = imap.world().log.clone();
    let listings: Vec<&String> = log.iter().filter(|line| line.contains("UID FETCH 1:*")).collect();
    assert_eq!(listings.iter().filter(|line| line.contains("(UID FLAGS X-GM-MSGID X-GM-LABELS)")).count(), 1, "{listings:?}");
    assert!(listings.len() > 1 && listings.iter().all(|line| line.contains("X-GM-LABELS)")), "{listings:?}");

    // Gmail sorts a message again: the next run says so, for the messages already here.
    let folders = applied(&local_folders(), &result);
    imap.world().gmail_categories.retain(|(_, uid, _)| *uid != 2);
    imap.world().gmail_categories.push(("INBOX".into(), 2, "updates".into()));
    let again = whole(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail());
    let inbox = delta(&again, "INBOX");
    assert!(inbox.new.is_empty());
    assert_eq!(inbox.gmail, [sorted(1, GmailCategory::Primary), sorted(2, GmailCategory::Updates), sorted(5, GmailCategory::Promotions)]);
}

#[test]
fn new_inbox_mail_is_handed_over_before_older_categories_are_refreshed() {
    check_new_mail_before_history(false);
    check_new_mail_before_history(true);
}

fn check_new_mail_before_history(retry_old_uid: bool) {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let mut folders = applied(&local_folders(), &first);
    if retry_old_uid {
        let state = folders.iter_mut().find(|f| f.remote == "INBOX").unwrap();
        state.known_uids.retain(|uid| *uid != 1);
        state.failing.insert(1, 1);
    }
    {
        let mut world = imap.world();
        inbox(&mut world).messages.push(message(7, "", "New message"));
        world.gmail_categories.retain(|(_, uid, _)| *uid != 2);
        world.gmail_categories.extend([("INBOX".into(), 2, "updates".into()), ("INBOX".into(), 7, "forums".into())]);
        world.log.clear();
    }

    let mut at_delivery = None;
    let mut later_category_delta = None;
    let mut result = SyncResult::default();
    sync_as(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail(), &AtomicBool::new(false), &mut |piece| {
        if let Some(message) = piece.folders.iter().filter(|f| f.remote == "INBOX").flat_map(|f| &f.new).find(|m| m.uid == 7) {
            at_delivery = Some((message.gmail_category, message.gmail_id, searches(&imap)));
        }
        if let Some(delta) = piece.folders.iter().find(|f| f.remote == "INBOX" && f.gmail.contains(&sorted(2, GmailCategory::Updates))) {
            assert!(at_delivery.is_some(), "historical categories arrived before the new message");
            later_category_delta = Some((delta.uid_validity, delta.uid_seen, delta.uid_from, delta.complete, delta.new.is_empty()));
        }
        result.absorb(piece);
    });

    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let (category, id, looked_for) = at_delivery.expect("new Inbox mail arrived");
    assert_eq!((category, id), (Some(GmailCategory::Forums), GMAIL_IDS + 7));
    let incoming = if retry_old_uid { "1,7" } else { "7" };
    let prefix = format!("UID SEARCH UID {incoming} UNDELETED ");
    assert!(looked_for.len() == GmailCategory::SEARCHED.len() && looked_for.iter().all(|search| search.starts_with(&prefix)), "{looked_for:?}");
    let inbox = delta(&result, "INBOX");
    let expected: &[_] = if retry_old_uid { &[1, 7] } else { &[7] };
    assert_eq!(uids(&inbox.new), expected);
    assert!(inbox.complete);
    assert_eq!(inbox.uid_seen, 7);
    assert_eq!(later_category_delta, Some((inbox.uid_validity, 0, 0, false, true)), "late categorization carries no cursor or completion update");
}

#[test]
fn no_other_server_is_asked() {
    let imap = Fake::imap(gmail_world());
    let result = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), Host::default());
    assert!(searches(&imap).is_empty());
    assert!(!imap.world().log.iter().any(|line| line.contains("X-GM-MSGID")));
    let inbox = delta(&result, "INBOX");
    assert!(inbox.gmail.is_empty() && inbox.new.iter().all(|m| m.gmail_category.is_none() && m.gmail_id == 0));
}

#[test]
fn a_search_that_is_refused_leaves_the_categories_out_and_the_mail_in() {
    // Gmail's name, and a server that doesn't know its search: no message is taken for Primary.
    let imap = Fake::imap(ImapWorld { gmail: false, ..gmail_world() });
    let result = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    assert_eq!(result.errors, Vec::<String>::new(), "nothing to tell the owner");
    let inbox = delta(&result, "INBOX");
    assert_eq!(uids(&inbox.new), [1, 2, 5]);
    assert!(inbox.gmail.is_empty() && inbox.new.iter().all(|m| m.gmail_category.is_none()));
    assert_eq!(searches(&imap).len(), 1, "given up after the first refusal");
}

#[test]
fn a_server_naming_other_messages_is_believed_for_its_own_alone() {
    let imap = Fake::imap(gmail_world());
    // Messages the Inbox hasn't got, a deleted one inside the set asked about, and one the set
    // didn't name.
    let said = "* SEARCH 1 6 99 4294967295\r\n{tag} OK done\r\n".to_string();
    imap.world().answers.push(("category:social".into(), said));
    let result = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let inbox = delta(&result, "INBOX");
    assert_eq!(inbox.gmail, [sorted(1, GmailCategory::Social), sorted(2, GmailCategory::Primary), sorted(5, GmailCategory::Promotions)]);
}

#[test]
fn a_large_inbox_is_searched_in_sets_the_answer_fits() {
    let mut world = gmail_world();
    let many: Vec<FakeMessage> = (1..=12_001).map(|uid| message(uid, "\\Seen", "Many")).collect();
    inbox(&mut world).messages = many;
    world.gmail_categories = vec![("INBOX".into(), 12_001, "forums".into()), ("INBOX".into(), 3, "social".into())];
    let imap = Fake::imap(world);
    // Only how far down it is read matters here: one message is downloaded.
    let request = SyncRequest { max_per_folder: 1, ..request(account(Some(&imap), None), local_folders()) };
    let result = whole(&request, Limits::in_pieces(), gmail());
    let sets: Vec<String> =
        searches(&imap).iter().filter(|s| s.ends_with("social\"")).map(|s| s.split(' ').nth(3).unwrap_or("").to_string()).collect();
    assert_eq!(sets, ["12001", "1:5000", "5001:10000", "10001:12000"]);
    let inbox = delta(&result, "INBOX");
    assert_eq!(inbox.gmail.len(), 12_001);
    assert_eq!(inbox.new.first().map(|m| (m.uid, m.gmail_category)), Some((12_001, Some(GmailCategory::Forums))));
    assert!(inbox.gmail.contains(&sorted(3, GmailCategory::Social)));
}

/// The sets of messages the searches went over, in order (each takes the same four).
fn sets(imap: &FakeImap) -> Vec<String> {
    searches(imap).iter().filter(|s| s.ends_with("social\"")).map(|s| s.split(' ').nth(3).unwrap_or("").to_string()).collect()
}

/// #3404: four searches for each 5,000 messages of the Inbox took minutes at every Send/Receive.
#[test]
fn a_large_inbox_has_its_older_mail_sorted_only_when_that_is_due() {
    let mut world = gmail_world();
    inbox(&mut world).messages = (1..=12_001).map(|uid| message(uid, "\\Seen", "Many")).collect();
    world.gmail_categories = vec![("INBOX".into(), 3, "social".into()), ("INBOX".into(), 11_000, "social".into())];
    let imap = Fake::imap(world);
    let run = |folders: Vec<FolderState>| {
        imap.world().log.clear();
        let request = SyncRequest { max_per_folder: 1, ..request(account(Some(&imap), None), folders) };
        let result = whole(&request, Limits::in_pieces(), gmail());
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result
    };
    let first = run(local_folders());
    assert_eq!(delta(&first, "INBOX").gmail_sorted, Some(true), "all were read");
    let folders = applied(&local_folders(), &first);

    // Nothing new: the newest 5,000 are looked at again, and nothing is said of the rest.
    for (_, _, category) in &mut imap.world().gmail_categories {
        *category = "updates".into();
    }
    let second = run(folders.clone());
    assert_eq!(sets(&imap), ["7002:12001"]);
    let news = delta(&second, "INBOX");
    assert_eq!((news.gmail_sorted, news.gmail.len()), (None, 5_000));
    assert!(news.gmail.contains(&sorted(11_000, GmailCategory::Updates)));

    // New mail has its own searches first, as ever.
    inbox(&mut imap.world()).messages.push(message(12_002, "", "New"));
    let third = run(folders.clone());
    assert_eq!(sets(&imap), ["12002", "7003:12001"]);
    assert_eq!(delta(&third, "INBOX").new.first().map(|m| (m.uid, m.gmail_category)), Some((12_002, Some(GmailCategory::Primary))));
    assert_eq!(delta(&third, "INBOX").gmail_sorted, None);

    // Due again: all of them, the change to an old one with them.
    let mut due = applied(&folders, &third);
    due.iter_mut().find(|f| f.remote == "INBOX").unwrap().gmail_sorted = false;
    let fourth = run(due.clone());
    assert_eq!(sets(&imap), ["1:5000", "5001:10000", "10001:12002"]);
    assert!(delta(&fourth, "INBOX").gmail.contains(&sorted(3, GmailCategory::Updates)));
    assert_eq!(delta(&fourth, "INBOX").gmail_sorted, Some(true));

    // Numbered anew, what was read of the old numbers says nothing of these.
    inbox(&mut imap.world()).uid_validity += 1;
    let anew = run(applied(&due, &fourth));
    assert_eq!(sets(&imap), ["12002", "1:5000", "5001:10000", "10001:12001"]);
    assert_eq!(delta(&anew, "INBOX").gmail_sorted, Some(true));
}

#[test]
fn a_small_inbox_is_sorted_whole_every_time() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    assert_eq!(delta(&first, "INBOX").gmail_sorted, Some(true));
    let folders = applied(&local_folders(), &first);
    imap.world().log.clear();
    let again = whole(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail());
    assert_eq!(sets(&imap), ["1:6"]);
    // (Not said again while it holds: nothing changed that is worth writing down.)
    assert_eq!((delta(&again, "INBOX").gmail.len(), delta(&again, "INBOX").gmail_sorted), (3, None));
}

#[test]
fn mail_that_came_without_its_category_has_all_read_next_time() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let folders = applied(&local_folders(), &first);
    // The searches are refused with nothing new: what is known stands.
    imap.world().gmail = false;
    let quiet = whole(&request(account(Some(&imap), None), folders.clone()), Limits::in_pieces(), gmail());
    assert_eq!(delta(&quiet, "INBOX").gmail_sorted, None);
    // And with new mail, which comes unsorted.
    inbox(&mut imap.world()).messages.push(message(7, "", "New"));
    let refused = whole(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail());
    let news = delta(&refused, "INBOX");
    assert_eq!((uids(&news.new), news.new[0].gmail_category, news.gmail_sorted), (vec![7], None, Some(false)));
}

/// Mail that comes unsorted says so with every piece: nothing after it may arrive.
#[test]
fn every_piece_of_unsorted_mail_has_all_read_next_time() {
    let mut world = gmail_world();
    world.gmail = false;
    inbox(&mut world).messages = (1..=30).map(|uid| message(uid, "", "Many")).collect();
    let imap = Fake::imap(world);
    let mut said = Vec::new();
    sync_as(&request(account(Some(&imap), None), local_folders()), batches_of(10), gmail(), &AtomicBool::new(false), &mut |piece| {
        said.extend(piece.folders.into_iter().filter(|f| f.remote == "INBOX" && !f.new.is_empty()).map(|f| f.gmail_sorted));
    });
    assert!(said.len() > 2, "{said:?}");
    assert!(said.iter().all(|all| *all == Some(false)), "{said:?}");
}

/// A run that ends before it has gone through all of them leaves them due.
#[test]
fn a_reading_of_all_that_is_cut_short_is_due_again() {
    let mut world = gmail_world();
    inbox(&mut world).messages = (1..=12_001).map(|uid| message(uid, "\\Seen", "Many")).collect();
    let imap = Fake::imap(world);
    let asked = |folders: Vec<FolderState>| SyncRequest { max_per_folder: 1, ..request(account(Some(&imap), None), folders) };
    let first = whole(&asked(local_folders()), Limits::in_pieces(), gmail());
    let mut due = applied(&local_folders(), &first);
    due.iter_mut().find(|f| f.remote == "INBOX").unwrap().gmail_sorted = false;
    inbox(&mut imap.world()).messages.push(message(12_002, "", "New"));
    // Called off as the new mail is handed over, before the late searches.
    let cancel = AtomicBool::new(false);
    let mut cut = SyncResult::default();
    sync_as(&asked(due), Limits::in_pieces(), gmail(), &cancel, &mut |piece| {
        if piece.folders.iter().any(|f| f.new.iter().any(|m| m.uid == 12_002)) {
            cancel.store(true, Ordering::Relaxed);
        }
        cut.absorb(piece);
    });
    assert_eq!(uids(&delta(&cut, "INBOX").new), [12_002]);
    assert_eq!(delta(&cut, "INBOX").gmail_sorted, None);
}

#[test]
fn deleted_messages_count_towards_the_sets_and_are_never_sorted() {
    let mut world = gmail_world();
    // Every other message marked as deleted by another program: the sets are of what the server
    // lists, so an answer naming all of a set still fits in a line.
    let many: Vec<FakeMessage> = (1..=6_000).map(|uid| message(uid, if uid % 2 == 0 { "\\Deleted" } else { "\\Seen" }, "Many")).collect();
    inbox(&mut world).messages = many;
    world.gmail_categories = vec![("INBOX".into(), 4, "social".into()), ("INBOX".into(), 5_999, "social".into())];
    // And a server whose search finds deleted messages anyway.
    world.gmail_finds_deleted = true;
    let imap = Fake::imap(world);
    let request = SyncRequest { max_per_folder: 1, ..request(account(Some(&imap), None), local_folders()) };
    let result = whole(&request, Limits::in_pieces(), gmail());
    assert_eq!(result.errors, Vec::<String>::new());
    let sets: Vec<String> =
        searches(&imap).iter().filter(|s| s.ends_with("social\"")).map(|s| s.split(' ').nth(3).unwrap_or("").to_string()).collect();
    assert_eq!(sets, ["5999:6000", "1:5000", "5001:5998"]);
    let inbox = delta(&result, "INBOX");
    assert_eq!(inbox.gmail.len(), 3_000, "the messages not marked as deleted, and no other");
    assert!(inbox.gmail.iter().all(|g| g.uid % 2 == 1));
    assert!(inbox.gmail.contains(&sorted(5_999, GmailCategory::Social)));
    assert!(inbox.gmail.contains(&sorted(1, GmailCategory::Primary)));
}

/// A Gmail account that signs in with Google, against the fake IMAP server, with moves between
/// categories to tell Gmail's API (the stand-in), whose token is the same as the IMAP server's.
fn signed_in(imap: &FakeImap, moves: Vec<GmailMove>) -> SyncRequest {
    let oauth = OAuth { provider: OAuthProvider::Google, client_id: "client-1".into(), ..Default::default() };
    let account = Account { oauth: Some(oauth), ..oauth_account(Some(imap), None) };
    SyncRequest { access_token: crate::gmail::standin::TOKEN.into(), gmail_moves: moves, ..request(account, local_folders()) }
}

fn google_world() -> ImapWorld {
    ImapWorld { user: "ada@example.org".into(), token: crate::gmail::standin::TOKEN.into(), ..gmail_world() }
}

fn moving(message: Id, uid: u32, category: GmailCategory) -> GmailMove {
    GmailMove { message, id: GMAIL_IDS + u64::from(uid), category }
}

/// The ids each batch the stand-in was sent named, in hex, in order.
fn batches(api: &crate::gmail::standin::StandIn) -> Vec<Vec<String>> {
    let ids = |body: &str| -> Option<Vec<String>> {
        serde_json::from_str::<serde_json::Value>(body).ok()?["ids"].as_array()?.iter().map(|v| v.as_str().map(str::to_string)).collect()
    };
    api.requests().iter().map(|a| ids(&a.body).unwrap_or_default()).collect()
}

fn hex(uid: u32) -> String {
    format!("{:x}", GMAIL_IDS + u64::from(uid))
}

#[test]
fn moves_between_categories_go_to_gmails_api_before_the_inbox_is_read() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    api.state().add(GMAIL_IDS + 1, &["INBOX", "CATEGORY_SOCIAL"]);
    api.state().add(GMAIL_IDS + 2, &["INBOX", "CATEGORY_SOCIAL"]);
    api.state().add(GMAIL_IDS + 5, &["INBOX", "CATEGORY_PROMOTIONS"]);
    let _routed = api.route();
    let moves = vec![moving(32, 5, GmailCategory::Updates), moving(31, 2, GmailCategory::Primary), moving(30, 1, GmailCategory::Primary)];
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    assert_eq!(result.errors, Vec::<String>::new());
    // One batch for each category moved to.
    assert_eq!(result.gmail_moved, [moves[2], moves[1], moves[0]]);
    assert!(api.requests().iter().all(|a| a.path == "/gmail/v1/users/me/messages/batchModify"));
    assert_eq!(batches(&api), [vec![hex(1), hex(2)], vec![hex(5)]]);
    assert_eq!(api.state().categories(GMAIL_IDS + 1), ["CATEGORY_PERSONAL"]);
    assert_eq!(api.state().categories(GMAIL_IDS + 2), ["CATEGORY_PERSONAL"]);
    assert_eq!(api.state().categories(GMAIL_IDS + 5), ["CATEGORY_UPDATES"]);
    // The Inbox was read after them, as ever.
    assert!(!delta(&result, "INBOX").gmail.is_empty());
}

#[test]
fn no_request_goes_to_gmails_api_without_moves_or_a_google_sign_in() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    api.state().add(GMAIL_IDS + 2, &["INBOX", "CATEGORY_SOCIAL"]);
    let _routed = api.route();
    // No moves (what a mailbox sends while moves are switched off): nothing at all.
    let result = whole(&signed_in(&imap, Vec::new()), Limits::in_pieces(), gmail());
    assert_eq!(result.errors, Vec::<String>::new());
    assert!(result.gmail_moved.is_empty());
    // Moves, but for an account signed in with a password, or another provider, or a server that
    // isn't Gmail's: none goes either.
    let moves = vec![moving(31, 2, GmailCategory::Primary)];
    let with_password = Fake::imap(gmail_world());
    let request = SyncRequest { gmail_moves: moves.clone(), ..request(account(Some(&with_password), None), local_folders()) };
    assert!(whole(&request, Limits::in_pieces(), gmail()).gmail_moved.is_empty());
    let mut microsoft = signed_in(&imap, moves.clone());
    microsoft.account.oauth = Some(OAuth { provider: OAuthProvider::Microsoft, ..Default::default() });
    assert!(whole(&microsoft, Limits::in_pieces(), gmail()).gmail_moved.is_empty());
    assert!(whole(&signed_in(&imap, moves), Limits::in_pieces(), Host::default()).gmail_moved.is_empty());
    assert!(api.requests().is_empty(), "{:?}", api.requests());
    assert_eq!(api.state().categories(GMAIL_IDS + 2), ["CATEGORY_SOCIAL"]);
}

#[test]
fn switched_off_a_request_with_moves_sends_nothing_to_gmails_api() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    api.state().add(GMAIL_IDS + 2, &["INBOX", "CATEGORY_SOCIAL"]);
    let _routed = api.route_switched_off();
    assert!(!crate::gmail::switched_on());
    let result = whole(&signed_in(&imap, vec![moving(31, 2, GmailCategory::Primary)]), Limits::in_pieces(), gmail());
    assert_eq!(result.errors, Vec::<String>::new());
    assert!(result.gmail_moved.is_empty());
    assert!(api.requests().is_empty(), "{:?}", api.requests());
    assert_eq!(api.state().categories(GMAIL_IDS + 2), ["CATEGORY_SOCIAL"]);
}

#[test]
fn a_lasting_403_refuses_every_move_left_and_a_rate_limit_403_only_waits() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    for uid in [1u32, 2] {
        api.state().add(GMAIL_IDS + u64::from(uid), &["INBOX", "CATEGORY_PERSONAL"]);
    }
    let _routed = api.route();
    let moves = vec![moving(30, 1, GmailCategory::Social), moving(31, 2, GmailCategory::Forums)];
    api.state().reason = "userRateLimitExceeded".into();
    api.state().faults.push_back(403);
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    assert!(result.gmail_refused.is_empty() && result.gmail_moved.is_empty());
    assert_eq!(api.requests().len(), 1);
    api.state().reason = "accessNotConfigured".into();
    api.state().faults.push_back(403);
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    assert_eq!(api.requests().len(), 2, "the second batch isn't tried after a lasting 403");
    assert!(result.gmail_moved.is_empty());
    assert_eq!(result.gmail_refused.len(), 2);
    assert!(result.errors.iter().any(|e| e.contains("isn't switched on")), "{:?}", result.errors);
}

#[test]
fn two_moves_of_one_message_send_its_id_once() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    api.state().add(GMAIL_IDS + 2, &["INBOX", "CATEGORY_SOCIAL"]);
    let _routed = api.route();
    // Two copies here of Gmail's one message.
    let moves = vec![moving(31, 2, GmailCategory::Primary), moving(41, 2, GmailCategory::Primary)];
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    assert_eq!(result.gmail_moved, moves);
    assert_eq!(batches(&api), [vec![hex(2)]]);
}

/// `uids`, each a message of Gmail's in Primary, moved here (as messages 100 + uid) to `category`.
fn all_to(api: &crate::gmail::standin::StandIn, uids: std::ops::RangeInclusive<u32>, category: GmailCategory) -> Vec<GmailMove> {
    uids.map(|uid| {
        api.state().add(GMAIL_IDS + u64::from(uid), &["INBOX", "CATEGORY_PERSONAL"]);
        moving(Id::from(uid) + 100, uid, category)
    })
    .collect()
}

fn sorted_by_message(mut moves: Vec<GmailMove>) -> Vec<GmailMove> {
    moves.sort_by_key(|m| m.message);
    moves
}

#[test]
fn a_stale_id_costs_a_few_requests_and_the_rest_go() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    let moves = all_to(&api, 1..=8, GmailCategory::Social);
    api.state().refused.push(GMAIL_IDS + 6);
    let _routed = api.route();
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    // Halved: 1-8 refused, 1-4 taken, 5-8 refused, 5-6 refused, 7-8 taken, 5 taken, 6 refused alone.
    let six = moves[5];
    assert_eq!(sorted_by_message(result.gmail_moved.clone()), moves.iter().copied().filter(|m| *m != six).collect::<Vec<_>>());
    assert_eq!(result.gmail_refused, [six]);
    assert_eq!((result.gmail_unsent, api.requests().len()), (0, 7));
    // Said by the engine, which counts the refusals: nothing here.
    assert_eq!(result.errors, Vec::<String>::new());
    assert_eq!(api.state().categories(GMAIL_IDS + 6), ["CATEGORY_PERSONAL"]);
    assert_eq!(api.state().categories(GMAIL_IDS + 7), ["CATEGORY_SOCIAL"]);
}

#[test]
fn halving_waits_for_every_categorys_first_batch_and_stops_at_the_cap() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    // Primary's batch refused through and through: its halves alone would take every request.
    let mut moves = all_to(&api, 1..=100, GmailCategory::Primary);
    api.state().refused = moves.iter().map(|m| m.id).collect();
    let social = all_to(&api, 101..=101, GmailCategory::Social);
    let updates = all_to(&api, 102..=102, GmailCategory::Updates);
    moves.extend(social.iter().chain(&updates).copied());
    let _routed = api.route();
    let result = whole(&signed_in(&imap, moves), Limits::in_pieces(), gmail());
    assert_eq!(result.gmail_moved, [social[0], updates[0]]);
    assert_eq!(batches(&api).get(1..3), Some(&[vec![hex(101)], vec![hex(102)]][..]));
    assert_eq!(api.requests().len(), 32);
    // The rest of Primary's waits; none of it was refused on its own yet.
    assert!(result.gmail_refused.is_empty());
    assert_eq!(result.gmail_unsent, 100);
    assert_eq!(result.errors, Vec::<String>::new());
    // All of them refused, and nothing else: the cap all the same.
    let before = api.requests().len();
    let all: Vec<GmailMove> = (1..=MAX_GMAIL_MOVES as u32).map(|uid| moving(Id::from(uid) + 1_000, uid, GmailCategory::Forums)).collect();
    api.state().refused = all.iter().map(|m| m.id).collect();
    let result = whole(&signed_in(&imap, all), Limits::in_pieces(), gmail());
    assert!(result.gmail_moved.is_empty());
    assert_eq!((api.requests().len() - before, result.gmail_unsent), (32, MAX_GMAIL_MOVES));
}

#[test]
fn the_moves_of_one_message_stay_in_one_half() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    let mut moves = all_to(&api, 1..=3, GmailCategory::Updates);
    // A second copy here of message 2, and message 3 stale: 1, 2, 2 | 3, not 1, 2 | 2, 3.
    moves.push(moving(202, 2, GmailCategory::Updates));
    api.state().refused.push(GMAIL_IDS + 3);
    let _routed = api.route();
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    assert_eq!(batches(&api), [vec![hex(1), hex(2), hex(3)], vec![hex(1), hex(2)], vec![hex(3)]]);
    assert_eq!(sorted_by_message(result.gmail_moved), sorted_by_message(vec![moves[0], moves[1], moves[3]]));
    assert_eq!(result.gmail_refused, [moves[2]]);
}

#[test]
fn a_stop_partway_through_halving_keeps_what_went_and_the_rest_waits() {
    for status in [401u16, 429, 500, 503] {
        let imap = Fake::imap(google_world());
        let api = crate::gmail::standin::StandIn::start().unwrap();
        let mut moves = all_to(&api, 1..=4, GmailCategory::Primary);
        let social = all_to(&api, 5..=5, GmailCategory::Social);
        moves.extend(&social);
        let _routed = api.route();
        api.state().echo = true;
        // Primary's 1-4 refused, Social's 5 taken, Primary's 1-2 taken, Primary's 3-4: `status`.
        api.state().faults.extend([400, 0, 0, status]);
        let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
        assert_eq!(sorted_by_message(result.gmail_moved.clone()), [moves[0], moves[1], social[0]], "{status}");
        assert!(result.gmail_refused.is_empty() && result.gmail_unsent == 0, "{status}");
        assert_eq!(api.requests().len(), 4, "{status}");
        assert_eq!(result.errors.len(), 1, "{status}: {:?}", result.errors);
        // Gmail turning the token down is the sign-in's refusal, said so; the others are not (#1556).
        assert_eq!(result.auth_refused, Some(status == 401), "{status}");
        let said = &result.errors[0];
        assert!(said.contains("2 messages") && !said.contains(crate::gmail::standin::TOKEN), "{status}: {said}");
        assert_eq!(api.state().categories(GMAIL_IDS + 3), ["CATEGORY_PERSONAL"], "{status}");
        // And the mail is read all the same.
        assert!(!delta(&result, "INBOX").gmail.is_empty(), "{status}");
    }
}

#[test]
fn a_batch_gmail_refuses_waits_and_a_busy_gmail_holds_the_rest() {
    let imap = Fake::imap(google_world());
    let api = crate::gmail::standin::StandIn::start().unwrap();
    for uid in [1u32, 2, 5] {
        api.state().add(GMAIL_IDS + u64::from(uid), &["INBOX", "CATEGORY_PERSONAL"]);
    }
    let _routed = api.route();
    let moves = vec![moving(30, 1, GmailCategory::Social), moving(31, 2, GmailCategory::Forums), moving(32, 5, GmailCategory::Updates)];
    // One refused (Social's, the first, on its own): the others go.
    api.state().faults.push_back(400);
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    assert_eq!(result.gmail_moved, [moves[2], moves[1]]);
    assert_eq!(result.gmail_refused, [moves[0]]);
    assert_eq!(api.state().categories(GMAIL_IDS + 1), ["CATEGORY_PERSONAL"]);
    // Busy: nothing after it is asked this run.
    let before = api.requests().len();
    api.state().faults.push_back(429);
    let result = whole(&signed_in(&imap, moves.clone()), Limits::in_pieces(), gmail());
    assert!(result.gmail_moved.is_empty());
    assert_eq!(api.requests().len(), before + 1);
    assert!(result.errors.iter().any(|e| e.contains("3 messages")), "{:?}", result.errors);
    // A token Gmail doesn't take: likewise, and the mail is read all the same.
    api.state().faults.push_back(401);
    let result = whole(&signed_in(&imap, moves), Limits::in_pieces(), gmail());
    assert!(result.gmail_moved.is_empty());
    assert!(!delta(&result, "INBOX").gmail.is_empty());
}

/// The flags listing alone can take tens of seconds (#3528). Record what the window
/// was waiting for, without making the test depend on network or wall-clock time.
fn inbox_listings(imap: &FakeImap) -> Vec<String> {
    imap.world().log.iter().filter(|line| line.contains("X-GM-MSGID")).filter_map(|line| line.split_whitespace().nth(3).map(str::to_owned)).collect()
}

#[test]
fn gmail_delivers_new_mail_before_listing_old_flags_and_still_reconciles_the_inbox() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let mut folders = applied(&local_folders(), &first);
    // A message left out for good is no pending retry and must not hold up new mail.
    let state = folders.iter_mut().find(|f| f.remote == "INBOX").unwrap();
    state.known_uids.retain(|uid| *uid != 5);
    state.failing.insert(5, mailcraft_model::sync::MAX_TRIES);
    {
        let mut world = imap.world();
        let mailbox = inbox(&mut world);
        mailbox.messages.retain(|m| m.uid != 1);
        mailbox.messages.iter_mut().find(|m| m.uid == 2).unwrap().flags = "\\Seen".into();
        mailbox.messages.push(message(9, "", "New"));
        world.gmail_labels.extend([("INBOX".into(), 2, "Work".into()), ("INBOX".into(), 9, "News".into())]);
        world.gmail_categories.push(("INBOX".into(), 9, "updates".into()));
        world.log.clear();
    }
    let mut result = SyncResult::default();
    sync_as(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail(), &AtomicBool::new(false), &mut |piece| {
        for d in piece.folders.iter().filter(|d| d.remote == "INBOX" && !d.new.is_empty()) {
            assert_eq!(inbox_listings(&imap), ["7:9"]);
            assert!(!d.complete && d.removed.is_empty() && d.flags.is_empty() && d.uid_gaps.is_none());
            assert_eq!((d.new[0].gmail_category, d.new[0].gmail_id), (Some(GmailCategory::Updates), GMAIL_IDS + 9));
            assert_eq!(d.new[0].gmail_labels, ["News"]);
        }
        result.absorb(piece);
    });
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(inbox_listings(&imap), ["7:9", "1:6"]);
    let news = delta(&result, "INBOX");
    assert_eq!((uids(&news.new), downloads(&imap)), (vec![9], 1));
    assert_eq!(news.removed, [1]);
    assert!(!news.flags.iter().any(|f| f.uid == 9));
    assert!(news.flags.iter().any(|f| f.uid == 2 && f.read && !f.flagged));
    assert!(news.gmail_labels.iter().any(|m| m.uid == 2 && m.labels == ["Work"]));
    assert!(news.complete && news.uid_seen == 9);
}

#[test]
fn stopping_gmail_before_old_flags_keeps_the_cursor_and_resumes_without_a_duplicate() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let folders = applied(&local_folders(), &first);
    inbox(&mut imap.world()).messages.extend((7..=10).map(|uid| message(uid, "", "New")));
    imap.world().log.clear();
    let cancel = AtomicBool::new(false);
    let mut cut = SyncResult::default();
    sync_as(&request(account(Some(&imap), None), folders.clone()), batches_of(1), gmail(), &cancel, &mut |piece| {
        if piece.folders.iter().any(|d| !d.new.is_empty()) {
            cancel.store(true, Ordering::Relaxed);
        }
        cut.absorb(piece);
    });
    assert_eq!(inbox_listings(&imap), ["7:10"]);
    let partial = delta(&cut, "INBOX");
    assert_eq!(uids(&partial.new), [10]);
    assert!(!partial.complete && partial.removed.is_empty() && partial.uid_seen <= 6);
    let resume = whole(&request(account(Some(&imap), None), applied(&folders, &cut)), Limits::in_pieces(), gmail());
    let done = delta(&resume, "INBOX");
    assert_eq!((uids(&done.new), downloads(&imap)), (vec![7, 8, 9], 4));
    assert!(done.complete && done.uid_seen == 10);
}

#[test]
fn gmail_checks_the_whole_listing_when_the_inbox_shrinks_between_ranges() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let folders = applied(&local_folders(), &first);
    inbox(&mut imap.world()).messages.push(message(7, "", "New"));
    imap.world().log.clear();
    let mut result = SyncResult::default();
    sync_as(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail(), &AtomicBool::new(false), &mut |piece| {
        if piece.folders.iter().any(|d| !d.new.is_empty()) {
            inbox(&mut imap.world()).messages.retain(|m| m.uid != 1);
        }
        result.absorb(piece);
    });
    assert_eq!(inbox_listings(&imap), ["7:7", "1:6", "1:*"]);
    assert_eq!(delta(&result, "INBOX").removed, [1]);
    assert_eq!(downloads(&imap), 1);
}

#[test]
fn gmail_can_check_two_broken_downloads_against_old_mail_after_the_new_range() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let folders = applied(&local_folders(), &first);
    {
        let mut world = imap.world();
        inbox(&mut world).messages.extend([message(7, "", "Cut"), message(8, "", "Hang up")]);
        world.cut_at_uids.push(7);
        world.hang_up_at_uid = Some(8);
        world.log.clear();
    }
    let result = whole(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail());
    assert_eq!(inbox_listings(&imap), ["7:8", "1:6"]);
    let news = delta(&result, "INBOX");
    assert_eq!(news.failed, [7, 8]);
    assert!(!news.complete && news.uid_seen == 6);
}

#[test]
fn gmail_delivers_the_newest_window_first_and_fills_the_gap_when_the_limit_grows() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let folders = applied(&local_folders(), &first);
    inbox(&mut imap.world()).messages.extend((7..=10).map(|uid| message(uid, "", "New")));
    imap.world().log.clear();
    let limited = SyncRequest { max_per_folder: 2, ..request(account(Some(&imap), None), folders.clone()) };
    let mut result = SyncResult::default();
    sync_as(&limited, Limits::in_pieces(), gmail(), &AtomicBool::new(false), &mut |piece| {
        if let Some(d) = piece.folders.iter().find(|d| d.remote == "INBOX" && !d.new.is_empty()) {
            assert_eq!(inbox_listings(&imap), ["7:10"]);
            assert_eq!(uids(&d.new), [9, 10]);
        }
        result.absorb(piece);
    });
    let news = delta(&result, "INBOX");
    assert_eq!(news.uid_gaps, Some(vec![(7, 8)]));
    assert!(news.left_out && news.uid_seen == 10);
    let next = whole(&request(account(Some(&imap), None), applied(&folders, &result)), Limits::in_pieces(), gmail());
    assert_eq!(uids(&delta(&next, "INBOX").new), [7, 8]);
    assert_eq!(downloads(&imap), 4);
}

#[test]
fn gmail_fallback_keeps_the_first_missed_uid_even_when_a_higher_uid_is_wanted() {
    // UID 7 won't fit this run. UID 9 becomes visible on the fallback listing and
    // either comes down or hits the message limit itself.
    for room_for_nine in [true, false] {
        let imap = Fake::imap(gmail_world());
        let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
        let folders = applied(&local_folders(), &first);
        {
            let mut world = imap.world();
            let mut large = message(7, "", "Large");
            large.claimed_size = Some(8_000);
            inbox(&mut world).messages.extend([large, message(8, "", "First"), message(9, "\\Deleted", "Restored")]);
            world.log.clear();
        }
        let limits = Limits { bytes: 4_000, messages: if room_for_nine { 2 } else { 1 }, ..Limits::in_pieces() };
        let mut result = SyncResult::default();
        sync_as(&request(account(Some(&imap), None), folders.clone()), limits, gmail(), &AtomicBool::new(false), &mut |piece| {
            if piece.folders.iter().any(|d| d.remote == "INBOX" && d.new.iter().any(|m| m.uid == 8)) {
                let mut world = imap.world();
                let messages = &mut inbox(&mut world).messages;
                messages.retain(|m| m.uid != 1);
                messages.iter_mut().find(|m| m.uid == 9).unwrap().flags.clear();
            }
            result.absorb(piece);
        });
        assert_eq!(inbox_listings(&imap), ["7:9", "1:6", "1:*"]);
        let news = delta(&result, "INBOX");
        assert_eq!(uids(&news.new), if room_for_nine { vec![8, 9] } else { vec![8] });
        assert_eq!(news.uid_seen, 6);
        assert!(!news.complete && news.failed.is_empty());
        let next = whole(&request(account(Some(&imap), None), applied(&folders, &result)), Limits::in_pieces(), gmail());
        let done = delta(&next, "INBOX");
        assert_eq!(uids(&done.new), if room_for_nine { vec![7] } else { vec![7, 9] });
        assert!(done.complete && done.uid_seen == 9);
        assert_eq!(downloads(&imap), 3);
    }
}

#[test]
fn gmail_fallback_retracts_early_mail_in_separate_and_combined_pieces() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let folders = applied(&local_folders(), &first);
    inbox(&mut imap.world()).messages.extend([message(7, "", "Gone"), message(8, "", "Stays")]);
    imap.world().log.clear();
    let mut streamed = folders.clone();
    let mut result = SyncResult::default();
    sync_as(&request(account(Some(&imap), None), folders.clone()), Limits::in_pieces(), gmail(), &AtomicBool::new(false), &mut |piece| {
        if piece.folders.iter().any(|d| d.remote == "INBOX" && d.new.iter().any(|m| m.uid == 7)) {
            inbox(&mut imap.world()).messages.retain(|m| m.uid != 1 && m.uid != 7);
        }
        streamed = applied(&streamed, &piece);
        result.absorb(piece);
    });
    assert_eq!(inbox_listings(&imap), ["7:8", "1:6", "1:*"]);
    let news = delta(&result, "INBOX");
    assert_eq!(news.removed, [1, 7]);
    assert_eq!(uids(&news.new), [8]);
    assert!(news.complete && news.uid_seen == 8);
    for states in [streamed, applied(&folders, &result)] {
        assert_eq!(states.iter().find(|s| s.remote == "INBOX").unwrap().known_uids, [2, 5, 8]);
    }
}

#[test]
fn gmail_fallback_refreshes_flags_and_labels_of_early_mail_in_separate_and_combined_pieces() {
    let imap = Fake::imap(gmail_world());
    let first = whole(&request(account(Some(&imap), None), local_folders()), Limits::in_pieces(), gmail());
    let folders = applied(&local_folders(), &first);
    inbox(&mut imap.world()).messages.push(message(7, "$Forwarded", "Stays"));
    imap.world().log.clear();
    let mut result = SyncResult::default();
    let mut refreshed = false;
    sync_as(&request(account(Some(&imap), None), folders), Limits::in_pieces(), gmail(), &AtomicBool::new(false), &mut |piece| {
        for d in piece.folders.iter().filter(|d| d.remote == "INBOX") {
            if let Some(m) = d.new.iter().find(|m| m.uid == 7) {
                assert!(!m.read && m.forwarded && m.gmail_labels.is_empty());
                let mut world = imap.world();
                let mailbox = inbox(&mut world);
                mailbox.messages.retain(|m| m.uid != 1);
                mailbox.messages.iter_mut().find(|m| m.uid == 7).unwrap().flags = "\\Seen \\Flagged Work".into();
                world.gmail_labels.push(("INBOX".into(), 7, "News".into()));
            }
            if d.flags.iter().any(|f| f.uid == 7 && f.read && f.flagged) {
                assert!(d.gmail_labels.iter().any(|g| g.uid == 7 && g.labels == ["News"]));
                refreshed = true;
            }
        }
        result.absorb(piece);
    });
    assert_eq!(inbox_listings(&imap), ["7:7", "1:6", "1:*"]);
    assert!(refreshed);
    let news = delta(&result, "INBOX");
    assert_eq!(uids(&news.new), [7]);
    let m = &news.new[0];
    assert!(m.read && m.flag == mailcraft_model::FlagStatus::Flagged);
    assert!(!m.forwarded);
    assert_eq!(m.keywords.words, ["Work"]);
    assert!(m.categories.is_empty());
    assert_eq!(m.gmail_labels, ["News"]);
}

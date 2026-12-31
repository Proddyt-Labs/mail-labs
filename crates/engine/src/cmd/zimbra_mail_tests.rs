// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Zimbra account (Z3), as the engine works out what a host should read and takes in what it
//! brings back, with results made by hand. (Against `mailcraft-zimbra`'s stand-in: the desktop
//! app's runner.)

use mailcraft_model::sync::{FolderListing, GraphFetched, GraphFolder, GraphMessage, ServerMessage, ZimbraMessagePage, ZimbraResume};
use mailcraft_model::{Address, FlagStatus};
use serde_json::json;

use super::*;

const ME: &str = "ada@example.org";
const URL: &str = "https://zimbra.example.org";

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    s.zimbra = true;
    let added = s.run("account.add", &json!({"email": ME, "kind": "zimbra", "zimbra": {"url": URL}})).unwrap();
    (s, added["id"].as_u64().unwrap())
}

fn folder(id: &str, parent: &str, name: &str, kind: FolderKind) -> GraphFolder {
    GraphFolder { id: id.into(), parent: parent.into(), name: name.into(), kind, ..Default::default() }
}

fn listing() -> FolderListing {
    FolderListing {
        folders: vec![
            folder("2", "", "Inbox", FolderKind::Inbox),
            folder("5", "", "Sent", FolderKind::Sent),
            folder("3", "", "Trash", FolderKind::Deleted),
            folder("300", "2", "Projects", FolderKind::Custom),
        ],
        complete: true,
    }
}

fn mail(id: &str, folder: &str, subject: &str, read: bool) -> GraphMessage {
    GraphMessage {
        server: ServerMessage { id: id.into(), folder: folder.into(), read: Some(read), size: 1_200, ..Default::default() },
        message_id: format!("{id}@example.org"),
        subject: subject.into(),
        from: Address::new("Bob", "bob@example.org"),
        to: vec![Address::new("", ME)],
        received: 1_700_000_000,
        sent: 1_700_000_000,
        preview: format!("Preview of {id}"),
        ..Default::default()
    }
}

fn result(account: Id, from: &str) -> ZimbraMailResult {
    ZimbraMailResult { account, email: ME.into(), url: URL.into(), username: ME.into(), from: from.into(), ..Default::default() }
}

fn apply(s: &mut Session, r: ZimbraMailResult) -> Value {
    s.run("sync.applyZimbra", &json!({"result": r})).unwrap()
}

#[test]
fn a_login_change_refuses_pieces_from_the_previous_login_before_listing() {
    let (mut s, account) = session();
    s.run("sync.zimbraRequest", &json!({"account": account})).unwrap();
    s.run("account.edit", &json!({"id": account, "zimbra": {"username": "another"}})).unwrap();
    let before = s.mailbox.clone();
    let mut old = result(account, "");
    old.listing = Some(listing());
    old.partial = true;
    assert!(s.run("sync.applyZimbra", &json!({"result": old})).is_err());
    assert_eq!(s.mailbox, before);
}

#[test]
fn sync_pieces_without_login_identity_are_refused_without_mailbox_changes() {
    let (mut s, account) = session();
    let before = s.mailbox.clone();
    let mut piece = result(account, "");
    piece.username.clear();
    piece.listing = Some(listing());
    piece.partial = true;
    assert!(s.run("sync.applyZimbra", &json!({"result": piece})).is_err());
    assert_eq!(s.mailbox, before);
}

#[test]
fn an_unusable_saved_token_can_be_replaced_by_a_fresh_result() {
    for bad in ["has spaces".to_string(), "\u{0}".into(), "x".repeat(257)] {
        let (mut s, account) = session();
        s.mailbox.account_mut(account).unwrap().zimbra.as_mut().unwrap().token = bad;
        let request: ZimbraMailRequest = serde_json::from_value(s.run("sync.zimbraRequest", &json!({"account": account})).unwrap()).unwrap();
        assert!(request.token.is_empty());
        let mut fresh = result(account, "");
        fresh.listing = Some(listing());
        (fresh.token, fresh.whole, fresh.resume) = ("4711".into(), true, Some(Vec::new()));
        apply(&mut s, fresh);
        assert_eq!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token, "4711");
    }
}

#[test]
fn missing_folders_keep_their_mail_until_reconciliation_finishes() {
    for finish in [true, false] {
        let (mut s, account) = session();
        first_read(&mut s, account);
        let id = s.mailbox.messages.values().find(|m| m.subject == "Filed").unwrap().id;
        let mut listed = result(account, "4711");
        let mut folders = listing();
        folders.folders.retain(|f| f.id != "300");
        folders.folders.push(folder("301", "", "Archive", FolderKind::Custom));
        listed.listing = Some(folders.clone());
        listed.partial = true;
        apply(&mut s, listed);
        assert!(s.mailbox.folder_by_server(account, "300").is_some());
        assert!(s.mailbox.messages.contains_key(&id));
        let mut end = result(account, "4711");
        if finish {
            let mut moved = result(account, "4711");
            moved.partial = true;
            moved.pages.push(ZimbraMessagePage { messages: vec![mail("259", "301", "Filed", true)], ..Default::default() });
            apply(&mut s, moved);
            end.listing = Some(folders);
            (end.token, end.whole, end.resume) = ("4712".into(), true, Some(Vec::new()));
        } else {
            end.listing = Some(folders);
            end.errors.push("Read failed".into());
        }
        apply(&mut s, end);
        assert_eq!(s.mailbox.folder_by_server(account, "300").is_none(), finish);
        let message = s.mailbox.messages.get(&id).unwrap();
        assert_eq!(message.server.as_ref().unwrap().folder, if finish { "301" } else { "300" });
    }
}

#[test]
fn an_incomplete_success_keeps_its_checkpoint_without_sweeping() {
    for resume in [Vec::new(), vec![ZimbraResume { folder: "2".into(), cursor: "257".into(), sort: 1 }]] {
        let (mut s, account) = session();
        first_read(&mut s, account);
        let mut removal = result(account, "4711");
        removal.partial = true;
        removal.pages.push(ZimbraMessagePage { removed: vec!["257".into()], ..Default::default() });
        apply(&mut s, removal);
        let mut checkpoint = result(account, "4711");
        checkpoint.token = "4712".into();
        checkpoint.resume = Some(resume.clone());
        let answer = apply(&mut s, checkpoint);
        assert_eq!(answer["summary"], "Stopped; carries on from here next time");
        let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
        assert_eq!(server.token, "4712");
        assert_eq!(server.resume, resume);
        assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    }
}

#[test]
fn a_completed_zimbra_round_sorts_later_inbox_arrivals() {
    for delta in [false, true] {
        let (mut s, account) = session();
        s.mailbox.junk_lists_mut(account).blocked.push("bob@example.org".into());
        first_read(&mut s, account);
        assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
        let inbox = s.mailbox.folder_by_server(account, "2").unwrap();
        let server = s.mailbox.folder(inbox).unwrap().server.as_ref().unwrap();
        assert!(server.caught_up && server.round_ended);
        assert!(server.delta.is_empty());
        let mut listed = result(account, "4711");
        let mut folders = listing();
        folders.folders.push(folder("4", "", "Junk", FolderKind::Junk));
        listed.listing = Some(folders);
        listed.partial = true;
        apply(&mut s, listed);
        let mut next = result(account, "4711");
        next.partial = true;
        next.pages.push(ZimbraMessagePage {
            folder: if delta { String::new() } else { "2".into() },
            messages: vec![mail("260", "2", "Blocked arrival", false)],
            last: true,
            ..Default::default()
        });
        apply(&mut s, next);
        assert_eq!(subjects(&s, account, "Junk"), ["Blocked arrival"]);
        assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    }
}

#[test]
fn a_delta_cannot_complete_a_pending_fresh_folder_read() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    let mut fresh = result(account, "4711");
    fresh.partial = true;
    fresh.pages.push(ZimbraMessagePage { folder: "2".into(), messages: vec![mail("257", "2", "Hello", false)], afresh: true, ..Default::default() });
    apply(&mut s, fresh);
    let mut delta = result(account, "4711");
    delta.partial = true;
    delta.pages.push(ZimbraMessagePage { messages: vec![mail("258", "2", "Later", true)], last: true, ..Default::default() });
    apply(&mut s, delta);
    let inbox = s.mailbox.folder_by_server(account, "2").unwrap();
    let server = s.mailbox.folder(inbox).unwrap().server.as_ref().unwrap();
    assert!(!server.caught_up && !server.round_ended);
    let mut tail = result(account, "4711");
    tail.partial = true;
    tail.pages.push(ZimbraMessagePage { folder: "2".into(), last: true, ..Default::default() });
    apply(&mut s, tail);
    let server = s.mailbox.folder(inbox).unwrap().server.as_ref().unwrap();
    assert!(server.caught_up && server.round_ended);
}

#[test]
fn a_page_for_a_missing_folder_blocks_the_run_token_and_sweep() {
    for delta in [false, true] {
        for split in [false, true] {
            let (mut s, account) = session();
            first_read(&mut s, account);
            let mut removal = result(account, "4711");
            removal.partial = true;
            removal.pages.push(ZimbraMessagePage { removed: vec!["257".into()], ..Default::default() });
            apply(&mut s, removal);
            let mut missing = result(account, "4711");
            missing.partial = split;
            missing.whole = !split;
            missing.pages.push(ZimbraMessagePage {
                folder: if delta { String::new() } else { "999".into() },
                messages: vec![mail("900", "999", "Not taken", false)],
                last: true,
                ..Default::default()
            });
            if !split {
                missing.token = "4712".into();
                missing.resume = Some(Vec::new());
            }
            let mut answer = apply(&mut s, missing);
            if split {
                let mut end = result(account, "4711");
                (end.token, end.whole, end.resume) = ("4712".into(), true, Some(Vec::new()));
                answer = apply(&mut s, end);
            }
            assert_eq!(answer["summary"], "Stopped; carries on from here next time");
            assert!(s.sync_status.starts_with("Stopped; carries on from here next time"));
            assert_eq!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token, "4711");
            assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
        }
    }
}

#[test]
fn reported_errors_survive_display_cleaning_and_block_a_later_finish() {
    for error in ["", "\u{0}", "\n \t", "Server error"] {
        for split in [false, true] {
            let (mut s, account) = session();
            first_read(&mut s, account);
            let mut removal = result(account, "4711");
            removal.partial = true;
            removal.pages.push(ZimbraMessagePage { removed: vec!["257".into()], ..Default::default() });
            apply(&mut s, removal);
            let mut failed = result(account, "4711");
            failed.errors.push(error.into());
            failed.partial = split;
            failed.whole = !split;
            if !split {
                failed.token = "4712".into();
                failed.resume = Some(Vec::new());
            }
            apply(&mut s, failed);
            if split {
                let mut end = result(account, "4711");
                (end.token, end.whole, end.resume) = ("4712".into(), true, Some(Vec::new()));
                apply(&mut s, end);
            }
            assert_eq!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token, "4711", "{error:?}, split={split}");
            assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
        }
    }
}

#[test]
fn an_incomplete_listing_prevents_a_later_piece_advancing_the_token() {
    let (mut s, account) = session();
    let mut partial = result(account, "");
    partial.listing = Some(FolderListing { folders: listing().folders, complete: false });
    partial.partial = true;
    apply(&mut s, partial);
    let mut end = result(account, "");
    end.whole = true;
    end.token = "5".into();
    end.resume = Some(Vec::new());
    apply(&mut s, end);
    assert!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token.is_empty());
}

#[test]
fn a_piece_for_what_is_no_zimbra_account_cuts_no_other_run() {
    // The set of cut runs is shared with Exchange server accounts: a piece sent to the wrong
    // account, or to none, is refused and leaves that account's own run as it was.
    let (mut s, zimbra) = session();
    let other = s.run("account.add", &json!({"email":"bob@example.org","incoming":{"host":"imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    for id in [other, 4242] {
        assert!(s.run("sync.applyZimbra", &json!({"result": result(id, "")})).is_err());
        assert!(!s.ews_run_cut.contains(&id), "{id}");
    }
    // The Zimbra account's own refused piece still cuts its run.
    assert!(s.run("sync.applyZimbra", &json!({"result": result(zimbra, "not-its-token")})).is_err());
    assert!(s.ews_run_cut.contains(&zimbra));
}

#[test]
fn work_offline_asks_the_zimbra_server_for_nothing() {
    let (mut s, account) = session();
    s.run("sync.offline", &json!({"value": true})).unwrap();
    for id in ["sync.zimbraRequest", "sync.zimbraFetchRequest"] {
        match s.run(id, &json!({"account": account})) {
            Err(CmdError::Disabled(why)) => assert_eq!(why, crate::cmd::send_receive::OFFLINE, "{id}"),
            other => panic!("{id} wasn't refused: {other:?}"),
        }
    }
}

#[test]
fn a_folder_whose_saved_cursor_is_no_cursor_is_read_from_its_start() {
    let (mut s, id) = session();
    s.mailbox.account_mut(id).unwrap().zimbra.as_mut().unwrap().resume =
        vec![ZimbraResume { folder: "2".into(), cursor: "25\u{0}7".into(), sort: 9 }];
    let request = s.run("sync.zimbraRequest", &json!({"account": id})).unwrap();
    assert_eq!(request["resume"], json!([{"folder": "2", "sort": 0}]));
}

#[test]
fn a_piece_that_cant_be_read_cuts_its_accounts_run() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    let mut removal = result(account, "4711");
    removal.partial = true;
    removal.pages.push(ZimbraMessagePage { removed: vec!["257".into()], ..Default::default() });
    apply(&mut s, removal);
    let mut odd = serde_json::to_value(result(account, "4711")).unwrap();
    odd["pages"] = json!(7);
    assert!(s.run("sync.applyZimbra", &json!({"result": odd})).is_err());
    assert!(s.ews_run_cut.contains(&account));
    let mut end = result(account, "4711");
    (end.token, end.whole, end.resume) = ("4712".into(), true, Some(Vec::new()));
    apply(&mut s, end);
    assert_eq!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token, "4711");
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
}

#[test]
fn a_saved_half_read_folder_holds_off_removal_until_its_read_ends() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    s.mailbox.account_mut(account).unwrap().zimbra.as_mut().unwrap().resume =
        vec![ZimbraResume { folder: "2".into(), cursor: "257".into(), sort: 1 }];
    let mut removal = result(account, "4711");
    removal.partial = true;
    removal.pages.push(ZimbraMessagePage { removed: vec!["257".into()], ..Default::default() });
    apply(&mut s, removal);
    // The run's end says it went well but brings no token, so no list of half-read folders either.
    let mut end = result(account, "4711");
    end.whole = true;
    apply(&mut s, end);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
}

#[test]
fn the_end_of_a_run_removes_and_moves_on_only_as_its_reads_allow() {
    // Every way a run can end, by what it brings (a token or none; no list of half-read folders,
    // an empty one or one with a folder in it; whole or not), what the account was left at (a
    // folder half-read or none) and whether a piece of the run was lost. One rule for all of
    // them: a refused or cut end changes nothing; the token moves, with its list, only when one
    // comes; and mail goes only when the run was whole and no folder is half-read after it.
    let open = || vec![ZimbraResume { folder: "2".into(), cursor: "257".into(), sort: 1 }];
    let mut wrong = Vec::new();
    for saved_open in [false, true] {
        for token in ["", "4712"] {
            for resume in [None, Some(false), Some(true)] {
                for whole in [false, true] {
                    for lost in [false, true] {
                        let (mut s, account) = session();
                        first_read(&mut s, account);
                        if saved_open {
                            s.mailbox.account_mut(account).unwrap().zimbra.as_mut().unwrap().resume = open();
                        }
                        let mut removal = result(account, "4711");
                        removal.partial = true;
                        removal.pages.push(ZimbraMessagePage { removed: vec!["257".into()], ..Default::default() });
                        apply(&mut s, removal);
                        if lost {
                            let mut odd = serde_json::to_value(result(account, "4711")).unwrap();
                            odd["pages"] = json!(7);
                            assert!(s.run("sync.applyZimbra", &json!({"result": odd})).is_err());
                        }
                        let mut end = result(account, "4711");
                        (end.token, end.whole) = (token.into(), whole);
                        end.resume = resume.map(|folders| if folders { open() } else { Vec::new() });
                        let refused = s.run("sync.applyZimbra", &json!({"result": end})).is_err();
                        // (A token comes with its list, or the piece is no end of a run.)
                        let kept = lost || (!token.is_empty() && resume.is_none());
                        let moved = !kept && !token.is_empty();
                        let left_open = if moved { resume == Some(true) } else { saved_open };
                        let removed = !kept && whole && !token.is_empty() && !left_open && resume != Some(true);
                        let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
                        let got = (refused, server.token.clone(), !server.resume.is_empty(), subjects(&s, account, "Inbox").len());
                        let want = (
                            !token.is_empty() && resume.is_none(),
                            if moved { "4712" } else { "4711" }.to_string(),
                            left_open,
                            if removed { 1 } else { 2 },
                        );
                        if got != want {
                            wrong.push(format!(
                                "saved_open={saved_open} token={token:?} resume={resume:?} whole={whole} lost={lost}: {got:?}, not {want:?}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_piece_lost_inside_a_fresh_read_keeps_the_token_and_the_mail() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // The server can't go on from the token, so the run reads the mailbox afresh: the Inbox's
    // first page marks what the folder held as gone until the read brings it again.
    let mut inbox = result(account, "4711");
    inbox.pages =
        vec![ZimbraMessagePage { folder: "2".into(), messages: vec![mail("257", "2", "Hello", false)], afresh: true, ..Default::default() }];
    inbox.partial = true;
    apply(&mut s, inbox);
    // The page that would have brought "Later" back can't be read.
    let mut odd = serde_json::to_value(result(account, "4711")).unwrap();
    odd["pages"] = json!(7);
    assert!(s.run("sync.applyZimbra", &json!({"result": odd})).is_err());
    // The run ends as if it had gone well: with a piece lost, it neither moves on nor removes.
    let mut end = result(account, "4711");
    (end.token, end.whole, end.resume) = ("4800".into(), true, Some(Vec::new()));
    apply(&mut s, end);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    // The folder the cut fresh read had begun is named to be read again, from its start.
    let again = ZimbraResume { folder: "2".into(), ..Default::default() };
    assert_eq!((server.token.as_str(), server.resume.as_slice()), ("4711", [again].as_slice()));
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    assert_eq!(subjects(&s, account, "Projects"), ["Filed"]);
}

#[test]
fn a_folder_read_again_from_its_start_misses_nothing_when_nothing_else_changed() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // The Inbox was left half-read, at a cursor that is none (a damaged file).
    s.mailbox.account_mut(account).unwrap().zimbra.as_mut().unwrap().resume =
        vec![ZimbraResume { folder: "2".into(), cursor: "25\u{0}7".into(), sort: 9 }];
    let request = s.run("sync.zimbraRequest", &json!({"account": account})).unwrap();
    assert_eq!((request["token"].as_str(), &request["resume"]), (Some("4711"), &json!([{"folder": "2", "sort": 0}])), "{request}");
    // The run that request asks for: no changes since the token, and the Inbox from its start,
    // which brings the older message the half-read left out.
    let mut inbox = result(account, "4711");
    inbox.pages = vec![ZimbraMessagePage {
        folder: "2".into(),
        messages: vec![mail("257", "2", "Hello", false), mail("258", "2", "Later", true), mail("120", "2", "Older", true)],
        afresh: true,
        last: true,
        ..Default::default()
    }];
    inbox.partial = true;
    apply(&mut s, inbox);
    let mut end = result(account, "4711");
    (end.token, end.whole, end.resume) = ("4711".into(), true, Some(Vec::new()));
    apply(&mut s, end);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later", "Older"]);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!((server.token.as_str(), server.resume.is_empty()), ("4711", true));
    // And nothing is asked for a second time.
    assert_eq!(s.run("sync.zimbraRequest", &json!({"account": account})).unwrap().get("resume"), None);
}

#[test]
fn the_request_goes_on_from_no_more_folders_than_a_listing_holds() {
    let (mut s, id) = session();
    let most = mailcraft_model::sync::MAX_LISTED_FOLDERS;
    s.mailbox.account_mut(id).unwrap().zimbra.as_mut().unwrap().resume =
        (0..most + 50).map(|i| ZimbraResume { folder: format!("{}", i + 10), ..Default::default() }).collect();
    let request = s.run("sync.zimbraRequest", &json!({"account": id})).unwrap();
    assert_eq!(request["resume"].as_array().map(Vec::len), Some(most));
}

#[test]
fn a_fresh_read_cut_short_then_a_delta_that_ends_whole_removes_nothing_the_server_has() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // The server can't go on from the token and falls back to a fresh read: the Inbox's first
    // page marks what the folder held as gone until the read brings it again.
    let mut inbox = result(account, "4711");
    inbox.pages =
        vec![ZimbraMessagePage { folder: "2".into(), messages: vec![mail("257", "2", "Hello", false)], afresh: true, ..Default::default() }];
    inbox.partial = true;
    apply(&mut s, inbox);
    // The run is cut there (a last piece that says something went wrong, no token kept): the
    // account is still at the old token, and the half-read folder is named to be read again.
    let mut bad = result(account, "4711");
    bad.errors = vec!["Couldn't send and receive with the Zimbra server while reading messages: refused".into()];
    apply(&mut s, bad);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    let again = ZimbraResume { folder: "2".into(), ..Default::default() };
    assert_eq!((server.token.as_str(), server.resume.as_slice()), ("4711", [again.clone()].as_slice()));
    // The request still goes on from the token, and names the folder to read from its start.
    let request = s.run("sync.zimbraRequest", &json!({"account": account})).unwrap();
    assert_eq!((request["token"].as_str(), &request["resume"]), (Some("4711"), &json!([{"folder": "2", "sort": 0}])), "{request}");
    // A run that ends whole but brings no token and no fresh resume list — a piece that
    // can't move the token can't wipe the saved entry either — sweeps nothing the marks
    // left: the half-read folder named in the saved list holds removal off.
    let mut end = result(account, "4711");
    end.whole = true;
    apply(&mut s, end);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    assert_eq!(subjects(&s, account, "Projects"), ["Filed"]);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!((server.token.as_str(), server.resume.as_slice()), ("4711", [again].as_slice()));
    // The run the request asks for reads the folder from its start (both messages back), and its
    // end's empty list lets the token stand; nothing was ever gone for good.
    let mut inbox = result(account, "4711");
    inbox.pages = vec![ZimbraMessagePage {
        folder: "2".into(),
        messages: vec![mail("257", "2", "Hello", false), mail("258", "2", "Later", true)],
        afresh: true,
        last: true,
        ..Default::default()
    }];
    inbox.partial = true;
    apply(&mut s, inbox);
    let mut end = result(account, "4711");
    (end.token, end.whole, end.resume) = ("4800".into(), true, Some(Vec::new()));
    apply(&mut s, end);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    assert_eq!(subjects(&s, account, "Projects"), ["Filed"]);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!((server.token.as_str(), server.resume.is_empty()), ("4800", true));
}

#[test]
fn a_message_the_server_really_dropped_still_goes_with_the_read_again() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // The same cut fresh read as above: the half-read Inbox is named to be read again.
    let mut inbox = result(account, "4711");
    inbox.pages =
        vec![ZimbraMessagePage { folder: "2".into(), messages: vec![mail("257", "2", "Hello", false)], afresh: true, ..Default::default() }];
    inbox.partial = true;
    apply(&mut s, inbox);
    let mut bad = result(account, "4711");
    bad.errors = vec!["Couldn't send and receive with the Zimbra server while reading messages: refused".into()];
    apply(&mut s, bad);
    // The re-read the next run makes brings only what the server still has: "Later" was really
    // dropped, and the end that follows removes it.
    let mut again = result(account, "4711");
    again.pages = vec![ZimbraMessagePage {
        folder: "2".into(),
        messages: vec![mail("257", "2", "Hello", false)],
        afresh: true,
        last: true,
        ..Default::default()
    }];
    again.partial = true;
    apply(&mut s, again);
    let mut end = result(account, "4711");
    (end.token, end.whole, end.resume) = ("4800".into(), true, Some(Vec::new()));
    apply(&mut s, end);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello"]);
    assert_eq!(subjects(&s, account, "Projects"), ["Filed"]);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!((server.token.as_str(), server.resume.is_empty()), ("4800", true));
}

#[test]
fn a_fresh_page_for_a_folder_the_saved_list_cannot_hold_takes_nothing_and_cuts_the_run() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // As many live folders as the saved list holds (two listing pieces, each under the
    // per-piece cap; the Inbox itself is not one of them).
    let most = mailcraft_model::sync::MAX_LISTED_FOLDERS;
    for half in 0..2 {
        let mut listed = result(account, "4711");
        let mut folders = FolderListing { complete: true, ..Default::default() };
        for i in 0..most / 2 {
            folders.folders.push(folder(&format!("{}", 1_000 + half * most / 2 + i), "", &format!("Folder {i}"), FolderKind::Custom));
        }
        listed.listing = Some(folders);
        listed.partial = true;
        apply(&mut s, listed);
    }
    s.mailbox.account_mut(account).unwrap().zimbra.as_mut().unwrap().resume =
        (0..most).map(|i| ZimbraResume { folder: format!("{}", 1_000 + i), ..Default::default() }).collect();
    // A fresh-read page for the Inbox can't be noted anywhere: it isn't taken, nothing is
    // marked gone, and the run counts as cut.
    let mut inbox = result(account, "4711");
    inbox.pages =
        vec![ZimbraMessagePage { folder: "2".into(), messages: vec![mail("257", "2", "Hello", false)], afresh: true, ..Default::default() }];
    inbox.partial = true;
    apply(&mut s, inbox);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!(server.resume.len(), most);
    assert!(!server.resume.iter().any(|entry| entry.folder == "2"));
    assert!(s.mailbox.messages.values().all(|m| m.server.as_ref().is_none_or(|server| !server.gone)));
    // And an end of the run that went 'well' sweeps nothing for the piece that was lost.
    let mut end = result(account, "4711");
    (end.token, end.whole, end.resume) = ("4800".into(), true, Some(Vec::new()));
    apply(&mut s, end);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!(server.token, "4711");
}

#[test]
fn a_fresh_page_whose_folder_is_no_id_names_nothing_and_cuts_the_run() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // A folder id that is no id is never named to be read again: the page is not taken and the
    // run counts as cut.
    assert!(!crate::cmd::zimbra_down::read_again(&mut s.mailbox, account, ""));
    assert!(!crate::cmd::zimbra_down::read_again(&mut s.mailbox, account, "bad\u{7}id"));
    assert!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().resume.is_empty());
    // The piece's own check already refuses such a page: nothing is marked gone, and the run
    // that was cut moves no token on its end.
    let mut page = result(account, "4711");
    page.partial = true;
    page.pages.push(ZimbraMessagePage {
        folder: "bad\u{7}id".into(),
        messages: vec![mail("257", "2", "Hello", false)],
        afresh: true,
        ..Default::default()
    });
    assert!(s.run("sync.applyZimbra", &json!({"result": page})).is_err());
    assert!(s.mailbox.messages.values().all(|m| m.server.as_ref().is_none_or(|server| !server.gone)));
    let mut end = result(account, "4711");
    (end.token, end.whole, end.resume) = ("4800".into(), true, Some(Vec::new()));
    apply(&mut s, end);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!(server.token, "4711");
    assert!(server.resume.is_empty());
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
}

#[test]
fn an_end_piece_that_brings_no_token_removes_nothing() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // A page marks "Hello" gone; the piece that ends the run says it went well but keeps no
    // token to go on from: nothing is pruned or swept.
    let mut removal = result(account, "4711");
    removal.partial = true;
    removal.pages.push(ZimbraMessagePage { removed: vec!["257".into()], ..Default::default() });
    apply(&mut s, removal);
    let mut end = result(account, "4711");
    end.whole = true;
    apply(&mut s, end);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!(server.token, "4711");
}

#[test]
fn a_folder_whose_name_cleans_to_nothing_is_kept_under_its_id() {
    let (mut s, account) = session();
    // A folder the server names with nothing that survives cleaning is kept, named by its id:
    // dropped, it would make the listing incomplete and cut every run for good.
    let mut listed = result(account, "");
    let mut folders = listing();
    folders.folders.push(folder("42", "", " \t", FolderKind::Custom));
    listed.listing = Some(folders);
    (listed.token, listed.whole, listed.resume) = ("4711".into(), true, Some(Vec::new()));
    apply(&mut s, listed);
    let kept = s.mailbox.folder_by_server(account, "42").unwrap();
    assert_eq!(s.mailbox.folder(kept).unwrap().name, "42");
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!(server.token, "4711");
}

#[test]
fn rules_leave_zimbra_arrivals_alone_but_a_blocked_sender_still_sorts() {
    let (mut s, account) = session();
    s.mailbox.junk_lists_mut(account).blocked.push("zoe@example.org".into());
    first_read(&mut s, account);
    let projects = s.mailbox.folder_by_server(account, "300").unwrap();
    // A rule that would file Bob's mail into Projects waits for nothing yet: nothing of a
    // Zimbra account's changes goes up in this part, so no rule sorts its arrivals.
    let rule = json!({"name": "File Bob", "account": account, "server": false,
        "conditions": [{"type": "fromContains", "value": "bob"}],
        "actions": [{"type": "moveTo", "value": projects}]});
    s.run("rules.add", &rule).unwrap();
    let mut listed = result(account, "4711");
    let mut folders = listing();
    folders.folders.push(folder("4", "", "Junk", FolderKind::Junk));
    listed.listing = Some(folders);
    listed.partial = true;
    apply(&mut s, listed);
    let mut zoe = mail("261", "2", "Blocked arrival", false);
    zoe.from = Address::new("Zoe", "zoe@example.org");
    let mut next = result(account, "4711");
    next.partial = true;
    next.pages.push(ZimbraMessagePage {
        folder: "2".into(),
        messages: vec![mail("260", "2", "Rule arrival", false), zoe],
        last: true,
        ..Default::default()
    });
    apply(&mut s, next);
    // The rule's move didn't happen; the Blocked Senders list still sorts.
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later", "Rule arrival"]);
    assert_eq!(subjects(&s, account, "Junk"), ["Blocked arrival"]);
    assert_eq!(subjects(&s, account, "Projects"), ["Filed"]);
}
fn subjects(s: &Session, account: Id, kind_or_name: &str) -> Vec<String> {
    let folder = s.mailbox.folders.iter().find(|f| f.account == account && f.name == kind_or_name).map(|f| f.id).unwrap();
    let mut out: Vec<String> = s.mailbox.messages.values().filter(|m| m.folder == folder).map(|m| m.subject.clone()).collect();
    out.sort();
    out
}

/// A first read: the folders, then each folder afresh, then the token in the last piece.
fn first_read(s: &mut Session, account: Id) {
    let mut listed = result(account, "");
    (listed.listing, listed.well_known, listed.partial) = (Some(listing()), vec!["2".into(), "3".into(), "5".into()], true);
    apply(s, listed);
    let mut inbox = result(account, "");
    inbox.pages = vec![ZimbraMessagePage {
        folder: "2".into(),
        messages: vec![mail("257", "2", "Hello", false), mail("258", "2", "Later", true)],
        afresh: true,
        last: true,
        ..Default::default()
    }];
    inbox.partial = true;
    apply(s, inbox);
    let mut projects = result(account, "");
    projects.pages = vec![ZimbraMessagePage {
        folder: "300".into(),
        messages: vec![mail("259", "300", "Filed", true)],
        afresh: true,
        last: true,
        ..Default::default()
    }];
    projects.partial = true;
    apply(s, projects);
    let mut last = result(account, "");
    (last.token, last.whole, last.resume) = ("4711".into(), true, Some(Vec::new()));
    apply(s, last);
}

#[test]
fn the_request_says_where_the_server_is_and_where_its_changes_go_on_from() {
    let (mut s, account) = session();
    let request = s.run("sync.zimbraRequest", &json!({"account": account})).unwrap();
    assert_eq!((request["url"].as_str(), request["email"].as_str(), request.get("token")), (Some(URL), Some(ME), None));
    assert!(request.get("password").is_none());
    s.mailbox.account_mut(account).unwrap().zimbra.as_mut().unwrap().token = "4711".into();
    assert_eq!(s.run("sync.zimbraRequest", &json!({"account": account})).unwrap()["token"], "4711");
    // A token that is no token is not gone on from.
    s.mailbox.account_mut(account).unwrap().zimbra.as_mut().unwrap().token = "47 11".into();
    assert!(s.run("sync.zimbraRequest", &json!({"account": account})).unwrap().get("token").is_none());
    s.zimbra = false;
    assert!(s.run("sync.zimbraRequest", &json!({"account": account})).is_err());
}

#[test]
fn a_first_read_brings_the_folders_and_their_mail_and_keeps_the_token() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    assert_eq!(subjects(&s, account, "Projects"), ["Filed"]);
    let projects = s.mailbox.folders.iter().find(|f| f.account == account && f.name == "Projects").unwrap();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    assert_eq!(projects.parent, Some(inbox));
    assert!(s.mailbox.folder(inbox).unwrap().server.as_ref().unwrap().well_known);
    assert_eq!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token, "4711");
    let hello = s.mailbox.messages.values().find(|m| m.subject == "Hello").unwrap();
    assert!(!hello.read && hello.server.as_ref().is_some_and(|sv| sv.id == "257"));
}

#[test]
fn a_delta_moves_marks_and_removes_by_server_id() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    let mut delta = result(account, "4711");
    delta.pages = vec![ZimbraMessagePage {
        messages: vec![mail("257", "300", "Hello", true), mail("260", "2", "Brand new", false)],
        removed: vec!["258".into()],
        last: true,
        ..Default::default()
    }];
    (delta.token, delta.whole, delta.resume) = ("4712".into(), true, Some(Vec::new()));
    let said = apply(&mut s, delta);
    assert_eq!(said["new"], 1);
    assert_eq!(subjects(&s, account, "Inbox"), ["Brand new"]);
    assert_eq!(subjects(&s, account, "Projects"), ["Filed", "Hello"]);
    let hello = s.mailbox.messages.values().find(|m| m.subject == "Hello").unwrap();
    assert!(hello.read);
    assert_eq!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token, "4712");
}

#[test]
fn a_piece_from_another_token_or_server_is_refused_and_a_cut_run_keeps_no_token() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    // Went on from a token the account isn't at.
    let mut stale = result(account, "1");
    stale.pages = vec![ZimbraMessagePage { removed: vec!["257".into()], last: true, ..Default::default() }];
    assert!(s.run("sync.applyZimbra", &json!({"result": stale})).is_err());
    let mut elsewhere = result(account, "4711");
    elsewhere.url = "https://other.example.org".into();
    assert!(s.run("sync.applyZimbra", &json!({"result": elsewhere})).is_err());
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    // A run that went wrong keeps the mailbox at its token, and removes nothing.
    let mut removal = result(account, "4711");
    removal.pages = vec![ZimbraMessagePage { removed: vec!["257".into()], last: true, ..Default::default() }];
    removal.partial = true;
    apply(&mut s, removal);
    let mut failed = result(account, "4711");
    (failed.token, failed.resume, failed.errors) = ("4712".into(), Some(Vec::new()), vec!["Couldn't send and receive".into()]);
    apply(&mut s, failed);
    assert_eq!(s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap().token, "4711");
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
}

#[test]
fn a_piece_names_the_account_and_server_it_is_for_whatever_their_case() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    let before = s.mailbox.clone();
    let mut no_email = result(account, "4711");
    no_email.email.clear();
    no_email.pages = vec![ZimbraMessagePage { removed: vec!["257".into()], last: true, ..Default::default() }];
    assert!(s.run("sync.applyZimbra", &json!({"result": no_email})).is_err());
    let mut no_server = result(account, "4711");
    no_server.url.clear();
    no_server.pages = vec![ZimbraMessagePage { removed: vec!["257".into()], last: true, ..Default::default() }];
    assert!(s.run("sync.applyZimbra", &json!({"result": no_server})).is_err());
    // (Another path at the same host is another service, as an edit of the account takes it.)
    let mut other_path = result(account, "4711");
    other_path.url = format!("{URL}/other");
    other_path.pages = vec![ZimbraMessagePage { removed: vec!["257".into()], last: true, ..Default::default() }];
    assert!(s.run("sync.applyZimbra", &json!({"result": other_path})).is_err());
    assert_eq!(s.mailbox, before);
    // The same server written in other capitals, and with a slash at its end, is the same server.
    let mut same = result(account, "4711");
    same.url = "HTTPS://Zimbra.Example.org/".into();
    same.email = ME.to_uppercase();
    assert!(s.run("sync.applyZimbra", &json!({"result": same})).is_ok());
}

#[test]
fn hostile_pieces_are_held_to_their_sizes() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    let mut odd = result(account, "4711");
    let mut bad = mail("bad\u{0}id", "2", "x", true);
    bad.server.folder = "2".into();
    odd.pages = vec![ZimbraMessagePage { messages: vec![bad, mail("261", "2", "Line\r\nbreak", false)], last: true, ..Default::default() }];
    (odd.token, odd.whole, odd.resume) = ("4712".into(), true, Some(Vec::new()));
    assert!(s.run("sync.applyZimbra", &json!({"result": odd.clone()})).is_err());
    // Past the model's check, a piece that had to be cut keeps no token.
    odd.pages[0].messages.remove(0);
    odd.pages[0].messages[0].server.categories = vec!["\u{7}".into()];
    apply(&mut s, odd);
    assert!(subjects(&s, account, "Inbox").contains(&"Line break".to_string()));
}

#[test]
fn a_folder_left_half_read_is_gone_on_from_and_nothing_goes_before_its_end() {
    let (mut s, account) = session();
    // A first read stopped inside the Inbox, at message 258.
    let mut listed = result(account, "");
    (listed.listing, listed.well_known, listed.partial) = (Some(listing()), vec!["2".into(), "3".into(), "5".into()], true);
    apply(&mut s, listed);
    let mut inbox = result(account, "");
    inbox.pages = vec![ZimbraMessagePage {
        folder: "2".into(),
        messages: vec![mail("257", "2", "Hello", false), mail("258", "2", "Later", true)],
        afresh: true,
        ..Default::default()
    }];
    inbox.partial = true;
    apply(&mut s, inbox);
    let mut last = result(account, "");
    (last.token, last.whole, last.resume) = ("4711".into(), true, Some(vec![ZimbraResume { folder: "2".into(), cursor: "258".into(), sort: 5 }]));
    apply(&mut s, last);
    // The next request goes on from where the read stopped, with the token.
    let request = s.run("sync.zimbraRequest", &json!({"account": account})).unwrap();
    assert_eq!(request["resume"], json!([{"folder": "2", "cursor": "258", "sort": 5}]), "{request}");
    // A delta that still leaves a folder half-read removes nothing, though the run went well.
    let mut delta = result(account, "4711");
    delta.pages = vec![ZimbraMessagePage { removed: vec!["257".into()], last: true, ..Default::default() }];
    (delta.token, delta.whole, delta.resume) = ("4712".into(), true, Some(vec![ZimbraResume { folder: "2".into(), cursor: "258".into(), sort: 5 }]));
    apply(&mut s, delta);
    assert_eq!(subjects(&s, account, "Inbox"), ["Hello", "Later"]);
    // The run that finishes the read ends it: "Hello" is gone, "Later" is all the read brought.
    let mut tail = result(account, "4712");
    tail.pages = vec![ZimbraMessagePage { folder: "2".into(), messages: vec![mail("258", "2", "Later", true)], last: true, ..Default::default() }];
    (tail.token, tail.whole, tail.resume) = ("4713".into(), true, Some(Vec::new()));
    apply(&mut s, tail);
    assert_eq!(subjects(&s, account, "Inbox"), ["Later"]);
    let server = s.mailbox.account(account).unwrap().zimbra.as_ref().unwrap();
    assert_eq!((server.token.as_str(), server.resume.is_empty()), ("4713", true));
}

#[test]
fn messages_are_fetched_whole_by_server_id() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    let hello = s.mailbox.messages.values().find(|m| m.subject == "Hello").map(|m| m.id).unwrap();
    let asked = s.run("sync.zimbraFetchRequest", &json!({"account": account, "message": hello})).unwrap();
    assert_eq!(asked["ids"], json!(["257"]));
    assert_eq!(asked["url"], URL);
    let mime =
        b"From: Bob <bob@example.org>\r\nTo: ada@example.org\r\nSubject: Hello\r\nMessage-ID: <257@example.org>\r\n\r\nThe whole text.\r\n".to_vec();
    let fetched = GraphFetchResult { account, email: ME.into(), fetched: vec![GraphFetched { id: "257".into(), mime }], ..Default::default() };
    s.run("sync.applyZimbraFetch", &json!({"result": fetched})).unwrap();
    let hello = s.mailbox.message(hello).unwrap();
    assert!(hello.body.text.contains("The whole text"));
    assert_eq!(hello.flag, FlagStatus::None);
}

/// A message larger than is taken is passed over, in later sessions too (#3129), and named once.
#[test]
fn a_message_too_large_to_download_is_not_asked_for_again() {
    let (mut s, account) = session();
    first_read(&mut s, account);
    let hello = s.mailbox.messages.values().find(|m| m.subject == "Hello").map(|m| m.id).unwrap();
    // (New enough to be kept offline.)
    let now = s.now();
    s.mailbox.message_mut(hello).unwrap().received = now;
    let asks = |s: &mut Session| {
        let asked = s.run("sync.zimbraFetchRequest", &json!({"account": account})).unwrap();
        asked["ids"].as_array().is_some_and(|ids| ids.contains(&json!("257")))
    };
    assert!(asks(&mut s));
    let result = || GraphFetchResult { account, email: ME.into(), too_large: vec!["257".into()], failed: vec!["257".into()], ..Default::default() };
    let answer = s.run("sync.applyZimbraFetch", &json!({"result": result()})).unwrap();
    assert_eq!(answer["tooLarge"].as_array().map(Vec::len), Some(1), "{answer}");
    assert!(s.mailbox.message(hello).unwrap().never_coming());
    // (As when the mailbox is opened again.)
    s.graph_unfetchable.clear();
    assert!(!asks(&mut s));
    let answer = s.run("sync.applyZimbraFetch", &json!({"result": result()})).unwrap();
    assert_eq!(answer["tooLarge"], json!([]), "said once");
}

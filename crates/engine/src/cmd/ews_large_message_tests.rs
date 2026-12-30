// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message of an Exchange server account that is larger than MailCraft takes (#3129): it stays
//! as its headers, says so, is told of once, and is never asked for again.

use mailcraft_model::Message;
use mailcraft_model::sync::{EwsFolderDeltas, EwsMessagePage, GraphFetched, GraphFolder, GraphMessage, ServerMessage};
use serde_json::json;

use super::*;

const ME: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

fn piece(account: Id) -> EwsMailResult {
    EwsMailResult { account, email: ME.into(), url: URL.into(), partial: true, ..Default::default() }
}

fn listed(id: &str, key: &str, draft: bool) -> GraphMessage {
    GraphMessage {
        server: ServerMessage { id: id.into(), size: 60 << 20, change_key: key.into(), ..Default::default() },
        subject: format!("About {id}"),
        received: 1_000,
        preview: "Attached are the drawings".into(),
        draft: Some(draft),
        ..Default::default()
    }
}

/// An account with "Drawings" (`big`) and "Kickoff" (`small`) listed in its Inbox, and a draft
/// (`draft`), keeping all its mail.
fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let added = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    s.run("account.edit", &json!({"id": account, "keepOffline": "all", "downloadInFull": "everything"})).unwrap();
    let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
    let changed = vec![folder("F1", "Inbox", FolderKind::Inbox), folder("F2", "Drafts", FolderKind::Drafts)];
    let folders = Some(EwsFolderDeltas { changed, afresh: true, ..Default::default() });
    apply_ews_mail(&mut s, EwsMailResult { folders, hierarchy: "H1".into(), ..piece(account) }).unwrap();
    page(&mut s, account, "F1", "", "S1", vec![listed("big", "K1", false), listed("small", "K1", false)]);
    page(&mut s, account, "F2", "", "D1", vec![listed("draft", "K1", true)]);
    (s, account)
}

fn page(s: &mut Session, account: Id, folder: &str, from: &str, state: &str, messages: Vec<GraphMessage>) {
    let page = EwsMessagePage {
        folder: folder.into(),
        messages,
        afresh: from.is_empty(),
        last: true,
        from: from.into(),
        state: state.into(),
        ..Default::default()
    };
    apply_ews_mail(s, EwsMailResult { pages: vec![page], ..piece(account) }).unwrap();
}

fn here<'s>(s: &'s Session, id: &str) -> &'s Message {
    s.mailbox.messages.values().find(|m| m.server.as_ref().is_some_and(|server| server.id == id)).unwrap()
}

fn too_large(account: Id, ids: &[&str]) -> GraphFetchResult {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    GraphFetchResult { account, email: ME.into(), failed: ids.clone(), too_large: ids, versions: versions("K1"), ..Default::default() }
}

/// "draft" asked for in the version `key`.
fn versions(key: &str) -> std::collections::BTreeMap<String, String> {
    [("draft".to_owned(), key.to_owned())].into()
}

fn queue(s: &Session, account: Id) -> Vec<String> {
    let mut ids = ews_fetch_request(s, account, None, 100).unwrap().ids;
    ids.sort();
    ids
}

/// The mailbox saved and opened again: what this session alone remembered is gone.
fn opened_again(s: &Session) -> Session {
    let mut again = Session::empty();
    again.mailbox = serde_json::from_value(serde_json::to_value(&s.mailbox).unwrap()).unwrap();
    again
}

/// Before, it was asked for again at every start, and each time its reading pane showed it.
#[test]
fn a_message_too_large_is_asked_for_once_and_not_again_after_a_restart() {
    let (mut s, account) = session();
    assert_eq!(queue(&s, account), ["big", "draft", "small"]);
    apply_ews_fetch(&mut s, too_large(account, &["big"])).unwrap();
    assert_eq!(queue(&s, account), ["draft", "small"]);
    let again = opened_again(&s);
    assert_eq!(queue(&again, account), ["draft", "small"], "it is not asked for at every start");
    let big = here(&again, "big");
    assert!(ews_fetch_request(&again, account, Some(big.id), 1).unwrap().ids.is_empty(), "nor when it is opened");
    assert!(!again.mailbox.fetchable(big));
    // It is still only its headers, on the server, and known to be: nothing takes it for whole.
    assert!(big.unfetched && big.not_downloaded > 50 << 20 && big.partly_here());
    assert_eq!((big.subject.as_str(), big.body.text.as_str()), ("About big", "Attached are the drawings"));
}

#[test]
fn the_owner_is_told_once_which_message_is_too_large() {
    let (mut s, account) = session();
    let said = apply_ews_fetch(&mut s, too_large(account, &["big"])).unwrap();
    let lines: Vec<&str> = said["tooLarge"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("About big") && lines[0].contains("50.0 MB"), "{lines:?}");
    // Said again by a host, it is no news.
    let said = apply_ews_fetch(&mut s, too_large(account, &["big"])).unwrap();
    assert_eq!(said["tooLarge"], json!([]));
}

/// A host's word is held to what is asked: an id that is none, or of a message that is here whole,
/// marks nothing; and one that came larger than is kept is as one the host said was.
#[test]
fn only_a_message_still_to_come_is_marked() {
    let (mut s, account) = session();
    let mime = b"From: zoe@example.org\r\nSubject: Kickoff\r\n\r\nThe whole text.\r\n".to_vec();
    let fetched = vec![GraphFetched { id: "small".into(), mime }];
    apply_ews_fetch(&mut s, GraphFetchResult { fetched, ..too_large(account, &["small", "nobody", "b\u{1}d"]) }).unwrap();
    assert!(!here(&s, "small").unfetched && here(&s, "small").not_downloaded == 0);
    let fetched = vec![GraphFetched { id: "big".into(), mime: vec![b'x'; (50 << 20) + 1] }];
    let said = apply_ews_fetch(&mut s, GraphFetchResult { fetched, ..too_large(account, &[]) }).unwrap();
    assert_eq!(said["tooLarge"].as_array().unwrap().len(), 1);
    assert!(here(&s, "big").not_downloaded > 0);
}

/// It can't be moved to another account, whose copy would be the headers alone, nor forwarded as
/// a file; and a draft made smaller elsewhere is fetched again.
#[test]
fn a_message_too_large_stays_where_it_is_and_a_draft_changed_there_is_fetched_again() {
    let (mut s, account) = session();
    apply_ews_fetch(&mut s, too_large(account, &["big", "draft"])).unwrap();
    let big = here(&s, "big").id;
    let why = s.run("mail.forwardAsAttachment", &json!({"ids": [big]})).unwrap_err().to_string();
    assert!(why.contains("too large to download"), "{why}");
    let local = s.run("account.add", &json!({"email": "zoe@example.org", "kind": "local"})).unwrap()["id"].as_u64().unwrap();
    let to = s.mailbox.folders.iter().find(|f| f.account == local).unwrap().id;
    let _ = s.run("mail.move", &json!({"ids": [big], "folder": to}));
    let big = here_or_moving(&s, big);
    assert!(big.unfetched && big.not_downloaded > 0, "never taken for whole, so its original is never let go");
    page(&mut s, account, "F2", "D1", "D2", vec![listed("draft", "K2", true)]);
    assert_eq!(here(&s, "draft").not_downloaded, 0);
    assert!(opened_again(&s).mailbox.fetchable(here(&s, "draft")));
}

fn here_or_moving(s: &Session, id: Id) -> &Message {
    s.mailbox.message(id).unwrap()
}

/// Nothing sends or prints the headers and preview as the message, and each says why: that it is
/// too large, not that it will come once it is opened. A reply only quotes what is here, as one to
/// an IMAP message too large to download does.
#[test]
fn a_message_too_large_is_never_sent_on_from_its_preview() {
    let (mut s, account) = session();
    apply_ews_fetch(&mut s, too_large(account, &["big", "draft"])).unwrap();
    let (big, draft) = (here(&s, "big").id, here(&s, "draft").id);
    s.mailbox.message_mut(big).unwrap().from = mailcraft_model::Address { email: ME.into(), ..Default::default() };
    let mut wrong = Vec::new();
    for (command, id) in [("mail.forward", big), ("mail.resend", big), ("mail.editDraft", draft)] {
        let params = json!({"id": id});
        // (The window waits for no download of it, so the command is what refuses.)
        assert!(s.fetch_first_plan(command, &params).ok().flatten().is_none(), "{command}");
        match s.run(command, &params) {
            Err(why) if why.to_string().contains("50.0 MB") => {}
            other => wrong.push((command, format!("{other:?}"))),
        }
    }
    match s.print_ids(&[big]) {
        Err(why) if why.to_string().contains("50.0 MB") => {}
        other => wrong.push(("file.print", format!("{other:?}"))),
    }
    for command in ["mail.reply", "mail.replyAll"] {
        s.run(command, &json!({"id": big})).unwrap();
    }
    match s.run("compose.attachItem", &json!({"id": big})) {
        Err(why) if why.to_string().contains("too large to download") => {}
        other => wrong.push(("compose.attachItem", format!("{other:?}"))),
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A list in part ends in no state, and the one kept from before goes too (#3144): gone on from, it
/// would bring the same changes, more than are taken in, before the list is read again, every run.
#[test]
fn a_folder_list_in_part_forgets_the_state_kept_from_before() {
    let (mut s, account) = session();
    let kept = |s: &Session| s.mailbox.account(account).unwrap().ews.as_ref().unwrap().hierarchy.clone();
    let changed = vec![GraphFolder { id: "F1".into(), name: "Inbox".into(), kind: FolderKind::Inbox, ..Default::default() }];
    let list = |in_part| Some(EwsFolderDeltas { changed: changed.clone(), in_part, ..Default::default() });
    // (A piece that had to be cut has no state either, and leaves the one here, to be read again.)
    apply_ews_mail(&mut s, EwsMailResult { folders: list(false), ..piece(account) }).unwrap();
    assert_eq!(kept(&s), "H1");
    s.dirty = false;
    let folders = s.mailbox.folders.len();
    apply_ews_mail(&mut s, EwsMailResult { folders: list(true), ..piece(account) }).unwrap();
    assert_eq!(kept(&s), "");
    assert!(s.dirty, "and that is saved");
    assert_eq!(s.mailbox.folders.len(), folders, "nothing goes for not being listed");
}

/// `id`, its size as its server lists it `listed`.
fn listed_at(s: &mut Session, id: &str, listed: u64) {
    let at = here(s, id).id;
    s.mailbox.message_mut(at).unwrap().server.as_mut().unwrap().size = listed;
}

/// Only what a message weighs says that it is too large: what the host found once it was read, or
/// an answer past what is read of one the server lists as too large as well. One that merely didn't
/// come is passed over for this session, whatever size is listed.
#[test]
fn a_message_that_only_failed_to_come_is_not_marked() {
    let (mut s, account) = session();
    listed_at(&mut s, "small", 2_000);
    let failed = vec!["small".to_owned(), "big".to_owned()];
    let said = apply_ews_fetch(&mut s, GraphFetchResult { failed, ..too_large(account, &[]) }).unwrap();
    assert_eq!(here(&s, "small").not_downloaded, 0);
    assert_eq!(queue(&s, account), ["draft"], "passed over now");
    assert!(queue(&opened_again(&s), account).contains(&"small".to_owned()), "and asked for again at the next start");
    // ("big" is listed at 60 MB, but it may only have been slow.)
    assert_eq!((here(&s, "big").not_downloaded, &said["tooLarge"]), (0, &json!([])));
    let past = vec!["small".to_owned(), "big".to_owned()];
    let said = apply_ews_fetch(&mut s, GraphFetchResult { failed: past.clone(), past_limit: past, ..too_large(account, &[]) }).unwrap();
    assert_eq!(here(&s, "small").not_downloaded, 0, "its server lists it as small");
    assert!(here(&s, "big").not_downloaded > 50 << 20);
    assert_eq!(said["tooLarge"].as_array().unwrap().len(), 1, "{said}");
}

/// What was found of one version of a draft says nothing of the next: neither an answer that comes
/// after the smaller version was listed, nor one from before it, keeps that one from coming.
#[test]
fn a_draft_is_too_large_only_in_the_version_found_so() {
    let found = |account, key: &str| GraphFetchResult { versions: versions(key), ..too_large(account, &["draft"]) };
    let smaller = |s: &mut Session, account| {
        let mut draft = listed("draft", "K2", true);
        draft.server.size = 2_000;
        page(s, account, "F2", "D1", "D2", vec![draft]);
    };
    // The listing first, then the late answer.
    let (mut s, account) = session();
    smaller(&mut s, account);
    let said = apply_ews_fetch(&mut s, found(account, "K1")).unwrap();
    assert_eq!((here(&s, "draft").not_downloaded, &said["tooLarge"]), (0, &json!([])));
    assert!(queue(&s, account).contains(&"draft".to_owned()), "the new version still comes, this session too");
    // The answer first, then the listing.
    let (mut s, account) = session();
    listed_at(&mut s, "draft", 2_000);
    apply_ews_fetch(&mut s, found(account, "K1")).unwrap();
    assert!(here(&s, "draft").not_downloaded > 0, "the version here was found so");
    assert!(!queue(&s, account).contains(&"draft".to_owned()));
    smaller(&mut s, account);
    assert_eq!(here(&s, "draft").not_downloaded, 0);
    assert!(queue(&s, account).contains(&"draft".to_owned()), "neither the mark nor the session keeps it out");
}

/// A draft whose size isn't known fails to come: it is passed over for the session.
fn draft_passed_over() -> (Session, Id) {
    let (mut s, account) = session();
    listed_at(&mut s, "draft", 2_000);
    apply_ews_fetch(&mut s, GraphFetchResult { failed: vec!["draft".into()], ..too_large(account, &[]) }).unwrap();
    assert!(!queue(&s, account).contains(&"draft".to_owned()));
    (s, account)
}

fn small_draft(key: &str) -> Vec<GraphMessage> {
    let mut draft = listed("draft", key, true);
    draft.server.size = 2_000;
    vec![draft]
}

/// A listing that gives no change key says nothing of a new version.
#[test]
fn a_draft_listed_without_a_change_key_stays_passed_over() {
    let (mut s, account) = draft_passed_over();
    page(&mut s, account, "F2", "D1", "D2", small_draft(""));
    assert!(!queue(&s, account).contains(&"draft".to_owned()));
}

/// Nor does a page that isn't taken in, for it doesn't follow the folder's state.
#[test]
fn a_draft_on_a_page_that_is_refused_stays_passed_over() {
    let (mut s, account) = draft_passed_over();
    page(&mut s, account, "F2", "D0", "D9", small_draft("K0"));
    assert_eq!(here(&s, "draft").server.as_ref().unwrap().change_key, "K1", "the page was refused");
    assert!(!queue(&s, account).contains(&"draft".to_owned()));
    page(&mut s, account, "F2", "D1", "D2", small_draft("K2"));
    assert!(queue(&s, account).contains(&"draft".to_owned()), "one that is taken in lets it come");
}

/// A host that gives the message itself, larger than is taken, says as much as one that names it:
/// it is marked, whatever its server lists. A draft isn't, for which version came isn't said.
#[test]
fn a_message_that_came_larger_than_is_taken_is_marked() {
    let (mut s, account) = session();
    listed_at(&mut s, "big", 2_000);
    listed_at(&mut s, "draft", 2_000);
    for (id, lines, marked) in [("big", 1, true), ("draft", 0, false)] {
        let versions = Default::default();
        let fetched = vec![GraphFetched { id: id.into(), mime: vec![b'x'; (50 << 20) + 1] }];
        let said = apply_ews_fetch(&mut s, GraphFetchResult { fetched, versions, ..too_large(account, &[]) }).unwrap();
        assert_eq!(said["tooLarge"].as_array().unwrap().len(), lines, "{id}");
        assert_eq!(here(&s, id).not_downloaded > 0, marked, "{id}");
    }
}

/// A message marked too large is taken all the same when another fetch, asked before, brings it.
#[test]
fn a_message_that_comes_after_it_was_marked_is_taken() {
    let (mut s, account) = session();
    apply_ews_fetch(&mut s, too_large(account, &["big"])).unwrap();
    assert!(here(&s, "big").never_coming());
    let mime = b"From: zoe@example.org\r\nSubject: About big\r\n\r\nThe whole text.\r\n".to_vec();
    apply_ews_fetch(&mut s, GraphFetchResult { fetched: vec![GraphFetched { id: "big".into(), mime }], ..too_large(account, &[]) }).unwrap();
    let big = here(&s, "big");
    assert!(!big.partly_here() && big.body.text.contains("The whole text."));
}

/// A print or a forward of several that waits for them stops at the first that doesn't come, and
/// says that it is too large when that is why.
#[test]
fn a_command_on_several_messages_says_which_is_too_large() {
    let stopped = |command: &str, first: &str, second: &str| {
        let (mut s, account) = session();
        for id in [first, second] {
            listed_at(&mut s, id, 2_000);
        }
        let ids = [here(&s, first).id, here(&s, second).id];
        let plan = s.fetch_first_plan(command, &json!({"ids": ids})).unwrap().unwrap();
        let (messages, opening) = (plan.messages.clone(), s.openings());
        s.fetch_waiting(plan);
        let failed = vec!["small".into(), "big".into()];
        let result = GraphFetchResult { failed, ..too_large(account, &["big"]) };
        match s.fetch_now_answered(&messages, opening, result).next {
            crate::sync_driver::fetch_flow::NowNext::Stopped { error, .. } => (messages[0] == here(&s, "big").id, error.to_string()),
            other => panic!("{command}: {other:?}"),
        }
    };
    for command in ["file.print", "mail.forward"] {
        for (first, second) in [("big", "small"), ("small", "big")] {
            let (big_first, why) = stopped(command, first, second);
            assert_eq!(why.contains("About big") && why.contains("50.0 MB"), big_first, "{command} {first}: {why}");
            assert_eq!(why.contains("About small"), !big_first, "{command} {first}: {why}");
        }
    }
}

/// The version last known of a draft stays known past a listing that gives none: the next one that
/// gives another is a new version, and it may come.
#[test]
fn a_draft_in_a_new_version_comes_after_a_listing_without_one() {
    let (mut s, account) = draft_passed_over();
    page(&mut s, account, "F2", "D1", "D2", small_draft(""));
    assert!(!queue(&s, account).contains(&"draft".to_owned()));
    page(&mut s, account, "F2", "D2", "D3", small_draft("K2"));
    assert!(queue(&s, account).contains(&"draft".to_owned()));
}

/// Sent from elsewhere under the id it had, a draft passed over is another message to fetch.
#[test]
fn a_draft_passed_over_and_then_sent_comes() {
    let (mut s, account) = draft_passed_over();
    let mut sent = small_draft("");
    sent[0].draft = Some(false);
    page(&mut s, account, "F2", "D1", "D2", sent);
    assert!(!here(&s, "draft").draft);
    assert!(queue(&s, account).contains(&"draft".to_owned()));
}

/// The request says which version of a draft it asks for.
#[test]
fn a_request_says_which_versions_of_the_drafts_it_asks_for() {
    let (s, account) = session();
    assert_eq!(ews_fetch_request(&s, account, None, 100).unwrap().versions, versions("K1"), "of the drafts alone");
}

/// A failure of a version that isn't here any more doesn't keep the new one out.
#[test]
fn a_draft_that_failed_in_an_older_version_still_comes() {
    let (mut s, account) = session();
    page(&mut s, account, "F2", "D1", "D2", small_draft("K2"));
    apply_ews_fetch(&mut s, GraphFetchResult { failed: vec!["draft".into()], ..too_large(account, &[]) }).unwrap();
    assert!(queue(&s, account).contains(&"draft".to_owned()));
}

/// Nor is an older version's text taken for the new one, whose mark stays: written on from there,
/// the draft would lose what the new version has.
#[test]
fn a_draft_that_comes_in_an_older_version_is_not_taken() {
    let (mut s, account) = session();
    page(&mut s, account, "F2", "D1", "D2", small_draft("K2"));
    let came = |key: &str| GraphFetchResult {
        fetched: vec![GraphFetched { id: "draft".into(), mime: b"Subject: About draft\r\n\r\nThe text.\r\n".to_vec() }],
        versions: versions(key),
        ..too_large(account, &[])
    };
    apply_ews_fetch(&mut s, came("K1")).unwrap();
    assert!(here(&s, "draft").unfetched);
    apply_ews_fetch(&mut s, GraphFetchResult { versions: versions("K2"), ..too_large(account, &["draft"]) }).unwrap();
    apply_ews_fetch(&mut s, came("K1")).unwrap();
    assert!(here(&s, "draft").never_coming());
    apply_ews_fetch(&mut s, came("K2")).unwrap();
    assert!(!here(&s, "draft").partly_here(), "the version here is taken");
}

/// "small" whole here, waiting for the bytes it came as alone (Check again), with the mark or not.
fn waits_for_its_original(s: &mut Session, not_downloaded: u64) -> Id {
    let id = here(s, "small").id;
    let m = s.mailbox.message_mut(id).unwrap();
    (m.unfetched, m.original_wanted, m.not_downloaded) = (true, true, not_downloaded);
    m.body.text = "All of it.".into();
    id
}

/// A message that is whole here is never one that is too large, whatever becomes of the bytes it
/// came as.
#[test]
fn a_message_whole_here_that_asks_for_its_original_is_not_marked() {
    let (mut s, account) = session();
    waits_for_its_original(&mut s, 0);
    let said = apply_ews_fetch(&mut s, too_large(account, &["small"])).unwrap();
    assert_eq!((here(&s, "small").not_downloaded, &said["tooLarge"]), (0, &json!([])));
}

/// And one that has the mark loses it once those bytes are here.
#[test]
fn a_marked_message_whose_original_comes_loses_the_mark() {
    let (mut s, account) = session();
    let id = waits_for_its_original(&mut s, 60 << 20);
    let mime = b"From: zoe@example.org\r\nSubject: About small\r\n\r\nAll of it.\r\n".to_vec();
    apply_ews_fetch(&mut s, GraphFetchResult { fetched: vec![GraphFetched { id: "small".into(), mime }], ..too_large(account, &[]) }).unwrap();
    assert!(!here(&s, "small").partly_here());
    s.run("mail.forward", &json!({"id": id})).unwrap();
}

/// Save Message As says that it is too large at once, and doesn't download it to find out.
#[test]
fn saving_a_message_too_large_asks_for_nothing() {
    let (mut s, account) = session();
    apply_ews_fetch(&mut s, too_large(account, &["big"])).unwrap();
    let params = json!({"id": here(&s, "big").id});
    assert!(s.fetch_first_plan("file.exportMessage", &params).unwrap().is_none());
    assert!(s.run("file.exportMessage", &params).unwrap_err().to_string().contains("too large to download"));
}

/// One asked for to be saved, and marked meanwhile, is taken in as well when it comes.
#[test]
fn a_message_that_comes_for_a_save_after_it_was_marked_is_taken() {
    let (mut s, account) = session();
    let (big, opening) = (here(&s, "big").id, s.openings());
    s.ask_for_save(big);
    apply_ews_fetch(&mut s, too_large(account, &["big"])).unwrap();
    let mime = b"From: zoe@example.org\r\nSubject: About big\r\n\r\nThe whole text.\r\n".to_vec();
    let came = GraphFetchResult { fetched: vec![GraphFetched { id: "big".into(), mime }], ..too_large(account, &[]) };
    s.fetch_now_answered(&[big], opening, came);
    assert!(!here(&s, "big").partly_here());
}

/// The draft asked for in version K1, sent from elsewhere meanwhile: listed so without a change key.
fn draft_sent_meanwhile() -> (Session, Id) {
    let (mut s, account) = session();
    let mut sent = small_draft("");
    sent[0].draft = Some(false);
    page(&mut s, account, "F2", "D1", "D2", sent);
    assert!(!here(&s, "draft").draft && here(&s, "draft").unfetched);
    (s, account)
}

fn old_draft(account: Id) -> GraphFetchResult {
    let mime = b"Subject: About draft\r\n\r\nThe old text.\r\n".to_vec();
    GraphFetchResult { fetched: vec![GraphFetched { id: "draft".into(), mime }], ..too_large(account, &[]) }
}

/// What comes of a draft says nothing of the message it was sent as.
#[test]
fn an_answer_to_a_draft_sent_meanwhile_counts_for_nothing() {
    let (mut s, account) = draft_sent_meanwhile();
    apply_ews_fetch(&mut s, old_draft(account)).unwrap();
    assert!(here(&s, "draft").unfetched, "the draft's text isn't the message's");
    apply_ews_fetch(&mut s, too_large(account, &["draft"])).unwrap();
    assert_eq!(here(&s, "draft").not_downloaded, 0);
    assert!(queue(&s, account).contains(&"draft".to_owned()));
}

/// Nor is it what a save writes: the save is told that the message didn't come.
#[test]
fn a_save_does_not_write_a_version_the_mailbox_drops() {
    let (mut s, account) = draft_sent_meanwhile();
    let (id, opening) = (here(&s, "draft").id, s.openings());
    s.ask_for_save(id);
    s.fetch_now_answered(&[id], opening, old_draft(account));
    assert!(s.take_for_save(id) == Some(crate::sync_driver::as_received::ServerCopy::NotSent));
}

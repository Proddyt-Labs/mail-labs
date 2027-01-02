// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account that has to be signed in again (#1556): an IMAP or SMTP password turned down, a
//! Google or Microsoft token that no longer works, a JMAP or Exchange server's refusal, a shared
//! mailbox's owner whose sign-in is refused all set the one mark, which Account Problems at the
//! top right and the folder pane show until a sign-in goes through. Nothing pops up by itself,
//! and a restart still says it. The hosts are fakes the tests answer; every address and secret
//! is invented.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mailcraft_engine::Session;
use mailcraft_model::Id;
use mailcraft_model::sync::{EwsFolderDeltas, EwsMailResult, GraphMailResult, JmapMailResult, SyncRequest, SyncResult, SyncStage, SyncStep, Tokens};
use serde_json::json;

use crate::{GraphRequest, GraphResult, MailApp, Services, approval, dialogs};

const NOW: i64 = 1_791_993_600;
const TYPED: &str = "invented-password";
const REFUSED: &str = "Couldn't check for new mail: sign-in failed: [AUTHENTICATIONFAILED] invalid credentials";
const SMTP_REFUSED: &str = "Couldn't send \"Hello\": sign-in failed: 535 5.7.8 authentication failed";
const EWS: &str = "https://exchange.example.org/EWS/Exchange.asmx";
const JMAP: &str = "https://jmap.example.org/jmap/session";

fn app() -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    a
}

/// What the IMAP host answers each run with, a run at a time: its pieces, the last one ending it.
type Runs = Arc<Mutex<VecDeque<Vec<SyncResult>>>>;

fn imap_host(a: &mut MailApp) -> Runs {
    let runs = Runs::default();
    let answers = runs.clone();
    a.services.sync = Some(Box::new(move |req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        for piece in answers.lock().unwrap().pop_front().unwrap_or_default() {
            tx.send(SyncResult { account: req.account.id, ..piece }).unwrap();
        }
        rx
    }));
    runs
}

/// A run turned down with `error` (the host says so itself, as `mailcraft-net` does), and one the
/// server lets in.
fn turned_down(error: &str) -> Vec<SyncResult> {
    vec![SyncResult { errors: vec![error.to_string()], auth_refused: Some(true), ..Default::default() }]
}

fn let_in() -> Vec<SyncResult> {
    vec![SyncResult { partial: true, step: Some(SyncStep::new(SyncStage::Listed, "Inbox", 0, 0)), ..Default::default() }, SyncResult::default()]
}

fn settle(a: &mut MailApp) {
    for _ in 0..12 {
        a.poll_sync();
        a.poll_graph();
        a.poll_sign_in();
    }
}

fn needed(a: &MailApp, id: Id) -> bool {
    a.session.mailbox.account(id).is_some_and(|x| x.sign_in_needed)
}

fn asks_password(a: &MailApp, id: Id) -> bool {
    matches!(a.dialog, Some(dialogs::Dialog::Password { account, .. }) if account == id)
}

fn tokens(refresh: &str) -> Tokens {
    Tokens { access: format!("access-{refresh}").into(), refresh: refresh.into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() }
}

/// A sign-in host that answers each sign-in with what comes next, and notes whether each went
/// to the page (no refresh token) and whether it was quiet.
type SignIns = (Arc<Mutex<VecDeque<Result<Tokens, String>>>>, Arc<Mutex<Vec<(bool, bool)>>>);

fn sign_in_host(a: &mut MailApp) -> SignIns {
    let (answers, asked): SignIns = Default::default();
    let (next, note) = (answers.clone(), asked.clone());
    a.services.sign_in = Some(Box::new(move |req| {
        note.lock().unwrap().push((req.refresh.is_empty(), req.quiet));
        let (tx, rx) = mpsc::channel();
        tx.send(next.lock().unwrap().pop_front().unwrap_or_else(|| Err("nothing to answer".into()))).unwrap();
        rx
    }));
    (answers, asked)
}

#[test]
fn an_imap_or_smtp_password_turned_down_marks_the_account_until_a_run_signs_in() {
    for error in [REFUSED, SMTP_REFUSED] {
        let mut a = app();
        let runs = imap_host(&mut a);
        let id = a
            .execute(
                "account.add",
                json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        runs.lock().unwrap().push_back(turned_down(error));
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        settle(&mut a);
        assert!(needed(&a, id), "{error}");
        assert_eq!(a.to_sign_in(), vec![(id, "avery@mail.example".to_string())]);
        assert_eq!(
            a.execute("account.list", json!({})).unwrap()["accounts"].as_array().unwrap().iter().find(|x| x["id"] == json!(id)).unwrap()["signInNeeded"],
            true
        );
        // Nothing came up by itself; a round by itself turned down again changes nothing.
        assert!(a.dialog.is_none());
        runs.lock().unwrap().push_back(turned_down(error));
        a.passwords.insert(id, "another".into());
        a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
        settle(&mut a);
        assert!(needed(&a, id) && a.dialog.is_none());
        // Sign in again is the account's Send/Receive: it asks for the password, and a run the
        // server lets in takes the mark away.
        a.execute("ui.sync", json!({"account": id})).unwrap();
        assert!(asks_password(&a, id));
        a.dialog = None;
        runs.lock().unwrap().push_back(let_in());
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        settle(&mut a);
        assert!(!needed(&a, id) && a.to_sign_in().is_empty());
    }
}

/// A refusal in a piece of the run is said at once, even when the run then stops without its
/// last piece (its thread ended early).
#[test]
fn a_refusal_in_a_run_that_stops_early_still_marks_the_account() {
    let mut a = app();
    let runs = imap_host(&mut a);
    let id =
        a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    runs.lock().unwrap().push_back(vec![SyncResult {
        partial: true,
        errors: vec![REFUSED.to_string()],
        auth_refused: Some(true),
        ..Default::default()
    }]);
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(!a.syncing());
    assert!(needed(&a, id));
    // And the password turned down is forgotten, as at a run's end: the next try asks again.
    assert!(!a.passwords.contains_key(&id) && !a.sync_refused);
    a.execute("ui.sync", json!({"account": id})).unwrap();
    assert!(asks_password(&a, id));
}

/// A run that was for the address the account had before (it was edited while the run was under
/// way) changes no mark, at once or at its end: the engine takes none of its pieces in either.
#[test]
fn a_run_for_the_address_the_account_had_before_leaves_the_mark_as_it_is() {
    let mut a = app();
    let runs = imap_host(&mut a);
    let id =
        a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let before = |run: Vec<SyncResult>| -> Vec<SyncResult> {
        run.into_iter().map(|piece| SyncResult { email: "before@mail.example".into(), ..piece }).collect()
    };
    runs.lock().unwrap().push_back(before(turned_down(REFUSED)));
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(!needed(&a, id), "the old address's refusal doesn't mark this one");
    // Marked by a run of its own, a run the old address's server let in leaves the mark.
    runs.lock().unwrap().push_back(turned_down(REFUSED));
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    runs.lock().unwrap().push_back(before(let_in()));
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id), "the old address's sign-in doesn't take the mark away");
}

fn add_google(a: &mut MailApp) -> Id {
    a.execute(
        "account.add",
        json!({"email": "ada@gmail.example", "auth": "oauth2", "provider": "google", "incoming": {"host": "imap.gmail.com"}, "outgoing": {"host": "smtp.gmail.com"}}),
    )
    .unwrap()["id"]
        .as_u64()
        .unwrap()
}

/// The words of a server that no longer takes an access token.
const TOKEN_REFUSED: &str = "Couldn't check for new mail: sign-in failed: [AUTHENTICATIONFAILED] Invalid credentials (Failure)";

/// A Google token turned down and the refresh token with it: the account is marked once the
/// renewal is refused, and a sign-in that goes through takes the mark away.
#[test]
fn a_revoked_google_token_marks_the_account_and_sign_in_again_fixes_it() {
    let mut a = app();
    let runs = imap_host(&mut a);
    let (answers, asked) = sign_in_host(&mut a);
    let id = add_google(&mut a);
    a.adopt_tokens(id, Tokens { email: "ada@gmail.example".into(), ..tokens("google-1") });
    runs.lock().unwrap().push_back(turned_down(TOKEN_REFUSED));
    answers.lock().unwrap().push_back(Err(approval::GOOGLE_REAUTH_REQUIRED.into()));
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert_eq!(*asked.lock().unwrap(), [(false, true)], "renewed quietly, and no page");
    answers.lock().unwrap().push_back(Ok(Tokens { email: "ada@gmail.example".into(), ..tokens("google-2") }));
    runs.lock().unwrap().push_back(let_in());
    a.execute("ui.sync", json!({"account": id})).unwrap();
    settle(&mut a);
    assert!(!needed(&a, id));
}

/// An access token that only ran out (or that the server let go of part-way) is renewed with the
/// refresh token by itself: the account is not marked for it at any moment, whether the run ends
/// as it should or its thread ends early.
#[test]
fn an_access_token_that_ran_out_doesnt_mark_an_account_that_can_renew_it() {
    for stops_early in [false, true] {
        let mut a = app();
        let runs = imap_host(&mut a);
        let (answers, asked) = sign_in_host(&mut a);
        let id = add_google(&mut a);
        a.adopt_tokens(id, Tokens { email: "ada@gmail.example".into(), ..tokens("google-1") });
        let mut refused = turned_down(TOKEN_REFUSED);
        refused[0].partial = stops_early;
        runs.lock().unwrap().push_back(refused);
        runs.lock().unwrap().push_back(let_in());
        answers.lock().unwrap().push_back(Ok(Tokens { email: "ada@gmail.example".into(), ..tokens("google-2") }));
        a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
        for _ in 0..12 {
            a.poll_sync();
            assert!(!needed(&a, id), "after a run, stops early: {stops_early}");
            a.poll_sign_in();
            assert!(!needed(&a, id), "after a renewal, stops early: {stops_early}");
        }
        if stops_early {
            // The next round renews the token.
            assert!(asked.lock().unwrap().is_empty());
            a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
            settle(&mut a);
        }
        assert_eq!(*asked.lock().unwrap(), [(false, true)]);
        assert!(!needed(&a, id) && runs.lock().unwrap().is_empty());
    }
}

/// A server that turns down the renewed token as well: the account is marked, and stays marked
/// while rounds by themselves renew the token and are turned down again. A run the server lets in
/// takes the mark away.
#[test]
fn a_renewed_token_that_is_refused_as_well_marks_the_account_until_a_run_is_let_in() {
    let mut a = app();
    let runs = imap_host(&mut a);
    let (answers, _) = sign_in_host(&mut a);
    let id = add_google(&mut a);
    let renewed = |n: u32| Ok(Tokens { email: "ada@gmail.example".into(), ..tokens(&format!("google-{n}")) });
    a.adopt_tokens(id, renewed(1).unwrap());
    for _ in 0..4 {
        runs.lock().unwrap().push_back(turned_down(TOKEN_REFUSED));
    }
    answers.lock().unwrap().extend([renewed(2), renewed(3), renewed(4)]);
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert_eq!(runs.lock().unwrap().len(), 2, "renewed and tried once more, no further");
    // The next round by itself: the mark never goes on the way, though its renewals work.
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    for _ in 0..12 {
        a.poll_sync();
        assert!(needed(&a, id));
        a.poll_sign_in();
        assert!(needed(&a, id), "a token renewed is no run let in");
    }
    assert!(runs.lock().unwrap().is_empty());
    runs.lock().unwrap().push_back(let_in());
    answers.lock().unwrap().push_back(renewed(5));
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(!needed(&a, id));
}

/// With no refresh token kept, only the owner can sign the account in again: marked at once.
#[test]
fn a_refused_token_with_nothing_to_renew_it_marks_the_account() {
    let mut a = app();
    let runs = imap_host(&mut a);
    let (_, asked) = sign_in_host(&mut a);
    let id = add_google(&mut a);
    a.adopt_tokens(id, Tokens { email: "ada@gmail.example".into(), ..tokens("google-1") });
    if let Some(kept) = a.tokens.get_mut(&id) {
        kept.refresh.clear();
    }
    a.secret_cache.clear();
    runs.lock().unwrap().push_back(turned_down(TOKEN_REFUSED));
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert!(asked.lock().unwrap().is_empty() && a.dialog.is_none());
}

/// A round by itself whose quiet renewal Google or Microsoft turns down marks the account and
/// opens nothing; trouble reaching the provider doesn't mark it, nor does a page the owner closed
/// on a first sign-in.
#[test]
fn a_quiet_renewal_turned_down_marks_the_account_and_opens_nothing() {
    let email = "ada@gmail.example";
    let cases: [(String, bool, bool); 8] = [
        (approval::GOOGLE_REAUTH_REQUIRED.to_string(), true, true),
        (approval::GOOGLE_NEEDS_SIGN_IN.to_string(), true, true),
        (approval::sign_in_run_out(email), true, true),
        ("Google sign-in could not reach the authorization server. Retry later.".to_string(), true, false),
        (approval::SIGN_IN_DECLINED.to_string(), false, true),
        (approval::SIGN_IN_TIMED_OUT.to_string(), false, true),
        // The refresh token was turned down and the page then said the account may not sign in
        // (Google's policy, an administrator's approval): still a sign-in to be had (#1556 review).
        (approval::GOOGLE_SIGN_IN_BLOCKED.to_string(), false, true),
        (approval::NEEDS_APPROVAL.to_string(), false, true),
    ];
    for (error, quiet, marks) in cases {
        let mut a = app();
        let (answers, _) = sign_in_host(&mut a);
        let id = add_google(&mut a);
        let oauth = a.session.mailbox.account(id).unwrap().oauth.clone().unwrap();
        answers.lock().unwrap().push_back(Err(error.clone()));
        a.begin_sign_in(id, oauth, email, "refresh-1".into(), quiet, false).unwrap();
        a.poll_sign_in();
        assert_eq!(needed(&a, id), marks, "{error}");
        assert!(a.dialog.is_none(), "{error}");
    }
    // The page closed on a sign-in that had no refresh token to renew says nothing of the account.
    let mut a = app();
    let (answers, _) = sign_in_host(&mut a);
    let id = add_google(&mut a);
    let oauth = a.session.mailbox.account(id).unwrap().oauth.clone().unwrap();
    answers.lock().unwrap().push_back(Err(approval::SIGN_IN_DECLINED.into()));
    a.begin_sign_in(id, oauth.clone(), email, String::new(), false, false).unwrap();
    a.poll_sign_in();
    assert!(!needed(&a, id));
    // Nor a first sign-in whose page says Google's policy blocks it: no sign-in was refused.
    a.dialog = None;
    answers.lock().unwrap().push_back(Err(approval::GOOGLE_SIGN_IN_BLOCKED.into()));
    a.begin_sign_in(id, oauth, email, String::new(), false, false).unwrap();
    a.poll_sign_in();
    assert!(!needed(&a, id));
}

/// A renewal that came to nothing, with something waiting to go, isn't tried again at every look:
/// it waits a few minutes, as after a run that failed (#3543 review). Also when the access token
/// was refused by a run the message was sent during, which would go at the next look.
#[test]
fn a_renewal_that_fails_with_something_waiting_isnt_tried_at_every_look() {
    for during in [false, true] {
        let mut a = app();
        let runs = imap_host(&mut a);
        let (_, asked) = sign_in_host(&mut a);
        let id = add_google(&mut a);
        a.session.prefs.sync_minutes = 0;
        a.session.driver.set_auto_sync(true);
        a.tokens.insert(id, tokens("refresh-1"));
        if during {
            runs.lock().unwrap().push_back(turned_down(TOKEN_REFUSED));
            a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
        } else {
            a.tokens.get_mut(&id).unwrap().access.clear();
        }
        a.execute("mail.new", json!({"account": id, "to": "bo@example.org", "subject": "Plan"})).unwrap();
        a.execute("compose.send", json!({})).unwrap();
        if !during {
            // (A run that never went, for want of a save, had noted that nothing waited.)
            a.session.driver.round.run_had.insert(id, Default::default());
        }
        for _ in 0..5 {
            settle(&mut a);
            a.session.driver.round.push_checked = 0.0;
            a.auto_sync();
            a.auto_sync();
        }
        assert_eq!(*asked.lock().unwrap(), [(false, true)], "during a run: {during}");
        assert_eq!(a.waiting_to_go(id), 1);
        // (Later it is tried again.)
        a.session.driver.round.push_seen.get_mut(&id).unwrap().1 -= mailcraft_engine::sync_driver::PUSH_RETRY_MS + 1.0;
        a.session.driver.round.push_checked = 0.0;
        a.auto_sync();
        a.auto_sync();
        assert_eq!(asked.lock().unwrap().len(), 2, "during a run: {during}");
    }
}

/// A sign-in the owner asked for whose refresh token the provider turned down, and whose page then
/// failed in some other way, still leaves the account to be signed in again: the host says the
/// token was turned down, whatever the page's words. One that never got as far as an answer to the
/// refresh token marks nothing.
#[test]
fn a_refresh_token_turned_down_marks_the_account_however_the_page_ends() {
    for turned_down in [true, false] {
        let mut a = app();
        let id = add_google(&mut a);
        a.services.sign_in = Some(Box::new(move |req| {
            req.refresh_refused.store(turned_down, Ordering::Relaxed);
            let (tx, rx) = mpsc::channel();
            tx.send(Err("The page came back with something this program doesn't know".into())).unwrap();
            rx
        }));
        let oauth = a.session.mailbox.account(id).unwrap().oauth.clone().unwrap();
        a.begin_sign_in(id, oauth, "ada@gmail.example", "refresh-1".into(), false, false).unwrap();
        a.poll_sign_in();
        assert_eq!(needed(&a, id), turned_down);
    }
}

/// A Microsoft account kept in step through Graph whose token was revoked: a round by itself is
/// turned down and marks the account without opening Microsoft's page; Sign in again opens it
/// (the refresh token is turned down again), and once signed in the mark is gone.
#[test]
fn a_revoked_microsoft_token_marks_the_account_and_sign_in_again_fixes_it() {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let id = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    a.tokens.insert(id, tokens("ms-1"));
    let refuse = Arc::new(AtomicBool::new(true));
    let turn_down = refuse.clone();
    a.services.graph = Some(Box::new(move |req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        let (account, email) = (req.account.id, req.account.email.clone());
        if turn_down.load(Ordering::Relaxed) {
            tx.send(GraphResult { account, sign_in_refused: true, ..Default::default() }).unwrap();
        } else {
            if let Some(pieces) = req.mail_pieces.clone() {
                let listing = Some(mailcraft_model::sync::FolderListing::default());
                pieces.send(GraphMailResult { account, email, listing, ..Default::default() }).unwrap();
            }
            tx.send(GraphResult { account, ..Default::default() }).unwrap();
        }
        rx
    }));
    a.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
    let (answers, asked) = sign_in_host(&mut a);
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert!(asked.lock().unwrap().is_empty() && a.dialog.is_none(), "a round by itself opens no page");
    // Sign in again: turned down once more, so Microsoft's page; signed in there, the mail comes.
    answers.lock().unwrap().push_back(Ok(tokens("ms-2")));
    a.execute("ui.sync", json!({"account": id})).unwrap();
    // (That run was handed its answer as it started; the runs after the sign-in are let in.)
    refuse.store(false, Ordering::Relaxed);
    settle(&mut a);
    settle(&mut a);
    assert_eq!(asked.lock().unwrap().first(), Some(&(true, false)));
    assert!(!needed(&a, id));
}

/// A Microsoft account whose sign-in is refused part-way through its mail (the token renewed during
/// the run, #306) is marked: the mail that came before the refusal is no proof the sign-in went
/// through, whether it came a piece at a time or all at once.
#[test]
fn mail_that_came_before_a_refusal_part_way_doesnt_take_the_mark_away() {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let id = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    a.tokens.insert(id, tokens("ms-1"));
    let in_pieces = Arc::new(AtomicBool::new(true));
    let pieces_now = in_pieces.clone();
    a.services.graph = Some(Box::new(move |req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        let (account, email) = (req.account.id, req.account.email.clone());
        let mail = GraphMailResult { account, email, ..Default::default() };
        match req.mail_pieces.clone().filter(|_| pieces_now.load(Ordering::Relaxed)) {
            Some(pieces) => {
                pieces.send(mail).unwrap();
                tx.send(GraphResult { account, sign_in_refused: true, ..Default::default() }).unwrap();
            }
            None => tx.send(GraphResult { account, mail: Some(mail), sign_in_refused: true, ..Default::default() }).unwrap(),
        }
        rx
    }));
    a.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
    for pieces in [true, false] {
        in_pieces.store(pieces, Ordering::Relaxed);
        a.note_sign_in_needed(id, false);
        a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
        settle(&mut a);
        assert!(needed(&a, id), "a piece at a time: {pieces}");
    }
}

/// A Graph run (or the Inbox pass before it, or a shared mailbox's) that brought nothing but what
/// went wrong is no sign-in that went through: the mark stays until Graph answers with its
/// folders or a page of mail, an empty one too.
#[test]
fn a_graph_run_that_brought_only_errors_leaves_the_mark() {
    use mailcraft_model::sync::{FolderListing, MessagePage};
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Whose {
        Own,
        Shared,
        Inbox,
    }
    for whose in [Whose::Own, Whose::Shared, Whose::Inbox] {
        for in_pieces in [true, false] {
            let mut a = MailApp::new(Session::empty(), Services::default());
            a.autosave = false;
            a.session.driver.set_auto_sync(false);
            let owner = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
            a.tokens.insert(owner, tokens("ms-1"));
            let shared =
                a.execute("account.addSharedMailbox", json!({"account": owner, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
            let answers = Arc::new(Mutex::new(0));
            let now = answers.clone();
            a.services.graph = Some(Box::new(move |req: GraphRequest| {
                let (tx, rx) = mpsc::channel();
                let (account, email) = (req.account.id, req.account.email.clone());
                let mail = GraphMailResult { account, email, ..Default::default() };
                let mail = match *now.lock().unwrap() {
                    0 => GraphMailResult { errors: vec!["Couldn't list the folders: the server answered 503".into()], ..mail },
                    1 => GraphMailResult { listing: Some(FolderListing::default()), ..mail },
                    _ => GraphMailResult { pages: vec![MessagePage::default()], ..mail },
                };
                let mail = match req.mail_pieces.clone().filter(|_| in_pieces) {
                    Some(pieces) => pieces.send(mail).map(|()| None).unwrap(),
                    None => Some(mail),
                };
                tx.send(GraphResult { account, mail, ..Default::default() }).unwrap();
                rx
            }));
            a.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
            for (step, stays) in [(0, true), (1, false), (0, true), (2, false)] {
                *answers.lock().unwrap() = step;
                a.note_sign_in_needed(owner, true);
                match whose {
                    Whose::Inbox => {
                        let result = |mail| GraphResult { account: owner, mail, ..Default::default() };
                        let empty = GraphMailResult { account: owner, ..Default::default() };
                        let mail = match step {
                            0 => GraphMailResult { errors: vec!["the server answered 503".into()], ..empty },
                            1 => GraphMailResult { listing: Some(FolderListing::default()), ..empty },
                            _ => GraphMailResult { pages: vec![MessagePage::default()], ..empty },
                        };
                        let signer = a.signer(owner);
                        a.finish_inbox_pass(owner, result((!in_pieces).then_some(mail)), step != 0, signer.as_deref());
                    }
                    _ => {
                        let account = if whose == Whose::Own { owner } else { shared };
                        a.execute("ui.sync", json!({"account": account, "quiet": true})).unwrap();
                        settle(&mut a);
                    }
                }
                assert_eq!(needed(&a, owner), stays, "{whose:?}, in pieces: {in_pieces}, answer {step}");
            }
        }
    }
}

/// An Exchange server that turns the password down marks the account; the first run it lets in
/// takes the mark away.
#[test]
fn an_exchange_server_that_turns_the_password_down_marks_the_account() {
    let mut a = app();
    let refuse = Arc::new(AtomicBool::new(true));
    let turn_down = refuse.clone();
    a.services.ews = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        let (account, email) = (job.request.account, job.request.email.clone());
        let piece = EwsMailResult { account, email, url: EWS.into(), ..Default::default() };
        let piece = if turn_down.load(Ordering::Relaxed) {
            EwsMailResult { auth_refused: true, ..piece }
        } else {
            EwsMailResult { whole: true, folders: Some(EwsFolderDeltas::default()), ..piece }
        };
        tx.send(piece).unwrap();
        rx
    }));
    let id = a.execute("account.add", json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": EWS}})).unwrap()["id"].as_u64().unwrap();
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert_eq!(a.to_sign_in(), vec![(id, "cy@example.org".to_string())]);
    // Sign in again asks for the password; the run it goes with is let in.
    a.execute("ui.sync", json!({"account": id})).unwrap();
    assert!(asks_password(&a, id));
    a.dialog = None;
    refuse.store(false, Ordering::Relaxed);
    a.execute("ui.sync", json!({"account": id, "password": "the-right-one"})).unwrap();
    settle(&mut a);
    assert!(!needed(&a, id));
}

/// An Exchange run turned down whose thread then ends before its last piece still marks the
/// account, and its password goes as at a run's end: the next Send/Receive asks for it again.
#[test]
fn an_exchange_run_turned_down_that_stops_early_still_marks_the_account() {
    let mut a = app();
    a.services.ews = Some(Box::new(|job| {
        let (tx, rx) = mpsc::channel();
        let (account, email) = (job.request.account, job.request.email.clone());
        // (The run's end goes with `tx`: nothing more comes, and no last piece.)
        tx.send(EwsMailResult { account, email, url: EWS.into(), partial: true, auth_refused: true, ..Default::default() }).unwrap();
        rx
    }));
    let id = a.execute("account.add", json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": EWS}})).unwrap()["id"].as_u64().unwrap();
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(!a.syncing());
    assert!(needed(&a, id));
    assert!(!a.passwords.contains_key(&id) && !a.sync_refused);
    a.execute("ui.sync", json!({"account": id})).unwrap();
    assert!(asks_password(&a, id));
}

/// An Exchange run for the address the account had before (it was edited while the run was under
/// way) changes no mark, turned down or let in: the engine takes none of its pieces in either.
#[test]
fn an_exchange_run_for_the_address_the_account_had_before_leaves_the_mark_as_it_is() {
    let mut a = app();
    let refuse = Arc::new(AtomicBool::new(true));
    let turn_down = refuse.clone();
    a.services.ews = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        let piece = EwsMailResult { account: job.request.account, email: "before@example.org".into(), url: EWS.into(), ..Default::default() };
        let piece = if turn_down.load(Ordering::Relaxed) {
            EwsMailResult { auth_refused: true, ..piece }
        } else {
            EwsMailResult { whole: true, folders: Some(EwsFolderDeltas::default()), ..piece }
        };
        tx.send(piece).unwrap();
        rx
    }));
    let id = a.execute("account.add", json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": EWS}})).unwrap()["id"].as_u64().unwrap();
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(!needed(&a, id), "the old address's refusal doesn't mark this one");
    assert!(a.passwords.contains_key(&id), "nor forget its password");
    a.note_sign_in_needed(id, true);
    refuse.store(false, Ordering::Relaxed);
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id), "the old address's sign-in doesn't take the mark away");
}

/// A JMAP server that turns the secret down marks the account; a run that ends without being
/// whole (a change the server refused) leaves it, and the first whole run takes it away.
#[test]
fn a_jmap_server_that_turns_the_secret_down_marks_the_account_until_it_answers() {
    let mut a = app();
    let answers: Arc<Mutex<VecDeque<JmapMailResult>>> = Default::default();
    let next = answers.clone();
    a.services.jmap = Some(Box::new(move |job: crate::jmap_mail::JmapJob| {
        let (tx, rx) = mpsc::channel();
        let piece = next.lock().unwrap().pop_front().unwrap_or_default();
        tx.send(JmapMailResult { account: job.request.account, email: job.request.email.clone(), ..piece }).unwrap();
        rx
    }));
    let id =
        a.execute("account.add", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": JMAP}})).unwrap()["id"].as_u64().unwrap();
    answers.lock().unwrap().push_back(JmapMailResult { auth_refused: true, ..Default::default() });
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert_eq!(a.to_sign_in(), vec![(id, "ada@example.org".to_string())]);
    assert!(a.dialog.is_none());
    // Sign in again asks for the secret; a run that brings nothing from the server (it was
    // called off before it answered) says nothing of it.
    a.execute("ui.sync", json!({"account": id})).unwrap();
    assert!(asks_password(&a, id));
    a.dialog = None;
    answers.lock().unwrap().push_back(JmapMailResult::default());
    a.execute("ui.sync", json!({"account": id, "password": "the-right-one"})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    // One the server answers with its mailboxes takes the mark away, whole or not (a mailbox it
    // couldn't read, say).
    let listed = JmapMailResult {
        listing: Some(mailcraft_model::sync::FolderListing::default()),
        errors: vec!["Couldn't read the mailbox Archive".into()],
        ..Default::default()
    };
    answers.lock().unwrap().push_back(listed);
    a.execute("ui.sync", json!({"account": id, "password": "the-right-one"})).unwrap();
    settle(&mut a);
    assert!(!needed(&a, id) && a.to_sign_in().is_empty());
}

#[test]
fn a_jmap_run_that_ends_early_after_its_sign_in_was_turned_down_still_marks_the_account() {
    let mut a = app();
    a.services.jmap = Some(Box::new(|job: crate::jmap_mail::JmapJob| {
        // A piece that says the sign-in was turned down, and then the task ends with no last piece.
        let (tx, rx) = mpsc::channel();
        let refused = JmapMailResult {
            account: job.request.account,
            email: job.request.email.clone(),
            auth_refused: true,
            partial: true,
            ..Default::default()
        };
        tx.send(refused).unwrap();
        rx
    }));
    let id =
        a.execute("account.add", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": JMAP}})).unwrap()["id"].as_u64().unwrap();
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert!(!a.passwords.contains_key(&id), "the refused secret isn't tried again");
    assert!(a.jmap_refused.contains(&id), "no round goes back by itself");
}

#[test]
fn a_mark_on_a_shared_mailbox_an_archive_or_an_account_with_no_server_is_never_shown() {
    // (As in a file edited by hand: nothing would ever take either away.)
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let owner = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let shared = a.execute("account.addSharedMailbox", json!({"account": owner, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    let local = a.execute("account.add", json!({"email": "here@example.org"})).unwrap()["id"].as_u64().unwrap();
    // (And an online archive, #1818, whose sign-in is its owner's too.)
    let archive = a.execute("account.add", json!({"email": "archive@example.org"})).unwrap()["id"].as_u64().unwrap();
    {
        let archive = a.session.mailbox.account_mut(archive).unwrap();
        archive.kind = mailcraft_model::AccountKind::Exchange;
        archive.archive_of = Some(owner);
    }
    for id in [shared, local, archive] {
        a.session.mailbox.account_mut(id).unwrap().sign_in_needed = true;
    }
    assert!(a.to_sign_in().is_empty(), "{:?}", a.to_sign_in());
    assert!(!a.session.mailbox.account(shared).unwrap().needs_sign_in());
    assert!(!a.session.mailbox.account(local).unwrap().needs_sign_in());
    assert!(!a.session.mailbox.account(archive).unwrap().needs_sign_in());
    // The owner's own mark still shows.
    a.session.mailbox.account_mut(owner).unwrap().sign_in_needed = true;
    assert_eq!(a.to_sign_in().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [owner]);
}

/// A shared mailbox whose run finds its owner's sign-in refused marks the owner's account, not
/// the shared mailbox; Account Problems lists the owner, whose Send/Receive signs in again.
#[test]
fn a_shared_mailbox_whose_owner_s_sign_in_is_refused_marks_the_owner() {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let owner = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    a.tokens.insert(owner, tokens("ms-1"));
    let shared = a.execute("account.addSharedMailbox", json!({"account": owner, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    a.services.graph = Some(Box::new(|req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        tx.send(GraphResult { account: req.account.id, sign_in_refused: true, ..Default::default() }).unwrap();
        rx
    }));
    a.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
    a.execute("ui.sync", json!({"account": shared, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(needed(&a, owner) && !needed(&a, shared));
    assert_eq!(a.to_sign_in().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [owner]);
    assert!(a.dialog.is_none());
}

fn window(app: MailApp) -> Harness<'static, MailApp> {
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

fn click_at(h: &mut Harness<'static, MailApp>, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

/// A window opened on a mailbox whose account has to be signed in again (as after a restart)
/// shows Account Problems and the folder pane's mark, and nothing else comes up; the menu's Sign
/// in again asks for the password; signed in, both are gone.
#[test]
fn account_problems_and_the_folder_pane_say_it_until_a_sign_in_goes_through() {
    let mut a = app();
    let runs = imap_host(&mut a);
    let id = a
        .execute(
            "account.add",
            json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    // Nothing to say for an account that is signed in.
    let mut h = window(a);
    assert!(h.state().hit.rect("accountProblems", 0).is_none() && h.state().hit.rect("accountSignInNeeded", id).is_none());
    mailcraft_engine::cmd::account::note_sign_in_needed(&mut h.state_mut().session, id, true);
    h.run_steps(3);
    let problems = h.state().hit.rect("accountProblems", 0).expect("Account Problems at the top right");
    assert!(problems.min.x > 640.0 && problems.max.y < 60.0, "{problems:?}");
    assert!(h.state().hit.rect("accountSignInNeeded", id).is_some(), "the folder pane's mark");
    assert!(h.query_all_by_label_contains("Account Problems").next().is_some());
    assert!(h.state().dialog.is_none());
    // The menu lists the account with Sign in again, which asks for its password.
    click_at(&mut h, problems.center());
    let again = h.state().hit.rect("accountProblemsSignIn", id).expect("the account's Sign in again");
    click_at(&mut h, again.center());
    assert!(asks_password(h.state(), id), "{:?}", h.state().dialog.as_ref().map(dialogs::Dialog::name));
    // Typed, and let in: nothing is said any more.
    h.state_mut().dialog = None;
    runs.lock().unwrap().push_back(let_in());
    h.state_mut().execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    settle(h.state_mut());
    h.run_steps(3);
    assert!(h.state().hit.rect("accountProblems", 0).is_none() && h.state().hit.rect("accountSignInNeeded", id).is_none());
}

/// The folder pane's mark is Sign in again too.
#[test]
fn the_folder_panes_mark_signs_in_again() {
    let mut a = app();
    let id = a.execute("account.add", json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": EWS}})).unwrap()["id"].as_u64().unwrap();
    a.services.ews = Some(Box::new(|_job| mpsc::channel().1));
    mailcraft_engine::cmd::account::note_sign_in_needed(&mut a.session, id, true);
    let mut h = window(a);
    let mark = h.state().hit.rect("accountSignInNeeded", id).expect("the folder pane's mark");
    click_at(&mut h, mark.center());
    assert!(asks_password(h.state(), id), "{:?}", h.state().dialog.as_ref().map(dialogs::Dialog::name));
}

/// The mark stands right after the account's name, clear of the unread count of a folded account
/// (#1950) and of the dot of its colour, however long the name is.
#[test]
fn the_folder_panes_mark_leaves_room_for_the_count_and_the_colour() {
    for name in ["Cy", "An account with a name that is far too long for the folder pane to show"] {
        let mut a = app();
        let id = a.execute("account.add", json!({"email": "cy@example.org", "name": name, "color": "#123456"})).unwrap()["id"].as_u64().unwrap();
        a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Imap;
        let folder = a.session.mailbox.folder_of_kind(id, mailcraft_model::FolderKind::Inbox).unwrap();
        a.session.mailbox.add_message(mailcraft_model::Message { folder, date: NOW - 60, ..Default::default() }).unwrap();
        mailcraft_engine::cmd::account::note_sign_in_needed(&mut a.session, id, true);
        a.execute("ui.toggleFolder", json!({"id": id})).unwrap();
        let h = window(a);
        let rect = |kind| h.state().hit.rect(kind, id).unwrap_or_else(|| panic!("no {kind}: {name}"));
        let (mark, count, dot) = (rect("accountSignInNeeded"), rect("headingCount"), rect("accountColor"));
        assert!(mark.max.x <= count.min.x && mark.max.x <= dot.min.x, "{name}: {mark:?} {count:?} {dot:?}");
    }
}

/// In a narrow window Account Problems is its icon alone, so that the search box keeps its place;
/// it is still named, and its menu opens as it does from the words.
#[test]
fn account_problems_leaves_room_for_the_search_box_in_a_narrow_window() {
    let _language = crate::i18n::RestoreLanguage::hold();
    let mut a = app();
    a.execute("ui.language", json!({"language": "en"})).unwrap();
    let id = a.execute("account.add", json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": EWS}})).unwrap()["id"].as_u64().unwrap();
    mailcraft_engine::cmd::account::note_sign_in_needed(&mut a.session, id, true);
    let mut h = window(a);
    let at = |h: &mut Harness<'static, MailApp>, width: f32| {
        h.set_size(egui::vec2(width, 700.0));
        h.run_steps(3);
        let button = h.state().hit.rect("accountProblems", 0).unwrap_or_else(|| panic!("no Account Problems at {width}"));
        assert!(h.query_all_by_label("Account Problems").next().is_some(), "named at {width}");
        (h.state().search_box_shown, button)
    };
    let (shown, words) = at(&mut h, 1280.0);
    assert!(shown && words.width() > 100.0, "{words:?}");
    for width in [760.0, 800.0] {
        let (shown, icon) = at(&mut h, width);
        assert!(shown, "the search box at {width}");
        assert!(icon.width() <= 24.0, "{width}: {icon:?}");
    }
    // Whatever the width, the words never take the search box's room.
    for width in (760..=1000).step_by(10) {
        assert!(at(&mut h, width as f32).0, "the search box at {width}");
    }
    let (_, icon) = at(&mut h, 760.0);
    click_at(&mut h, icon.center());
    assert!(h.state().hit.rect("accountProblemsSignIn", id).is_some(), "the menu's Sign in again");
    // Longer words take the icon's place later; from the right in Hebrew it is the same.
    for language in ["de", "he"] {
        h.state_mut().execute("ui.language", json!({"language": language})).unwrap();
        for width in [760.0, 800.0] {
            h.set_size(egui::vec2(width, 700.0));
            h.run_steps(3);
            assert!(h.state().search_box_shown, "{language}: the search box at {width}");
        }
    }
}

/// Account Problems' menu, opened on `accounts` accounts that all have to be signed in again.
fn open_problems(language: &str, accounts: usize) -> (Harness<'static, MailApp>, Vec<Id>) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    a.execute("ui.language", json!({"language": language})).unwrap();
    a.services.ews = Some(Box::new(|_job| mpsc::channel().1));
    let ids: Vec<Id> = (0..accounts)
        .map(|n| {
            let account = json!({"email": format!("cy{n}@example.org"), "kind": "exchange", "ews": {"url": EWS}});
            let id = a.execute("account.add", account).unwrap()["id"].as_u64().unwrap();
            mailcraft_engine::cmd::account::note_sign_in_needed(&mut a.session, id, true);
            id
        })
        .collect();
    let mut h = window(a);
    h.set_size(egui::vec2(1280.0, 500.0));
    h.run_steps(3);
    let problems = h.state().hit.rect("accountProblems", 0).expect("Account Problems at the top right");
    click_at(&mut h, problems.center());
    (h, ids)
}

/// With more accounts than the window is tall, the menu scrolls: the last one's Sign in again is
/// reached and works.
#[test]
fn a_long_list_of_account_problems_scrolls() {
    let _language = crate::i18n::RestoreLanguage::hold();
    let (mut h, ids) = open_problems("en", 24);
    let (first, last) = (ids[0], ids[23]);
    let button = |h: &Harness<'static, MailApp>, id| h.state().hit.rect("accountProblemsSignIn", id).expect("in the menu");
    let screen = h.ctx.content_rect();
    assert!(!screen.contains_rect(button(&h, last)), "too many to show at once");
    h.event(egui::Event::PointerMoved(button(&h, first).center()));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -10_000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    h.run_steps(60);
    let again = button(&h, last);
    assert!(screen.contains_rect(again), "{again:?}");
    click_at(&mut h, again.center());
    assert!(asks_password(h.state(), last), "{:?}", h.state().dialog.as_ref().map(dialogs::Dialog::name));
}

/// The menu's lines run from the right in Hebrew: Sign in again ends them at the left.
#[test]
fn account_problems_is_mirrored_in_hebrew() {
    let _language = crate::i18n::RestoreLanguage::hold();
    for language in ["en", "he"] {
        let (h, ids) = open_problems(language, 1);
        let again = h.state().hit.rect("accountProblemsSignIn", ids[0]).expect("in the menu");
        let words = h.get_by_label(tl!("Mail doesn't arrive for these accounts until you sign in again.")).rect();
        assert_eq!(again.center().x < words.center().x, language == "he", "{language}: {again:?} beside {words:?}");
    }
}

/// Signed in again for a shared mailbox, as its owner: the owner's mark goes at once, whatever
/// reading the shared mailbox then comes to.
#[test]
fn an_owner_who_signs_in_again_for_a_shared_mailbox_is_signed_in() {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let owner = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    a.tokens.insert(owner, tokens("ms-1"));
    let shared = a.execute("account.addSharedMailbox", json!({"account": owner, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    a.note_sign_in_needed(owner, true);
    // (Graph won't read it: what the sign-in did is all that is looked at.)
    a.services.graph = Some(Box::new(|req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        tx.send(GraphResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    a.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
    let (answers, _) = sign_in_host(&mut a);
    answers.lock().unwrap().push_back(Ok(tokens("ms-2")));
    a.begin_shared_sign_in(shared).unwrap();
    settle(&mut a);
    assert!(!needed(&a, owner));
}

/// A Microsoft account with the mark, and the one page for an older sign-in, opened from the
/// Tasks (`ui.allowTasks`, as the Rules and Automatic Replies pages open it too), answered with
/// `who`'s tokens.
fn signed_in_on_the_sync_page(who: &str) -> (MailApp, Id) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let owner = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    a.tokens.insert(owner, tokens("ms-1"));
    a.note_sign_in_needed(owner, true);
    // (No run that starts after it ever answers: what the sign-in did is all that is looked at.
    // Each run's sender is kept, unused, as long as the app is, so the run stays unanswered
    // rather than ending.)
    let graph_senders: Arc<Mutex<Vec<mpsc::Sender<GraphResult>>>> = Arc::default();
    a.services.graph = Some(Box::new(move |_req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        graph_senders.lock().unwrap().push(tx);
        rx
    }));
    let sync_senders: Arc<Mutex<Vec<mpsc::Sender<SyncResult>>>> = Arc::default();
    a.services.sync = Some(Box::new(move |_req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        sync_senders.lock().unwrap().push(tx);
        rx
    }));
    let (answers, _) = sign_in_host(&mut a);
    answers.lock().unwrap().push_back(Ok(Tokens { email: who.into(), ..tokens("ms-2") }));
    a.run("ui.allowTasks", json!({"account": owner, "confirmed": true})).unwrap();
    settle(&mut a);
    (a, owner)
}

/// Signed in as the account on that page: the mark goes, as for any other sign-in that goes
/// through.
#[test]
fn a_sign_in_on_the_page_the_tasks_rules_and_automatic_replies_open_takes_the_mark_away() {
    let (a, owner) = signed_in_on_the_sync_page("noor@example.org");
    assert!(!needed(&a, owner));
}

/// Signed in there as somebody else: those tokens are nobody's here (#103), so the mark stays.
#[test]
fn somebody_else_signed_in_on_that_page_leaves_the_mark() {
    let (a, owner) = signed_in_on_the_sync_page("someone.else@example.org");
    assert!(needed(&a, owner));
}

/// An account signed in on a provider's page whose run stops at a setting, in words that say
/// "sign-in" (a Microsoft sign-in for a server that isn't Microsoft's), is not marked: Sign in
/// again wouldn't mend it, and the token it has is kept. Only the run's own verdict marks an
/// account, never the words of a problem; a host that gives none marks nothing (#1556 review).
#[test]
fn a_setting_that_stops_a_run_is_no_sign_in_to_be_had() {
    const SETTING: &str = "Couldn't connect: a Microsoft sign-in is only used with Microsoft's own mail servers: this account names another server";
    for verdict in [Some(false), None] {
        let mut a = app();
        let runs = imap_host(&mut a);
        let id = a
            .execute(
                "account.add",
                json!({"email": "avery@mail.example", "auth": "oauth2", "provider": "microsoft", "incoming": {"host": "imap.mail.example"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        a.tokens.insert(id, tokens("ms-1"));
        runs.lock().unwrap().push_back(vec![SyncResult { errors: vec![SETTING.into()], auth_refused: verdict, ..Default::default() }]);
        a.execute("ui.sync", json!({"account": id})).unwrap();
        settle(&mut a);
        assert!(!needed(&a, id) && a.to_sign_in().is_empty(), "{verdict:?}");
        assert_eq!(a.tokens.get(&id).map(|t| t.access.as_str()), Some("access-ms-1"), "{verdict:?}: the token is no worse for it");
    }
}

/// An IMAP run turned down, its account's address edited before the run ends (and a new password
/// given for it): the end of the run forgets nothing of the new address, whether the run ends
/// with its last piece or its thread stops early (#1556 review).
#[test]
fn an_address_edited_after_its_refusal_keeps_its_new_password() {
    for early in [false, true] {
        let mut a = app();
        let sender: Arc<Mutex<Option<mpsc::Sender<SyncResult>>>> = Default::default();
        let keep = sender.clone();
        a.services.sync = Some(Box::new(move |_req: SyncRequest| {
            let (tx, rx) = mpsc::channel();
            *keep.lock().unwrap() = Some(tx);
            rx
        }));
        let id = a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        let tx = sender.lock().unwrap().take().unwrap();
        let refused = SyncResult {
            account: id,
            email: "avery@mail.example".into(),
            partial: true,
            errors: vec![REFUSED.into()],
            auth_refused: Some(true),
            ..Default::default()
        };
        tx.send(refused).unwrap();
        a.poll_sync();
        assert!(needed(&a, id), "said as soon as it came");
        a.execute("account.edit", json!({"id": id, "email": "avery.new@mail.example"})).unwrap();
        a.passwords.insert(id, "new-password".into());
        if early {
            drop(tx);
        } else {
            tx.send(SyncResult { account: id, email: "avery@mail.example".into(), ..Default::default() }).unwrap();
        }
        settle(&mut a);
        assert!(!a.syncing(), "early: {early}");
        assert_eq!(a.passwords.get(&id).map(|p| p.as_str()), Some("new-password"), "early: {early}");
    }
}

/// A Microsoft account whose mail came a piece at a time before a renewal part-way was turned
/// down: what the run met before then is noted with the account's problems, as a run's end notes
/// them, not left out for the last run's list to stand (#1556 review).
#[test]
fn a_run_turned_down_part_way_says_its_own_problems() {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let id = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    a.tokens.insert(id, tokens("ms-1"));
    a.services.graph = Some(Box::new(move |req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        let (account, email) = (req.account.id, req.account.email.clone());
        if let Some(pieces) = req.mail_pieces.clone() {
            pieces.send(GraphMailResult { account, email, ..Default::default() }).unwrap();
        }
        tx.send(GraphResult { account, sign_in_refused: true, errors: vec!["This run's own trouble".into()], ..Default::default() }).unwrap();
        rx
    }));
    a.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
    a.note_sync_problems(id, &["The last run's trouble".to_string()], true);
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    let lines = a.account_problem_lines(id).join("\n");
    assert!(lines.contains("This run's own trouble"), "{lines}");
}

/// A Graph run started for the address the account had before (edited while it was under way)
/// neither marks the account nor takes its mark away (#1556 review).
#[test]
fn a_graph_run_for_the_address_before_an_edit_leaves_the_mark_as_it_is() {
    for refused in [true, false] {
        let mut a = MailApp::new(Session::empty(), Services::default());
        a.autosave = false;
        a.session.driver.set_auto_sync(false);
        let id = a.execute("account.add", json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        a.tokens.insert(id, tokens("ms-1"));
        let held: Arc<Mutex<Option<mpsc::Sender<GraphResult>>>> = Default::default();
        let keep = held.clone();
        a.services.graph = Some(Box::new(move |_req: GraphRequest| {
            let (tx, rx) = mpsc::channel();
            *keep.lock().unwrap() = Some(tx);
            rx
        }));
        a.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
        a.note_sign_in_needed(id, !refused);
        a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
        let tx = held.lock().unwrap().take().unwrap();
        a.execute("account.edit", json!({"id": id, "email": "noor.new@example.org"})).unwrap();
        // (With its folders listed: an answer of the server's, which would take the mark away.)
        let listing = Some(mailcraft_model::sync::FolderListing::default());
        let mail = (!refused).then(|| GraphMailResult { account: id, email: "noor@example.org".into(), listing, ..Default::default() });
        tx.send(GraphResult { account: id, sign_in_refused: refused, mail, ..Default::default() }).unwrap();
        settle(&mut a);
        assert_eq!(needed(&a, id), !refused, "refused: {refused}");
    }
}

/// A JMAP run started for the session the account had before (edited while it was under way)
/// neither marks the account nor takes its mark away, and the secret given since is kept
/// (#1556 review).
#[test]
fn a_jmap_run_for_the_session_before_an_edit_leaves_the_mark_as_it_is() {
    for refused in [true, false] {
        let mut a = app();
        let held: Arc<Mutex<Option<mpsc::Sender<JmapMailResult>>>> = Default::default();
        let keep = held.clone();
        a.services.jmap = Some(Box::new(move |_job: crate::jmap_mail::JmapJob| {
            let (tx, rx) = mpsc::channel();
            *keep.lock().unwrap() = Some(tx);
            rx
        }));
        let id =
            a.execute("account.add", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": JMAP}})).unwrap()["id"].as_u64().unwrap();
        a.note_sign_in_needed(id, !refused);
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        let tx = held.lock().unwrap().take().unwrap();
        a.execute("account.edit", json!({"id": id, "jmap": {"session": "https://jmap.example.org/other/session"}})).unwrap();
        a.passwords.insert(id, "new-secret".into());
        let piece = JmapMailResult {
            account: id,
            email: "ada@example.org".into(),
            auth_refused: refused,
            whole: !refused,
            listing: (!refused).then(mailcraft_model::sync::FolderListing::default),
            ..Default::default()
        };
        tx.send(piece).unwrap();
        settle(&mut a);
        assert_eq!(needed(&a, id), !refused, "refused: {refused}");
        assert_eq!(a.passwords.get(&id).map(|p| p.as_str()), Some("new-secret"), "refused: {refused}");
    }
}

/// The two quiet ends of a sign-in the desktop host answers with are said in the window's
/// language (#1556 review): the host's English words are what it is matched by, and the
/// catalogue has them.
#[test]
fn a_quiet_sign_in_s_end_is_said_in_the_window_s_language() {
    let email = "ada@example.org";
    assert_eq!(approval::sign_in_run_out(email), "The sign-in for ada@example.org has run out. Use Send/Receive to sign in again.");
    assert_eq!(approval::said_in_language(&approval::sign_in_run_out(email), email), approval::sign_in_run_out(email));
    assert_eq!(approval::said_in_language(approval::GOOGLE_NEEDS_SIGN_IN, email), approval::GOOGLE_NEEDS_SIGN_IN);
    let pot = include_str!("../../i18n/po/messages.pot");
    for msgid in [approval::SIGN_IN_RUN_OUT, approval::GOOGLE_NEEDS_SIGN_IN] {
        assert!(pot.contains(&format!("msgid \"{msgid}\"")), "{msgid}");
    }
}

/// The same sign-in, a password typed after the server said no, before the run's end: the refusal was
/// of the one the run went with, so the new one is kept to be tried next, and the mark the refusal
/// made stays until a sign-in goes through (#1556 review). What the run signed in as is let go of at its end, so nothing after it reads it.
#[test]
fn a_password_typed_during_a_refused_run_is_kept() {
    for early in [false, true] {
        let mut a = app();
        let sender: Arc<Mutex<Option<mpsc::Sender<SyncResult>>>> = Default::default();
        let keep = sender.clone();
        a.services.sync = Some(Box::new(move |_req: SyncRequest| {
            let (tx, rx) = mpsc::channel();
            *keep.lock().unwrap() = Some(tx);
            rx
        }));
        let id = a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        let tx = sender.lock().unwrap().take().unwrap();
        let refused = SyncResult {
            account: id,
            email: "avery@mail.example".into(),
            partial: true,
            errors: vec![REFUSED.into()],
            auth_refused: Some(true),
            ..Default::default()
        };
        tx.send(refused).unwrap();
        a.poll_sync();
        a.passwords.insert(id, "new-password".into());
        if early {
            drop(tx);
        } else {
            tx.send(SyncResult { account: id, email: "avery@mail.example".into(), ..Default::default() }).unwrap();
        }
        settle(&mut a);
        assert!(!a.syncing(), "early: {early}");
        assert_eq!(a.passwords.get(&id).map(|p| p.as_str()), Some("new-password"), "early: {early}");
        assert!(needed(&a, id), "early: {early}");
        assert!(a.sync_signer.is_none() && a.sync_password.is_none(), "early: {early}");
    }
    // The password the run went with, still the one in memory, is forgotten.
    let mut a = app();
    let sender: Arc<Mutex<Option<mpsc::Sender<SyncResult>>>> = Default::default();
    let keep = sender.clone();
    a.services.sync = Some(Box::new(move |_req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        *keep.lock().unwrap() = Some(tx);
        rx
    }));
    let id =
        a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    let tx = sender.lock().unwrap().take().unwrap();
    tx.send(SyncResult { account: id, email: "avery@mail.example".into(), auth_refused: Some(true), ..Default::default() }).unwrap();
    settle(&mut a);
    assert!(!a.passwords.contains_key(&id) && needed(&a, id));
}

/// A run that went with an empty password (a script's Send/Receive) and was turned down says nothing
/// of one typed while it was under way: that one is kept, and nothing is marked (#1556 review).
#[test]
fn a_password_typed_during_a_run_that_went_with_an_empty_one_is_kept() {
    let mut a = app();
    let held = held_runs(&mut a);
    let id =
        a.execute("account.add", json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("ui.sync", json!({"account": id, "password": ""})).unwrap();
    let tx = held.lock().unwrap().take().unwrap();
    a.passwords.insert(id, TYPED.into());
    tx.send(SyncResult { account: id, email: "avery@mail.example".into(), auth_refused: Some(true), ..Default::default() }).unwrap();
    settle(&mut a);
    assert!(!a.syncing() && !needed(&a, id));
    assert_eq!(a.passwords.get(&id).map(|p| p.as_str()), Some(TYPED));
}

/// A new password given before the server's refusal of the one the run went with came: it hasn't been
/// tried, so the account isn't marked, for the incoming server's as for the outgoing one's own
/// (#1556 review).
#[test]
fn an_imap_or_smtp_password_turned_down_after_a_new_one_was_given_marks_nothing() {
    for (outgoing, typed) in [(false, true), (false, false), (true, true), (true, false)] {
        let label = format!("outgoing: {outgoing}, typed: {typed}");
        let mut a = app();
        let held = held_runs(&mut a);
        let id = own_outgoing(&mut a);
        a.passwords.insert(id, TYPED.into());
        a.outgoing_passwords.insert(id, TYPED.into());
        a.execute("ui.sync", json!({"account": id})).unwrap();
        let tx = held.lock().unwrap().take().unwrap();
        if typed {
            let given = if outgoing { &mut a.outgoing_passwords } else { &mut a.passwords };
            given.insert(id, "new-password".into());
        }
        let turned_down = SyncResult { account: id, auth_refused: Some(!outgoing), smtp_auth_refused: Some(outgoing), ..Default::default() };
        tx.send(turned_down).unwrap();
        settle(&mut a);
        assert!(!a.syncing(), "{label}");
        assert_eq!(needed(&a, id), !typed, "{label}");
        let kept = if outgoing { a.outgoing_passwords.get(&id) } else { a.passwords.get(&id) };
        assert_eq!(kept.map(|p| p.as_str()), typed.then_some("new-password"), "{label}");
    }
}

/// A password typed while a JMAP or an Exchange first run was under way is not the one the server
/// turned down: it is kept to be tried, and the account is neither marked nor held back, nor is its
/// password asked for again; the one the run went with is forgotten when nothing was typed (#2555
/// review). An Exchange run is tried at its end and when it stops early; a JMAP run is one piece.
#[test]
fn a_password_typed_during_a_refused_jmap_or_exchange_run_is_kept() {
    for (jmap, early, typed) in
        [(true, false, true), (true, false, false), (false, false, true), (false, true, true), (false, false, false), (false, true, false)]
    {
        let label = format!("jmap: {jmap}, early: {early}, typed: {typed}");
        let mut a = app();
        let held_jmap: Arc<Mutex<Option<mpsc::Sender<JmapMailResult>>>> = Default::default();
        let held_ews: Arc<Mutex<Option<mpsc::Sender<EwsMailResult>>>> = Default::default();
        let (keep_jmap, keep_ews) = (held_jmap.clone(), held_ews.clone());
        a.services.jmap = Some(Box::new(move |_job: crate::jmap_mail::JmapJob| {
            let (tx, rx) = mpsc::channel();
            *keep_jmap.lock().unwrap() = Some(tx);
            rx
        }));
        a.services.ews = Some(Box::new(move |_job| {
            let (tx, rx) = mpsc::channel();
            *keep_ews.lock().unwrap() = Some(tx);
            rx
        }));
        let (add, email) = if jmap {
            (json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": JMAP}}), "ada@example.org")
        } else {
            (json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": EWS}}), "cy@example.org")
        };
        let id = a.execute("account.add", add).unwrap()["id"].as_u64().unwrap();
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        if jmap {
            let tx = held_jmap.lock().unwrap().take().unwrap();
            if typed {
                a.passwords.insert(id, "new-password".into());
            }
            tx.send(JmapMailResult { account: id, email: email.into(), auth_refused: true, ..Default::default() }).unwrap();
        } else {
            let tx = held_ews.lock().unwrap().take().unwrap();
            let piece = EwsMailResult { account: id, email: email.into(), url: EWS.into(), ..Default::default() };
            tx.send(EwsMailResult { partial: true, auth_refused: true, ..piece.clone() }).unwrap();
            a.poll_sync();
            if typed {
                a.passwords.insert(id, "new-password".into());
            }
            if !early {
                tx.send(piece).unwrap();
            }
        }
        settle(&mut a);
        let want = typed.then_some("new-password");
        assert_eq!(a.passwords.get(&id).map(|p| p.as_str()), want, "{label}");
        assert_eq!(needed(&a, id), !typed, "{label}");
        assert_eq!(a.can_sync_quietly(id), typed, "{label}");
        assert!(!typed || a.dialog.is_none(), "{label}");
    }
}

/// A window whose IMAP host keeps each run's end for the test to answer.
fn held_runs(a: &mut MailApp) -> Arc<Mutex<Option<mpsc::Sender<SyncResult>>>> {
    let held: Arc<Mutex<Option<mpsc::Sender<SyncResult>>>> = Default::default();
    let keep = held.clone();
    a.services.sync = Some(Box::new(move |_req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        *keep.lock().unwrap() = Some(tx);
        rx
    }));
    held
}

/// A run that began with another port, another encryption or another application (the one in File ›
/// Options, for an account that names none) neither marks the account nor takes its mark away: the
/// settings it has now were never tried (#1556 review).
#[test]
fn a_run_for_other_settings_than_the_accounts_leaves_the_mark_as_it_is() {
    type Change = fn(&mut MailApp, Id);
    let changes: [(&str, bool, Change); 6] = [
        ("incoming port", false, |a, id| {
            a.execute("account.edit", json!({"id": id, "incoming": {"host": "imap.mail.example", "port": 1993}})).unwrap();
        }),
        ("incoming encryption", false, |a, id| {
            a.execute("account.edit", json!({"id": id, "incoming": {"host": "imap.mail.example", "port": 993, "security": "starttls"}})).unwrap();
        }),
        ("outgoing port", false, |a, id| {
            a.execute("account.edit", json!({"id": id, "outgoing": {"host": "smtp.mail.example", "port": 1465}})).unwrap();
        }),
        ("no sign-in at the outgoing server", false, |a, id| {
            a.execute("account.edit", json!({"id": id, "outgoingWithoutSignIn": true})).unwrap();
        }),
        ("the application", true, |a, _| a.ui.google_client_id = "another-application".into()),
        ("nothing", false, |_, _| {}),
    ];
    for (what, google, change) in changes {
        for refused in [true, false] {
            let mut a = app();
            let held = held_runs(&mut a);
            let id = if google {
                let id = add_google(&mut a);
                a.adopt_tokens(id, Tokens { email: "ada@gmail.example".into(), ..tokens("google-1") });
                id
            } else {
                let add = json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example", "port": 993}, "outgoing": {"host": "smtp.mail.example", "port": 465}});
                let id = a.execute("account.add", add).unwrap()["id"].as_u64().unwrap();
                a.passwords.insert(id, TYPED.into());
                id
            };
            a.note_sign_in_needed(id, !refused);
            a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
            let tx = held.lock().unwrap().take().unwrap();
            change(&mut a, id);
            for piece in if refused { turned_down(REFUSED) } else { let_in() } {
                tx.send(SyncResult { account: id, ..piece }).unwrap();
            }
            settle(&mut a);
            // (Only a run for the settings the account still has is heard.)
            assert_eq!(needed(&a, id), if what == "nothing" { refused } else { !refused }, "{what}, refused: {refused}");
        }
    }
}

/// A renewal turned down for settings the account no longer signs in with (how the client secret is
/// sent, or the application in File › Options, changed while the provider was asked) doesn't mark
/// it (#1556 review).
#[test]
fn a_renewal_turned_down_for_other_settings_than_the_accounts_marks_nothing() {
    type Change = fn(&mut MailApp, Id);
    let changes: [(&str, Change); 3] = [
        ("how the secret is sent", |a, id| {
            a.session.mailbox.account_mut(id).unwrap().oauth.as_mut().unwrap().client_auth = mailcraft_model::ClientAuth::Post
        }),
        ("the application", |a, _| a.ui.google_client_id = "another-application".into()),
        ("nothing", |_, _| {}),
    ];
    for (what, change) in changes {
        let mut a = app();
        let (tx, rx) = mpsc::channel();
        let waiting = Mutex::new(Some(rx));
        a.services.sign_in = Some(Box::new(move |req| {
            req.refresh_refused.store(true, Ordering::Relaxed);
            waiting.lock().unwrap().take().unwrap()
        }));
        let id = add_google(&mut a);
        let oauth = a.session.mailbox.account(id).unwrap().oauth.clone().unwrap();
        a.begin_sign_in(id, oauth, "ada@gmail.example", "refresh-1".into(), true, false).unwrap();
        change(&mut a, id);
        tx.send(Err("the provider said no".into())).unwrap();
        settle(&mut a);
        assert!(!a.signing_in(), "{what}");
        assert_eq!(needed(&a, id), what == "nothing", "{what}");
    }
}

/// A sign-in on a page that comes back for an application changed since (in File › Options, while
/// the page was open) is let go of whole, whichever page it was: the mark stays, as it does for an
/// account edited meanwhile, and nothing of the answer is kept (#1556 review).
#[test]
fn a_page_that_comes_back_for_an_application_changed_since_leaves_the_mark() {
    for page in ["mail", "calendar", "sync"] {
        for changed in [true, false] {
            let what = format!("{page}, changed: {changed}");
            let mut a = app();
            let (tx, rx) = mpsc::channel();
            let waiting = Mutex::new(Some(rx));
            a.services.sign_in = Some(Box::new(move |_req| waiting.lock().unwrap().take().unwrap()));
            let silent: Arc<Mutex<Vec<mpsc::Sender<SyncResult>>>> = Arc::default();
            a.services.sync = Some(Box::new(move |_req| {
                let (tx, rx) = mpsc::channel();
                silent.lock().unwrap().push(tx);
                rx
            }));
            let silent: Arc<Mutex<Vec<mpsc::Sender<GraphResult>>>> = Arc::default();
            a.services.graph = Some(Box::new(move |_req| {
                let (tx, rx) = mpsc::channel();
                silent.lock().unwrap().push(tx);
                rx
            }));
            let (id, email) = if page == "mail" {
                (add_google(&mut a), "ada@gmail.example")
            } else {
                let add = json!({"email": "noor@example.org", "kind": "microsoft"});
                (a.execute("account.add", add).unwrap()["id"].as_u64().unwrap(), "noor@example.org")
            };
            a.note_sign_in_needed(id, true);
            if page == "sync" {
                a.begin_sync_sign_in(id).unwrap();
            } else {
                let oauth = a.session.mailbox.account(id).unwrap().oauth.clone().unwrap();
                a.begin_sign_in(id, oauth, email, String::new(), false, page == "calendar").unwrap();
            }
            if changed {
                let command = if page == "mail" { "ui.googleClientId" } else { "ui.microsoftClientId" };
                a.execute(command, json!({"value": "another-application"})).unwrap();
            }
            tx.send(Ok(Tokens { email: email.into(), ..tokens("new") })).unwrap();
            settle(&mut a);
            assert!(!a.signing_in() && !a.sync_asking.contains(&id), "{what}");
            assert_eq!(needed(&a, id), changed, "{what}");
            let kept = |held: Option<&Tokens>| held.is_some_and(|t| t.refresh.as_str() == "new");
            assert_eq!(kept(a.tokens.get(&id)) || kept(a.graph_tokens.get(&id)), !changed, "{what}");
        }
    }
}

/// An Exchange run that began with another trusted certificate neither marks the account nor takes
/// its mark away (#1556 review).
#[test]
fn an_exchange_run_for_another_certificate_leaves_the_mark_as_it_is() {
    for refused in [true, false] {
        let mut a = app();
        let held: Arc<Mutex<Option<mpsc::Sender<EwsMailResult>>>> = Default::default();
        let keep = held.clone();
        a.services.ews = Some(Box::new(move |_job| {
            let (tx, rx) = mpsc::channel();
            *keep.lock().unwrap() = Some(tx);
            rx
        }));
        let add = json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": EWS}});
        let id = a.execute("account.add", add).unwrap()["id"].as_u64().unwrap();
        a.note_sign_in_needed(id, !refused);
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        let tx = held.lock().unwrap().take().unwrap();
        a.session.mailbox.account_mut(id).unwrap().ews.as_mut().unwrap().trusted = "ab".repeat(32);
        let folders = (!refused).then(EwsFolderDeltas::default);
        tx.send(EwsMailResult { account: id, email: "cy@example.org".into(), url: EWS.into(), auth_refused: refused, folders, ..Default::default() })
            .unwrap();
        settle(&mut a);
        assert_eq!(needed(&a, id), !refused, "refused: {refused}");
    }
}

/// An account with an outgoing sign-in of its own, a message waiting to go.
fn own_outgoing(a: &mut MailApp) -> Id {
    let id = a
        .execute(
            "account.add",
            json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}, "outgoingOwnSignIn": true, "outgoingUsername": "relay@mail.example"}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let folder = a.session.mailbox.folder_of_kind(id, mailcraft_model::FolderKind::Outbox).unwrap();
    let to = vec![mailcraft_model::Address::new("Bob", "bob@example.org")];
    a.session.mailbox.add_message(mailcraft_model::Message { account: id, folder, to, subject: "Waiting".into(), ..Default::default() }).unwrap();
    id
}

/// The outgoing server turning down the password of its own marks the account as well, though the
/// incoming server lets the same run in and its password stays: until the outgoing one is taken,
/// and not while mail waits for want of it (#1556 review).
#[test]
fn an_outgoing_password_of_its_own_turned_down_marks_the_account_until_one_is_taken() {
    let mut a = app();
    let runs = imap_host(&mut a);
    let id = own_outgoing(&mut a);
    let mut refused = let_in();
    refused.insert(
        0,
        SyncResult {
            partial: true,
            errors: vec![SMTP_REFUSED.into()],
            smtp_auth_refused: Some(true),
            auth_refused: Some(false),
            ..Default::default()
        },
    );
    runs.lock().unwrap().push_back(refused);
    a.execute("ui.sync", json!({"account": id, "password": TYPED, "smtpPassword": "wrong"})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id));
    assert!(a.passwords.contains_key(&id), "the incoming server took its own");
    // A round by itself goes without it: the mail comes, the message waits, the mark stays.
    runs.lock().unwrap().push_back(let_in());
    a.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    settle(&mut a);
    assert!(needed(&a, id) && a.dialog.is_none());
    // Sign in again asks for that password alone; the server takes it, and the mark goes.
    assert_eq!(a.execute("ui.sync", json!({"account": id})).unwrap()["pending"], "outgoingPassword");
    a.dialog = None;
    let mut taken = let_in();
    taken.insert(0, SyncResult { partial: true, smtp_signed_in: Some(true), auth_refused: Some(false), ..Default::default() });
    runs.lock().unwrap().push_back(taken);
    a.execute("ui.sync", json!({"account": id, "smtpPassword": "the-right-one"})).unwrap();
    settle(&mut a);
    assert!(!needed(&a, id));
}

/// An account that only sends has no incoming server to be let in by: its outgoing server taking
/// the password takes the mark away (#1556 review). With an incoming server, that one's word is
/// waited for.
#[test]
fn an_account_that_only_sends_is_signed_in_once_its_outgoing_server_takes_the_password() {
    for only_sends in [true, false] {
        let mut a = app();
        let runs = imap_host(&mut a);
        let mut add = json!({"email": "avery@mail.example", "outgoing": {"host": "smtp.mail.example"}});
        if !only_sends {
            add["incoming"] = json!({"host": "imap.mail.example"});
        }
        let id = a.execute("account.add", add).unwrap()["id"].as_u64().unwrap();
        runs.lock().unwrap().push_back(turned_down(SMTP_REFUSED));
        a.execute("ui.sync", json!({"account": id, "password": "wrong"})).unwrap();
        settle(&mut a);
        assert!(needed(&a, id));
        let sent = SyncResult {
            step: Some(SyncStep::new(SyncStage::Sending, "", 1, 1)),
            smtp_signed_in: Some(true),
            auth_refused: Some(false),
            ..Default::default()
        };
        runs.lock().unwrap().push_back(vec![sent]);
        a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
        settle(&mut a);
        assert_eq!(needed(&a, id), !only_sends, "only sends: {only_sends}");
    }
}

/// A JMAP secret no request can carry (a line break in it) never reaches the server: it is asked
/// for again, and the account isn't marked as turned down (#1556 review).
#[test]
fn a_jmap_secret_that_cant_be_sent_is_asked_for_again_and_marks_nothing() {
    for (bearer, secret) in [(false, "two\nlines"), (true, "two words"), (true, "two\nlines")] {
        let mut a = app();
        let runs = Arc::new(Mutex::new(0));
        let count = runs.clone();
        a.services.jmap = Some(Box::new(move |job: crate::jmap_mail::JmapJob| {
            *count.lock().unwrap() += 1;
            let (tx, rx) = mpsc::channel();
            // (As the desktop's runner answers a secret it can't send.)
            tx.send(JmapMailResult { account: job.request.account, email: job.request.email.clone(), auth_refused: true, ..Default::default() })
                .unwrap();
            rx
        }));
        let add = json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": JMAP, "bearer": bearer}});
        let id = a.execute("account.add", add).unwrap()["id"].as_u64().unwrap();
        a.execute("ui.sync", json!({"account": id, "password": secret})).unwrap();
        settle(&mut a);
        assert!(!needed(&a, id), "{secret:?}, bearer: {bearer}");
        assert!(asks_password(&a, id) && *runs.lock().unwrap() == 0);
        // One that can go does (a password may have spaces).
        a.dialog = None;
        a.execute("ui.sync", json!({"account": id, "password": if bearer { "tok-1" } else { "two words" }})).unwrap();
        settle(&mut a);
        assert!(needed(&a, id) && *runs.lock().unwrap() == 1);
    }
}

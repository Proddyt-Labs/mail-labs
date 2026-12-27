// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A whole Send/Receive round of a host with no window, against a runner that asks no server.
//! Nothing here leaves this machine.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailcraft_engine::Session;
use mailcraft_engine::cmd::graph_mail::{apply_graph_fetch, apply_graph_mail};
use mailcraft_engine::sync_driver::ClientIds;
use mailcraft_model::sync::{
    FolderListing, GraphFetchResult, GraphFetched, GraphFolder, GraphMailResult, GraphMessage, MessagePage, ServerMessage, Tokens,
};
use mailcraft_model::{AccountKind, Address, FolderKind, Mailbox, OAuth, OAuthProvider};
use serde_json::json;

use crate::graph::{GraphRequest, GraphResult};
use crate::secrets::{SecretError, SecretStore, secret_key};
use crate::sync::{Adopted, Context, Left, SendReceive, Step, Taken};
use crate::{Host, Platform, init};

struct Quiet;
impl Platform for Quiet {}

#[derive(Default)]
struct Store(Mutex<HashMap<String, String>>);
impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        self.0.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

fn host() -> Host {
    init(Arc::new(Quiet)).unwrap()
}

fn session(kind: AccountKind) -> (Session, u64) {
    let mut mb = Mailbox::with_local_account("Me", "me@example.org");
    mb.accounts[0].kind = kind;
    mb.accounts[0].oauth = Some(OAuth { provider: OAuthProvider::Microsoft, ..Default::default() });
    let id = mb.accounts[0].id;
    (Session::new(mb), id)
}

fn ctx<'a>(store: &'a Store, now_ms: f64) -> Context<'a> {
    Context {
        secrets: Some(store),
        remember: true,
        ids: ClientIds { microsoft_built_in: "app-id", ..Default::default() },
        now_ms,
        now_s: 1_000,
        minutes: 5.0,
        persist: None,
        unconfirmed: false,
        data_removed: false,
        job_busy: None,
    }
}

/// Take in until the run is over (a second at most).
fn until_over(sr: &mut SendReceive, s: &mut Session, c: &Context) -> Taken {
    for _ in 0..500 {
        match sr.take_result(s, c) {
            Taken::Piece | Taken::Pending => std::thread::sleep(Duration::from_millis(2)),
            other => return other,
        }
    }
    panic!("the run never ended");
}

/// Waits (a bounded time) for the run's first piece; fails at once if the run ends first.
fn first_piece(sr: &mut SendReceive, s: &mut Session, c: &Context<'_>) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match sr.take_result(s, c) {
            Taken::Piece => return,
            Taken::Pending => {}
            other => panic!("the run ended before its first piece: done={}", matches!(other, Taken::Done { .. })),
        }
        assert!(std::time::Instant::now() < deadline, "no piece came within the time");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_round_that_is_due_runs_the_account_with_the_stored_sign_in_and_keeps_the_newest_one() {
    let (mut s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    let key = secret_key("refresh", s.mailbox.account(id).unwrap());
    store.set(&key, "old-refresh").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    let mut sr = SendReceive::with_runner(move |req: GraphRequest| {
        // (Its renewed sign-in must be the account's own: the run checks it before anything goes.)
        let signer = req.signer.as_ref().map(|a| a.id) == Some(req.account.id);
        seen2.lock().unwrap().push((req.refresh.clone(), req.oauth.client_id.clone(), req.access.is_empty(), signer));
        let pieces = req.mail_pieces.clone().unwrap();
        let _ = pieces.send(GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() });
        GraphResult {
            account: req.account.id,
            tokens: Some(Tokens { refresh: "new-refresh".into(), expires_at: 9_999, ..Default::default() }),
            ..Default::default()
        }
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { account } if account == id));
    assert!(sr.busy());
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Waiting), "one run at a time");
    assert!(matches!(until_over(&mut sr, &mut s, &c), Taken::Done { account, .. } if account == id));
    assert!(!sr.busy());
    assert_eq!(*seen.lock().unwrap(), [("old-refresh".to_string(), "app-id".to_string(), true, true)]);
    assert_eq!(store.get(&key).as_deref(), Some("new-refresh"), "the newest refresh token is the account's");
    // The round is over and the next is not due for the owner's minutes.
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Idle));
}

#[test]
fn a_run_nobody_asked_for_has_no_page_put_in_front_of_the_owner_and_one_asked_for_has() {
    let (mut s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    let mut sr = SendReceive::with_runner(|req| GraphResult { account: req.account.id, ..Default::default() });
    let h = host();
    let c = ctx(&store, 10_000.0);
    // (Nothing to run with, so a round by itself doesn't even start it.)
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::LeftOut { why: Left::NoSignIn, .. }));
    assert!(sr.start_round(&mut s, &c, &[id], false));
    match sr.what_to_run(&h, &mut s, &c) {
        Step::SignIn { account, oauth, address } => {
            assert_eq!((account, address.as_str(), oauth.client_id.as_str()), (id, "me@example.org", "app-id"));
        }
        other => panic!("{other:?}"),
    }
    assert!(!sr.busy());
}

#[test]
fn another_persons_sign_in_ends_the_run_and_is_never_kept() {
    let (mut s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    let key = secret_key("refresh", s.mailbox.account(id).unwrap());
    store.set(&key, "mine").unwrap();
    let mut sr = SendReceive::with_runner(|req| GraphResult {
        account: req.account.id,
        tokens: Some(Tokens { refresh: "theirs".into(), email: "you@example.org".into(), ..Default::default() }),
        ..Default::default()
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    assert_eq!(until_over(&mut sr, &mut s, &c), Taken::WrongPerson { account: id });
    assert_eq!(store.get(&key).as_deref(), Some("mine"));
}

#[test]
fn a_refused_sign_in_asks_the_owner_again_and_an_account_of_another_kind_is_the_front_ends() {
    let (mut s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    store.set(&secret_key("refresh", s.mailbox.account(id).unwrap()), "r").unwrap();
    let mut sr = SendReceive::with_runner(|req| GraphResult { account: req.account.id, sign_in_refused: true, ..Default::default() });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    assert_eq!(until_over(&mut sr, &mut s, &c), Taken::SignInAgain { account: id, consent: false, errors: Vec::new() });

    let (mut imap, _) = session(AccountKind::Jmap);
    let mut sr = SendReceive::new();
    assert!(matches!(sr.what_to_run(&h, &mut imap, &c), Step::Unsupported { kind: AccountKind::Jmap, .. }));
}

#[test]
fn without_auto_sync_nothing_starts_by_itself_and_a_new_mailbox_forgets_the_old_sign_ins() {
    let (mut s, _) = session(AccountKind::Microsoft);
    let store = Store::default();
    s.driver.set_auto_sync(false);
    let mut sr = SendReceive::new();
    let h = host();
    assert!(matches!(sr.what_to_run(&h, &mut s, &ctx(&store, 10_000.0)), Step::Idle));
    assert_eq!(format!("{sr:?}"), "SendReceive { running: None, .. }");
}

fn one_with_a_sign_in() -> (Session, u64, Store) {
    let (s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    store.set(&secret_key("refresh", s.mailbox.account(id).unwrap()), "r").unwrap();
    (s, id, store)
}

#[test]
fn working_offline_starts_nothing_and_refuses_a_round() {
    let (mut s, id, store) = one_with_a_sign_in();
    s.prefs.offline = true;
    let ran = Arc::new(Mutex::new(0));
    let ran2 = ran.clone();
    let mut sr = SendReceive::with_runner(move |req| {
        *ran2.lock().unwrap() += 1;
        GraphResult { account: req.account.id, ..Default::default() }
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Idle), "a round is due, and nothing starts");
    assert!(!sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Idle));
    assert_eq!(*ran.lock().unwrap(), 0);
    s.prefs.offline = false;
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
}

#[test]
fn an_unconfirmed_mailbox_starts_nothing_reads_and_keeps_no_secret_and_refuses_a_round() {
    let (mut s, id, store) = one_with_a_sign_in();
    let mut sr = SendReceive::with_runner(|req| GraphResult { account: req.account.id, ..Default::default() });
    let h = host();
    let mut c = ctx(&store, 10_000.0);
    c.unconfirmed = true;
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Idle));
    assert!(!sr.start_round(&mut s, &c, &[id], false));
    assert!(sr.refresh_for(&s, &c, id).is_none(), "no remembered secret is read");
    let tokens = Tokens { refresh: "new".into(), ..Default::default() };
    assert_eq!(sr.adopt_tokens(&s, &c, id, tokens.clone()), Adopted::Refused);
    // Data removed: nothing is kept again either, though a sign-in may be read.
    c.unconfirmed = false;
    c.data_removed = true;
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Idle));
    assert_eq!(sr.adopt_tokens(&s, &c, id, tokens), Adopted::Refused);
    let key = secret_key("refresh", s.mailbox.account(id).unwrap());
    assert_eq!(store.get(&key).as_deref(), Some("r"));
    assert!(sr.take_written_keys().is_empty());
}

#[test]
fn a_sign_in_handed_in_is_kept_reported_and_refused_for_another_person() {
    let (mut s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    let mut sr = SendReceive::new();
    let c = ctx(&store, 10_000.0);
    let theirs = Tokens { refresh: "theirs".into(), email: "you@example.org".into(), ..Default::default() };
    assert_eq!(sr.adopt_tokens(&s, &c, id, theirs), Adopted::WrongPerson);
    let key = secret_key("refresh", s.mailbox.account(id).unwrap());
    assert!(store.get(&key).is_none());
    let mine = Tokens { refresh: "mine".into(), email: "me@example.org".into(), ..Default::default() };
    assert_eq!(sr.adopt_tokens(&s, &c, id, mine), Adopted::Kept);
    assert_eq!(store.get(&key).as_deref(), Some("mine"));
    assert_eq!(sr.take_written_keys(), [key]);
    assert!(sr.take_written_keys().is_empty(), "reported once");
    // And a run now starts with it, without the store.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    let mut sr2 = SendReceive::with_runner(move |req| {
        seen2.lock().unwrap().push(req.refresh.clone());
        GraphResult { account: req.account.id, ..Default::default() }
    });
    let mut c2 = ctx(&store, 10_000.0);
    c2.secrets = None;
    let _ = sr2.adopt_tokens(&s, &c2, id, Tokens { refresh: "kept".into(), email: "me@example.org".into(), ..Default::default() });
    let step = sr2.what_to_run(&host(), &mut s, &c2);
    assert!(matches!(step, Step::Started { .. }), "{step:?}");
    assert_eq!(until_over(&mut sr2, &mut s, &c2), Taken::Done { account: id, errors: Vec::new() });
    assert_eq!(*seen.lock().unwrap(), ["kept"]);
}

#[test]
fn a_run_let_go_of_is_called_off_and_never_calls_off_or_is_called_off_by_the_next() {
    let (mut s, id, store) = one_with_a_sign_in();
    let flags: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::default();
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let flags2 = flags.clone();
    let mut sr = SendReceive::with_runner(move |req: GraphRequest| {
        let first = {
            let mut all = flags2.lock().unwrap();
            all.push(req.cancel.clone());
            all.len() == 1
        };
        if first {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
            // The orphan's failed hand-over calls its own run off.
            req.cancel.store(true, Ordering::Relaxed);
        }
        GraphResult { account: req.account.id, ..Default::default() }
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    while flags.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(2));
    }
    sr.forget();
    assert!(flags.lock().unwrap()[0].load(Ordering::Relaxed), "the run let go of is called off");
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    let _ = release.send(());
    while flags.lock().unwrap().len() < 2 {
        std::thread::sleep(Duration::from_millis(2));
    }
    {
        let all = flags.lock().unwrap();
        assert!(all[0].load(Ordering::Relaxed));
        assert!(!all[1].load(Ordering::Relaxed), "the next run starts with a flag of its own");
    }
    assert!(matches!(until_over(&mut sr, &mut s, &c), Taken::Done { .. }));
    assert!(!flags.lock().unwrap()[1].load(Ordering::Relaxed), "and the orphan's flag never reached it");
}

#[test]
fn errors_of_the_pieces_reach_the_end_and_the_answer_sets_the_calendar_consent() {
    let (mut s, id, store) = one_with_a_sign_in();
    let mut sr = SendReceive::with_runner(move |req: GraphRequest| {
        let pieces = req.mail_pieces.clone().unwrap();
        let _ = pieces.send(GraphMailResult {
            account: req.account.id,
            email: req.account.email.clone(),
            errors: vec!["a folder was refused".into()],
            ..Default::default()
        });
        GraphResult { account: req.account.id, consent_needed: true, mail: Some(GraphMailResult::default()), ..Default::default() }
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    // Taken a piece at a time, as a front end does: the error of an earlier call is not lost.
    let mut last = Taken::Nothing;
    for _ in 0..500 {
        last = sr.take_result(&mut s, &c);
        match last {
            Taken::Piece | Taken::Pending => std::thread::sleep(Duration::from_millis(2)),
            _ => break,
        }
    }
    match last {
        Taken::Done { errors, .. } => assert!(errors.iter().any(|e| e.contains("refused")), "{errors:?}"),
        other => panic!("{other:?}"),
    }
    assert!(s.driver.calendar.consent_needed.contains(&id));
}

#[test]
fn a_busy_calendar_job_makes_the_account_wait_and_another_kind_is_the_front_ends_to_run() {
    let (mut s, id, store) = one_with_a_sign_in();
    let mut sr = SendReceive::with_runner(|req| GraphResult { account: req.account.id, ..Default::default() });
    let h = host();
    let busy = AtomicBool::new(true);
    let job = |_: u64| busy.load(Ordering::Relaxed);
    let mut c = ctx(&store, 10_000.0);
    c.job_busy = Some(&job);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Waiting));
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Waiting), "still in line");
    busy.store(false, Ordering::Relaxed);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { account } if account == id));

    // An account of another kind is handed back and not left out: the front end runs it.
    let (mut imap, other) = session(AccountKind::Jmap);
    let mut sr = SendReceive::new();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut imap, &c), Step::Unsupported { account, .. } if account == other));
    assert!(imap.sync_progress.accounts.iter().any(|r| r.account == other), "its row is the front end's to settle");
}

#[test]
fn something_made_here_during_a_long_run_calls_it_off_and_it_goes_first_again() {
    use mailcraft_model::{Address, FolderKind, Message};
    let (mut s, id, store) = one_with_a_sign_in();
    let flag: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let flag2 = flag.clone();
    let mut sr = SendReceive::with_runner(move |req: GraphRequest| {
        let pieces = req.mail_pieces.clone().unwrap();
        *flag2.lock().unwrap() = Some(req.cancel.clone());
        let _ = pieces.send(GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() });
        let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
        GraphResult { account: req.account.id, ..Default::default() }
    });
    let h = host();
    // (A look is due: the clock is far past the last one.)
    let c = ctx(&store, 100_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    first_piece(&mut sr, &mut s, &c);
    let called_off = || flag.lock().unwrap().as_ref().is_some_and(|f| f.load(Ordering::Relaxed));
    assert!(!called_off(), "nothing new was made here");
    let outbox = s.mailbox.folder_of_kind(id, FolderKind::Outbox).unwrap();
    let m = Message { account: id, folder: outbox, subject: "Later".into(), to: vec![Address::new("", "kit@example.net")], ..Default::default() };
    s.mailbox.add_message(m).unwrap();
    let later = ctx(&store, 200_000.0);
    assert!(matches!(sr.take_result(&mut s, &later), Taken::Pending | Taken::Piece));
    assert!(called_off());
    let _ = release.send(());
    assert!(matches!(until_over(&mut sr, &mut s, &later), Taken::Done { .. }));
    assert!(s.driver.round.is_queued(id), "it goes on at once, as it was");
}

#[test]
fn an_explicit_stop_after_a_call_off_never_puts_the_run_back() {
    use mailcraft_model::{Address, FolderKind, Message};
    let (mut s, id, store) = one_with_a_sign_in();
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let mut sr = SendReceive::with_runner(move |req: GraphRequest| {
        let pieces = req.mail_pieces.clone().unwrap();
        let _ = pieces.send(GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() });
        let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(5));
        GraphResult { account: req.account.id, ..Default::default() }
    });
    let h = host();
    let c = ctx(&store, 100_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    first_piece(&mut sr, &mut s, &c);
    let outbox = s.mailbox.folder_of_kind(id, FolderKind::Outbox).unwrap();
    let m = Message { account: id, folder: outbox, subject: "Later".into(), to: vec![Address::new("", "kit@example.net")], ..Default::default() };
    s.mailbox.add_message(m).unwrap();
    let later = ctx(&store, 200_000.0);
    let _ = sr.take_result(&mut s, &later); // called off
    sr.stop(&mut s);
    let _ = release.send(());
    assert!(matches!(until_over(&mut sr, &mut s, &later), Taken::Done { .. }));
    assert!(!s.driver.round.is_queued(id), "a stop is not undone by an earlier call-off");
}

#[test]
fn a_sign_in_that_could_not_be_noted_for_removal_is_not_written() {
    let (mut s, id, store) = one_with_a_sign_in();
    let mut sr = SendReceive::new();
    sr.fill_written(1000);
    let before = store.0.lock().unwrap().len();
    let c = ctx(&store, 1.0);
    let mine = Tokens { refresh: "fresh-token".into(), email: "me@example.org".into(), ..Default::default() };
    assert_eq!(sr.adopt_tokens(&s, &c, id, mine), Adopted::Kept);
    let kept = store.0.lock().unwrap();
    assert_eq!(kept.len(), before, "nothing new is written");
    assert!(!kept.values().any(|v| v.contains("fresh-token")), "the new token is in no entry");
    drop(kept);
    assert_eq!(sr.take_written_keys().len(), 1000);
    let _ = &mut s;
}

#[test]
fn a_store_that_says_nothing_more_reads_and_removes_as_it_gets_and_deletes() {
    let store = Store::default();
    store.set("refresh:a@example.org|graph", "r").unwrap();
    assert_eq!(store.read("refresh:a@example.org|graph"), Ok(Some("r".to_string())));
    assert_eq!(store.remove("refresh:a@example.org|graph"), Ok(()));
    assert_eq!(store.read("refresh:a@example.org|graph"), Ok(None));
}

#[test]
fn a_refresh_token_another_job_got_is_kept_and_leaves_the_mail_token_alone() {
    let (s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    let key = secret_key("refresh", s.mailbox.account(id).unwrap());
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    let mail = Tokens { access: "mail-access".into(), refresh: "first".into(), expires_at: 9_999, ..Default::default() };
    assert_eq!(sr.adopt_tokens(&s, &c, id, mail), Adopted::Kept);
    // The calendar's or the to-dos' job renewed the sign-in for itself.
    let theirs = Tokens { access: "calendar-access".into(), refresh: "second".into(), expires_at: 9_999, ..Default::default() };
    assert_eq!(sr.adopt_refresh(&s, &c, id, &theirs), Adopted::Kept);
    assert_eq!(sr.refresh_for(&s, &c, id).as_deref(), Some("second"));
    assert_eq!(store.get(&key).as_deref(), Some("second"));
    assert!(matches!(sr.mail_access(&s, &c, id), Some(crate::fetch::Access::Held(t)) if t == "mail-access"));
    // Somebody else's is not kept.
    let other = Tokens { refresh: "third".into(), email: "someone@example.net".into(), ..Default::default() };
    assert_eq!(sr.adopt_refresh(&s, &c, id, &other), Adopted::WrongPerson);
    assert_eq!(sr.refresh_for(&s, &c, id).as_deref(), Some("second"));
    // With no session token yet, the next mail job renews one with it.
    let mut fresh = SendReceive::new();
    assert_eq!(fresh.adopt_refresh(&s, &c, id, &theirs), Adopted::Kept);
    assert!(matches!(fresh.mail_access(&s, &c, id), Some(crate::fetch::Access::Renew { refresh, .. }) if refresh == "second"));
}

#[test]
fn an_account_held_back_is_in_no_round_until_let_go() {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), 1_791_993_600, 0);
    let added = s.run("account.add", &serde_json::json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap();
    let a = added["id"].as_u64().unwrap();
    for mut sr in [SendReceive::default(), SendReceive::default().own_kinds_only()] {
        assert!(sr.eligible(&s, a));
        sr.hold(a, true);
        assert!(sr.held(a) && !sr.eligible(&s, a));
        sr.hold(a, false);
        assert!(sr.eligible(&s, a));
        sr.hold(a, true);
        sr.release_all();
        assert!(sr.eligible(&s, a));
    }
}

#[test]
fn an_account_held_back_after_its_round_was_queued_is_left_out_of_it() {
    let (mut s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    let mut sr = SendReceive::with_runner(|req| GraphResult { account: req.account.id, ..Default::default() });
    let (h, c) = (host(), ctx(&store, 10_000.0));
    assert!(sr.start_round(&mut s, &c, &[id], false));
    sr.hold(id, true);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::LeftOut { why: Left::Held, account } if account == id));
    assert!(!sr.busy());
}

#[test]
fn a_run_refused_for_its_sign_in_still_takes_in_what_went_with_the_accounts_own() {
    // A run whose sign-in turned out somebody else's part-way: the message that went before, with
    // the account's own token, is filed as sent and never sent again; the tokens are not kept.
    let (mut s, id) = session(AccountKind::Microsoft);
    let outbox = s.mailbox.folder_of_kind(id, mailcraft_model::FolderKind::Outbox).unwrap();
    let message =
        s.mailbox.add_message(mailcraft_model::Message { folder: outbox, account: id, subject: "Invoice".into(), ..Default::default() }).unwrap();
    let store = Store::default();
    let key = secret_key("refresh", s.mailbox.account(id).unwrap());
    store.set(&key, "mine").unwrap();
    let mut sr = SendReceive::with_runner(move |req| GraphResult {
        account: req.account.id,
        sent: vec![message],
        tokens: Some(Tokens { refresh: "theirs".into(), email: "you@example.org".into(), ..Default::default() }),
        ..Default::default()
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    // (The message waiting to go queues a round first; then the account's run starts.)
    let mut started = false;
    for _ in 0..3 {
        started = matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. });
        if started {
            break;
        }
    }
    assert!(started);
    assert_eq!(until_over(&mut sr, &mut s, &c), Taken::WrongPerson { account: id });
    assert_eq!(store.get(&key).as_deref(), Some("mine"), "the stranger's tokens are not kept");
    assert!(s.mailbox.message(message).is_none_or(|m| m.folder != outbox), "sent, and gone from the Outbox");
}

/// A personal account's mail that waits for permission to go over SMTP (#2603): what the run read
/// is taken in, and the owner is asked to sign in again (with consent), never told it is done.
#[test]
fn mail_waiting_for_permission_to_go_over_smtp_asks_the_owner() {
    let (mut s, id) = session(AccountKind::Microsoft);
    let store = Store::default();
    store.set(&secret_key("refresh", s.mailbox.account(id).unwrap()), "r").unwrap();
    let mut sr = SendReceive::with_runner(|req| GraphResult {
        account: req.account.id,
        smtp_consent_needed: true,
        mail: Some(GraphMailResult { account: req.account.id, ..Default::default() }),
        errors: vec!["Couldn't bring a folder down".into()],
        ..Default::default()
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    assert_eq!(
        until_over(&mut sr, &mut s, &c),
        Taken::SignInAgain { account: id, consent: true, errors: vec!["Couldn't bring a folder down".into()] }
    );
}

/// A message listed in the Inbox of [`waiting_for_time`]'s account, headers and a preview alone.
fn listed(id: &str) -> GraphMessage {
    GraphMessage {
        server: ServerMessage { id: id.into(), folder: "in".into(), size: 1_200, ..Default::default() },
        message_id: format!("{id}@example.org"),
        subject: format!("Statement {id}"),
        from: Address::new("Zoe Park", "zoe@example.org"),
        ..Default::default()
    }
}

/// HTML of some 32 KB, its own for `id`: far past a budget of one byte.
fn invoice_html(id: &str) -> String {
    let para = "<p>Autumn offers on everything in store, this week only.</p>\r\n";
    format!("<p>Your invoice host-{id}</p>\r\n{}", para.repeat(32 * 1024 / para.len()))
}

/// A Microsoft account whose Inbox was read once, a rule of this computer that shows an alert for
/// mail whose text says "invoice", and two new messages fetched whole in one answer: the rules
/// read the first, and the second waits for time.
fn waiting_for_time() -> (Session, u64) {
    const EMAIL: &str = "owner@example.org";
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": EMAIL, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let rule =
        json!({"name": "Invoices", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [], "alert": true});
    s.run("rules.add", &rule).unwrap();
    let folders = vec![GraphFolder { id: "in".into(), name: "Inbox".into(), kind: FolderKind::Inbox, ..Default::default() }];
    let page = |messages: Vec<GraphMessage>, link: &str| MessagePage {
        folder: "in".into(),
        messages,
        link: link.into(),
        caught_up: true,
        ..Default::default()
    };
    let first = GraphMailResult {
        account,
        email: EMAIL.into(),
        listing: Some(FolderListing { folders, complete: true }),
        pages: vec![page(Vec::new(), "link-1")],
        whole: true,
        ..Default::default()
    };
    apply_graph_mail(&mut s, first).unwrap();
    apply_graph_mail(
        &mut s,
        GraphMailResult { account, email: EMAIL.into(), pages: vec![page(vec![listed("w1"), listed("w2")], "link-2")], ..Default::default() },
    )
    .unwrap();
    s.rule_work = 1;
    let fetched = ["w1", "w2"]
        .iter()
        .map(|id| GraphFetched {
            id: id.to_string(),
            mime: format!(
                "From: Zoe Park <zoe@example.org>\r\nTo: {EMAIL}\r\nSubject: Statement {id}\r\nContent-Type: text/html\r\n\r\n{}\r\n",
                invoice_html(id)
            )
            .into_bytes(),
        })
        .collect();
    apply_graph_fetch(&mut s, GraphFetchResult { account, email: EMAIL.into(), fetched, ..Default::default() }).unwrap();
    (s, account)
}

/// The messages a rule marks for an alert as a run's answers are taken in (#2145): mail here whole
/// whose rules waited for time to read it has them run then, when a new period of the rules' work
/// has begun, and the binding is told which, once, to tell the owner of them as the desktop's
/// window does.
#[test]
fn a_rules_alert_for_mail_whose_rules_waited_is_kept_from_the_runs_answer_for_the_binding() {
    let (mut s, account) = waiting_for_time();
    let w2 = s.mailbox.messages.values().find(|m| m.server.as_ref().is_some_and(|sv| sv.id == "w2")).unwrap().id;
    assert!(s.mailbox.message(w2).is_some_and(|m| m.rules_waiting.is_some() && !m.rule_alert), "it waits for time");
    // The rules' next period has begun by the time the run's answer is taken in.
    s.rule_period = Duration::ZERO;
    let store = Store::default();
    store.set(&secret_key("refresh", s.mailbox.account(account).unwrap()), "stored-refresh").unwrap();
    let mut sr = SendReceive::with_runner(|req: GraphRequest| {
        if let Some(pieces) = &req.mail_pieces {
            let _ = pieces.send(GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() });
        }
        GraphResult { account: req.account.id, ..Default::default() }
    });
    let h = host();
    let c = ctx(&store, 10_000.0);
    assert!(sr.take_alerted().is_empty());
    assert!(sr.start_round(&mut s, &c, &[account], false));
    assert!(matches!(sr.what_to_run(&h, &mut s, &c), Step::Started { .. }));
    let taken = until_over(&mut sr, &mut s, &c);
    assert!(matches!(taken, Taken::Done { .. }), "{taken:?}");
    assert!(s.mailbox.message(w2).is_some_and(|m| m.rules_waiting.is_none() && m.rule_alert), "its rules had their say");
    assert_eq!(sr.take_alerted(), [w2]);
    assert!(sr.take_alerted().is_empty(), "reported once");
}

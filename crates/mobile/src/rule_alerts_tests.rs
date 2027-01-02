// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Rules that wait on the phone (#2145): mail here whole whose rules wait for time to read it
//! brings the driver back at the rules' next period, not at the idle wait; and a rule that shows an
//! alert, once it has acted on mail it waited for (at a wake, or as the mail is fetched whole), is a
//! notification as new mail is, once: not a second one for mail a round's end told of already.
//! Through a core over a fake platform, with stand-ins for the server. Nothing here leaves this
//! machine; every message is invented.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use mailcraft_engine::Session;
use mailcraft_engine::cmd::graph_mail::{apply_graph_fetch, apply_graph_mail};
use mailcraft_host::graph::{GraphRequest, GraphResult};
use mailcraft_host::secrets::secret_key;
use mailcraft_host::sync::SendReceive;
use mailcraft_model::sync::{
    FolderListing, GraphFetchRequest, GraphFetchResult, GraphFetched, GraphFolder, GraphMailResult, GraphMessage, MessagePage, ServerMessage,
};
use mailcraft_model::{Address, FolderKind, GmailCategory, RULE_PERIOD};
use serde_json::json;

use crate::fake_tests::{FakePlatform, block_on};
use crate::fetch_tests::{drain, id_of, nothing_found, runner, until};
use crate::sync::IDLE_WAIT;
use crate::{Core, Event, NotificationRecord, OpenState};

const EMAIL: &str = "owner@example.org";

/// A rule of this phone that shows an alert, and does nothing else, for mail whose text says
/// "invoice".
fn invoices() -> serde_json::Value {
    json!({"name": "Invoices", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [], "alert": true})
}

/// A Microsoft account with no clock of its own for rounds and no download in the background (only
/// what a test brings comes), and the rule.
fn account() -> (Session, u64) {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": EMAIL, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.prefs.sync_minutes = 0;
    s.sync_progress.full_paused = true;
    s.run("rules.add", &invoices()).unwrap();
    (s, account)
}

fn listed(id: &str) -> GraphMessage {
    GraphMessage {
        server: ServerMessage { id: id.into(), folder: "in".into(), size: 1_200, ..Default::default() },
        message_id: format!("{id}@example.org"),
        subject: format!("Statement {id}"),
        from: Address::new("Zoe Park", "zoe@example.org"),
        ..Default::default()
    }
}

/// The first download: the folders, and an Inbox with nothing in it yet, caught up.
fn first_download(account: u64) -> GraphMailResult {
    let folders = vec![GraphFolder { id: "in".into(), name: "Inbox".into(), kind: FolderKind::Inbox, ..Default::default() }];
    GraphMailResult {
        account,
        email: EMAIL.into(),
        listing: Some(FolderListing { folders, complete: true }),
        pages: vec![MessagePage { folder: "in".into(), link: "link-1".into(), caught_up: true, ..Default::default() }],
        whole: true,
        ..Default::default()
    }
}

/// A later run that lists `ids` as new in the Inbox (headers and a preview, as a delta has them).
fn later_run(account: u64, ids: &[&str]) -> GraphMailResult {
    GraphMailResult {
        account,
        email: EMAIL.into(),
        pages: vec![MessagePage {
            folder: "in".into(),
            messages: ids.iter().map(|id| listed(id)).collect(),
            link: "link-2".into(),
            caught_up: true,
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// [`account`], its Inbox read once, then `ids` listed in it: their rules wait for them whole.
fn listed_session(ids: &[&str]) -> Session {
    let (mut s, account) = account();
    apply_graph_mail(&mut s, first_download(account)).unwrap();
    apply_graph_mail(&mut s, later_run(account, ids)).unwrap();
    s
}

/// HTML of some 32 KB, its own for `tag` and `id` (a body worked out once is remembered and costs
/// nothing the next time): far past a budget of one byte.
fn html(tag: &str, id: &str) -> String {
    let para = "<p>Autumn offers on everything in store, this week only.</p>\r\n";
    format!("<p>Your invoice {tag} {id}</p>\r\n{}", para.repeat(32 * 1024 / para.len()))
}

/// `ids` fetched whole in one answer, with HTML that says "invoice", taken in as the phone's
/// background download takes such an answer in.
fn whole_at_once(s: &mut Session, tag: &str, ids: &[&str]) {
    let account = s.mailbox.accounts.iter().find(|a| a.email == EMAIL).unwrap().id;
    let fetched = ids
        .iter()
        .map(|id| GraphFetched {
            id: id.to_string(),
            mime: format!(
                "From: Zoe Park <zoe@example.org>\r\nTo: {EMAIL}\r\nSubject: Statement {id}\r\nContent-Type: text/html\r\n\r\n{}\r\n",
                html(tag, id)
            )
            .into_bytes(),
        })
        .collect();
    apply_graph_fetch(s, GraphFetchResult { account, email: EMAIL.into(), fetched, ..Default::default() }).unwrap();
}

/// How many messages here whole have rules waiting for time.
fn waiting(core: &Core) -> usize {
    block_on(core.call(|s| Ok(s.mailbox.messages.values().filter(|m| m.rules_waiting.is_some() && !m.partly_here()).count()))).unwrap()
}

/// One wake of the driver, done: a call queued behind it has answered.
fn tick(core: &Core) {
    core.enqueue_tick();
    block_on(core.call(|_| Ok(()))).unwrap();
}

fn notifications(events: &[Event]) -> Vec<NotificationRecord> {
    events
        .iter()
        .filter_map(|e| match e {
            // (A group's summary says how many; these tests are about which messages are told of.
            // It is "New mail" alone with the privacy switch, and then it is the notification.)
            Event::Notification { notification }
                if notification.message.is_some() || notification.group.as_ref().is_none_or(|g| !g.summary) || notification.title == "New mail" =>
            {
                Some(notification.clone())
            }
            _ => None,
        })
        .collect()
}

fn said(told: &[NotificationRecord]) -> Vec<(String, String)> {
    told.iter().map(|n| (n.title.clone(), n.body.clone())).collect()
}

/// The notifications of the wakes to come, until there are `most` (three seconds at most).
fn told_within(core: &Core, most: usize) -> Vec<NotificationRecord> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut told = Vec::new();
    while told.len() < most && Instant::now() < deadline {
        tick(core);
        told.extend(notifications(&drain(core)));
        std::thread::sleep(Duration::from_millis(20));
    }
    told
}

/// A fetch stand-in's answer: each message asked for, whole, with text that says "invoice".
fn invoices_whole(request: &GraphFetchRequest) -> GraphFetchResult {
    let mime = |id: &str| {
        format!(
            "From: Zoe Park <zoe@example.org>\r\nTo: {EMAIL}\r\nSubject: Statement {id}\r\nContent-Type: text/plain\r\n\r\nThe invoice for {id}.\r\n"
        )
        .into_bytes()
    };
    GraphFetchResult {
        account: request.account,
        email: request.email.clone(),
        fetched: request.ids.iter().map(|id| GraphFetched { id: id.clone(), mime: mime(id) }).collect(),
        ..Default::default()
    }
}

/// The platform's credential store keeps the account's sign-in, as an earlier one left it.
fn sign_in(core: &Core, platform: &FakePlatform) {
    let key = block_on(core.call(|s| Ok(secret_key("refresh", s.mailbox.accounts.iter().find(|a| a.email == EMAIL).unwrap())))).unwrap();
    platform.secrets.kept.lock().unwrap().push((key, "stored-refresh".to_string()));
}

#[test]
fn mail_whose_rules_wait_for_time_brings_the_driver_back_at_the_rules_next_period() {
    let core = Core::start(FakePlatform::new(), || {
        let mut s = listed_session(&["a1", "a2", "a3", "a4"]);
        // (The first body of a period, whatever it costs, and nothing more.)
        s.rule_work = 1;
        whole_at_once(&mut s, "wake", &["a1", "a2", "a3", "a4"]);
        s
    })
    .unwrap();
    assert!(waiting(&core) >= 2, "one was read as it came whole, the rest wait for time");
    tick(&core);
    assert!(block_on(core.call(|s| Ok(s.rules_still_waiting))).unwrap());
    let wait = core.sync.next_wait();
    assert!(wait <= RULE_PERIOD, "the driver comes back for the rules' next period, not in {wait:?}");
    // Once none waits, it is the idle wait again: no wake every second for nothing.
    block_on(core.call(|s| {
        s.rule_period = Duration::ZERO;
        Ok(())
    }))
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while waiting(&core) > 0 {
        assert!(Instant::now() < deadline, "the rules that wait never had their say");
        tick(&core);
    }
    tick(&core);
    assert_eq!(core.sync.next_wait(), IDLE_WAIT);
}

#[test]
fn a_rules_alert_once_its_rules_had_the_time_is_a_notification_once() {
    let core = Core::start(FakePlatform::new(), || {
        let mut s = listed_session(&["b1", "b2"]);
        (s.rule_work, s.rule_period) = (1, Duration::ZERO);
        // b1 is read as it comes whole (the alert is that answer's, which the test took in
        // itself); b2 waits for the next period.
        whole_at_once(&mut s, "alert", &["b1", "b2"]);
        s
    })
    .unwrap();
    let b2 = id_of(&core, "b2");
    let told = told_within(&core, 1);
    assert_eq!(said(&told), [("Zoe Park".to_string(), "Statement b2".to_string())]);
    assert_eq!(told[0].message.map(|m| m.id), Some(b2), "it names the message, for its buttons");
    assert_eq!(waiting(&core), 0);
    // Once.
    for _ in 0..3 {
        tick(&core);
    }
    assert!(notifications(&drain(&core)).is_empty());
}

#[test]
fn a_rules_alert_for_mail_fetched_whole_is_a_notification_as_the_owner_wants_them() {
    let platform = FakePlatform::new();
    let core = Core::start(platform.clone(), || listed_session(&["c1", "c2", "c3", "c4"])).unwrap();
    sign_in(&core, &platform);
    let (run, _fake) = runner(Arc::new(invoices_whole), nothing_found(), true);
    core.sync.set_fetch_runner(run);
    let open = |server: &str| {
        let id = id_of(&core, server);
        assert_eq!(block_on(core.open_message(id)).unwrap(), OpenState::Fetching);
        let events = until(&core, |e| matches!(e, Event::MessageFetched { message } if *message == id));
        tick(&core);
        let mut told = notifications(&events);
        told.extend(notifications(&drain(&core)));
        told
    };
    // New-mail notifications switched off: a rule's are not shown either.
    core.set_notify_new_mail(false);
    assert!(open("c1").is_empty());
    core.set_notify_new_mail(true);
    // "Primary only" leaves out what Gmail put in another category, a rule's alert too.
    core.set_notify_primary_only(true);
    let c3 = id_of(&core, "c3");
    block_on(core.call(move |s| {
        if let Some(m) = s.mailbox.messages.get_mut(&c3) {
            Arc::make_mut(m).gmail_category = Some(GmailCategory::Promotions);
        }
        Ok(())
    }))
    .unwrap();
    assert!(open("c3").is_empty());
    let told = open("c2");
    assert_eq!(said(&told), [("Zoe Park".to_string(), "Statement c2".to_string())]);
    assert_eq!(told[0].message.map(|m| m.id), Some(id_of(&core, "c2")));
    // The privacy switch: "New mail" and nothing of the message, for a rule's alert as for new mail.
    core.set_notify_new_mail_only(true);
    let told = open("c4");
    assert_eq!(said(&told), [("New mail".to_string(), String::new())]);
    assert_eq!(told[0].message, None, "{told:?}");
}

/// Rounds of a Graph stand-in: the first download, then a run that lists `n1`, then `n2`. A run
/// after the first waits for `gate` to open before it ends (ten seconds at most), its mail in.
fn rounds(gate: Arc<(Mutex<bool>, Condvar)>) -> SendReceive {
    let runs = AtomicUsize::new(0);
    SendReceive::with_runner(move |req: GraphRequest| {
        let n = runs.fetch_add(1, Ordering::SeqCst);
        let piece = match n {
            0 => first_download(req.account.id),
            1 => later_run(req.account.id, &["n1"]),
            _ => later_run(req.account.id, &["n2"]),
        };
        if let Some(pieces) = &req.mail_pieces {
            let _ = pieces.send(GraphMailResult { email: req.account.email.clone(), ..piece });
        }
        if n > 0 {
            let (lock, cv) = &*gate;
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut open = lock.lock().unwrap();
            while !*open && Instant::now() < deadline {
                open = cv.wait_timeout(open, Duration::from_millis(20)).unwrap().0;
            }
        }
        GraphResult { account: req.account.id, ..Default::default() }
    })
}

fn set(gate: &(Mutex<bool>, Condvar), open: bool) {
    *gate.0.lock().unwrap() = open;
    gate.1.notify_all();
}

/// A signed-in core with the rule whose rounds are [`rounds`], and whose fetches bring a message
/// whole with text that says "invoice".
fn with_rounds(gate: Arc<(Mutex<bool>, Condvar)>) -> Arc<Core> {
    let platform = FakePlatform::new();
    let core = Core::start_with(platform.clone(), || account().0, rounds(gate)).unwrap();
    sign_in(&core, &platform);
    let (run, _fake) = runner(Arc::new(invoices_whole), nothing_found(), true);
    core.sync.set_fetch_runner(run);
    // The first download tells of nothing.
    assert!(block_on(core.sync_now()).unwrap().started);
    let first = until(&core, |e| matches!(e, Event::SyncFinished { .. }));
    assert!(notifications(&first).is_empty(), "{first:?}");
    core
}

#[test]
fn mail_a_rounds_end_told_of_while_its_rules_waited_is_not_told_of_again_by_its_rule() {
    let gate = Arc::new((Mutex::new(true), Condvar::new()));
    let core = with_rounds(gate);
    assert!(block_on(core.sync_now()).unwrap().started);
    let round = until(&core, |e| matches!(e, Event::SyncFinished { .. }));
    // (Its preview alone came: its rule can't tell yet, and it is told of as new mail.)
    assert_eq!(said(&notifications(&round)), [("Zoe Park".to_string(), "Statement n1".to_string())]);
    let n1 = id_of(&core, "n1");
    assert!(block_on(core.call(move |s| Ok(s.mailbox.message(n1).is_some_and(|m| m.rules_waiting.is_some())))).unwrap());
    // Fetched whole, its rule shows an alert: not a second notification.
    assert_eq!(block_on(core.open_message(n1)).unwrap(), OpenState::Fetching);
    let events = until(&core, |e| matches!(e, Event::MessageFetched { message } if *message == n1));
    assert!(block_on(core.call(move |s| Ok(s.mailbox.message(n1).is_some_and(|m| m.rule_alert)))).unwrap(), "the rule acted");
    tick(&core);
    let mut told = notifications(&events);
    told.extend(notifications(&drain(&core)));
    assert!(told.is_empty(), "{told:?}");
}

#[test]
fn a_rules_alert_during_a_round_for_mail_it_brought_comes_once_at_its_end() {
    let gate = Arc::new((Mutex::new(true), Condvar::new()));
    let core = with_rounds(gate.clone());
    // Round two lists n1 and ends; round three lists n2, then waits.
    assert!(block_on(core.sync_now()).unwrap().started);
    until(&core, |e| matches!(e, Event::SyncFinished { .. }));
    set(&gate, false);
    assert!(block_on(core.sync_now()).unwrap().started);
    let deadline = Instant::now() + Duration::from_secs(10);
    let n2 = loop {
        let found = block_on(core.call(|s| Ok(s.mailbox.messages.values().find(|m| m.subject == "Statement n2").map(|m| m.id)))).unwrap();
        if let Some(id) = found {
            break id;
        }
        assert!(Instant::now() < deadline, "the round's mail never came");
        std::thread::sleep(Duration::from_millis(10));
    };
    // The owner opens it while the round is still under way: fetched whole, its rule acts.
    assert_eq!(block_on(core.open_message(n2)).unwrap(), OpenState::Fetching);
    let during = until(&core, |e| matches!(e, Event::MessageFetched { message } if *message == n2));
    assert!(block_on(core.call(move |s| Ok(s.mailbox.message(n2).is_some_and(|m| m.rule_alert)))).unwrap(), "the rule acted");
    assert!(notifications(&during).is_empty(), "not before the round's end: {during:?}");
    set(&gate, true);
    let end = until(&core, |e| matches!(e, Event::SyncFinished { .. }));
    tick(&core);
    let mut told = notifications(&end);
    told.extend(notifications(&drain(&core)));
    assert_eq!(said(&told), [("Zoe Park".to_string(), "Statement n2".to_string())]);
}

/// Rounds of a Graph stand-in: the first download, then a run that lists each of `lists` in turn
/// (and nothing new after the last).
fn listing(lists: Vec<Vec<String>>) -> SendReceive {
    let runs = AtomicUsize::new(0);
    SendReceive::with_runner(move |req: GraphRequest| {
        let n = runs.fetch_add(1, Ordering::SeqCst);
        let piece = match n.checked_sub(1).and_then(|i| lists.get(i)) {
            None if n == 0 => first_download(req.account.id),
            None => later_run(req.account.id, &[]),
            Some(ids) => later_run(req.account.id, &ids.iter().map(String::as_str).collect::<Vec<_>>()),
        };
        if let Some(pieces) = &req.mail_pieces {
            let _ = pieces.send(GraphMailResult { email: req.account.email.clone(), ..piece });
        }
        GraphResult { account: req.account.id, ..Default::default() }
    })
}

#[test]
fn mail_told_of_while_its_rules_wait_is_not_told_of_again_however_much_is_told_of_after_it() {
    // m1, then as much new mail as a round tells of, every rule waiting for its message whole.
    let more: Vec<String> = (0..mailcraft_engine::arrivals::MOST).map(|i| format!("p{i}")).collect();
    let platform = FakePlatform::new();
    let core = Core::start_with(platform.clone(), || account().0, listing(vec![vec!["m1".to_string()], more])).unwrap();
    sign_in(&core, &platform);
    let (run, _fake) = runner(Arc::new(invoices_whole), nothing_found(), true);
    core.sync.set_fetch_runner(run);
    let round = || {
        assert!(block_on(core.sync_now()).unwrap().started);
        notifications(&until(&core, |e| matches!(e, Event::SyncFinished { .. })))
    };
    assert!(round().is_empty(), "the first download tells of nothing");
    assert_eq!(said(&round()), [("Zoe Park".to_string(), "Statement m1".to_string())]);
    let told = round();
    assert_eq!(told.len(), 3, "the newest few are told of one by one, the group's summary counts them all: {:?}", said(&told));
    let m1 = id_of(&core, "m1");
    let still = block_on(core.call(|s| Ok(s.mailbox.messages.values().filter(|m| m.rules_waiting.is_some()).count()))).unwrap();
    assert_eq!(still, mailcraft_engine::arrivals::MOST + 1, "every rule still waits");
    // Fetched whole, m1's rule shows an alert: it was told of already, while its rule waited.
    assert_eq!(block_on(core.open_message(m1)).unwrap(), OpenState::Fetching);
    let events = until(&core, |e| matches!(e, Event::MessageFetched { message } if *message == m1));
    assert!(block_on(core.call(move |s| Ok(s.mailbox.message(m1).is_some_and(|m| m.rule_alert)))).unwrap(), "the rule acted");
    tick(&core);
    let mut told = notifications(&events);
    told.extend(notifications(&drain(&core)));
    assert!(told.is_empty(), "{:?}", said(&told));
}

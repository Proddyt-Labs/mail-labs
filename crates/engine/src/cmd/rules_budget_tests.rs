// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The rules read what the reading pane shows of mail as it comes only within
//! [`Session::rule_work`] for each [`Session::rule_period`], however many answers come in it: a
//! sender can make one body cost most of a second to work out, and the window waits on this. A
//! message whose body didn't fit has all its rules wait, unrun, kept with it in the file, and run
//! in order at a later turn. Counted in bodies worked out, not in time, except in the tests of
//! when a period begins (#2139), which use the real clock: `Session` has no other.

use mailcraft_model::shown::remembered;
use mailcraft_model::sync::{FolderDelta, SyncResult};
use mailcraft_model::{Address, Body, FlagStatus, FolderKind, Id, Message};
use serde_json::json;

use crate::Session;
use crate::cmd::account::apply_sync;

/// An IMAP account whose Inbox has been read whole once, with two rules of this computer: one that
/// reads the text (it files invoices in Archive), one that doesn't (it flags Zoe's mail).
pub(super) fn imap() -> (Session, Id) {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let first = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 1, complete: true, ..Default::default() };
    apply_sync(&mut s, SyncResult { account: a, folders: vec![first], ..Default::default() }).unwrap();
    let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).unwrap();
    let invoices =
        json!({"name": "Invoices", "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [{"type": "moveTo", "value": archive}]});
    s.run("rules.add", &invoices).unwrap();
    let zoe = json!({"name": "Zoe", "conditions": [{"type": "fromContains", "value": "zoe"}], "actions": [{"type": "flag"}]});
    s.run("rules.add", &zoe).unwrap();
    (s, a)
}

/// HTML of some 32 KB in four looks (wide or narrow, light or dark), its own for `tag` and `uid`,
/// and these tests' own: the shown text of a body is remembered for the whole process
/// (`mailcraft_model::shown::remembered`), so a body another file's test makes too would be found
/// there already worked out, whichever test ran first.
fn html(tag: &str, uid: u32) -> String {
    let sheet = "<style>@media (max-width:600px){.c{color:#123}} @media (prefers-color-scheme: dark){.c{color:#eee}}</style>";
    let para = "<p class=c>Autumn offers on everything in store, this week only.</p>";
    format!("{sheet}<p>Your invoice {tag} {uid} (a rule's)</p>{}", para.repeat(32 * 1024 / para.len()))
}

/// What working out one of those bodies costs (a body of its own, read once here).
fn cost(tag: &str) -> u64 {
    cost_of(html(&format!("{tag}-probe"), 0))
}

fn cost_of(html: String) -> u64 {
    let m = Message { body: Body { text: String::new(), html: Some(html) }, ..Default::default() };
    let mut budget = mailcraft_model::shown::ShownBudget::of(u64::MAX);
    let _ = m.shown_within(&mut budget);
    u64::MAX - budget.work
}

pub(super) fn arriving(a: Id, tag: &str, uids: std::ops::RangeInclusive<u32>) -> SyncResult {
    let new = uids
        .clone()
        .map(|uid| Message {
            uid,
            from: Address::new("Zoe Park", "zoe@example.org"),
            subject: format!("Statement {uid}"),
            message_id: format!("{tag}-{uid}@example.org"),
            body: Body { text: String::new(), html: Some(html(tag, uid)) },
            ..Default::default()
        })
        .collect();
    let delta = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: *uids.end(), new, ..Default::default() };
    SyncResult { account: a, folders: vec![delta], ..Default::default() }
}

/// (Filed, waiting) of the messages that came.
pub(super) fn filed(s: &Session, a: Id) -> (usize, usize) {
    let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).unwrap();
    let came = || s.mailbox.messages.values().filter(|m| m.subject.starts_with("Statement "));
    (came().filter(|m| m.folder == archive).count(), came().filter(|m| m.rules_waiting.is_some()).count())
}

#[test]
fn rules_read_arriving_mail_within_a_budget_and_the_rest_waits_its_turn() {
    let (mut s, a) = imap();
    let each = cost("budget-r");
    // Given again at every answer here: the first body of each, whatever it costs, and one more
    // (the most one can cost: its HTML in every look there can be).
    let most = html("budget-r", 2).len() as u64 * mailcraft_html::MAX_MEDIA_ENVS as u64;
    (s.rule_work, s.rule_period) = (each + most, std::time::Duration::ZERO);
    let before = remembered::worked();
    apply_sync(&mut s, arriving(a, "budget-r", 2..=7)).unwrap();
    assert_eq!(remembered::worked() - before, 2, "bodies worked out");
    assert_eq!(filed(&s, a), (2, 4));
    // None of a waiting message's rules has run: the one that reads no text waits its turn too.
    let flagged = |s: &Session| s.mailbox.messages.values().filter(|m| m.subject.starts_with("Statement ") && m.flag == FlagStatus::Flagged).count();
    assert_eq!(flagged(&s), 2);
    // What waits is kept with the message in the file, and said to be waiting for time.
    let one = s.mailbox.messages.values().find(|m| m.rules_waiting.is_some()).unwrap();
    let written = serde_json::to_value(one.as_ref()).unwrap();
    assert_eq!(written["rulesWaiting"]["deferred"], true, "{}", written["rulesWaiting"]);
    // Each later answer, though it brings nothing, gives the rest their turn, until none waits.
    for _ in 0..2 {
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    }
    assert_eq!(filed(&s, a), (6, 0));
    assert_eq!(flagged(&s), 6);
    assert_eq!(remembered::worked() - before, 6, "each body worked out once");
}

/// The work is given once a period, however many answers come in it (the window takes in several
/// at a frame): within the period, the next answer reads nothing more.
#[test]
fn the_rules_read_once_a_period_however_many_answers_come() {
    let (mut s, a) = imap();
    // (The first body of the period, whatever it costs, and nothing more.)
    (s.rule_work, s.rule_period) = (1, std::time::Duration::from_secs(3600));
    let before = remembered::worked();
    apply_sync(&mut s, arriving(a, "budget-p", 2..=4)).unwrap();
    for _ in 0..3 {
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    }
    assert_eq!(remembered::worked() - before, 1);
    assert_eq!(filed(&s, a), (1, 2));
}

/// A rule that asks for attachments lays out the HTML of mail whose only file is a picture it may
/// show in place (#2806): within the same work, and the rest waits its turn.
#[test]
fn a_rule_about_attachments_keeps_to_the_budget_too() {
    let (mut s, a) = imap();
    let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).unwrap();
    s.mailbox.rules.clear();
    let files = json!({"name": "Files", "conditions": [{"type": "hasAttachment"}], "actions": [{"type": "moveTo", "value": archive}]});
    s.run("rules.add", &files).unwrap();
    // (The first body of the period, whatever it costs, and nothing more.)
    (s.rule_work, s.rule_period) = (1, std::time::Duration::from_secs(3600));
    let mut came = arriving(a, "budget-files", 2..=5);
    for m in &mut came.folders[0].new {
        let html = m.body.html.take().unwrap();
        m.body.html = Some(format!("{html}<p hidden><img src=\"cid:logo@a.example\"></p>"));
        let logo = mailcraft_model::Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec());
        m.attachments = vec![mailcraft_model::Attachment { content_id: "logo@a.example".into(), inline: true, ..logo }];
    }
    apply_sync(&mut s, came).unwrap();
    assert_eq!(filed(&s, a), (1, 3));
    for _ in 0..3 {
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    }
    assert_eq!(filed(&s, a), (1, 3), "the same period");
    // One more each period, until none waits.
    s.rule_period = std::time::Duration::ZERO;
    for n in 2..=4 {
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
        assert_eq!(filed(&s, a), (n, 4 - n));
    }
}

/// What the rules do to a message is the same whether its body was read as it came or at a later
/// turn: no rule runs before the body is read, so none changes what an earlier one reads.
#[test]
fn a_rule_that_waits_reads_the_message_as_it_came() {
    let outcome = |work: u64, tag: &str| {
        let (mut s, a) = imap();
        let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).unwrap();
        s.mailbox.rules.clear();
        let first = json!({"name": "Invoices", "conditions": [{"type": "bodyContains", "value": "invoice"}],
            "exceptions": [{"type": "category", "value": "Processed"}], "actions": [{"type": "moveTo", "value": archive}], "stop": true});
        s.run("rules.add", &first).unwrap();
        let then = json!({"name": "Mark", "conditions": [{"type": "fromContains", "value": "zoe"}], "actions": [{"type": "categorize", "value": "Processed"}]});
        s.run("rules.add", &then).unwrap();
        (s.rule_work, s.rule_period) = (work, std::time::Duration::ZERO);
        // (The first body of a period is read whatever it costs: the second is the one that waits.)
        apply_sync(&mut s, arriving(a, tag, 2..=3)).unwrap();
        let waited = s.mailbox.messages.values().any(|m| m.subject == "Statement 3" && m.rules_waiting.is_some());
        s.rule_work = mailcraft_model::RULE_WORK;
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
        let m = s.mailbox.messages.values().find(|m| m.subject == "Statement 3").unwrap();
        (waited, m.folder == archive, m.categories.clone(), m.rules_waiting.is_some())
    };
    assert_eq!(outcome(mailcraft_model::RULE_WORK, "budget-t"), (false, true, Vec::<String>::new(), false));
    assert_eq!(outcome(1, "budget-u"), (true, true, Vec::<String>::new(), false));
}

/// A rule that moves a message into another account, and one after it that reads the text: with
/// the body read late, both act, as they do with it read at once.
#[test]
fn a_rule_after_a_move_into_another_account_still_reads_the_text() {
    let outcome = |work: u64, tag: &str| {
        let (mut s, a) = imap();
        let servers = json!({"email": "blake@other.example", "incoming": {"host": "imap.other.example"}, "outgoing": {"host": "smtp.other.example"}});
        let b = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
        let delta = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 9, ..Default::default() };
        apply_sync(&mut s, SyncResult { account: b, folders: vec![delta], ..Default::default() }).unwrap();
        let theirs = s.mailbox.folder_of_kind(b, FolderKind::Inbox).unwrap();
        s.mailbox.rules.clear();
        let out = json!({"name": "Out", "account": a, "server": false, "conditions": [{"type": "fromContains", "value": "zoe"}], "actions": [{"type": "moveTo", "value": theirs}]});
        s.run("rules.add", &out).unwrap();
        let flag = json!({"name": "Urgent", "account": a, "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [{"type": "flag"}]});
        s.run("rules.add", &flag).unwrap();
        (s.rule_work, s.rule_period) = (work, std::time::Duration::ZERO);
        apply_sync(&mut s, arriving(a, tag, 2..=3)).unwrap();
        s.rule_work = mailcraft_model::RULE_WORK;
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
        let m = s.mailbox.messages.values().find(|m| m.subject == "Statement 3").unwrap();
        (m.folder == theirs, m.flag, m.rules_waiting.is_some())
    };
    let at_once = outcome(mailcraft_model::RULE_WORK, "budget-v");
    assert_eq!(at_once, (true, FlagStatus::Flagged, false));
    assert_eq!(outcome(1, "budget-w"), at_once);
}

/// The first body of a period is read whatever it costs: no message waits for ever.
#[test]
fn a_body_larger_than_the_budget_is_read_at_its_turn() {
    let (mut s, a) = imap();
    (s.rule_work, s.rule_period) = (1, std::time::Duration::ZERO);
    apply_sync(&mut s, arriving(a, "budget-s", 2..=3)).unwrap();
    assert_eq!(filed(&s, a), (1, 1));
    apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    assert_eq!(filed(&s, a), (2, 0));
}

/// A legacy list of waiting rules, from a version that didn't mark it `deferred` (written by this
/// one, opened by an older one and saved): its rules run at the next turn all the same.
#[test]
fn rules_waiting_without_the_mark_run_all_the_same() {
    let (mut s, a) = imap();
    (s.rule_work, s.rule_period) = (1, std::time::Duration::ZERO);
    apply_sync(&mut s, arriving(a, "budget-x", 2..=3)).unwrap();
    for m in s.mailbox.messages.values_mut() {
        if let Some(w) = std::sync::Arc::make_mut(m).rules_waiting.as_mut() {
            w.deferred = false;
        }
    }
    apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    assert_eq!(filed(&s, a), (2, 0));
}

/// A message whose folder the owner deletes while its rules wait (the folder, its id kept, goes
/// into Deleted Items) is the owner's filing: the rules let it alone, as for one they moved.
#[test]
fn rules_that_wait_let_alone_a_message_whose_folder_was_deleted() {
    let outcome = |delete: bool, tag: &str| {
        let (mut s, a) = imap();
        let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).unwrap();
        let projects = s.run("folder.new", &json!({"name": "Projects", "account": a, "parent": null})).unwrap()["id"].as_u64().unwrap();
        (s.rule_work, s.rule_period) = (1, std::time::Duration::ZERO);
        apply_sync(&mut s, arriving(a, tag, 2..=3)).unwrap();
        let id = s.mailbox.messages.values().find(|m| m.rules_waiting.is_some()).unwrap().id;
        // (As though it had come into Projects, and waited there.)
        let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap());
        m.folder = projects;
        m.rules_waiting.as_mut().unwrap().folder = projects;
        if delete {
            s.run("folder.delete", &json!({"id": projects})).unwrap();
        }
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
        let m = s.mailbox.message(id).unwrap();
        (m.folder == archive, m.rules_waiting.is_some())
    };
    assert_eq!(outcome(false, "budget-y"), (true, false));
    assert_eq!(outcome(true, "budget-z"), (false, false));
}

/// A body that may cost more than is left of a period waits for a later one, and the reading goes
/// on with cheaper mail: 20 costly messages don't hold up the ordinary one that came after them.
/// Then, with no server answer at all, the window's frames ([`Session::rules_tick`]) give the
/// rest their turn, a costly one a period.
#[test]
fn costly_mail_waits_and_cheaper_mail_after_it_is_read_and_the_rest_runs_without_answers() {
    let (mut s, a) = imap();
    let mut result = arriving(a, "budget-k", 2..=22);
    for m in result.folders[0].new.iter_mut().filter(|m| m.uid < 22) {
        m.body.html = m.body.html.take().map(|h| h.repeat(4));
    }
    let costly = cost_of(html("budget-k-probe", 0).repeat(4));
    let ordinary_most = html("budget-k", 22).len() as u64 * mailcraft_html::MAX_MEDIA_ENVS as u64;
    (s.rule_work, s.rule_period) = (costly + ordinary_most, std::time::Duration::from_secs(3600));
    let before = remembered::worked();
    apply_sync(&mut s, result).unwrap();
    assert_eq!(remembered::worked() - before, 2, "the first costly one, and the ordinary one");
    let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).unwrap();
    assert!(s.mailbox.messages.values().any(|m| m.subject == "Statement 22" && m.folder == archive));
    assert_eq!(filed(&s, a), (2, 19));
    assert!(s.rules_still_waiting);
    // Within the period, a frame reads nothing more.
    assert!(s.rules_tick().is_empty());
    assert_eq!(remembered::worked() - before, 2);
    // A period each: no answers come.
    s.rule_period = std::time::Duration::ZERO;
    for _ in 0..19 {
        s.rules_tick();
    }
    assert_eq!(filed(&s, a), (21, 0));
    assert_eq!(remembered::worked() - before, 21, "each body worked out once");
    assert!(!s.rules_still_waiting);
}

/// How long a turn here goes on past its read, in the tests of when a period begins (#2139). The
/// frame or answer that checks no period is free yet comes straight after the period is set, so
/// such a check fails falsely only if the test is held up this long between the two.
const SLOW: std::time::Duration = std::time::Duration::from_millis(500);

/// The next period counts from when the turn that read the first body of the last one ended, not
/// from when its work was given (#2139): that read costs whatever it costs, and a turn that takes
/// longer than a period still leaves the window a whole period of frames, and answers, before the
/// next is read.
#[test]
fn the_next_period_counts_from_when_the_turn_that_read_ended() {
    let (mut s, a) = imap();
    // (The first body of each period, whatever it costs, and nothing more.)
    (s.rule_work, s.rule_period) = (1, std::time::Duration::ZERO);
    let before = remembered::worked();
    apply_sync(&mut s, arriving(a, "budget-e", 2..=4)).unwrap();
    assert_eq!(filed(&s, a), (1, 2));
    // A turn that reads the next (before it takes in its answer) and then goes on for SLOW, as a
    // slow body or a large answer would make it. The stopwatch starts after its work was given.
    let mut reading = None;
    crate::cmd::with_rule_work(&mut s, |_| {
        reading = Some(mailcraft_time::Stopwatch::start());
        std::thread::sleep(SLOW);
        Ok(json!({}))
    })
    .unwrap();
    assert_eq!(filed(&s, a), (2, 1));
    // The period is as long as the stopwatch had run when it is set: by the next frame at least
    // that much has gone by since the work was given, and some SLOW less since the turn ended.
    s.rule_period = reading.unwrap().so_far();
    s.rules_tick();
    assert_eq!(filed(&s, a), (2, 1), "a frame read again with no period free since the turn that read ended");
    apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    assert_eq!(filed(&s, a), (2, 1), "an answer read again with no period free since the turn that read ended");
    assert_eq!(remembered::worked() - before, 2);
    // A period after it ended, the next frame reads the last one.
    std::thread::sleep(s.rule_period);
    s.rules_tick();
    assert_eq!(filed(&s, a), (3, 0));
    assert_eq!(remembered::worked() - before, 3, "each body worked out once");
}

/// A period whose first turn reads nothing (a frame with nothing waiting) begins again as the
/// later turn that reads its first body ends, not as that first turn did (#2139).
#[test]
fn a_period_begins_again_as_the_later_turn_that_reads_its_first_body_ends() {
    let (mut s, a) = imap();
    (s.rule_work, s.rule_period) = (1, std::time::Duration::ZERO);
    apply_sync(&mut s, arriving(a, "budget-h", 2..=2)).unwrap();
    assert_eq!(filed(&s, a), (1, 0));
    // A frame begins a period and finds nothing to read.
    s.rules_tick();
    let begun = mailcraft_time::Stopwatch::start();
    s.rule_period = std::time::Duration::from_secs(3600);
    // SLOW into it, an answer brings two: the first is read, whatever it costs; the other waits.
    std::thread::sleep(SLOW);
    apply_sync(&mut s, arriving(a, "budget-h", 3..=4)).unwrap();
    assert_eq!(filed(&s, a), (2, 1));
    // The period is as long as has gone by since the frame: some SLOW less since that turn ended.
    s.rule_period = begun.so_far();
    s.rules_tick();
    assert_eq!(filed(&s, a), (2, 1), "a frame read again with no period free since the turn that read ended");
    apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    assert_eq!(filed(&s, a), (2, 1), "an answer read again with no period free since the turn that read ended");
}

/// Answers that read nothing don't put the next period off, however often they come: a period
/// begins again only as the turn that read its first body ends (#2139).
#[test]
fn answers_that_read_nothing_dont_put_off_the_next_period() {
    let (mut s, a) = imap();
    (s.rule_work, s.rule_period) = (1, std::time::Duration::ZERO);
    apply_sync(&mut s, arriving(a, "budget-g", 2..=3)).unwrap();
    assert_eq!(filed(&s, a), (1, 1));
    // Four answers a period, with nothing to read until it is over: the last comes a whole period
    // after the read ended, and reads the one that waits.
    s.rule_period = std::time::Duration::from_millis(100);
    for _ in 0..4 {
        std::thread::sleep(s.rule_period / 4);
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    }
    assert_eq!(filed(&s, a), (2, 0));
}

/// Nor does a later turn that reads only within what is left of a period already under way: the
/// period still counts from when the turn that read its first body ended (#2139).
#[test]
fn a_read_within_what_is_left_doesnt_put_off_the_next_period() {
    let (mut s, a) = imap();
    let each = cost("budget-i");
    let most = html("budget-i", 2).len() as u64 * mailcraft_html::MAX_MEDIA_ENVS as u64;
    // (The first body of each period, whatever it costs, and one more.)
    (s.rule_work, s.rule_period) = (each + most, std::time::Duration::ZERO);
    apply_sync(&mut s, arriving(a, "budget-i", 2..=2)).unwrap();
    assert_eq!(filed(&s, a), (1, 0));
    let begun = mailcraft_time::Stopwatch::start();
    s.rule_period = std::time::Duration::from_secs(3600);
    // SLOW into the period, an answer brings two: the first is read within what is left of it,
    // the other waits.
    std::thread::sleep(SLOW);
    apply_sync(&mut s, arriving(a, "budget-i", 3..=4)).unwrap();
    assert_eq!(filed(&s, a), (2, 1));
    // The period is as long as has gone by since the first turn ended: the next frame reads.
    s.rule_period = begun.so_far();
    s.rules_tick();
    assert_eq!(filed(&s, a), (3, 0), "the period began again at a read within what was left of it");
}

/// Rough timings (`cargo test -p mailcraft-engine --release rules_budget_cost -- --ignored --nocapture`):
/// 100 hostile messages (1 MB of HTML in 14 looks) come in four answers at one frame to a rule that
/// reads the text; with `UNBOUNDED=1`, as rules with no bound would read them.
#[test]
#[ignore = "a timing note, not a check"]
fn rules_budget_cost() {
    use std::time::Instant;
    let (mut s, a) = imap();
    let mut sheet = String::from("<style>");
    for w in 0..6 {
        sheet.push_str(&format!("@media (max-width:{}px){{.c{w}{{color:#123}}}}", 320 + w * 160));
    }
    sheet.push_str("@media (prefers-color-scheme: dark){.c1{color:#eee}}</style>");
    // Four answers of 25 each at one frame, as the window takes them in.
    let mut answers: Vec<SyncResult> = (0..4u32)
        .map(|n| {
            let mut result = arriving(a, &format!("cost{n}"), (2 + n * 25)..=(26 + n * 25));
            for (i, m) in result.folders[0].new.iter_mut().enumerate() {
                m.body.html = Some(format!("{sheet}<p>{n} {i}</p>{}", "<p class=c1>Autumn offers on everything this week only.</p>".repeat(19_500)));
            }
            result
        })
        .collect();
    if std::env::var_os("UNBOUNDED").is_some() {
        s.rule_work = u64::MAX;
    }
    let t = Instant::now();
    for result in answers.drain(..) {
        apply_sync(&mut s, result).unwrap();
    }
    println!("frame of 4 answers: {:?}, {:?} filed/waiting", t.elapsed(), filed(&s, a));
    let t = Instant::now();
    for _ in 0..4 {
        apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    }
    println!("next frame, same period: {:?}, {:?}", t.elapsed(), filed(&s, a));
    std::thread::sleep(mailcraft_model::RULE_PERIOD);
    let t = Instant::now();
    apply_sync(&mut s, SyncResult { account: a, ..Default::default() }).unwrap();
    println!("next period: {:?}, {:?}", t.elapsed(), filed(&s, a));
}

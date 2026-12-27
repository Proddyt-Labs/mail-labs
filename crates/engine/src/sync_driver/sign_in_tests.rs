// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A server's no to a password that it doesn't call wrong (#2804): how long what starts by itself
//! waits, what ends the wait, and that it is kept with the mailbox.

use mailcraft_model::sync::{GraphFetchResult, SignInNo, SyncResult};
use mailcraft_model::{Address, FolderKind, Id, Message};
use serde_json::json;

use crate::Session;
use crate::cmd::account::{SyncTotals, apply_sync_part};
use crate::sync_driver::SignInFor::{self, Background, Calendars, Opened, Owner, Round, Send, Watch};

const NOW: i64 = 1_791_993_600;
const MINUTE: i64 = 60;

fn no(ask: bool) -> SignInNo {
    SignInNo { said: "Couldn't check for new mail: sign-in failed: LOGIN failed.".into(), ask }
}

fn rig() -> (Session, Id) {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), NOW, 0);
    let added = s.run(
        "account.add",
        &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example", "port": 993}, "outgoing": {"host": "smtp.mail.example", "port": 465}}),
    );
    let id = added.unwrap()["id"].as_u64().unwrap();
    (s, id)
}

fn at(s: &mut Session, now: i64) {
    s.clock.now = Some(now);
}

#[test]
fn each_wait_is_twice_the_last_up_to_four_hours_and_a_busy_server_s_half_an_hour() {
    for (ask, outgoing, waits) in [
        (true, false, [5, 10, 20, 40, 80, 160, 240, 240]),
        (false, false, [1, 5, 10, 20, 30, 30, 30, 30]),
        (true, true, [5, 10, 20, 30, 30, 30, 30, 30]),
    ] {
        let (mut s, a) = rig();
        let mut now = NOW;
        for wait in waits {
            at(&mut s, now);
            s.note_sign_in_no(a, outgoing, &no(ask));
            assert!(s.sign_in_waits(a, outgoing) && !s.sign_in_waits(a, !outgoing));
            at(&mut s, now + wait * MINUTE - 1);
            assert!(s.sign_in_waits(a, outgoing), "{wait}");
            now += wait * MINUTE;
            at(&mut s, now);
            assert!(!s.sign_in_waits(a, outgoing), "{wait}");
            assert!(s.sign_in_trouble(a, outgoing).is_some(), "over, but not in");
        }
    }
}

/// The background worker's process ends after each run: what it learnt is in the mailbox.
#[test]
fn the_wait_is_kept_with_the_mailbox_and_a_jump_of_the_clock_holds_nobody_up() {
    let (mut s, a) = rig();
    let rev = s.rev();
    for _ in 0..4 {
        s.note_sign_in_no(a, false, &no(true));
    }
    assert!(s.rev() != rev, "there is something to save");
    let kept = serde_json::to_string(&s.mailbox).unwrap();
    let mut later = Session::at(serde_json::from_str(&kept).unwrap(), NOW + 39 * MINUTE, 0);
    assert!(later.sign_in_waits(a, false));
    // The clock is set back, by a day or by a year: an account is never held up by it.
    for back in [1, 86_400, 366 * 86_400] {
        at(&mut later, NOW - back);
        assert!(!later.sign_in_waits(a, false), "{back}");
    }
    // It was ahead when the server said no, and was put right since.
    at(&mut later, NOW + 10 * 366 * 86_400);
    later.note_sign_in_no(a, false, &no(true));
    at(&mut later, NOW);
    assert!(!later.sign_in_waits(a, false));
    // And what a file says is bounded.
    let w = &mut later.mailbox.account_mut(a).unwrap().sign_in_waits[0];
    (w.since, w.until, w.tries) = (i64::MIN, i64::MAX, u32::MAX);
    assert!(!later.sign_in_waits(a, false));
    later.note_sign_in_no(a, false, &no(true));
    at(&mut later, NOW + 240 * MINUTE);
    assert!(!later.sign_in_waits(a, false));
}

#[test]
fn what_ends_a_wait_and_what_only_lets_one_try_go() {
    let (mut s, a) = rig();
    let both = |s: &mut Session| {
        s.note_sign_in_no(a, false, &no(true));
        s.note_sign_in_no(a, true, &no(true));
    };
    both(&mut s);
    both(&mut s);
    // The owner asks: one try each, and the next wait goes on from there.
    s.run_request(a, Owner).unwrap();
    assert!(!s.sign_in_waits(a, false) && !s.sign_in_waits(a, true) && s.sign_in_trouble(a, false).is_some());
    s.note_sign_in_no(a, false, &no(true));
    at(&mut s, NOW + 19 * MINUTE);
    assert!(s.sign_in_waits(a, false));
    // Another password: the outgoing server is shown the same one, unless it has its own.
    s.password_typed(a, false);
    assert!(s.sign_in_trouble(a, false).is_none() && s.sign_in_trouble(a, true).is_none());
    both(&mut s);
    s.run("account.edit", &json!({"id": a, "outgoingOwnSignIn": true, "outgoingUsername": "relay"})).unwrap();
    s.note_sign_in_no(a, true, &no(true));
    s.password_typed(a, false);
    assert!(s.sign_in_trouble(a, false).is_none() && s.sign_in_trouble(a, true).is_some());
    s.password_typed(a, true);
    assert!(s.sign_in_trouble(a, true).is_none());
    // Another server, or another name on it.
    for edit in [json!({"id": a, "username": "ada"}), json!({"id": a, "incoming": {"host": "imap2.mail.example", "port": 993}})] {
        s.note_sign_in_no(a, false, &no(true));
        s.run("account.edit", &edit).unwrap();
        assert!(s.sign_in_trouble(a, false).is_none() && !s.sign_in_waits(a, false), "{edit}");
    }
    // An undo of something else brings none back, and ends none.
    s.note_sign_in_no(a, false, &no(true));
    s.run("folder.new", &json!({"name": "Plans"})).unwrap();
    s.end_sign_in_wait(a, false);
    s.undo();
    assert!(s.sign_in_trouble(a, false).is_none());
    s.redo();
    s.note_sign_in_no(a, false, &no(true));
    s.undo();
    assert!(s.sign_in_waits(a, false));
}

/// What a run's answer says of its sign-ins, whatever else went wrong in it.
#[test]
fn a_run_that_was_let_in_ends_the_wait_even_when_a_folder_failed() {
    let (mut s, a) = rig();
    let apply = |s: &mut Session, r: SyncResult| {
        apply_sync_part(s, &mut SyncTotals::default(), SyncResult { account: a, ..r }).unwrap();
    };
    let said = no(true).said;
    let refused = SyncResult { errors: vec![said.clone()], auth_refused: Some(false), sign_in_unclear: Some(no(true)), ..Default::default() };
    for _ in 0..3 {
        apply(&mut s, refused.clone());
    }
    assert_eq!(s.sign_in_trouble(a, false).map(|w| (w.tries, w.said.clone())), Some((3, said)));
    // Trouble with the network says nothing of it.
    apply(&mut s, SyncResult { errors: vec!["no network".into()], ..Default::default() });
    assert!(s.sign_in_waits(a, false));
    apply(&mut s, SyncResult { errors: vec!["Couldn't open \"Archive\"".into()], signed_in: true, partial: true, ..Default::default() });
    assert!(s.sign_in_trouble(a, false).is_none());
    apply(&mut s, refused);
    assert_eq!(s.sign_in_trouble(a, false).unwrap().tries, 1, "counted from the start");
    // A no for good: the password is asked for anyway.
    apply(&mut s, SyncResult { errors: vec!["wrong".into()], auth_refused: Some(true), ..Default::default() });
    assert!(s.sign_in_trouble(a, false).is_none());
}

#[test]
fn the_owner_is_asked_when_the_password_may_be_the_reason() {
    let (mut s, a) = rig();
    s.note_sign_in_no(a, false, &no(false));
    assert!(s.password_question(a).is_none(), "the server named another reason");
    s.note_sign_in_no(a, false, &no(true));
    assert!(s.password_question(a).is_some_and(|(outgoing, _)| !outgoing));
    s.end_sign_in_wait(a, false);
    // The outgoing server's: while something waits for it.
    s.note_sign_in_no(a, true, &no(true));
    assert!(s.password_question(a).is_none() && s.outbox_held_by_sign_in(a).is_none());
    let folder = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.add_message(Message { account: a, folder, to: vec![Address::new("", "bob@example.org")], ..Default::default() }).unwrap();
    assert!(s.password_question(a).is_some_and(|(outgoing, _)| outgoing) && s.outbox_held_by_sign_in(a).is_some());
    // The incoming server took the same password: typing it again changes nothing, and why the mail
    // waits is still there to say.
    let run = SyncResult { account: a, signed_in: true, smtp_sign_in_unclear: Some(no(true)), errors: vec![no(true).said], ..Default::default() };
    apply_sync_part(&mut s, &mut SyncTotals::default(), run).unwrap();
    assert!(s.password_question(a).is_none() && s.outbox_held_by_sign_in(a).is_some());
}

/// Mail for `a`, put in its Outbox at `date`.
fn queue(s: &mut Session, a: Id, date: i64) {
    let folder = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.add_message(Message { account: a, folder, date, to: vec![Address::new("", "bob@example.org")], ..Default::default() }).unwrap();
}

fn may(s: &Session, a: Id) -> Vec<SignInFor> {
    [Owner, Round, Send, Background, Watch, Opened, Calendars].into_iter().filter(|by| s.may_sign_in(a, *by)).collect()
}

/// The one place every host asks before it takes a password out to sign in with.
#[test]
fn who_may_show_a_server_the_password_after_a_no() {
    let (mut s, a) = rig();
    let all = [Owner, Round, Send, Background, Watch, Opened, Calendars];
    assert_eq!(may(&s, a), all);
    s.note_sign_in_no(a, false, &no(false));
    assert_eq!(may(&s, a), [Owner, Send, Calendars], "busy: the calendars' server may well take it");
    at(&mut s, NOW + MINUTE);
    assert_eq!(may(&s, a), [Owner, Round, Send, Opened, Calendars], "the wait is over: a round tries, or what is opened");
    s.note_sign_in_no(a, false, &no(true));
    assert_eq!(may(&s, a), [Owner, Send]);
    s.end_sign_in_wait(a, false);
    s.note_sign_in_no(a, true, &no(false));
    assert_eq!(may(&s, a), [Owner, Round, Background, Watch, Opened, Calendars]);
    // Another password: the run alone shows it, until the server says something of it.
    s.end_sign_in_wait(a, true);
    let answers = [
        (SyncResult { account: a, partial: true, ..Default::default() }, vec![Owner, Round, Send]),
        (SyncResult { account: a, ..Default::default() }, vec![Owner, Round, Send, Calendars]),
        (SyncResult { account: a, sign_in_unclear: Some(no(false)), ..Default::default() }, vec![Owner, Send, Calendars]),
        (SyncResult { account: a, partial: true, signed_in: true, ..Default::default() }, all.to_vec()),
    ];
    for (answer, then) in answers {
        s.password_typed(a, false);
        s.run_request(a, Owner).unwrap();
        assert_eq!(may(&s, a), [Owner, Round, Send]);
        apply_sync_part(&mut s, &mut SyncTotals::default(), answer).unwrap();
        assert_eq!(may(&s, a), then);
    }
    // The outgoing server's own is another matter, and so is an account without a password.
    s.run("account.edit", &json!({"id": a, "outgoingOwnSignIn": true, "outgoingUsername": "relay"})).unwrap();
    s.password_typed(a, true);
    assert_eq!(may(&s, a), all);
    s.password_typed(a, false);
    s.mailbox.account_mut(a).unwrap().oauth = Some(Default::default());
    assert_eq!(may(&s, a), all);
}

/// A slip gives way to the password from before it: its waits come back, of the servers it is shown to
/// alone, and what is still heard of the slip is about nothing.
#[test]
fn the_password_from_before_comes_back_with_its_own_waits() {
    let (mut s, a) = rig();
    s.run("account.edit", &json!({"id": a, "outgoingOwnSignIn": true, "outgoingUsername": "relay"})).unwrap();
    s.note_sign_in_no(a, false, &no(true));
    s.note_sign_in_no(a, true, &no(true));
    let waits = s.password_typed(a, true);
    s.end_sign_in_wait(a, false);
    s.run_request(a, Owner).unwrap();
    s.password_restored(a, true, waits);
    assert!(s.sign_in_waits(a, true) && !s.sign_in_waits(a, false));
    let answer = SyncResult { account: a, smtp_auth_refused: Some(true), signed_in: true, ..Default::default() };
    apply_sync_part(&mut s, &mut SyncTotals::default(), answer).unwrap();
    assert!(s.sign_in_waits(a, true));
}

/// A run that starts by itself: what of it may go, and what its request leaves out.
#[test]
fn mail_goes_while_only_the_incoming_server_says_no_and_comes_while_only_the_outgoing_one_does() {
    let (mut s, a) = rig();
    s.note_sign_in_no(a, false, &no(true));
    assert_eq!(s.quiet_run(a), None);
    assert!(s.begin_auto_round(vec![a], 1.0).is_empty());
    queue(&mut s, a, NOW - 60);
    assert_eq!(s.quiet_run(a), Some(Send));
    assert_eq!(s.begin_auto_round(vec![a], 1.0), [a]);
    let request = s.run_request(a, Send).unwrap();
    assert!(request.send_only && request.outbox.len() == 1);
    s.note_sign_in_no(a, true, &no(true));
    assert_eq!(s.quiet_run(a), None);
    s.end_sign_in_wait(a, false);
    let request = s.run_request(a, Round).unwrap();
    assert!(!request.send_only && request.outbox.is_empty());
    // The owner's own Send/Receive: everything, however long the waits still are.
    s.note_sign_in_no(a, false, &no(true));
    let request = s.run_request(a, Owner).unwrap();
    assert!(!request.send_only && request.outbox.len() == 1);
}

/// Pressing Send is the owner's request: one try, whatever the outgoing server said before.
#[test]
fn a_message_sent_since_the_no_goes_at_once_and_only_once() {
    let (mut s, a) = rig();
    queue(&mut s, a, NOW - 60);
    s.note_sign_in_no(a, true, &no(true));
    at(&mut s, NOW + 30);
    assert!(s.sign_in_waits(a, true));
    queue(&mut s, a, NOW + 30);
    assert!(!s.sign_in_waits(a, true));
    assert_eq!(s.run_request(a, Round).unwrap().outbox.len(), 2);
    s.note_sign_in_no(a, true, &no(true));
    assert!(s.sign_in_waits(a, true));
    // One with a date still to come (another computer's clock) lets nothing go.
    queue(&mut s, a, NOW + 3600);
    assert!(s.sign_in_waits(a, true));
}

/// The clock has no more than seconds: one sent in the very second of the no goes at once as well,
/// and what the server said no to already doesn't go by itself.
#[test]
fn a_message_sent_in_the_second_of_the_no_goes_at_once_too() {
    let (mut s, a) = rig();
    queue(&mut s, a, NOW);
    for outgoing in [false, true] {
        s.note_sign_in_no(a, outgoing, &no(true));
    }
    assert!(s.sign_in_waits(a, true), "what was refused alone");
    s.run("mail.new", &json!({"account": a, "to": "bob@example.org", "subject": "Now", "body": "Hello"})).unwrap();
    s.run("compose.send", &json!({"confirmed": true})).unwrap();
    for now in [NOW, NOW + 1] {
        at(&mut s, now);
        assert!(!s.sign_in_waits(a, true) && s.sign_in_waits(a, false), "{now}");
    }
    s.note_sign_in_no(a, true, &no(true));
    assert!(s.sign_in_waits(a, true));
    assert_eq!(s.sign_in_trouble(a, true).unwrap().tries, 2, "the count goes on");
}

/// The incoming server's yes is the only thing a run says: that the outgoing one's no isn't about the
/// password is something to save.
#[test]
fn a_question_that_is_answered_is_saved() {
    let (mut s, a) = rig();
    s.note_sign_in_no(a, true, &no(true));
    let yes = || SyncResult { account: a, signed_in: true, partial: true, ..Default::default() };
    let rev = s.rev();
    apply_sync_part(&mut s, &mut SyncTotals::default(), yes()).unwrap();
    assert!(s.sign_in_trouble(a, true).is_some_and(|w| !w.ask) && s.rev() != rev);
    let rev = s.rev();
    apply_sync_part(&mut s, &mut SyncTotals::default(), yes()).unwrap();
    assert_eq!(s.rev(), rev, "nothing changed");
}

/// What an answer says is about the server and the password it was asked with.
#[test]
fn a_no_to_the_old_password_or_the_old_server_is_not_about_the_new_one() {
    let answer = |a, out: bool| SyncResult {
        account: a,
        sign_in_unclear: (!out).then(|| no(true)),
        smtp_sign_in_unclear: out.then(|| no(true)),
        errors: vec![no(true).said],
        ..Default::default()
    };
    let apply = |s: &mut Session, r: SyncResult| apply_sync_part(s, &mut SyncTotals::default(), r).unwrap();
    for out in [false, true] {
        let (mut s, a) = rig();
        s.run_request(a, Owner).unwrap();
        s.password_typed(a, false);
        apply(&mut s, answer(a, out));
        assert!(s.sign_in_trouble(a, out).is_none(), "typed, {out}");
        s.run_request(a, Owner).unwrap();
        let server = if out { "outgoing" } else { "incoming" };
        s.run("account.edit", &json!({"id": a, server: {"host": "new.mail.example", "port": 993}})).unwrap();
        apply(&mut s, answer(a, out));
        assert!(s.sign_in_trouble(a, out).is_none(), "moved, {out}");
        s.run_request(a, Owner).unwrap();
        apply(&mut s, answer(a, out));
        assert!(s.sign_in_trouble(a, out).is_some(), "{out}");
        // Nor does the old password's yes end what the new one was told.
        s.run_request(a, Owner).unwrap();
        s.password_typed(a, false);
        s.note_sign_in_no(a, out, &no(true));
        apply(&mut s, SyncResult { account: a, signed_in: true, smtp_signed_in: Some(true), ..Default::default() });
        assert!(s.sign_in_trouble(a, out).is_some_and(|w| w.ask), "yes, {out}");
    }
    // A download's alike.
    let (mut s, a) = rig();
    let refused = GraphFetchResult { account: a, sign_in_unclear: Some(no(true)), ..Default::default() };
    s.sign_in_begins(a, Background);
    s.password_typed(a, false);
    s.note_download(a, Background, &refused);
    assert!(s.sign_in_trouble(a, false).is_none());
    s.sign_in_begins(a, Background);
    s.note_download(a, Background, &refused);
    assert!(s.sign_in_trouble(a, false).is_some());
    // One that brought something was let in; one that brought nothing says nothing.
    s.note_download(a, Background, &GraphFetchResult { account: a, ..Default::default() });
    assert!(s.sign_in_trouble(a, false).is_some());
    s.note_download(a, Background, &GraphFetchResult { account: a, fetched: vec![Default::default()], ..Default::default() });
    assert!(s.sign_in_trouble(a, false).is_none());
}

/// A no to the watch says nothing of rounds, and is never a way to show a wrong password again and again.
#[test]
fn a_watch_turned_away_waits_by_itself() {
    let (mut s, a) = rig();
    let mut now = NOW;
    for wait in [5, 10, 20, 40, 80, 160, 240, 240] {
        at(&mut s, now);
        s.note_watch_no(a, false);
        assert_eq!(may(&s, a), [Owner, Round, Send, Background, Opened, Calendars]);
        now += wait * MINUTE;
        at(&mut s, now - 1);
        assert!(!s.may_sign_in(a, Watch), "{wait}");
        at(&mut s, now);
        assert!(s.may_sign_in(a, Watch), "{wait}");
    }
    // One long after is the first again.
    now += 240 * MINUTE;
    at(&mut s, now);
    s.note_watch_no(a, false);
    now += 5 * MINUTE;
    at(&mut s, now);
    assert!(s.may_sign_in(a, Watch));
    // The password may be the reason: not before a run was let in, however long that takes.
    s.note_watch_no(a, true);
    at(&mut s, now + 90 * 86_400);
    assert!(!s.may_sign_in(a, Watch) && s.may_sign_in(a, Round));
    s.end_sign_in_wait(a, false);
    assert!(s.may_sign_in(a, Watch));
    // Let in or not, its own wait goes on.
    s.note_watch_no(a, true);
    s.end_sign_in_wait(a, false);
    assert!(!s.may_sign_in(a, Watch));
    // The clock is set back; another password.
    at(&mut s, now);
    assert!(s.may_sign_in(a, Watch));
    s.note_watch_no(a, true);
    s.password_typed(a, false);
    s.end_sign_in_wait(a, false);
    assert!(s.may_sign_in(a, Watch));
}

/// The words of a file's own are shown to the owner: few, and none that show nothing or turn the text.
#[test]
fn what_a_file_says_a_server_said_is_cleaned() {
    let (mut s, a) = rig();
    s.note_sign_in_no(a, false, &SignInNo { said: format!("a\u{202e}b\u{7}\nc{}", "x".repeat(5000)), ask: true });
    let noted = s.sign_in_trouble(a, false).unwrap().said.clone();
    assert!(noted.chars().count() <= 400 && !noted.contains(['\u{202e}', '\u{7}', '\n']), "{noted}");
    let mut file = serde_json::to_value(&s.mailbox).unwrap();
    let account = file["accounts"].as_array_mut().unwrap().iter_mut().find(|x| x["id"] == json!(a)).unwrap();
    let mut wait = account["signInWaits"][0].clone();
    wait["said"] = json!(format!("a\u{202e}b\u{7}\nc{}", "x".repeat(5000)));
    account["signInWaits"] = json!([wait, wait, wait, "?", wait]);
    let read: mailcraft_model::Mailbox = serde_json::from_value(file).unwrap();
    let waits = &read.account(a).unwrap().sign_in_waits;
    assert_eq!((waits.len(), &waits[0].said), (2, &noted));
}

/// Third review: the account signs in on its provider's page now: no password is shown to anybody.
#[test]
fn r3_an_account_that_no_longer_has_a_password_waits_for_nothing() {
    let (mut s, a) = rig();
    for _ in 0..7 {
        s.note_sign_in_no(a, false, &no(true));
    }
    s.run("account.edit", &json!({"id": a, "auth": "oauth2", "provider": "google"})).unwrap();
    assert!(s.mailbox.account(a).unwrap().oauth.is_some());
    assert!(!s.sign_in_waits(a, false), "rounds with the token wait for the password's sake");
}

/// Third review: an undo of a change to a folder leaves what the server has of it as it is known now.
#[test]
fn r3_an_undo_of_a_folder_s_change_keeps_what_is_known_of_the_server() {
    use mailcraft_model::sync::FolderDelta;
    let (mut s, a) = rig();
    let run = |s: &mut Session, not_here: (u32, u32), uid: u32| {
        let new = vec![Message { uid, message_id: format!("<{uid}@x>"), ..Default::default() }];
        let folder = FolderDelta {
            remote: "Lists".into(),
            kind: FolderKind::Custom,
            uid_validity: 7,
            uid_seen: uid,
            uid_from: 1,
            uid_gaps: Some(vec![(2, 9)]),
            complete: true,
            not_here: Some(not_here),
            new,
            ..Default::default()
        };
        crate::cmd::account::apply_sync(s, SyncResult { account: a, folders: vec![folder], ..Default::default() }).unwrap();
    };
    run(&mut s, (0, 0), 10);
    let id = s.mailbox.folders.iter().find(|f| f.remote == "Lists").unwrap().id;
    s.run("folder.rename", &json!({"id": id, "name": "Rosters"})).unwrap();
    let remote = s.mailbox.folder(id).unwrap().remote.clone();
    let new = vec![Message { uid: 11, message_id: "<11@x>".into(), ..Default::default() }];
    let folder = FolderDelta {
        remote,
        kind: FolderKind::Custom,
        uid_validity: 7,
        uid_seen: 11,
        uid_from: 1,
        uid_gaps: Some(vec![(2, 9)]),
        complete: true,
        not_here: Some((8, 8)),
        new,
        ..Default::default()
    };
    crate::cmd::account::apply_sync(&mut s, SyncResult { account: a, folders: vec![folder], ..Default::default() }).unwrap();
    assert_eq!((s.mailbox.folder(id).unwrap().not_here, s.mailbox.folder(id).unwrap().older_there), (8, 8));
    assert!(s.undo());
    let f = s.mailbox.folder(id).unwrap();
    assert_eq!((f.not_here, f.older_there, f.uid_gaps.clone()), (8, 8, vec![(2, 9)]), "{}", f.name);
}

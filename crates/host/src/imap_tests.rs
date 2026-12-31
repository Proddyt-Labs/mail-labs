// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Send/Receive of a host with no window for accounts over IMAP and SMTP (#2804), against the
//! fake servers of `mailcraft-net` on this machine. Nothing here leaves it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::SyncTotals;
use mailcraft_engine::sync_driver::{ClientIds, SignInFor};
use mailcraft_model::sync::{SignInNo, SyncResult, Tokens};
use mailcraft_model::{AccountKind, FolderKind, Id, Mailbox, OAuth, Security, Server};
use mailcraft_net::fake::{Fake, FakeImap, FakeMailbox, FakeMessage, FakeSmtp, ImapWorld, SmtpWorld};
use serde_json::json;

use crate::imap::{Credential, ImapJob, Verdict, run_renewing, sign_in_refused};
use crate::secrets::{SecretError, SecretStore, mail_password_key};
use crate::sync::{Adopted, Context, Left, PasswordKept, SendReceive, Step, Taken};
use crate::{Host, Platform, init};

const PASSWORD: &str = "correct horse battery";

struct Quiet;
impl Platform for Quiet {}

#[derive(Default)]
struct Store {
    kept: Mutex<HashMap<String, String>>,
    /// Refuse to keep anything.
    full: AtomicBool,
    /// Refuse to let go of anything.
    sticky: AtomicBool,
    /// Refuse to keep an outgoing server's own password.
    no_outgoing: AtomicBool,
}
impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.kept.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        if self.full.load(Ordering::Relaxed) || (self.no_outgoing.load(Ordering::Relaxed) && key.starts_with("smtp:")) {
            return Err(SecretError::Refused);
        }
        self.kept.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        if !self.sticky.load(Ordering::Relaxed) {
            self.kept.lock().unwrap().remove(key);
        }
    }
}

fn eml(subject: &str) -> String {
    format!(
        "From: Bob <bob@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: {subject}\r\nDate: Tue, 01 Jul 2003 10:52:37 +0200\r\n\
         Message-ID: <{}@example.org>\r\n\r\nThe body of {subject}.\r\n",
        subject.to_lowercase()
    )
}

fn servers() -> (FakeImap, FakeSmtp) {
    let imap = Fake::imap(ImapWorld {
        user: "ada@example.org".into(),
        password: PASSWORD.into(),
        uidplus: true,
        can_move: true,
        mailboxes: vec![
            FakeMailbox::new("INBOX", "", 11, vec![FakeMessage::new(1, "\\Seen", eml("One")), FakeMessage::new(2, "", eml("Two"))]),
            FakeMailbox::new("Sent", "\\Sent", 21, Vec::new()),
            FakeMailbox::new("Trash", "\\Trash", 31, Vec::new()),
        ],
        ..Default::default()
    });
    let smtp = Fake::smtp(SmtpWorld { user: "ada@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
    (imap, smtp)
}

/// A mailbox with one IMAP account on the fake servers.
fn session(imap: &FakeImap, smtp: &FakeSmtp) -> (Session, Id) {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let server = |port| Some(Server { host: "127.0.0.1".into(), port, security: Security::None });
    let a = &mut mb.accounts[0];
    a.kind = AccountKind::Imap;
    (a.incoming, a.outgoing) = (server(imap.port), server(smtp.port));
    a.username = "ada@example.org".into();
    let id = a.id;
    (Session::new(mb), id)
}

fn host() -> Host {
    init(Arc::new(Quiet)).unwrap()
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

fn until_over(sr: &mut SendReceive, s: &mut Session, c: &Context) -> Taken {
    for _ in 0..5_000 {
        match sr.take_result(s, c) {
            Taken::Piece | Taken::Pending => std::thread::sleep(Duration::from_millis(2)),
            other => return other,
        }
    }
    panic!("the run never ended");
}

/// A Send/Receive the owner asked for, to its end.
fn round(sr: &mut SendReceive, s: &mut Session, c: &Context, id: Id) -> Taken {
    assert!(sr.start_round(s, c, &[id], false));
    let step = sr.what_to_run(&host(), s, c);
    assert!(matches!(step, Step::Started { account } if account == id), "{step:?}");
    until_over(sr, s, c)
}

fn subjects(s: &Session, kind: FolderKind) -> Vec<String> {
    let mut all: Vec<String> =
        s.mailbox.messages.values().filter(|m| s.mailbox.folder(m.folder).is_some_and(|f| f.kind == kind)).map(|m| m.subject.clone()).collect();
    all.sort();
    all
}

fn write(s: &mut Session, id: Id, subject: &str) -> Id {
    s.run("mail.new", &json!({"account": id, "to": "bob@example.org", "subject": subject, "body": "Hello"})).unwrap();
    s.run("compose.send", &json!({"confirmed": true})).unwrap()["id"].as_u64().unwrap()
}

fn done(taken: Taken) {
    match taken {
        Taken::Done { errors, .. } => assert!(errors.is_empty(), "{errors:?}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_round_sends_the_outbox_tells_the_server_what_changed_and_brings_the_mail() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new().own_kinds_only();
    assert_eq!(sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None), PasswordKept::Kept);
    done(round(&mut sr, &mut s, &c, id));
    assert_eq!(subjects(&s, FolderKind::Inbox), ["One", "Two"]);

    // Read here, deleted here, and a message written: the next round tells the servers.
    let of = |s: &Session, subject: &str| s.mailbox.messages.values().find(|m| m.subject == subject).unwrap().id;
    let (one, two) = (of(&s, "One"), of(&s, "Two"));
    s.run("mail.markRead", &json!({"id": two})).unwrap();
    s.run("mail.delete", &json!({"id": one})).unwrap();
    write(&mut s, id, "Outward");
    done(round(&mut sr, &mut s, &c, id));
    assert_eq!(smtp.world().delivered.len(), 1);
    assert!(imap.world().mailbox("INBOX").messages.iter().all(|m| m.uid == 2 && m.has("\\Seen")));
    assert_eq!(imap.world().mailbox("Trash").messages.len(), 1);
    assert_eq!(subjects(&s, FolderKind::Outbox), Vec::<String>::new());
    assert_eq!(subjects(&s, FolderKind::Sent), ["Outward"]);

    // And nothing goes or comes twice.
    done(round(&mut sr, &mut s, &c, id));
    assert_eq!((smtp.world().delivered.len(), imap.world().mailbox("Sent").messages.len()), (1, 1));
    assert_eq!((subjects(&s, FolderKind::Inbox), subjects(&s, FolderKind::Sent)), (vec!["Two".to_string()], vec!["Outward".to_string()]));
}

#[test]
fn the_password_is_in_the_store_and_nowhere_else() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    let key = mail_password_key("password", s.mailbox.account(id).unwrap());
    assert_eq!(store.get(&key).as_deref(), Some(PASSWORD));
    assert_eq!(sr.take_written_keys(), [key]);
    done(round(&mut sr, &mut s, &c, id));
    assert!(!serde_json::to_string(&s.mailbox).unwrap().contains(PASSWORD));
    assert!(!format!("{sr:?} {:?}", sr.imap_access(&s, &c, id, SignInFor::Owner)).contains(PASSWORD));

    // Another process (Android ended this one) goes by the store.
    let mut later = SendReceive::new();
    done(round(&mut later, &mut s, &c, id));
}

#[test]
fn a_password_the_store_wont_keep_is_kept_nowhere() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    store.full.store(true, Ordering::Relaxed);
    let mut sr = SendReceive::new();
    let c = ctx(&store, 10_000.0);
    assert_eq!(sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None), PasswordKept::NotStored);
    assert!(sr.imap_access(&s, &c, id, SignInFor::Owner).is_none() && sr.take_written_keys().is_empty());
    // Nor one of an account that isn't there, or an empty one.
    store.full.store(false, Ordering::Relaxed);
    assert_eq!(sr.adopt_password(&mut s, &c, id + 100, PASSWORD.into(), None), PasswordKept::Refused);
    assert_eq!(sr.adopt_password(&mut s, &c, id, "".into(), None), PasswordKept::Refused);
    assert!(store.kept.lock().unwrap().is_empty());
}

#[test]
fn a_refused_password_is_forgotten_at_once_and_never_tried_again_by_itself() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, "changed since".into(), None);
    // (A store that won't let go of it, on top.)
    store.sticky.store(true, Ordering::Relaxed);
    match round(&mut sr, &mut s, &c, id) {
        Taken::PasswordRefused { account, errors } => {
            assert_eq!(account, id);
            assert!(!errors.is_empty() && !errors.iter().any(|e| e.contains("changed since")), "{errors:?}");
        }
        other => panic!("{other:?}"),
    }
    let connections = imap.world().connections;
    // The clock's next round leaves the account out; one the owner asks for asks for the password.
    let later = ctx(&store, 10_000_000.0);
    assert!(matches!(sr.what_to_run(&host(), &mut s, &later), Step::LeftOut { why: Left::NoSignIn, .. }));
    assert!(sr.start_round(&mut s, &later, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &later), Step::Password { account } if account == id));
    assert_eq!(imap.world().connections, connections, "no server was asked");
    // The right one puts it right.
    store.sticky.store(false, Ordering::Relaxed);
    assert_eq!(sr.adopt_password(&mut s, &later, id, PASSWORD.into(), None), PasswordKept::Kept);
    done(round(&mut sr, &mut s, &later, id));
}

#[test]
fn a_removed_accounts_password_never_comes_back() {
    let (imap, smtp) = servers();
    imap.world().stall_on = Some("LIST".into());
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::Started { .. }));
    // Removed while its run is under way.
    let key = mail_password_key("password", s.mailbox.account(id).unwrap());
    sr.forget_account(id);
    store.delete(&key);
    assert!(!sr.busy());
    assert_eq!(sr.take_result(&mut s, &c), Taken::Nothing);
    assert!(sr.imap_access(&s, &c, id, SignInFor::Owner).is_none());
    assert!(store.kept.lock().unwrap().is_empty());
}

#[test]
fn a_run_that_dies_never_sends_a_message_twice() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let saved = Mutex::new(Vec::new());
    // What Android would find on disk after it ended the process: the mailbox as last written.
    let persist = |s: &Session, _| {
        saved.lock().unwrap().push(serde_json::to_string(&s.mailbox).unwrap());
        Ok(())
    };
    let c = Context { persist: Some(&persist), ..ctx(&store, 10_000.0) };
    let message = write(&mut s, id, "Once");
    // The message goes, and nothing of the answer is ever taken in.
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::Started { .. }));
    for _ in 0..5_000 {
        if !smtp.world().delivered.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(smtp.world().delivered.len(), 1);
    let on_disk = saved.lock().unwrap().last().unwrap().clone();
    drop(sr);

    let mut s = Session::new(serde_json::from_str(&on_disk).unwrap());
    let mut sr = SendReceive::new();
    let _ = round(&mut sr, &mut s, &c, id);
    let _ = round(&mut sr, &mut s, &c, id);
    assert_eq!(smtp.world().delivered.len(), 1, "never sent again by itself");
    assert!(s.mailbox.message(message).is_none_or(|m| !m.held.is_empty()), "held for the owner, or filed");
}

#[test]
fn nothing_is_sent_when_the_mark_cant_be_written() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let persist = |_: &Session, _| Err("no room".to_string());
    let c = Context { persist: Some(&persist), minutes: 0.0, ..ctx(&store, 10_000.0) };
    write(&mut s, id, "Waits");
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::LeftOut { why: Left::NotSaved, .. }));
    assert_eq!((smtp.world().connections, imap.world().connections), (0, 0));
    assert_eq!(subjects(&s, FolderKind::Outbox), ["Waits"]);
    // And the looks that follow don't write the mailbox again and again.
    let later = Context { now_ms: 12_000.0, ..c };
    assert!(matches!(sr.what_to_run(&host(), &mut s, &later), Step::Idle), "not tried at the next look");
}

#[test]
fn what_is_done_while_a_run_is_under_way_goes_with_one_right_after_it() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = Context { minutes: 0.0, ..ctx(&store, 10_000.0) };
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    done(round(&mut sr, &mut s, &c, id));
    let mut ids: Vec<Id> = s.mailbox.messages.keys().copied().collect();
    ids.sort_unstable();
    s.run("mail.flag", &json!({"ids": [ids[0]]})).unwrap();
    let first = Context { now_ms: 20_000.0, minutes: 0.0, ..ctx(&store, 0.0) };
    assert!(matches!(sr.what_to_run(&host(), &mut s, &first), Step::Waiting), "put in line");
    assert!(matches!(sr.what_to_run(&host(), &mut s, &first), Step::Started { .. }));
    // The run was planned without this one.
    s.run("mail.flag", &json!({"ids": [ids[1]]})).unwrap();
    done(until_over(&mut sr, &mut s, &first));
    let next = Context { now_ms: 22_000.0, minutes: 0.0, ..ctx(&store, 0.0) };
    assert!(matches!(sr.what_to_run(&host(), &mut s, &next), Step::Waiting), "not left for five minutes");
    assert!(matches!(sr.what_to_run(&host(), &mut s, &next), Step::Started { .. }));
    done(until_over(&mut sr, &mut s, &next));
    // All of it went: nothing asks for another run.
    let last = Context { now_ms: 24_000.0, minutes: 0.0, ..ctx(&store, 0.0) };
    assert!(matches!(sr.what_to_run(&host(), &mut s, &last), Step::Idle));
}

#[test]
fn what_is_done_while_a_run_only_brings_mail_goes_right_after_it() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = Context { minutes: 0.0, ..ctx(&store, 10_000.0) };
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    done(round(&mut sr, &mut s, &c, id));
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::Started { .. }));
    let first = s.mailbox.messages.keys().copied().min().unwrap();
    s.run("mail.flag", &json!({"ids": [first]})).unwrap();
    done(until_over(&mut sr, &mut s, &c));
    let next = Context { now_ms: 12_000.0, minutes: 0.0, ..ctx(&store, 0.0) };
    assert!(matches!(sr.what_to_run(&host(), &mut s, &next), Step::Waiting), "not left for five minutes");
}

#[test]
fn a_sent_copy_the_server_cant_take_now_is_not_tried_again_at_the_next_look() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = Context { minutes: 0.0, ..ctx(&store, 10_000.0) };
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    done(round(&mut sr, &mut s, &c, id));
    imap.world().hang_up_on = Some("APPEND".into());
    write(&mut s, id, "Report");
    let _ = round(&mut sr, &mut s, &c, id);
    assert_eq!(smtp.world().delivered.len(), 1);
    assert!(mailcraft_engine::sync_driver::waiting_to_go(&s, id) > 0, "its copy waits");
    // It has a few tries in all: they are not used up in seconds.
    let next = Context { now_ms: 12_000.0, minutes: 0.0, ..ctx(&store, 0.0) };
    assert!(matches!(sr.what_to_run(&host(), &mut s, &next), Step::Idle));
}

#[test]
fn a_message_to_be_signed_is_held_and_never_goes_without() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let message = write(&mut s, id, "Signed");
    s.mailbox.message_mut(message).unwrap().sign_with = Some(serde_json::from_value(json!({"format": "smime", "fingerprint": "00"})).unwrap());
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    let _ = round(&mut sr, &mut s, &c, id);
    assert!(smtp.world().delivered.is_empty());
    assert!(!s.mailbox.message(message).unwrap().held.is_empty());
}

#[test]
fn an_unencrypted_server_or_one_without_starttls_is_never_given_the_password() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let a = s.mailbox.accounts.iter_mut().find(|a| a.id == id).unwrap();
    a.incoming.as_mut().unwrap().security = Security::StartTls;
    a.outgoing.as_mut().unwrap().security = Security::StartTls;
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    match round(&mut sr, &mut s, &c, id) {
        // (Not the password's fault: it stays.)
        Taken::Done { errors, .. } => assert!(!errors.is_empty()),
        other => panic!("{other:?}"),
    }
    assert!(!imap.world().log.iter().any(|line| line.contains("LOGIN") || line.contains("AUTHENTICATE")));
    assert!(sr.imap_access(&s, &c, id, SignInFor::Owner).is_some());
}

#[test]
fn an_access_token_goes_the_same_way_renewed_first_and_somebody_elses_stops_the_run() {
    let (imap, smtp) = servers();
    imap.world().token = "access-2".into();
    smtp.world().token = "access-2".into();
    let (mut s, id) = session(&imap, &smtp);
    s.mailbox.accounts.iter_mut().find(|a| a.id == id).unwrap().oauth = Some(OAuth { client_id: "client-1".into(), ..Default::default() });
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let who = Arc::new(Mutex::new("ada@example.org".to_string()));
    let renewals = Arc::new(AtomicUsize::new(0));
    let (whose, renewed) = (who.clone(), renewals.clone());
    let mut sr = SendReceive::new().with_imap_runner(move |job: ImapJob| {
        let _allowed = mailcraft_net::graph::standin::allow_loopback_tokens();
        run_renewing(job, &|_, refresh| {
            assert_eq!(refresh, "refresh-1");
            renewed.fetch_add(1, Ordering::Relaxed);
            Ok(Tokens {
                access: "access-2".into(),
                refresh: "refresh-1".into(),
                expires_at: 100_000,
                email: whose.lock().unwrap().clone(),
                ..Default::default()
            })
        })
    });
    // With no sign-in at all, the owner is asked for one: the provider's page, never a password.
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::SignIn { address, .. } if address == "ada@example.org"));
    assert_eq!(sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None), PasswordKept::Refused);

    let first = Tokens { refresh: "refresh-1".into(), ..Default::default() };
    assert_eq!(sr.adopt_refresh(&s, &c, id, &first), Adopted::Kept);
    write(&mut s, id, "By token");
    done(round(&mut sr, &mut s, &c, id));
    assert_eq!((smtp.world().delivered.len(), renewals.load(Ordering::Relaxed)), (1, 1));
    // The token is good for the next run as it is.
    done(round(&mut sr, &mut s, &c, id));
    assert_eq!(renewals.load(Ordering::Relaxed), 1);

    // Somebody else's: nothing is sent, and it isn't kept.
    let c = Context { now_s: 200_000, ..ctx(&store, 10_000.0) };
    *who.lock().unwrap() = "eve@example.org".into();
    let message = write(&mut s, id, "Mine");
    let connections = imap.world().connections;
    assert_eq!(round(&mut sr, &mut s, &c, id), Taken::WrongPerson { account: id });
    assert_eq!((smtp.world().delivered.len(), imap.world().connections), (1, connections));
    let m = s.mailbox.message(message).unwrap();
    assert!(m.held.is_empty() && !m.sending, "it waits for the next run");
}

#[test]
fn what_a_run_says_of_its_sign_in() {
    let piece = |refused: Option<bool>, error: &str| SyncResult { auth_refused: refused, errors: vec![error.to_string()], ..Default::default() };
    assert!(sign_in_refused(&piece(Some(true), "")));
    assert!(!sign_in_refused(&piece(Some(false), "the sign-in page is down")));
    // The run's own word alone counts, never the words of a problem (#1556).
    assert!(!sign_in_refused(&piece(None, "AccessTokenExpired")) && !sign_in_refused(&piece(None, "no route to host")));

    let clean = SyncTotals::default();
    assert_eq!(Verdict::of(false, &clean, false), Verdict { keep: true, ..Default::default() });
    assert_eq!(Verdict::of(true, &clean, false), Verdict { forget: true, ..Default::default() });
    let stopped = SyncTotals { stopped: true, ..Default::default() };
    assert_eq!(Verdict::of(false, &stopped, false), Verdict::default());
    let outgoing = SyncTotals { smtp_auth_refused: Some(true), ..Default::default() };
    assert_eq!(Verdict::of(true, &outgoing, false), Verdict { forget_outgoing: true, ..Default::default() });
    assert_eq!(Verdict::of(true, &outgoing, true), Verdict { forget: true, forget_outgoing: true, ..Default::default() });
    let signed = SyncTotals { smtp_signed_in: Some(true), ..Default::default() };
    assert_eq!(Verdict::of(false, &signed, true), Verdict { keep: true, keep_outgoing: true, ..Default::default() });
    assert_eq!(format!("{:?}", Credential::Password { incoming: "x1y2".into(), outgoing: None }), "Credential::Password");
}

/// #2804: a busy server costs the owner nothing, and isn't shown the password at every round.
#[test]
fn a_sign_in_that_says_nothing_of_the_password_keeps_it_and_the_clocks_rounds_wait() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    imap.world().password_replies = vec!["NO Too many simultaneous connections".into()];
    match round(&mut sr, &mut s, &c, id) {
        Taken::Done { errors, .. } => assert!(errors.iter().any(|e| e.contains("Too many simultaneous connections")), "{errors:?}"),
        other => panic!("{other:?}"),
    }
    assert!(store.kept.lock().unwrap().values().any(|p| p == PASSWORD));
    let connections = imap.world().connections;
    // (Before the wait of five minutes is over, whatever the owner's minutes are.)
    let at = s.now();
    s.clock.now = Some(at + 299);
    let soon = Context { minutes: 1.0, ..ctx(&store, 10_000.0 + 299_000.0) };
    assert!(matches!(sr.what_to_run(&host(), &mut s, &soon), Step::Idle));
    assert_eq!(imap.world().connections, connections);
    s.clock.now = Some(at + 700);
    let later = ctx(&store, 10_000.0 + 700_000.0);
    assert!(matches!(sr.what_to_run(&host(), &mut s, &later), Step::Started { .. }));
    done(until_over(&mut sr, &mut s, &later));
    assert!(s.sign_in_trouble(id, false).is_none());
}

/// While the incoming server turns the sign-in away, what the owner sends goes all the same, and
/// nothing else shows it the password; while the outgoing one does, mail comes in and the Outbox waits.
#[test]
fn trouble_with_one_server_does_not_hold_up_the_other() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let mut sr = SendReceive::new();
    let c = ctx(&store, 10_000.0);
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    done(round(&mut sr, &mut s, &c, id));
    let no = SignInNo { said: "LOGIN failed.".into(), ask: true };
    s.note_sign_in_no(id, false, &no);
    let connections = imap.world().connections;
    assert!(sr.imap_access(&s, &c, id, SignInFor::Background).is_none(), "nor does a download");
    // A round it was put in line for before the no is left out.
    assert!(sr.start_round(&mut s, &c, &[id], true));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::LeftOut { why: Left::Held, .. }));
    // Nor does a change made here start a run that couldn't tell anybody.
    let one = s.mailbox.messages.values().find(|m| m.subject == "Two").unwrap().id;
    s.run("mail.markRead", &json!({"id": one})).unwrap();
    assert!(mailcraft_engine::sync_driver::waiting_to_go(&s, id) > 0);
    let mut later = ctx(&store, 10_000.0 + 30_000.0);
    later.minutes = 0.0;
    assert!(matches!(sr.what_to_run(&host(), &mut s, &later), Step::Idle));
    write(&mut s, id, "Goes at once");
    let mut later = ctx(&store, 10_000.0 + 60_000.0);
    later.minutes = 0.0;
    assert!(matches!(sr.what_to_run(&host(), &mut s, &later), Step::Waiting));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &later), Step::Started { .. }));
    done(until_over(&mut sr, &mut s, &later));
    assert_eq!((smtp.world().delivered.len(), imap.world().connections), (1, connections));
    assert!(s.sign_in_waits(id, false), "the outgoing server's yes is not the incoming one's");
    // The other way round.
    s.end_sign_in_wait(id, false);
    write(&mut s, id, "Waits");
    s.clock.now = Some(s.now() + 1);
    s.note_sign_in_no(id, true, &no);
    let connections = (imap.world().connections, smtp.world().connections);
    assert!(sr.start_round(&mut s, &c, &[id], true));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::Started { .. }));
    done(until_over(&mut sr, &mut s, &c));
    assert_eq!((imap.world().connections, smtp.world().connections), (connections.0 + 1, connections.1));
    assert!(s.sign_in_waits(id, true));
    // The owner's own Send/Receive goes whole.
    done(round(&mut sr, &mut s, &c, id));
    assert_eq!(smtp.world().delivered.len(), 2);
    assert!(s.sign_in_trouble(id, true).is_none());
}

/// The owner puts the password right while a run still goes with the old one: its no isn't to the new.
#[test]
fn a_password_typed_during_a_run_does_not_wait_for_the_old_one_s_sake() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, "the old one".into(), None);
    imap.world().password_replies = vec!["NO Login failed".into()];
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::Started { .. }));
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    done_with_errors(until_over(&mut sr, &mut s, &c));
    assert!(s.sign_in_trouble(id, false).is_none());
    done(round(&mut sr, &mut s, &c, id));
}

fn done_with_errors(taken: Taken) {
    assert!(matches!(&taken, Taken::Done { errors, .. } if !errors.is_empty()), "{taken:?}");
}

/// The password of a run that has begun to go with `account`'s present servers and user.
fn shown(sr: &mut SendReceive, s: &Session, c: &Context, id: Id) -> Option<String> {
    match sr.imap_access(s, c, id, SignInFor::Owner)? {
        Credential::Password { incoming, .. } => Some(incoming.to_string()),
        Credential::Token(_) => None,
    }
}

/// A password is for the server and the user it was typed for: neither memory nor the store gives it to
/// others, and it isn't left in the store with nobody it belongs to.
#[test]
fn a_password_goes_to_no_other_server_and_for_no_other_user() {
    let (imap, smtp) = servers();
    for edit in [
        json!({"incoming": {"host": "imap.elsewhere.example", "port": 993}}),
        json!({"outgoing": {"host": "smtp.elsewhere.example", "port": 465}}),
        json!({"username": "somebody.else"}),
    ] {
        for restarted in [false, true] {
            let (mut s, id) = session(&imap, &smtp);
            let store = Store::default();
            let c = ctx(&store, 10_000.0);
            let mut sr = SendReceive::new();
            sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
            assert_eq!(shown(&mut sr, &s, &c, id).as_deref(), Some(PASSWORD));
            if restarted {
                sr = SendReceive::new();
            }
            let mut params = edit.clone();
            params["id"] = json!(id);
            s.run("account.edit", &params).unwrap();
            assert_eq!(shown(&mut sr, &s, &c, id), None, "{edit} {restarted}");
            assert!(sr.start_round(&mut s, &c, &[id], false));
            assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::Password { account } if account == id), "{edit} {restarted}");
            assert!(restarted || store.kept.lock().unwrap().is_empty(), "{edit}");
            // The new one's own is taken as ever.
            assert_eq!(sr.adopt_password(&mut s, &c, id, "the new one".into(), None), PasswordKept::Kept);
            assert_eq!(shown(&mut sr, &s, &c, id).as_deref(), Some("the new one"));
        }
    }
}

/// An account whose outgoing server has a sign-in of its own, both kept.
fn with_own_outgoing(imap: &FakeImap, smtp: &FakeSmtp, store: &Store) -> (Session, Id) {
    smtp.world().user = "relay".into();
    let (mut s, id) = session(imap, smtp);
    let a = s.mailbox.account_mut(id).unwrap();
    (a.outgoing_own_sign_in, a.outgoing_username) = (true, "relay".into());
    let kept = SendReceive::new().adopt_password(&mut s, &ctx(store, 10_000.0), id, PASSWORD.into(), Some("relay one".into()));
    assert_eq!(kept, PasswordKept::Kept);
    (s, id)
}

/// The outgoing server's own password, read from the store in a new process, is wrong.
#[test]
fn a_refused_outgoing_password_leaves_the_store_after_a_restart_too() {
    for sticky in [false, true] {
        let (imap, smtp) = servers();
        let store = Store::default();
        let (mut s, id) = with_own_outgoing(&imap, &smtp, &store);
        write(&mut s, id, "Outward");
        store.sticky.store(sticky, Ordering::Relaxed);
        let c = ctx(&store, 10_000.0);
        let mut sr = SendReceive::new();
        done_with_errors(round(&mut sr, &mut s, &c, id));
        assert_eq!(store.kept.lock().unwrap().values().any(|p| p == "relay one"), sticky);
        assert!(store.kept.lock().unwrap().values().any(|p| p == PASSWORD), "the incoming server took its own");
        let connections = smtp.world().connections;
        let _ = round(&mut sr, &mut s, &c, id);
        assert_eq!(smtp.world().connections, connections, "not shown again");
    }
}

/// The servers took the very same password again while a run was still under way: that run's older no
/// says nothing of it.
#[test]
fn an_older_no_does_not_cost_the_same_password_typed_again() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    imap.world().password_replies = vec!["NO [AUTHENTICATIONFAILED] no".into(); 2];
    assert!(sr.start_round(&mut s, &c, &[id], false));
    assert!(matches!(sr.what_to_run(&host(), &mut s, &c), Step::Started { .. }));
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    done_with_errors(until_over(&mut sr, &mut s, &c));
    assert_eq!(shown(&mut sr, &s, &c, id).as_deref(), Some(PASSWORD));
    assert!(store.kept.lock().unwrap().values().any(|p| p == PASSWORD));
}

/// A replacement the store won't keep leaves what it had, for both servers' passwords alike.
#[test]
fn a_replacement_the_store_wont_keep_leaves_the_one_before() {
    let (imap, smtp) = servers();
    let (mut s, id) = session(&imap, &smtp);
    let store = Store::default();
    let c = ctx(&store, 10_000.0);
    let mut sr = SendReceive::new();
    sr.adopt_password(&mut s, &c, id, PASSWORD.into(), None);
    store.full.store(true, Ordering::Relaxed);
    assert_eq!(sr.adopt_password(&mut s, &c, id, "the new one".into(), None), PasswordKept::NotStored);
    for sr in [&mut sr, &mut SendReceive::new()] {
        assert_eq!(shown(sr, &s, &c, id).as_deref(), Some(PASSWORD));
    }
    // The incoming server's is kept, and the outgoing one's isn't: neither is.
    let store = Store::default();
    let (mut s, id) = with_own_outgoing(&imap, &smtp, &store);
    let before = store.kept.lock().unwrap().clone();
    store.no_outgoing.store(true, Ordering::Relaxed);
    let kept = SendReceive::new().adopt_password(&mut s, &ctx(&store, 10_000.0), id, "new".into(), Some("new relay".into()));
    assert_eq!((kept, store.kept.lock().unwrap().clone()), (PasswordKept::NotStored, before));
}

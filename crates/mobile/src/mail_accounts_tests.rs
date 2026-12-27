// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Accounts over IMAP and SMTP with a password through the binding (#2804), against the fake
//! servers of `mailcraft-net` on this machine. Every address and password is invented, and nothing
//! here leaves the machine.

use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailcraft_engine::Session;
use mailcraft_host::sync::SendReceive;
use mailcraft_model::provider::{Discovered, FoundServer, Via};
use mailcraft_model::{FolderKind, KeepOffline, Mailbox, Security, Server};
use mailcraft_net::fake::{Fake, FakeImap, FakeMailbox, FakeMessage, FakeSmtp, ImapWorld, SmtpWorld};
use serde_json::json;

use crate::fake_tests::{FakePlatform, block_on, now};
use crate::fetch_tests::{eventually, until};
use crate::limits::DownloadSettings;
use crate::mail_accounts::{MailAccountOutcome, MailLookup, MailSetup, ServerSecurity, checked_as};
use crate::sync_tests::drain;
use crate::{Core, Event, FetchFailure, NetworkKind, OpenState};

const EMAIL: &str = "ada@example.org";
const PASSWORD: &str = "correct horse battery";
const DAY: i64 = 86_400;

/// The domains that were looked up (the tests' own stand-in for the look-up).
static LOOKED_UP: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the look-up of `domain` finds, in a test's build.
pub(crate) fn discovered(domain: &str) -> Option<Discovered> {
    LOOKED_UP.lock().unwrap().push(domain.to_string());
    let found = |host: &str, port, security| Some(FoundServer { server: Server { host: host.into(), port, security }, via: Via::Srv });
    match domain {
        "lumen.example" => Some(Discovered {
            incoming: found("mail.lumen.example", 143, Security::StartTls),
            outgoing: found("smtp.hoster.example", 465, Security::Tls),
            ..Default::default()
        }),
        "hosted.example" => Some(Discovered { exchangers: vec!["hosted-example.mail.protection.outlook.com".into()], ..Default::default() }),
        _ => None,
    }
}

/// `at` with `between` the day, the month and the year: a message's date, or a server's.
fn date(at: i64, between: &str) -> String {
    let t = mailcraft_time::DateTime::from_timestamp(at, 0);
    let month = &mailcraft_time::month_name(t.date.month)[..3];
    format!("{:02}{between}{month}{between}{:04} {:02}:{:02}:{:02} +0000", t.date.day, t.date.year, t.hour, t.minute, t.second)
}

fn eml(subject: &str, at: i64, text: &str) -> String {
    let id = subject.to_lowercase().replace(' ', "-");
    let date = date(at, " ");
    format!(
        "From: Bob Lumen <bob@example.org>\r\nTo: Ada <{EMAIL}>\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: <{id}@example.org>\r\n\
         Content-Type: text/plain\r\n\r\n{text}\r\n"
    )
}

/// A message that arrived at `at`.
fn arrived(uid: u32, flags: &str, subject: &str, at: i64, text: &str) -> FakeMessage {
    let mut m = FakeMessage::new(uid, flags, eml(subject, at, text));
    m.internal_date = date(at, "-");
    m
}

/// A read one, larger than what a listing brings.
fn long(uid: u32, subject: &str, at: i64) -> FakeMessage {
    arrived(uid, "\\Seen", subject, at, &format!("{subject} begins. {}\r\nThe last line of it.", "word ".repeat(8_000)))
}

fn servers(messages: Vec<FakeMessage>) -> (FakeImap, FakeSmtp) {
    let imap = Fake::imap(ImapWorld {
        user: EMAIL.into(),
        password: PASSWORD.into(),
        uidplus: true,
        can_move: true,
        mailboxes: vec![
            FakeMailbox::new("INBOX", "", 11, messages),
            FakeMailbox::new("Sent", "\\Sent", 21, Vec::new()),
            FakeMailbox::new("Trash", "\\Trash", 31, Vec::new()),
        ],
        ..Default::default()
    });
    let smtp = Fake::smtp(SmtpWorld { user: EMAIL.into(), password: PASSWORD.into(), auth: true, ..Default::default() });
    (imap, smtp)
}

fn core() -> (Arc<Core>, Arc<FakePlatform>) {
    let platform = FakePlatform::new();
    let make = || {
        let mut s = Session::at(Mailbox::with_local_account("", ""), now(), 0);
        s.prefs.sync_minutes = 0;
        crate::limits::settle(&mut s, None);
        s
    };
    let core = Core::start_with(platform.clone(), make, SendReceive::with_runner(|_| panic!("Microsoft was asked"))).unwrap();
    core.sync.set_fetch_runner(crate::fetch::real_runner());
    (core, platform)
}

/// The form for `EMAIL`, pointed at the fake servers as an owner who types other servers would.
fn setup(core: &Core, imap: &FakeImap, smtp: &FakeSmtp) -> MailSetup {
    let MailLookup::Servers { mut setup } = block_on(core.find_mail_servers(EMAIL.into())).unwrap() else { panic!("no servers") };
    for (server, port) in [(&mut setup.incoming, imap.port), (&mut setup.outgoing, smtp.port)] {
        (server.host, server.port) = ("127.0.0.1".into(), port);
    }
    setup
}

fn add(core: &Core, setup: MailSetup, password: &str) -> MailAccountOutcome {
    block_on(core.add_mail_account(setup, "Ada Example".into(), password.into(), DownloadSettings::default())).unwrap()
}

fn added(core: &Core, imap: &FakeImap, smtp: &FakeSmtp) -> u64 {
    match add(core, setup(core, imap, smtp), PASSWORD) {
        MailAccountOutcome::Ready { account } => account,
        other => panic!("{other:?}"),
    }
}

fn round(core: &Core) -> Vec<Event> {
    assert!(block_on(core.sync_now()).unwrap().started);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut all = Vec::new();
    while !all.iter().any(|e| matches!(e, Event::SyncFinished { .. })) {
        assert!(Instant::now() < deadline, "the round never ended: {all:?}");
        std::thread::sleep(Duration::from_millis(5));
        all.extend(drain(core));
    }
    all
}

fn run(core: &Core, command: &'static str, params: serde_json::Value) -> serde_json::Value {
    block_on(core.call(move |s| s.run(command, &params).map_err(crate::CoreError::from))).unwrap()
}

/// Each message of the folders of `kind`: subject, whether only its start is here.
fn listed(core: &Core, kind: FolderKind) -> Vec<(String, bool)> {
    let mut all: Vec<(String, bool)> = block_on(core.call(move |s| {
        let of = |m: &mailcraft_model::Message| s.mailbox.folder(m.folder).is_some_and(|f| f.kind == kind);
        Ok(s.mailbox.messages.values().filter(|m| of(m)).map(|m| (m.subject.clone(), m.unfetched)).collect())
    }))
    .unwrap();
    all.sort();
    all
}

fn id_of(core: &Core, subject: &'static str) -> u64 {
    block_on(core.call(move |s| Ok(s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id)))).unwrap().unwrap()
}

fn accounts(core: &Core) -> usize {
    block_on(core.call(|s| Ok(s.mailbox.accounts.iter().filter(|a| a.kind == mailcraft_model::AccountKind::Imap).count()))).unwrap()
}

/// The secrets kept but the index of their names.
fn secrets(platform: &FakePlatform) -> Vec<String> {
    let kept = platform.secrets.kept.lock().unwrap();
    kept.iter().filter(|(name, _)| !name.contains("index")).map(|(_, secret)| secret.clone()).collect()
}

#[test]
fn a_known_provider_needs_no_look_up_and_says_what_password_it_wants() {
    let (core, _) = core();
    for (email, service, host) in
        [("ada@yahoo.com", "Yahoo", "imap.mail.yahoo.com"), ("ada@icloud.com", "iCloud", "imap.mail.me.com"), ("ada@gmx.de", "GMX", "imap.gmx.net")]
    {
        let MailLookup::Servers { setup } = block_on(core.find_mail_servers(email.into())).unwrap() else { panic!("{email}") };
        assert_eq!((setup.service.as_str(), setup.incoming.host.as_str(), setup.found), (service, host, true));
        assert!(!setup.incoming.outside && !setup.outgoing.outside);
        let domain = email.split_once('@').unwrap().1;
        assert!(!LOOKED_UP.lock().unwrap().iter().any(|d| d == domain), "{email} was looked up");
    }
    let MailLookup::Servers { setup } = block_on(core.find_mail_servers("ada@yahoo.com".into())).unwrap() else { panic!() };
    assert!(setup.note.contains("app password"), "{}", setup.note);
}

#[test]
fn another_address_is_looked_up_by_its_domain_alone() {
    let (core, _) = core();
    let MailLookup::Servers { setup } = block_on(core.find_mail_servers(" ada.private@lumen.example ".into())).unwrap() else { panic!() };
    assert_eq!((setup.incoming.host.as_str(), setup.incoming.port, setup.incoming.security), ("mail.lumen.example", 143, ServerSecurity::StartTls));
    assert_eq!((setup.outgoing.host.as_str(), setup.outgoing.security), ("smtp.hoster.example", ServerSecurity::Tls));
    assert!(!setup.incoming.outside && setup.outgoing.outside && setup.found, "{setup:?}");
    assert!(LOOKED_UP.lock().unwrap().iter().all(|d| !d.contains("private") && !d.contains('@')));
    // Nothing found: a guess, said to be one.
    let MailLookup::Servers { setup } = block_on(core.find_mail_servers("ada@unknown.example".into())).unwrap() else { panic!() };
    assert!(!setup.found && setup.incoming.host.ends_with("unknown.example"), "{setup:?}");
    // Microsoft's: by the address, and by who has the domain's mail.
    for email in ["ada@outlook.com", "ada@hosted.example"] {
        assert_eq!(block_on(core.find_mail_servers(email.into())).unwrap(), MailLookup::Microsoft, "{email}");
    }
    for bad in ["", "ada", "@", "ada@", "\u{0}@\u{0}", "ada@exa mple.org"] {
        assert!(matches!(block_on(core.find_mail_servers(bad.into())).unwrap(), MailLookup::Refused { .. }), "{bad:?}");
    }
}

#[test]
fn an_account_brings_its_mail_sends_and_tells_the_server_what_changed() {
    let (imap, smtp) = servers(vec![arrived(1, "", "One", now() - DAY, "Hello"), arrived(2, "", "Two", now() - DAY, "Hi")]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    assert_eq!(secrets(&platform), [PASSWORD], "the password is in the secure store");
    let records = block_on(core.folders(0)).unwrap().accounts;
    assert!(records.iter().any(|a| a.id == account && a.kind == "imap" && a.password_sign_in && a.display_name == "Ada Example"), "{records:?}");
    let mut events = round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox), [("One".to_string(), false), ("Two".to_string(), false)]);
    assert!(!events.iter().any(|e| matches!(e, Event::Notification { .. })), "a first download is not new mail");

    // New mail is told of.
    imap.world().mailboxes[0].messages.push(arrived(3, "", "Three", now(), "New"));
    events.extend(round(&core));
    let told = events.iter().any(|e| matches!(e, Event::Notification { notification } if notification.body == "Three"));
    assert!(told, "{events:?}");

    // Read here, flagged here, deleted here, written here.
    let (one, two) = (id_of(&core, "One"), id_of(&core, "Two"));
    run(&core, "mail.markRead", json!({"id": one}));
    run(&core, "mail.flag", json!({"id": one}));
    run(&core, "mail.delete", json!({"id": two}));
    run(&core, "mail.new", json!({"account": account, "to": "bob@example.org", "subject": "An answer", "body": "Yes"}));
    run(&core, "compose.send", json!({"confirmed": true}));
    events.extend(round(&core));
    assert_eq!(smtp.world().delivered.len(), 1);
    {
        let world = imap.world();
        let first = world.mailboxes[0].messages.iter().find(|m| m.uid == 1).unwrap();
        assert!(first.has("\\Seen") && first.has("\\Flagged"), "{}", first.flags);
        assert!(!world.mailboxes[0].uids().contains(&2));
        assert_eq!((world.mailboxes[1].messages.len(), world.mailboxes[2].messages.len()), (1, 1), "a copy in Sent, the deleted one in Trash");
    }
    events.extend(round(&core));
    assert_eq!(smtp.world().delivered.len(), 1, "sent once");
    // The password is in nothing the app is told, and in nothing the mailbox writes.
    assert!(!format!("{events:?}").contains(PASSWORD));
    let written = block_on(core.call(|s| Ok(serde_json::to_string(&s.mailbox).unwrap()))).unwrap();
    assert!(!written.contains(PASSWORD));
}

#[test]
fn a_set_up_that_does_not_come_to_its_end_keeps_nothing() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let form = setup(&core, &imap, &smtp);
    let refused = add(&core, form.clone(), "a wrong one");
    assert!(matches!(&refused, MailAccountOutcome::PasswordRefused { reason } if !reason.contains("a wrong one")), "{refused:?}");
    // The outgoing server is asked too.
    smtp.world().password = "another".into();
    assert!(matches!(add(&core, form.clone(), PASSWORD), MailAccountOutcome::PasswordRefused { .. }));
    smtp.world().password = PASSWORD.into();
    // Nobody there.
    let mut nowhere = form.clone();
    nowhere.incoming.port = 1;
    assert!(matches!(add(&core, nowhere, PASSWORD), MailAccountOutcome::Failed { .. }));
    assert!(matches!(add(&core, form.clone(), ""), MailAccountOutcome::Failed { .. }));
    assert!(matches!(add(&core, form.clone(), &"x".repeat(5_000)), MailAccountOutcome::Failed { .. }));
    // A store that keeps nothing.
    platform.secrets.refuse.store(true, Ordering::Relaxed);
    assert!(matches!(add(&core, form.clone(), PASSWORD), MailAccountOutcome::Failed { .. }));
    platform.secrets.refuse.store(false, Ordering::Relaxed);
    assert_eq!((accounts(&core), secrets(&platform).len()), (0, 0));
    // And once it does, a second account of the same address is refused.
    assert!(matches!(add(&core, form.clone(), PASSWORD), MailAccountOutcome::Ready { .. }));
    assert!(matches!(add(&core, form, PASSWORD), MailAccountOutcome::Failed { .. }));
    assert!(matches!(block_on(core.find_mail_servers("ADA@example.org".into())).unwrap(), MailLookup::Refused { .. }));
    assert_eq!(accounts(&core), 1);
}

#[test]
fn a_server_that_is_not_encrypted_is_never_signed_in_to() {
    // (Anything but the fake servers' own address is TLS or STARTTLS.)
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let mut form = setup(&core, &imap, &smtp);
    (form.incoming.host, form.incoming.security) = ("localhost".into(), ServerSecurity::StartTls);
    let answer = add(&core, form, PASSWORD);
    assert!(matches!(answer, MailAccountOutcome::Failed { .. }), "{answer:?}");
    assert!(!imap.world().log.iter().any(|line| line.contains("LOGIN") || line.contains("AUTHENTICATE")), "no sign-in without STARTTLS");
    assert_eq!((accounts(&core), secrets(&platform).len()), (0, 0));
}

#[test]
fn a_refused_password_is_forgotten_and_the_next_one_is_kept_once_the_servers_take_it() {
    let (imap, smtp) = servers(vec![arrived(1, "", "One", now(), "Hello")]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    imap.world().password = "changed since".into();
    smtp.world().password = "changed since".into();
    let events = round(&core);
    assert!(events.iter().any(|e| matches!(e, Event::SignInNeeded { account: a } if *a == account)), "{events:?}");
    assert_eq!(block_on(core.sync_status()).unwrap().needs_sign_in, [account]);
    assert!(secrets(&platform).is_empty(), "a refused password is not kept");

    let wrong = block_on(core.enter_password(account, PASSWORD.into())).unwrap();
    assert!(matches!(wrong, MailAccountOutcome::PasswordRefused { .. }), "{wrong:?}");
    assert!(secrets(&platform).is_empty());
    let right = block_on(core.enter_password(account, "changed since".into())).unwrap();
    assert_eq!(right, MailAccountOutcome::Ready { account });
    assert_eq!(secrets(&platform), ["changed since"]);
    assert!(block_on(core.sync_status()).unwrap().needs_sign_in.is_empty());
    round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox).len(), 1);
}

#[test]
fn removing_the_account_and_forgetting_the_sign_ins_take_the_password() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    block_on(core.remove_account(account)).unwrap();
    assert_eq!((accounts(&core), secrets(&platform).len()), (0, 0));

    let again = added(&core, &imap, &smtp);
    assert_eq!(secrets(&platform).len(), 1);
    block_on(core.forget_sign_ins()).unwrap();
    assert!(secrets(&platform).is_empty());
    let _ = drain(&core);
    let _ = round(&core);
    assert_eq!(block_on(core.sync_status()).unwrap().needs_sign_in, [again], "nothing to sign in with");
    // A store that won't let go of it says so, and the account stays: Remove again finishes it.
    assert!(matches!(block_on(core.enter_password(again, PASSWORD.into())).unwrap(), MailAccountOutcome::Ready { .. }));
    platform.secrets.stuck.store(true, Ordering::Relaxed);
    assert!(block_on(core.remove_account(again)).is_err());
    assert_eq!((accounts(&core), secrets(&platform).len()), (1, 1));
    platform.secrets.stuck.store(false, Ordering::Relaxed);
    block_on(core.remove_account(again)).unwrap();
    assert_eq!((accounts(&core), secrets(&platform).len()), (0, 0));
}

#[test]
fn mail_comes_as_headers_and_whole_when_it_is_opened_or_the_connection_is_free() {
    let (imap, smtp) = servers(vec![long(1, "Ancient", now() - 400 * DAY), long(2, "Recent", now() - 2 * DAY), long(3, "Yesterday", now() - DAY)]);
    let (core, platform) = core();
    added(&core, &imap, &smtp);
    round(&core);
    let start_only = |subject: &str| (subject.to_string(), true);
    assert_eq!(listed(&core, FolderKind::Inbox), [start_only("Ancient"), start_only("Recent"), start_only("Yesterday")]);

    // Opened: whole, on a connection that is paid by the byte.
    let ancient = id_of(&core, "Ancient");
    assert_eq!(block_on(core.open_message(ancient)).unwrap(), OpenState::Fetching);
    until(&core, |e| matches!(e, Event::MessageFetched { message } if *message == ancient));
    let text = block_on(core.call(move |s| Ok(s.mailbox.message(ancient).map(|m| m.body.text.clone())))).unwrap().unwrap();
    assert!(text.contains("The last line of it."));
    assert!(imap.world().mailboxes[0].messages.iter().all(|m| m.has("\\Seen")), "reading changed nothing");

    // The background brings what is recent once the connection isn't.
    *platform.net.lock().unwrap() = NetworkKind::Online { metered: false, data_saving: false };
    round(&core);
    eventually("the recent mail is whole", || {
        core.enqueue_tick();
        listed(&core, FolderKind::Inbox).iter().all(|(_, start)| !start)
    });
}

#[test]
fn a_password_refused_while_a_message_is_fetched_is_asked_for_again() {
    let (imap, smtp) = servers(vec![long(1, "Recent", now() - DAY)]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    imap.world().password = "changed since".into();
    let recent = id_of(&core, "Recent");
    assert_eq!(block_on(core.open_message(recent)).unwrap(), OpenState::Fetching);
    let events = until(&core, |e| matches!(e, Event::FetchFailed { reason: FetchFailure::SignInNeeded, .. }));
    assert!(events.iter().any(|e| matches!(e, Event::SignInNeeded { account: a } if *a == account)), "{events:?}");
    assert!(secrets(&platform).is_empty());
}

#[test]
fn keeping_within_the_phones_limits_takes_nothing_off_the_server_and_brings_nothing_down_again() {
    let (imap, smtp) = servers(vec![long(1, "Ancient", now() - 400 * DAY), long(2, "Recent", now() - 2 * DAY), long(3, "Yesterday", now() - DAY)]);
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    // Everything whole, and "Ancient" flagged here without a word to the server yet.
    for subject in ["Ancient", "Recent", "Yesterday"] {
        let id = id_of(&core, subject);
        block_on(core.open_message(id)).unwrap();
        until(&core, |e| matches!(e, Event::MessageFetched { message } if *message == id));
    }
    // The phone was closed since: what was opened isn't kept for it any more.
    fn reopened(s: &mut Session) {
        *s = Session::at(s.mailbox.clone(), now(), 0);
        s.prefs.sync_minutes = 0;
    }
    let ancient = id_of(&core, "Ancient");
    run(&core, "mail.flag", json!({"id": ancient}));
    let trim = |s: &mut Session| {
        reopened(s);
        s.run("account.trimDevice", &json!({})).map_err(crate::CoreError::from)
    };
    block_on(core.call(trim)).unwrap();
    assert!(!listed(&core, FolderKind::Inbox)[0].1, "one with a change the server hasn't heard of stays as it is");
    round(&core);
    block_on(core.call(trim)).unwrap();
    // Older than the window: its headers stay; the rest is whole.
    let after = [("Ancient".to_string(), true), ("Recent".to_string(), false), ("Yesterday".to_string(), false)];
    assert_eq!(listed(&core, FolderKind::Inbox), after);
    assert_eq!(block_on(core.call(move |s| Ok(s.mailbox.keep_offline_of(account)))).unwrap(), KeepOffline::Month1);

    // Past a cap the oldest leaves the phone: not the server, and it doesn't come again.
    block_on(core.call(|s| {
        reopened(s);
        if let Some(limits) = s.mailbox.device_limits.as_mut() {
            limits.messages = 2_000;
        }
        // (The least the cap can be is 2,000: as many local ones as leave room for two.)
        let folder = s.mailbox.accounts.first().and_then(|a| s.mailbox.folder_of_kind(a.id, FolderKind::Inbox)).unwrap();
        for _ in 0..1_998 {
            s.mailbox.add_message(mailcraft_model::Message { folder, received: now(), ..Default::default() }).unwrap();
        }
        s.run("account.trimDevice", &json!({})).map_err(crate::CoreError::from)
    }))
    .unwrap();
    let left = |core: &Core| listed(core, FolderKind::Inbox).into_iter().map(|(subject, _)| subject).filter(|s| !s.is_empty()).collect::<Vec<_>>();
    assert_eq!(left(&core), ["Recent", "Yesterday"]);
    let downloads = |imap: &FakeImap| imap.world().log.iter().filter(|line| line.contains("BODY.PEEK[")).count();
    let before = downloads(&imap);
    round(&core);
    assert_eq!(left(&core), ["Recent", "Yesterday"]);
    assert_eq!(downloads(&imap), before);
    assert_eq!(imap.world().mailboxes[0].uids(), [1, 2, 3], "the server has them all");
}

#[test]
fn a_rule_that_reads_the_text_waits_until_the_message_is_here_whole() {
    let (imap, smtp) = servers(vec![arrived(1, "", "First", now() - DAY, "Hello")]);
    let (core, platform) = core();
    added(&core, &imap, &smtp);
    round(&core);
    run(
        &core,
        "rules.add",
        json!({"name": "Last lines", "server": false, "conditions": [{"type": "bodyContains", "value": "the last line of it"}], "actions": [{"type": "markRead"}]}),
    );
    let mut late = long(2, "Late", now());
    late.flags = String::new();
    imap.world().mailboxes[0].messages.push(late);
    round(&core);
    let read = |core: &Core| block_on(core.call(|s| Ok(s.mailbox.messages.values().any(|m| m.subject == "Late" && m.read)))).unwrap();
    assert!(!read(&core), "its end isn't here yet");
    *platform.net.lock().unwrap() = NetworkKind::Online { metered: false, data_saving: false };
    eventually("the rule read all of it", || {
        core.enqueue_tick();
        read(&core)
    });
}

// ---- review of #2804 ----

/// Yahoo/AOL answer `NO [LIMIT]`, others `[INUSE]`, for a sign-in they are too busy for (RFC 5530):
/// the password is good.
#[test]
fn a_busy_server_does_not_cost_the_password_in_a_round() {
    let (imap, smtp) = servers(vec![arrived(1, "", "One", now(), "Hello")]);
    let (core, platform) = core();
    added(&core, &imap, &smtp);
    imap.world().password_replies = vec!["NO [LIMIT] LOGIN Rate limit hit".into(), "NO [LIMIT] LOGIN Rate limit hit".into()];
    round(&core);
    assert_eq!(secrets(&platform), [PASSWORD]);
    // What the server said is there to read, and no background run asks it again at once.
    let said = block_on(core.sync_status()).unwrap();
    assert!(said.messages.iter().any(|m| m.contains("Rate limit hit")) && said.needs_sign_in.is_empty(), "{:?}", said.messages);
    let connections = imap.world().connections;
    let _ = block_on(core.background_sync(5_000));
    assert_eq!(imap.world().connections, connections);
    assert!(!block_on(core.sync_status()).unwrap().messages.is_empty());
    // The owner may, and it goes well again.
    imap.world().password_replies.clear();
    round(&core);
    assert!(imap.world().connections > connections && block_on(core.sync_status()).unwrap().messages.is_empty());
}

#[test]
fn one_no_to_a_background_fetch_does_not_cost_the_password() {
    let (imap, smtp) = servers(vec![long(1, "Recent", now() - DAY)]);
    let (core, platform) = core();
    added(&core, &imap, &smtp);
    round(&core);
    imap.world().password_replies = vec!["NO [ALERT] Too many simultaneous connections. (Failure)".into()];
    let recent = id_of(&core, "Recent");
    block_on(core.open_message(recent)).unwrap();
    until(&core, |e| matches!(e, Event::FetchFailed { .. }));
    assert_eq!(secrets(&platform), [PASSWORD]);
}

fn big(uid: u32, flags: &str, subject: &str) -> FakeMessage {
    arrived(uid, flags, subject, now() - DAY, &"word word word word\r\n".repeat(250_000))
}

/// N3: bodies don't come by themselves on a metered connection (the fake platform's).
#[test]
fn drafts_are_not_downloaded_whole_on_a_metered_connection() {
    let (imap, smtp) = servers(vec![big(1, "\\Draft", "Flagged"), big(2, "\\Seen", "Plain")]);
    let mut draft = long(2, "In Drafts", now() - DAY);
    draft.flags = "\\Draft".into();
    imap.world().mailboxes.push(FakeMailbox::new("Drafts", "\\Drafts", 41, vec![big(1, "\\Seen", "Big in Drafts"), draft]));
    let (core, _) = core();
    added(&core, &imap, &smtp);
    round(&core);
    let of: Vec<(String, bool, usize)> =
        block_on(core.call(|s| Ok(s.mailbox.messages.values().map(|m| (m.subject.clone(), m.unfetched, m.body.text.len())).collect()))).unwrap();
    assert!(of.iter().all(|m| m.1), "{of:?}");
    // Its start alone is never written on, saved or sent: opened, it comes whole.
    let id = id_of(&core, "In Drafts");
    let refused = block_on(core.compose_start(crate::ComposeStart::Draft { id })).unwrap_err();
    assert!(format!("{refused:?}").contains("isn't downloaded yet"), "{refused:?}");
    assert_eq!(block_on(core.open_message(id)).unwrap(), OpenState::Fetching);
    until(&core, |e| matches!(e, Event::MessageFetched { message } if *message == id));
    let whole = block_on(core.compose_start(crate::ComposeStart::Draft { id })).unwrap();
    assert!(whole.text.contains("The last line of it."));
}

/// A server that leaves INTERNALDATE out of its answers.
#[test]
fn a_server_that_names_no_dates_does_not_get_every_body_downloaded() {
    let mut m = big(1, "\\Seen", "Undated");
    m.internal_date = String::new();
    let (imap, smtp) = servers(vec![m]);
    let (core, _) = core();
    added(&core, &imap, &smtp);
    round(&core);
    let of = listed(&core, FolderKind::Inbox);
    assert!(of.iter().all(|m| m.1), "{of:?}");
}

/// M1: the cap of messages holds while a first download is under way.
#[test]
fn a_first_download_keeps_near_the_cap_of_messages() {
    let (imap, smtp) = servers(Vec::new());
    for f in 0..20u32 {
        // (A long list of recipients, as anybody can write one.)
        let to: String = (0..350).map(|n| format!(",\r\n <person{n}@list.example.org>")).collect();
        let all = (1..=500)
            .map(|uid| {
                let mut m = arrived(uid, "\\Seen", &format!("F{f} M{uid}"), now() - DAY, "Hello");
                m.body = String::from_utf8(m.body).unwrap().replacen(&format!("<{EMAIL}>"), &format!("<{EMAIL}>{to}"), 1).into_bytes();
                m
            })
            .collect();
        imap.world().mailboxes.push(FakeMailbox::new(&format!("Folder {f}"), "", 100 + f, all));
    }
    let (core, _) = core();
    added(&core, &imap, &smtp);
    block_on(core.call(|s| {
        if let Some(l) = s.mailbox.device_limits.as_mut() {
            l.messages = 2_000;
        }
        Ok(())
    }))
    .unwrap();
    assert!(block_on(core.sync_now()).unwrap().started);
    let (mut most, end) = (0, Instant::now() + Duration::from_secs(120));
    let mut over = false;
    while !over && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        most = most.max(block_on(core.call(|s| Ok(s.mailbox.messages.len()))).unwrap());
        over = drain(&core).iter().any(|e| matches!(e, Event::SyncFinished { .. }));
    }
    assert!(over && most <= 4_000, "{most}");
}

/// What is only here (categories) of a message past the cap.
#[test]
fn a_message_with_a_category_only_this_phone_knows_does_not_leave() {
    let (imap, smtp) = servers(vec![long(1, "Ancient", now() - 400 * DAY)]);
    let (core, _) = core();
    added(&core, &imap, &smtp);
    round(&core);
    let id = id_of(&core, "Ancient");
    block_on(core.call(move |s| {
        s.mailbox.message_mut(id).unwrap().categories.push("Project".into());
        *s = Session::at(s.mailbox.clone(), now(), 0);
        s.mailbox.device_limits.as_mut().unwrap().messages = 2_000;
        let folder = s.mailbox.accounts.first().and_then(|a| s.mailbox.folder_of_kind(a.id, FolderKind::Inbox)).unwrap();
        for _ in 0..2_000 {
            s.mailbox.add_message(mailcraft_model::Message { folder, received: now(), ..Default::default() }).unwrap();
        }
        s.run("account.trimDevice", &json!({})).map_err(crate::CoreError::from)
    }))
    .unwrap();
    assert!(block_on(core.call(move |s| Ok(s.mailbox.message(id).is_some()))).unwrap());
}

/// The clock's round of a process that starts with no password kept says nothing to the app.
#[test]
fn a_missing_password_is_told_after_a_restart() {
    let (imap, smtp) = servers(Vec::new());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    block_on(core.forget_sign_ins()).unwrap();
    let _ = drain(&core);
    block_on(core.call(|s| {
        s.prefs.sync_minutes = 1;
        Ok(())
    }))
    .unwrap();
    let mut all = Vec::new();
    for _ in 0..200 {
        core.enqueue_tick();
        std::thread::sleep(Duration::from_millis(10));
        all.extend(drain(&core));
    }
    assert!(all.iter().any(|e| matches!(e, Event::SignInNeeded { account: a } if *a == account)));
}

/// A rule that moves new mail into another account's folder (its condition is in the header).
#[test]
fn a_rule_into_another_account_acts_once_the_message_is_whole() {
    let (imap, smtp) = servers(vec![arrived(1, "", "First", now() - DAY, "Hello")]);
    let (core, platform) = core();
    added(&core, &imap, &smtp);
    round(&core);
    let local = block_on(core.call(|s| {
        let a = s.mailbox.accounts.first().unwrap().id;
        Ok(s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap())
    }))
    .unwrap();
    run(
        &core,
        "rules.add",
        json!({"name": "Out", "server": false, "conditions": [{"type": "subjectContains", "value": "Late"}], "actions": [{"type": "moveTo", "value": local}]}),
    );
    imap.world().mailboxes[0].messages.push(long(2, "Late", now()));
    round(&core);
    let place = |core: &Core| {
        block_on(core.call(|s| Ok(s.mailbox.messages.values().find(|m| m.subject == "Late").map(|m| (m.folder, m.unfetched))))).unwrap()
    };
    *platform.net.lock().unwrap() = NetworkKind::Online { metered: false, data_saving: false };
    for _ in 0..100 {
        core.enqueue_tick();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(place(&core), Some((local, false)));
}

/// Cancel while the servers are asked: does the password still go to the outgoing server?
#[test]
fn cancelling_the_check_sends_the_password_no_further() {
    let (imap, smtp) = servers(Vec::new());
    imap.world().drip_on = Some(("LOGIN".into(), Duration::from_millis(20)));
    let (core, _) = core();
    let form = setup(&core, &imap, &smtp);
    {
        let mut call = Box::pin(core.add_mail_account(form, "Ada".into(), PASSWORD.into(), DownloadSettings::default()));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let end = Instant::now() + Duration::from_secs(10);
        while !imap.world().log.iter().any(|l| l.contains("LOGIN")) && Instant::now() < end {
            assert!(call.as_mut().poll(&mut cx).is_pending());
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!((accounts(&core), smtp.world().connections), (0, 0));
}

/// Both servers took the password and the owner cancels before the account is added, then after it:
/// nothing of it is there, or all of it is.
#[test]
fn a_cancel_and_the_adding_never_both_happen() {
    for cancelled_first in [true, false] {
        let (imap, smtp) = servers(Vec::new());
        imap.world().drip_on = Some(("LOGIN".into(), Duration::from_millis(5)));
        let (core, platform) = core();
        let form = setup(&core, &imap, &smtp);
        let mut call = Box::pin(core.add_mail_account(form, "Ada".into(), PASSWORD.into(), DownloadSettings::default()));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        // (The session is busy with something else from the moment the servers are asked.)
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let mut wait = Some(wait);
        let end = Instant::now() + Duration::from_secs(20);
        while !smtp.world().log.iter().any(|l| l.contains("AUTH")) && Instant::now() < end {
            assert!(call.as_mut().poll(&mut cx).is_pending());
            if imap.world().log.iter().any(|l| l.contains("LOGIN"))
                && let Some(wait) = wait.take()
            {
                let core = core.clone();
                std::thread::spawn(move || {
                    block_on(core.call(move |_| {
                        let _ = wait.recv_timeout(Duration::from_secs(20));
                        Ok(())
                    }))
                });
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(wait.is_none());
        // The check ends, and the adding is put in line.
        std::thread::sleep(Duration::from_millis(500));
        assert!(call.as_mut().poll(&mut cx).is_pending());
        if cancelled_first {
            drop(call);
            go.send(()).unwrap();
        } else {
            go.send(()).unwrap();
            eventually("the adding", || accounts(&core) == 1);
            drop(call);
        }
        let there = usize::from(!cancelled_first);
        assert_eq!((accounts(&core), secrets(&platform).len()), (there, there));
    }
}

/// The app opens after the password was forgotten, or in a new process, with no round yet: the
/// status alone says so, and stops once the password is there again.
#[test]
fn the_status_says_which_account_needs_its_password_before_any_round() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    assert!(block_on(core.sync_status()).unwrap().needs_sign_in.is_empty());
    let mailbox = block_on(core.call(|s| Ok(s.mailbox.clone()))).unwrap();
    let start = || {
        let make = || {
            let mut s = Session::at(mailbox, now(), 0);
            s.prefs.sync_minutes = 0;
            s
        };
        Core::start_with(platform.clone(), make, SendReceive::with_runner(|_| panic!("Microsoft was asked"))).unwrap()
    };
    let later = start();
    assert!(block_on(later.sync_status()).unwrap().needs_sign_in.is_empty(), "the store has it");
    platform.secrets.kept.lock().unwrap().clear();
    assert_eq!(block_on(later.sync_status()).unwrap().needs_sign_in, [account]);
    assert!(matches!(block_on(later.enter_password(account, PASSWORD.into())).unwrap(), MailAccountOutcome::Ready { .. }));
    assert!(block_on(later.sync_status()).unwrap().needs_sign_in.is_empty());
}

/// Mail the phone doesn't keep is said, never missing in silence.
#[test]
fn a_folder_with_more_mail_on_the_server_says_so() {
    let (imap, smtp) = servers((1..=8).map(|uid| arrived(uid, "\\Seen", &format!("M{uid}"), now() - DAY, "Hello")).collect());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    block_on(core.call(|s| {
        s.prefs.sync_limit = 5;
        Ok(())
    }))
    .unwrap();
    let more = || {
        let folders = block_on(core.folders(account)).unwrap().folders;
        folders.into_iter().filter(|f| f.more_on_server).map(|f| f.kind).collect::<Vec<String>>()
    };
    assert!(more().is_empty(), "nothing was read yet");
    round(&core);
    assert_eq!(more(), ["inbox"]);
    // (One that waits to be deleted there is not mail that is missing.)
    block_on(core.call(|s| {
        s.prefs.sync_limit = 0;
        Ok(())
    }))
    .unwrap();
    round(&core);
    assert!(more().is_empty());
    run(&core, "mail.delete", json!({"id": id_of(&core, "M8")}));
    assert!(more().is_empty());
}

/// The app is killed during a first download: what had come is on the phone, and the next run goes
/// on from there instead of starting over.
#[test]
fn a_first_download_that_is_killed_goes_on_where_it_was() {
    let mail = (1..=400).map(|uid| arrived(uid, "\\Seen", &format!("M{uid}"), now() - DAY, "Hello")).collect();
    let (imap, smtp) = servers(mail);
    let dirs = [0, 1].map(|n| std::env::temp_dir().join(format!("mc-killed-{}-{n}", std::process::id())));
    for dir in &dirs {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
    }
    let platform = FakePlatform::new();
    let open = |dir: &std::path::Path| {
        let make = |keep: Option<&crate::keep::Keep>| {
            let mut s = Session::at(keep.unwrap().open(), now(), 0);
            s.prefs.sync_minutes = 0;
            crate::limits::settle(&mut s, None);
            s
        };
        Core::start_stored(platform.clone(), make, SendReceive::new(), Some(dir.to_str().unwrap().to_string()), &[]).unwrap()
    };
    let count = |core: &Core| block_on(core.call(|s| Ok(s.mailbox.messages.len()))).unwrap();
    let first = open(&dirs[0]);
    added(&first, &imap, &smtp);
    block_on(first.save_now()).unwrap();
    // Slowly, so that the mailbox is written while the run goes on.
    imap.world().drip_on = Some(("BODY.PEEK[]<0.".into(), Duration::from_micros(40)));
    assert!(block_on(first.sync_now()).unwrap().started);
    let end = Instant::now() + Duration::from_secs(60);
    // What a kill leaves is the folder as it is on the disk.
    let kept = loop {
        assert!(Instant::now() < end, "nothing was written during the run");
        std::thread::sleep(Duration::from_millis(250));
        let _ = std::fs::remove_dir_all(&dirs[1]);
        copy(&dirs[0], &dirs[1]);
        let left = open(&dirs[1]);
        let kept = count(&left);
        if kept > 20 {
            break kept;
        }
    };
    assert!(kept < 400, "{kept}: the run was over already");
    drop(first);
    imap.world().drip_on = None;
    std::thread::sleep(Duration::from_millis(300));
    // How many messages were asked for: one command names many (`UID FETCH 1:50,60 (…`).
    let fetched = || imap.world().log.iter().filter(|l| l.contains("BODY.PEEK[]<0.")).map(|l| asked_for(l)).sum::<usize>();
    let before = fetched();
    let second = open(&dirs[1]);
    round(&second);
    assert_eq!(count(&second), 400);
    assert_eq!(fetched() - before, 400 - kept, "nothing came twice");
    for dir in &dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// How many messages a `UID FETCH` names.
fn asked_for(line: &str) -> usize {
    let set = line.split("UID FETCH ").nth(1).and_then(|rest| rest.split(' ').next()).unwrap();
    set.split(',')
        .map(|part| {
            let (first, last) = part.split_once(':').unwrap_or((part, part));
            last.parse::<usize>().unwrap() - first.parse::<usize>().unwrap() + 1
        })
        .sum()
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let at = to.join(e.file_name());
        // (A file being written goes: another copy is made.)
        if e.path().is_dir() {
            copy(&e.path(), &at);
        } else {
            let _ = std::fs::copy(e.path(), at);
        }
    }
}

#[test]
fn no_address_is_asked_for_and_not_said_to_be_there_already() {
    let (core, _) = core();
    // (As a phone has it: its own folders are an account with no address.)
    assert!(block_on(core.call(|s| Ok(s.mailbox.accounts.iter().any(|a| a.email.is_empty())))).unwrap());
    for typed in ["", "  "] {
        let said = format!("{:?}", block_on(core.find_mail_servers(typed.into())));
        assert!(said.contains("Type your whole e-mail address."), "{said}");
    }
}

// ---- second review ----

fn more_kinds(core: &Core, account: u64) -> Vec<String> {
    block_on(core.folders(account)).unwrap().folders.into_iter().filter(|f| f.more_on_server).map(|f| f.kind).collect()
}

/// A message deleted on the phone goes up in a push-only run: the folder then says the server has
/// more, though nothing is missing.
#[test]
fn r2_a_pushed_delete_does_not_make_the_folder_say_there_is_more() {
    let (imap, smtp) = servers((1..=8).map(|uid| arrived(uid, "\\Seen", &format!("M{uid}"), now() - DAY, "Hello")).collect());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    assert!(more_kinds(&core, account).is_empty());
    run(&core, "mail.delete", json!({"id": id_of(&core, "M8")}));
    let end = Instant::now() + Duration::from_secs(20);
    while imap.world().mailboxes[0].messages.len() == 8 && Instant::now() < end {
        core.enqueue_tick();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(imap.world().mailboxes[0].messages.len(), 7, "pushed");
    while !block_on(core.call(|s| Ok(s.mailbox.pending.is_empty()))).unwrap() && Instant::now() < end {
        core.enqueue_tick();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(block_on(core.call(|s| Ok(s.mailbox.pending.is_empty()))).unwrap());
    assert!(more_kinds(&core, account).is_empty(), "{:?}", more_kinds(&core, account));
}

/// The background worker starts a new process nearly every time: is the wait still there?
#[test]
fn r2_the_wait_after_an_unclear_no_outlives_the_process() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    added(&core, &imap, &smtp);
    // The owner changed the password; the server says no without a code, as Exchange and Courier do.
    imap.world().password_replies = vec!["NO LOGIN failed.".into(); 50];
    round(&core);
    let mailbox = block_on(core.call(|s| Ok(s.mailbox.clone()))).unwrap();
    drop(core);
    let tries = || imap.world().log.iter().filter(|l| l.contains("LOGIN") || l.contains("AUTHENTICATE")).count();
    let before = tries();
    for _ in 0..4 {
        let mailbox = mailbox.clone();
        let make = move || {
            let mut s = Session::at(mailbox, now(), 0);
            s.prefs.sync_minutes = 0;
            s
        };
        let later = Core::start_with(platform.clone(), make, SendReceive::with_runner(|_| panic!("Microsoft was asked"))).unwrap();
        let _ = block_on(later.background_sync(5_000));
    }
    assert_eq!(tries() - before, 0, "the password was shown again by each new process");
}

/// The outgoing server says no without judging the password: what is told of it after the next quiet run.
#[test]
fn r2_mail_held_by_an_outgoing_wait_is_still_said() {
    let (imap, smtp) = servers(Vec::new());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    smtp.world().refused_sign_in = "550 5.7.1 Too many tries".into();
    block_on(core.call(move |s| {
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        s.mailbox
            .add_message(mailcraft_model::Message {
                account,
                folder,
                to: vec![mailcraft_model::Address::new("Bob", "bob@example.org")],
                subject: "Waiting".into(),
                ..Default::default()
            })
            .map(|_| ())
            .map_err(|_| crate::CoreError::Internal)
    }))
    .unwrap();
    round(&core);
    let said = block_on(core.sync_status()).unwrap().messages;
    assert!(said.iter().any(|m| m.contains("Too many tries")), "{said:?}");
    let _ = block_on(core.background_sync(5_000));
    let said = block_on(core.sync_status()).unwrap().messages;
    assert!(!said.is_empty(), "mail waits in the Outbox and nothing says why");
}

/// The password was changed and the server gives no code: is the owner asked?
#[test]
fn r2_a_changed_password_on_a_server_without_codes_is_asked_for() {
    let (imap, smtp) = servers(Vec::new());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    imap.world().password_replies = vec!["NO LOGIN failed.".into(); 50];
    for _ in 0..3 {
        round(&core);
    }
    assert_eq!(block_on(core.sync_status()).unwrap().needs_sign_in, [account]);
}

/// Everything of that state is saved with the mailbox: a server that puts the password in its answer
/// puts it in no file.
#[test]
fn what_is_kept_of_a_refusal_never_has_the_password() {
    let (imap, smtp) = servers(Vec::new());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    imap.world().password_replies = vec![format!("NO no user with {PASSWORD}")];
    round(&core);
    let (kept, said) = block_on(core.call(move |s| {
        let said = s.sign_in_trouble(account, false).map(|w| w.said.clone());
        Ok((serde_json::to_string(&s.mailbox).unwrap(), said))
    }))
    .unwrap();
    assert!(said.is_some_and(|w| w.contains("no user with")) && !kept.contains(PASSWORD));
    let status = block_on(core.sync_status()).unwrap();
    assert!(!format!("{status:?}").contains(PASSWORD) && status.accounts[0].password_said.contains("no user with"));
}

/// The owner's own request goes at once; a password typed again ends it all.
#[test]
fn the_owner_s_try_goes_at_once_and_a_busy_server_asks_for_nothing() {
    let (imap, smtp) = servers(Vec::new());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let tries = || imap.world().log.iter().filter(|l| l.contains("LOGIN") || l.contains("AUTHENTICATE")).count();
    imap.world().password_replies = vec!["NO [UNAVAILABLE] Try later".into(), "NO LOGIN failed.".into()];
    let before = tries();
    round(&core);
    let status = block_on(core.sync_status()).unwrap();
    assert!(status.needs_sign_in.is_empty() && status.accounts[0].password_said.is_empty() && !status.messages.is_empty(), "{status:?}");
    let _ = block_on(core.background_sync(5_000));
    assert_eq!(tries() - before, 1, "nothing by itself");
    round(&core);
    assert_eq!(tries() - before, 2, "the owner's");
    assert_eq!(block_on(core.sync_status()).unwrap().needs_sign_in, [account]);
    assert!(matches!(block_on(core.enter_password(account, PASSWORD.into())).unwrap(), MailAccountOutcome::Ready { .. }));
    assert!(block_on(core.sync_status()).unwrap().needs_sign_in.is_empty());
    assert!(block_on(core.background_sync(5_000)).unwrap().ran, "and nothing waits");
}

/// Two accounts: the round of one says nothing of the other, and takes nothing away from it.
#[test]
fn each_account_keeps_its_own_trouble() {
    let (imap, smtp) = servers(Vec::new());
    let (core, _) = core();
    let (imap_b, smtp_b) = servers(Vec::new());
    (imap_b.world().user, smtp_b.world().user) = ("bea@example.org".into(), "bea@example.org".into());
    let mut form = setup(&core, &imap_b, &smtp_b);
    let ada = added(&core, &imap, &smtp);
    (form.email, form.username) = ("bea@example.org".into(), "bea@example.org".into());
    let MailAccountOutcome::Ready { account: bea } = add(&core, form, PASSWORD) else { panic!("not added") };
    imap.world().password_replies = vec!["NO [LIMIT] Ada's is full".into()];
    imap_b.world().password_replies = vec!["NO [LIMIT] Bea's is full".into()];
    round(&core);
    let of = |core: &Core, account: u64| {
        let status = block_on(core.sync_status()).unwrap();
        status.accounts.into_iter().find(|a| a.account == account).map(|a| a.messages.join("|")).unwrap_or_default()
    };
    assert!(of(&core, ada).contains("Ada's") && !of(&core, ada).contains("Bea's") && of(&core, bea).contains("Bea's"));
    // Bea's wait is over, and her server lets her in: Ada's trouble stays, hers goes.
    block_on(core.call(move |s| {
        s.end_sign_in_wait(bea, false);
        Ok(())
    }))
    .unwrap();
    assert!(block_on(core.background_sync(5_000)).unwrap().ran);
    assert!(of(&core, ada).contains("Ada's") && of(&core, bea).is_empty(), "{:?}", block_on(core.sync_status()));
}

/// What the phone lets go of is on the server, and said to be; a message given up on isn't more mail.
#[test]
fn there_is_more_on_the_server_when_mail_left_the_phone_and_not_when_it_was_moved() {
    let (imap, smtp) = servers((1..=8).map(|uid| arrived(uid, "\\Seen", &format!("M{uid}"), now() - DAY, "Hello")).collect());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let trash = block_on(core.call(move |s| Ok(s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap()))).unwrap();
    run(&core, "mail.move", json!({"ids": [id_of(&core, "M8")], "folder": trash}));
    assert!(more_kinds(&core, account).is_empty());
    round(&core);
    round(&core);
    assert!(more_kinds(&core, account).is_empty(), "moved");
    let old = arrived(9, "\\Seen", "Old", now() - 4_000 * DAY, "Hello");
    imap.world().mailboxes[0].messages.push(old);
    round(&core);
    round(&core);
    let there = block_on(core.call(|s| Ok(s.mailbox.messages.values().any(|m| m.subject == "Old")))).unwrap();
    assert_eq!(more_kinds(&core, account).is_empty(), there, "older than the phone keeps");
}

// ---- third review ----

/// While the incoming server turns the sign-in away, neither a download in the background nor a
/// background run shows it the password again, and what the owner sends still goes.
#[test]
fn only_the_outgoing_server_is_asked_while_the_incoming_one_says_no() {
    let (imap, smtp) = servers(vec![long(1, "Recent", now() - DAY)]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let no = mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true };
    block_on(core.call(move |s| {
        s.note_sign_in_no(account, false, &no);
        Ok(())
    }))
    .unwrap();
    *platform.net.lock().unwrap() = NetworkKind::Online { metered: false, data_saving: false };
    let connections = imap.world().connections;
    for _ in 0..20 {
        core.enqueue_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = block_on(core.background_sync(5_000));
    assert_eq!(imap.world().connections, connections);
    let delivered = smtp.world().delivered.len();
    block_on(core.call(move |s| {
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let to = vec![mailcraft_model::Address::new("Bob", "bob@example.org")];
        let m = mailcraft_model::Message { account, folder, to, subject: "Goes".into(), ..Default::default() };
        s.mailbox.add_message(m).map(|_| ()).map_err(|_| crate::CoreError::Internal)
    }))
    .unwrap();
    let _ = block_on(core.background_sync(5_000));
    assert_eq!((smtp.world().delivered.len(), imap.world().connections), (delivered + 1, connections));
    let status = block_on(core.sync_status()).unwrap();
    assert!(status.messages.iter().any(|m| m.contains("LOGIN failed.")), "{:?}", status.messages);
}

/// The owner puts the password right while a message is fetched with the old one: that no isn't to it.
#[test]
fn a_password_typed_during_a_download_does_not_wait_for_the_old_one_s_sake() {
    let (imap, smtp) = servers(vec![long(1, "Recent", now() - DAY)]);
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let gate = Arc::new(std::sync::Barrier::new(2));
    imap.world().greeting_barrier_after_first = Some(gate.clone());
    imap.world().password_replies = vec!["NO LOGIN failed.".into(); 2];
    let recent = id_of(&core, "Recent");
    assert_eq!(block_on(core.open_message(recent)).unwrap(), OpenState::Fetching);
    block_on(core.call(move |s| {
        s.password_typed(account, false);
        Ok(())
    }))
    .unwrap();
    gate.wait();
    until(&core, |e| matches!(e, Event::FetchFailed { .. }));
    assert!(block_on(core.call(move |s| Ok(s.sign_in_trouble(account, false).is_none()))).unwrap());
    // The same with nothing typed meanwhile.
    block_on(core.open_message(recent)).unwrap();
    gate.wait();
    until(&core, |e| matches!(e, Event::FetchFailed { .. }));
    assert!(block_on(core.call(move |s| Ok(s.sign_in_trouble(account, false).is_some()))).unwrap());
}

// ---- what costs a password, or keeps one ----

/// A set-up whose password the store won't keep leaves everything as it was, the steps to undo and to
/// do again among it.
#[test]
fn a_set_up_that_fails_at_the_store_costs_no_step_to_undo() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let form = setup(&core, &imap, &smtp);
    for name in ["Plans", "Notes"] {
        run(&core, "folder.new", json!({"name": name}));
    }
    run(&core, "edit.undo", json!({}));
    let state = |core: &Core| block_on(core.call(|s| Ok((s.mailbox.clone(), s.undo_label(), s.redo_label())))).unwrap();
    let before = state(&core);
    assert!(before.1.is_some() && before.2.is_some());
    platform.secrets.refuse.store(true, Ordering::Relaxed);
    assert!(matches!(add(&core, form, PASSWORD), MailAccountOutcome::Failed { .. }));
    assert!(state(&core) == before);
    let folders = |core: &Core| {
        let named = |f: &&mailcraft_model::Folder| ["Plans", "Notes"].contains(&f.name.as_str());
        block_on(core.call(move |s| Ok(s.mailbox.folders.iter().filter(named).count()))).unwrap()
    };
    run(&core, "edit.redo", json!({}));
    assert_eq!(folders(&core), 2);
    for left in [1, 0] {
        run(&core, "edit.undo", json!({}));
        assert_eq!(folders(&core), left);
    }
}

/// An outgoing server that takes no password never said yes to it.
#[test]
fn an_outgoing_server_that_never_took_the_password_is_not_checked() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let form = setup(&core, &imap, &smtp);
    smtp.world().auth = false;
    let answer = add(&core, form.clone(), PASSWORD);
    assert!(matches!(&answer, MailAccountOutcome::Failed { reason } if reason.contains("sign-in")), "{answer:?}");
    assert_eq!((accounts(&core), secrets(&platform).len()), (0, 0));
    smtp.world().auth = true;
    let account = added(&core, &imap, &smtp);
    smtp.world().auth = false;
    // (Typed again it is kept: the incoming server took it, and mail comes in.)
    let again = |password: &str| block_on(core.enter_password(account, password.into())).unwrap();
    assert_eq!(again(PASSWORD), MailAccountOutcome::Ready { account });
    // One the owner said takes mail without a sign-in is not asked for one.
    run(&core, "account.edit", json!({"id": account, "outgoingWithoutSignIn": true}));
    assert_eq!(again(PASSWORD), MailAccountOutcome::Ready { account });
    // Nor is one with a sign-in of its own shown the account's password.
    smtp.world().auth = true;
    run(&core, "account.edit", json!({"id": account, "outgoingWithoutSignIn": false, "outgoingOwnSignIn": true, "outgoingUsername": "relay"}));
    let asked = smtp.world().connections;
    assert_eq!(again(PASSWORD), MailAccountOutcome::Ready { account });
    assert_eq!(smtp.world().connections, asked);
}

/// The store fails as a password is replaced: the one before stays kept, for the next start too.
#[test]
fn a_replacement_that_is_not_kept_leaves_the_password_before_it() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    imap.world().password = "the new one".into();
    smtp.world().password = "the new one".into();
    platform.secrets.refuse.store(true, Ordering::Relaxed);
    let answer = block_on(core.enter_password(account, "the new one".into())).unwrap();
    assert!(matches!(answer, MailAccountOutcome::Failed { .. }), "{answer:?}");
    assert_eq!(secrets(&platform), [PASSWORD]);
}

/// The store can't be read for a moment as a message is opened: once one comes, nobody is asked for
/// the password any more.
#[test]
fn a_message_that_comes_takes_back_the_question_for_the_password() {
    let (imap, smtp) = servers(vec![long(1, "Recent", now() - DAY)]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let recent = id_of(&core, "Recent");
    core.sync.lock().needs_sign_in.insert(account);
    assert_eq!(block_on(core.sync_status()).unwrap().needs_sign_in, [account]);
    assert_eq!(block_on(core.open_message(recent)).unwrap(), OpenState::Fetching);
    until(&core, |e| matches!(e, Event::MessageFetched { .. }));
    assert!(block_on(core.sync_status()).unwrap().needs_sign_in.is_empty());
    assert_eq!(secrets(&platform), [PASSWORD]);
}

/// The owner types the password while a message is still being fetched, and both servers take it: the
/// fetch's older no costs nothing, and the message comes.
#[test]
fn a_fetch_refused_before_the_password_was_typed_again_does_not_cost_it() {
    let (imap, smtp) = servers(vec![long(1, "Recent", now() - DAY)]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (wait, real) = (Mutex::new(Some(wait)), crate::fetch::real_runner());
    core.sync.set_fetch_runner(Arc::new(move |access, work, flag| {
        let Some(wait) = wait.lock().unwrap().take() else { return real(access, work, flag) };
        let _ = wait.recv_timeout(Duration::from_secs(20));
        let refused = mailcraft_model::sync::GraphFetchResult { account, auth_refused: true, ..Default::default() };
        crate::fetch::FetchDone { answer: Some(crate::fetch::Answer::Messages(refused)), renewal: Default::default() }
    }));
    let recent = id_of(&core, "Recent");
    assert_eq!(block_on(core.open_message(recent)).unwrap(), OpenState::Fetching);
    assert_eq!(block_on(core.enter_password(account, PASSWORD.into())).unwrap(), MailAccountOutcome::Ready { account });
    go.send(()).unwrap();
    let events = until(&core, |e| matches!(e, Event::MessageFetched { .. } | Event::FetchFailed { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::MessageFetched { message } if *message == recent)), "{events:?}");
    assert!(!events.iter().any(|e| matches!(e, Event::SignInNeeded { .. })), "{events:?}");
    assert_eq!(secrets(&platform), [PASSWORD]);
}

/// The same for a round the app starts by itself while another account runs: put in that round's
/// line, it is still nobody's asking, so the wait stays and only what waits to go goes.
#[test]
fn a_round_of_the_apps_that_joins_another_keeps_the_wait() {
    let (imap, smtp) = servers(Vec::new());
    let (imap_b, smtp_b) = servers(Vec::new());
    (imap_b.world().user, smtp_b.world().user) = ("bea@example.org".into(), "bea@example.org".into());
    let (core, _) = core();
    let mut form = setup(&core, &imap_b, &smtp_b);
    let ada = added(&core, &imap, &smtp);
    (form.email, form.username) = ("bea@example.org".into(), "bea@example.org".into());
    let MailAccountOutcome::Ready { account: bea } = add(&core, form, PASSWORD) else { panic!("not added") };
    round(&core);
    let no = mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true };
    block_on(core.call(move |s| {
        s.note_sign_in_no(bea, false, &no);
        let folder = s.mailbox.folder_of_kind(bea, FolderKind::Outbox).unwrap();
        let to = vec![mailcraft_model::Address::new("Bob", "bob@example.org")];
        let m = mailcraft_model::Message { account: bea, folder, to, subject: "Goes".into(), ..Default::default() };
        s.mailbox.add_message(m).map(|_| ()).map_err(|_| crate::CoreError::Internal)
    }))
    .unwrap();
    let (asked, delivered) = (imap_b.world().connections, smtp_b.world().delivered.len());
    // Ada's run stands at her server's greeting.
    let gate = Arc::new(std::sync::Barrier::new(2));
    imap.world().greeting_barrier_after_first = Some(gate.clone());
    let before = imap.world().connections;
    assert!(block_on(core.refresh_mail(Some(ada))).unwrap().started);
    eventually("her server is asked", || imap.world().connections > before);
    imap.world().greeting_barrier_after_first = None;
    assert!(block_on(core.sync_keeping_holds()).unwrap().started);
    gate.wait();
    eventually("what waits to go goes", || {
        core.enqueue_tick();
        smtp_b.world().delivered.len() == delivered + 1
    });
    block_on(core.mail_in(None)).unwrap();
    assert_eq!(imap_b.world().connections, asked, "the incoming server isn't shown the password");
    assert!(block_on(core.call(move |s| Ok(s.sign_in_trouble(bea, false).is_some()))).unwrap());
}

/// A rule that copies new mail within its account: once the message is here whole, and once.
#[test]
fn a_rule_that_copies_within_the_account_acts_once_the_message_is_whole() {
    let (imap, smtp) = servers(vec![arrived(1, "", "First", now() - DAY, "Hello")]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let archive = block_on(core.call(move |s| Ok(s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap()))).unwrap();
    run(
        &core,
        "rules.add",
        json!({"name": "Keep", "server": false, "conditions": [{"type": "subjectContains", "value": "Late"}], "actions": [{"type": "copyTo", "value": archive}]}),
    );
    imap.world().mailboxes[0].messages.push(long(2, "Late", now()));
    round(&core);
    assert!(listed(&core, FolderKind::Archive).is_empty(), "only its start is here");
    *platform.net.lock().unwrap() = NetworkKind::Online { metered: false, data_saving: false };
    eventually("the copy is made", || {
        core.enqueue_tick();
        !listed(&core, FolderKind::Archive).is_empty()
    });
    round(&core);
    assert_eq!(listed(&core, FolderKind::Archive), [("Late".to_string(), false)]);
}

// ---- a run that brings no mail, and a no from the outgoing server alone ----

/// Asked for mail while the account's run only tells the server what changed here: a run that reads the
/// folders follows it.
#[test]
fn mail_asked_for_during_a_run_that_only_tells_the_server_still_comes() {
    for owner in [true, false] {
        let (imap, smtp) = servers(vec![arrived(1, "", "One", now() - DAY, "Hello")]);
        let (core, _) = core();
        let account = added(&core, &imap, &smtp);
        round(&core);
        let gate = Arc::new(std::sync::Barrier::new(2));
        imap.world().greeting_barrier_after_first = Some(gate.clone());
        let before = imap.world().connections;
        block_on(core.call(move |s| Ok(s.driver.round.queue_pushes(&[account])))).unwrap();
        eventually("the server is told", || {
            core.enqueue_tick();
            imap.world().connections > before
        });
        imap.world().greeting_barrier_after_first = None;
        imap.world().mailboxes[0].messages.push(arrived(2, "", "Two", now(), "Hello"));
        if owner {
            assert!(block_on(core.refresh_mail(Some(account))).unwrap().started);
        } else {
            assert!(block_on(core.sync_keeping_holds()).unwrap().started);
        }
        gate.wait();
        block_on(core.mail_in(None)).unwrap();
        assert_eq!(listed(&core, FolderKind::Inbox).len(), 2, "asked by the owner: {owner}");
    }
}

/// The owner pulls while a run only sends, its incoming server waiting: that server is asked.
#[test]
fn a_pull_during_a_run_that_only_sends_asks_the_incoming_server() {
    let (imap, smtp) = servers(Vec::new());
    let (core, _) = core();
    let account = added(&core, &imap, &smtp);
    round(&core);
    let no = mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true };
    block_on(core.call(move |s| {
        s.note_sign_in_no(account, false, &no);
        Ok(())
    }))
    .unwrap();
    waits_in_the_outbox(&core, account);
    // (Both on the session's thread, so that the pull comes before the run's answer is taken in.)
    let (sync, before) = (core.sync.clone(), imap.world().connections);
    let running = block_on(core.call(move |s| {
        sync.tick(s);
        let quiet = sync.ask(s, None, false, None).started;
        sync.tick(s);
        Ok((quiet, sync.ask(s, None, true, Some(account)).started))
    }))
    .unwrap();
    assert_eq!(running, (true, true));
    block_on(core.mail_in(None)).unwrap();
    assert!(imap.world().connections > before, "the owner's request goes at once");
    assert!(block_on(core.call(move |s| Ok(s.sign_in_trouble(account, false).is_none()))).unwrap());
}

/// A message of `account`'s that goes with its next run.
fn waits_in_the_outbox(core: &Core, account: u64) {
    block_on(core.call(move |s| {
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let to = vec![mailcraft_model::Address::new("Bob", "bob@example.org")];
        let m = mailcraft_model::Message { account, folder, to, subject: "Goes".into(), ..Default::default() };
        s.mailbox.add_message(m).map(|_| ()).map_err(|_| crate::CoreError::Internal)
    }))
    .unwrap();
}

/// The outgoing server calls the password wrong that the incoming one takes: mail goes on coming, only
/// sending waits, and why is said, once.
#[test]
fn an_outgoing_no_to_a_password_the_incoming_server_takes_stops_only_sending() {
    let (imap, smtp) = servers(vec![arrived(1, "", "One", now() - DAY, "Hello")]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    smtp.world().refused_sign_in = format!("535 5.7.139 {}", "sending is switched off for this mailbox ".repeat(9));
    waits_in_the_outbox(&core, account);
    round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox).len(), 1);
    assert_eq!(secrets(&platform), [PASSWORD]);
    let status = block_on(core.sync_status()).unwrap();
    assert!(status.needs_sign_in.is_empty(), "{status:?}");
    assert_eq!(status.messages.iter().filter(|m| m.contains("switched off")).count(), 1, "{:?}", status.messages);
    imap.world().mailboxes[0].messages.push(arrived(2, "", "Two", now(), "Hello"));
    round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox).len(), 2);

    // The password is changed: the new one, which the incoming server takes, is kept.
    imap.world().password = "the new one".into();
    round(&core);
    assert!(secrets(&platform).is_empty());
    assert!(matches!(block_on(core.enter_password(account, PASSWORD.into())).unwrap(), MailAccountOutcome::PasswordRefused { .. }));
    assert_eq!(block_on(core.enter_password(account, "the new one".into())).unwrap(), MailAccountOutcome::Ready { account });
    assert_eq!(secrets(&platform), ["the new one"]);
    let status = block_on(core.sync_status()).unwrap();
    assert!(status.needs_sign_in.is_empty() && status.messages.iter().any(|m| m.contains("switched off")), "{status:?}");
    imap.world().mailboxes[0].messages.push(arrived(3, "", "Three", now(), "Hello"));
    round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox).len(), 3);
}

/// An outgoing server that is only busy says nothing of the password the incoming one took: it is kept
/// too, and an account isn't added on it.
#[test]
fn a_busy_outgoing_server_does_not_cost_the_password_typed_again() {
    let (imap, smtp) = servers(vec![arrived(1, "", "One", now() - DAY, "Hello")]);
    let (core, platform) = core();
    smtp.world().busy_sign_in = true;
    assert!(matches!(add(&core, setup(&core, &imap, &smtp), PASSWORD), MailAccountOutcome::Failed { .. }));
    assert_eq!((accounts(&core), secrets(&platform).len()), (0, 0));
    smtp.world().busy_sign_in = false;
    let account = added(&core, &imap, &smtp);
    waits_in_the_outbox(&core, account);
    imap.world().password = "the new one".into();
    smtp.world().busy_sign_in = true;
    assert_eq!(block_on(core.enter_password(account, "the new one".into())).unwrap(), MailAccountOutcome::Ready { account });
    assert_eq!(secrets(&platform), ["the new one"]);
    let status = block_on(core.sync_status()).unwrap();
    assert!(status.needs_sign_in.is_empty() && status.messages.iter().any(|m| m.contains("Temporary")), "{status:?}");
    round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox).len(), 1);
}

/// What the servers said is about the sign-in they were asked with: not about another outgoing one.
#[test]
fn a_check_is_not_about_another_outgoing_sign_in() {
    let before = mailcraft_model::Account { id: 1, email: "ada@example.org".into(), kind: mailcraft_model::AccountKind::Imap, ..Default::default() };
    assert!(checked_as(&before, &mailcraft_model::Account { display_name: "Ada".into(), ..before.clone() }));
    for now in [
        mailcraft_model::Account { outgoing_username: "relay".into(), ..before.clone() },
        mailcraft_model::Account { outgoing_own_sign_in: true, ..before.clone() },
        mailcraft_model::Account { outgoing_without_sign_in: true, ..before.clone() },
    ] {
        assert!(!checked_as(&before, &now));
    }
}

/// The outgoing server can't be reached, as where a network blocks its port: the password the
/// incoming one took is kept all the same, and nothing waits for a no that was never said.
#[test]
fn an_outgoing_server_out_of_reach_does_not_cost_the_password_typed_again() {
    let (imap, smtp) = servers(vec![arrived(1, "", "One", now() - DAY, "Hello")]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    imap.world().password = "the new one".into();
    drop(smtp);
    assert_eq!(block_on(core.enter_password(account, "the new one".into())).unwrap(), MailAccountOutcome::Ready { account });
    assert_eq!(secrets(&platform), ["the new one"]);
    assert!(block_on(core.call(move |s| Ok(s.sign_in_trouble(account, true).is_none()))).unwrap());
    round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox).len(), 1);
}

/// The outgoing server says 535 while the incoming one can't be reached: nobody said that the
/// password is wrong, so it stays, and mail comes once that server is back.
#[test]
fn an_outgoing_no_while_the_incoming_server_says_nothing_keeps_the_password() {
    let (imap, smtp) = servers(vec![arrived(1, "", "One", now() - DAY, "Hello")]);
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    smtp.world().refused_sign_in = "535 5.7.139 sending is switched off".into();
    waits_in_the_outbox(&core, account);
    imap.world().password_replies = vec!["NO [UNAVAILABLE] Try later".into()];
    round(&core);
    assert_eq!(secrets(&platform), [PASSWORD]);
    round(&core);
    assert_eq!(listed(&core, FolderKind::Inbox).len(), 1);
    assert!(block_on(core.sync_status()).unwrap().needs_sign_in.is_empty());
}

/// With no incoming server to take it, a password the outgoing one refuses is not kept.
#[test]
fn a_refused_password_is_not_kept_for_an_account_that_only_sends() {
    let (imap, smtp) = servers(Vec::new());
    let (core, platform) = core();
    let account = added(&core, &imap, &smtp);
    block_on(core.call(move |s| {
        s.mailbox.account_mut(account).map_err(|_| crate::CoreError::Internal)?.incoming = None;
        Ok(())
    }))
    .unwrap();
    assert!(matches!(block_on(core.enter_password(account, "wrong".into())).unwrap(), MailAccountOutcome::PasswordRefused { .. }));
    assert!(!secrets(&platform).contains(&"wrong".to_string()));
}

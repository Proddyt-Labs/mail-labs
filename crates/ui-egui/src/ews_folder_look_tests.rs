// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder on screen of an Exchange server account read by itself (Q15): after the selection
//! settles and not before, not again within a minute, never while a run is under way, offline,
//! with Send/Receive by itself off, without a password at hand, with a password turned down or a
//! certificate question waiting; quiet, and no round. A run under way is told the folder on
//! screen. The host is a fake that notes every job; every address is invented.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::{EwsMailRequest, EwsMailResult, EwsMessagePage, EwsScope, ServerMessage};
use mailcraft_model::{Account, AccountKind, Address, EwsServer, FolderKind, Id, Mailbox, Message, ServerFolder};
use serde_json::json;

use super::{AGAIN_MS, SETTLE_MS};
use crate::{MailApp, Services};

const EMAIL: &str = "ada@corp.example";
const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";
/// A clock of the tests' own (ms).
const T0: f64 = 1_000_000.0;

/// A job the fake host was given: its request, what it is told is on screen, and the way to end it.
struct Job {
    request: EwsMailRequest,
    on_screen: Arc<Mutex<String>>,
    tx: Sender<EwsMailResult>,
}

type Jobs = Arc<Mutex<Vec<Job>>>;

/// A window with an Exchange server account whose Inbox and folders "Projects" and "Travel" are
/// the server's, a password in memory, Send/Receive by itself on, and a host that keeps each job.
fn window() -> (MailApp, Id, Id, Id, Jobs) {
    let mut app = MailApp::new(Session::empty(), Services::default());
    app.autosave = false;
    app.session.prefs.sync_minutes = 5;
    app.session.driver.set_auto_sync(true);
    let mb = &mut app.session.mailbox;
    let server = EwsServer { url: URL.into(), ..Default::default() };
    let account =
        mb.add_account(Account { name: "Work".into(), email: EMAIL.into(), kind: AccountKind::Exchange, ews: Some(server), ..Default::default() });
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mb.folder_mut(inbox).unwrap().server = Some(ServerFolder { id: "INBOX-ID".into(), ..Default::default() });
    let projects = mb.add_folder(account, None, "Projects").unwrap();
    mb.folder_mut(projects).unwrap().server = Some(ServerFolder { id: "PROJECTS-ID".into(), ..Default::default() });
    let travel = mb.add_folder(account, None, "Travel").unwrap();
    mb.folder_mut(travel).unwrap().server = Some(ServerFolder { id: "TRAVEL-ID".into(), ..Default::default() });
    app.session.view.folder = inbox;
    app.passwords.insert(account, "an invented password".into());
    let jobs: Jobs = Default::default();
    let kept = jobs.clone();
    app.services.ews = Some(Box::new(move |job: crate::ews_mail::EwsJob| -> Receiver<EwsMailResult> {
        let (tx, rx) = channel();
        kept.lock().unwrap().push(Job { request: job.request, on_screen: job.on_screen, tx });
        rx
    }));
    (app, account, projects, travel, jobs)
}

fn count(jobs: &Jobs) -> usize {
    jobs.lock().unwrap().len()
}

/// The run under way ends, as a host ends it: its last piece, taken in.
fn finish(app: &mut MailApp, jobs: &Jobs, account: Id) {
    let last = EwsMailResult { account, email: EMAIL.into(), url: URL.into(), ..Default::default() };
    jobs.lock().unwrap().last().unwrap().tx.send(last).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none(), "the run is over");
}

/// `folder` comes on screen at `at` and stays there: the ticks until a light run could start.
fn show(app: &mut MailApp, folder: Id, at: f64) -> Option<Id> {
    app.session.view.folder = folder;
    assert_eq!(app.folder_look_tick_at(at), None, "nothing at once");
    assert_eq!(app.folder_look_tick_at(at + SETTLE_MS - 100.0), None, "not before it settles");
    app.folder_look_tick_at(at + SETTLE_MS + 10.0)
}

#[test]
fn a_folder_that_stays_on_screen_is_read_quietly_with_the_inbox() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    assert_eq!(count(&jobs), 1);
    {
        let all = jobs.lock().unwrap();
        let job = &all[0];
        assert_eq!(job.request.scope, EwsScope::Light { also: vec!["PROJECTS-ID".into()] });
        assert!(job.request.background && !job.request.list_folders && job.request.directory.is_none());
        assert_eq!(job.on_screen.lock().unwrap().as_str(), "PROJECTS-ID", "the run knows the folder on screen");
    }
    // Quiet: no row of Progress, no word in the status line, and it is no round.
    assert!(app.session.sync_progress.accounts.is_empty(), "{:?}", app.session.sync_progress.accounts.len());
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    assert_eq!(app.session.driver.round.last_auto, 0.0, "the next round comes when it would have");
    assert!(app.session.driver.round.queue.is_empty());
    // Ticks while it runs start nothing more.
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), None);
    assert_eq!(count(&jobs), 1);
}

#[test]
fn arrowing_through_the_folders_starts_nothing_until_one_stays() {
    let (mut app, account, projects, travel, jobs) = window();
    let inbox = app.session.view.folder;
    let mut at = T0;
    for folder in [projects, travel, inbox, projects, travel] {
        app.session.view.folder = folder;
        assert_eq!(app.folder_look_tick_at(at), None);
        at += 400.0;
        assert_eq!(app.folder_look_tick_at(at), None);
        at += 400.0;
    }
    assert_eq!(count(&jobs), 0, "no run for a folder passed over");
    // Travel stays on screen.
    assert_eq!(app.folder_look_tick_at(at + SETTLE_MS), Some(account));
    assert_eq!(jobs.lock().unwrap()[0].request.scope, EwsScope::Light { also: vec!["TRAVEL-ID".into()] });
}

#[test]
fn a_folder_is_not_read_so_again_within_a_minute() {
    let (mut app, account, projects, travel, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    finish(&mut app, &jobs, account);
    // Away and back within the minute: nothing.
    assert_eq!(show(&mut app, travel, T0 + 5_000.0), Some(account));
    finish(&mut app, &jobs, account);
    assert_eq!(show(&mut app, projects, T0 + 10_000.0), None);
    assert_eq!(count(&jobs), 2);
    // Staying there doesn't read it later either; coming back after the minute does.
    assert_eq!(app.folder_look_tick_at(T0 + AGAIN_MS + 30_000.0), None);
    app.session.view.folder = travel;
    let _ = app.folder_look_tick_at(T0 + AGAIN_MS + 31_000.0);
    assert_eq!(show(&mut app, projects, T0 + AGAIN_MS + 32_000.0), Some(account));
    assert_eq!(count(&jobs), 3);
}

/// A light run ends as any run does, and leaves what File › Info says of the folders a whole run
/// couldn't read as it was.
#[test]
fn a_light_run_leaves_the_last_whole_runs_word_on_unreadable_folders() {
    let (mut app, account, projects, _, jobs) = window();
    app.ews_unreadable.insert(account, vec!["Old".into()]);
    assert_eq!(show(&mut app, projects, T0), Some(account));
    finish(&mut app, &jobs, account);
    assert!(app.folder_look.running.is_none());
    assert_eq!(app.ews_unreadable.get(&account), Some(&vec!["Old".to_owned()]));
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
}

#[test]
fn while_another_run_is_under_way_the_folder_waits_and_is_read_after() {
    let (mut app, account, projects, _, jobs) = window();
    let other = app.session.mailbox.add_account(Account {
        name: "Home".into(),
        email: "noor@home.example".into(),
        kind: AccountKind::Exchange,
        ews: Some(EwsServer { url: "https://home.example/EWS/Exchange.asmx".into(), ..Default::default() }),
        ..Default::default()
    });
    app.passwords.insert(other, "another invented password".into());
    app.start_ews_mail(other, true, &json!({})).unwrap();
    assert_eq!(count(&jobs), 1);
    assert_eq!(show(&mut app, projects, T0), None, "a run is under way");
    assert_eq!(app.folder_look_tick_at(T0 + 10_000.0), None);
    let last = EwsMailResult {
        account: other,
        email: "noor@home.example".into(),
        url: "https://home.example/EWS/Exchange.asmx".into(),
        ..Default::default()
    };
    jobs.lock().unwrap()[0].tx.send(last).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none());
    // Still on screen: read now.
    assert_eq!(app.folder_look_tick_at(T0 + 11_000.0), Some(account));
    assert_eq!(count(&jobs), 2);
}

/// A run of the folder's own account under way reads it next (it is told what is on screen), and
/// nothing more is started for it.
#[test]
fn a_run_of_its_own_account_under_way_reads_it_and_nothing_more_starts() {
    let (mut app, account, projects, travel, jobs) = window();
    app.start_ews_mail(account, true, &json!({})).unwrap();
    assert_eq!(jobs.lock().unwrap()[0].request.scope, EwsScope::All);
    assert_eq!(show(&mut app, projects, T0), None);
    assert_eq!(jobs.lock().unwrap()[0].on_screen.lock().unwrap().as_str(), "PROJECTS-ID", "the run is told");
    app.session.view.folder = travel;
    let _ = app.folder_look_tick_at(T0 + 3_000.0);
    assert_eq!(jobs.lock().unwrap()[0].on_screen.lock().unwrap().as_str(), "TRAVEL-ID", "and told again");
    app.session.view.folder = projects;
    let _ = app.folder_look_tick_at(T0 + 4_000.0);
    assert_eq!(app.folder_look_tick_at(T0 + 4_000.0 + SETTLE_MS + 10.0), None);
    // The run reads it to its end.
    let page = EwsMessagePage { folder: "PROJECTS-ID".into(), last: true, afresh: true, state: "P1".into(), ..Default::default() };
    let read = EwsMailResult { account, email: EMAIL.into(), url: URL.into(), partial: true, pages: vec![page], ..Default::default() };
    jobs.lock().unwrap()[0].tx.send(read).unwrap();
    finish(&mut app, &jobs, account);
    assert_eq!(app.folder_look_tick_at(T0 + 20_000.0), None, "it was read by that run");
    assert_eq!(count(&jobs), 1);
    // Another module: no folder on screen, and the runs are told so.
    app.session.view.module = mailcraft_engine::Module::Calendar;
    let _ = app.folder_look_tick_at(T0 + 21_000.0);
    assert!(app.ews_on_screen.lock().unwrap().is_empty());
}

#[test]
fn nothing_is_read_where_the_owner_said_no_or_would_be_asked() {
    type Setup = fn(&mut MailApp, Id);
    let cases: [(&str, Setup); 7] = [
        ("offline", |app, _| app.session.prefs.offline = true),
        ("Send/Receive by itself off", |app, _| app.session.prefs.sync_minutes = 0),
        ("no round by itself", |app, _| app.session.driver.set_auto_sync(false)),
        ("no password at hand", |app, account| {
            app.passwords.remove(&account);
        }),
        ("a password turned down", |app, account| {
            app.ews_password_refused(account, None);
        }),
        ("a certificate question waiting", |app, account| {
            app.ews_certificate.insert(account, "ab".repeat(32));
        }),
        ("a mailbox opened from a file, its servers not confirmed", |app, _| app.unconfirmed = true),
    ];
    for (why, setup) in cases {
        let (mut app, account, projects, _, jobs) = window();
        setup(&mut app, account);
        assert_eq!(show(&mut app, projects, T0), None, "{why}");
        assert_eq!(app.folder_look_tick_at(T0 + 30_000.0), None, "{why}");
        assert_eq!(count(&jobs), 0, "{why}");
        assert!(app.dialog.is_none(), "{why}: nothing asked");
    }
}

/// A folder of an online archive has its own read (`archive_tick`): not this one as well.
#[test]
fn an_online_archives_folder_is_left_to_its_own_read() {
    let (mut app, account, _, _, jobs) = window();
    let archive = app.session.mailbox.add_archive(account).unwrap();
    let year = app.session.mailbox.add_folder(archive, None, "2019").unwrap();
    app.session.mailbox.folder_mut(year).unwrap().server = Some(ServerFolder { id: "YEAR-ID".into(), ..Default::default() });
    assert_eq!(show(&mut app, year, T0), None);
    assert_eq!(app.folder_look_tick_at(T0 + 30_000.0), None);
    assert_eq!(count(&jobs), 0);
    // The archive's own read takes it, once.
    app.archive_tick();
    assert_eq!(count(&jobs), 1);
    assert!(jobs.lock().unwrap()[0].request.archive);
    assert_eq!(app.folder_look_tick_at(T0 + 31_000.0), None, "not doubled");
    assert_eq!(count(&jobs), 1);
}

/// A folder here only (not the server's yet), or of an account of another kind: nothing.
#[test]
fn a_folder_the_server_has_not_or_of_another_account_kind_is_not_read_so() {
    let (mut app, account, _, _, jobs) = window();
    let local = app.session.mailbox.add_folder(account, None, "Here only").unwrap();
    assert_eq!(show(&mut app, local, T0), None);
    let pop = app.session.mailbox.add_account(Account { name: "Other".into(), email: "zoe@example.org".into(), ..Default::default() });
    let other_inbox = app.session.mailbox.folder_of_kind(pop, FolderKind::Inbox).unwrap();
    assert_eq!(show(&mut app, other_inbox, T0 + 10_000.0), None);
    assert_eq!(count(&jobs), 0);
}

/// A light run of one folder doesn't read the next one the owner selects meanwhile: that folder
/// waits for it to end and is read after, not passed over (#2367 review).
#[test]
fn a_folder_selected_while_a_light_run_of_another_goes_is_read_after_it() {
    let (mut app, account, projects, travel, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    // Travel comes on screen while the light run of Projects is under way: it waits.
    assert_eq!(show(&mut app, travel, T0 + 3_000.0), None);
    assert_eq!(app.folder_look_tick_at(T0 + 8_000.0), None);
    assert_eq!(count(&jobs), 1);
    finish(&mut app, &jobs, account);
    // Still on screen: read now.
    assert_eq!(app.folder_look_tick_at(T0 + 9_000.0), Some(account));
    assert_eq!(count(&jobs), 2);
    assert_eq!(jobs.lock().unwrap()[1].request.scope, EwsScope::Light { also: vec!["TRAVEL-ID".into()] });
}

/// A light run whose piece can't be taken in stays quiet: the status line and Send/Receive's own
/// word are left as they were, and the log has it (#2367 review).
#[test]
fn a_light_run_whose_piece_is_refused_says_nothing() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    // A piece for another address than the account's: the engine refuses it.
    let wrong = EwsMailResult { account, email: "someone@else.example".into(), url: URL.into(), ..Default::default() };
    jobs.lock().unwrap()[0].tx.send(wrong).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none(), "the run is over");
    assert!(app.status_msg.is_none(), "{:?}", app.status_msg);
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    assert!(app.folder_look.running.is_none());
}

/// A light run whose host ends without its last piece stays quiet too (#2367 review); a Send/Receive
/// the owner asked for still says it stopped.
#[test]
fn a_light_run_that_stops_without_its_last_piece_says_nothing() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    jobs.lock().unwrap().clear();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none(), "the run is let go of");
    assert!(app.folder_look.running.is_none());
    assert!(app.status_msg.is_none(), "{:?}", app.status_msg);
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    // An ordinary Send/Receive keeps its word.
    app.start_ews_mail(account, false, &json!({})).unwrap();
    jobs.lock().unwrap().clear();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(!app.session.sync_status.is_empty(), "Send/Receive says it stopped");
}

/// A message to send put in the Outbox of `account` here: it waits to go up.
fn queue_one(app: &mut MailApp, account: Id) {
    let before = app.waiting_to_go(account);
    let outbox = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let message = Message {
        account,
        folder: outbox,
        subject: "Plan".into(),
        from: Address::new("Ada", EMAIL),
        to: vec![Address::new("Zoe Park", "zoe@example.org")],
        ..Default::default()
    };
    app.session.mailbox.add_message(message).unwrap();
    assert!(app.waiting_to_go(account) > before, "the message waits to go up");
}

/// A look for changes waiting to go up that is due, with no round of its own due.
fn look_for_changes(app: &mut MailApp) {
    app.session.driver.round.last_auto = crate::now_ms();
    app.session.driver.round.push_checked = 0.0;
    app.auto_sync();
}

/// A change the owner makes while the folder on screen is read by itself calls that read off
/// quietly: no "Sending your changes…", no row of Progress, no run of the account queued after
/// it; the folder is read again after, and that read takes the change up (#2367 review).
#[test]
fn a_change_during_the_look_calls_it_off_quietly_and_the_folder_is_read_after() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    queue_one(&mut app, account);
    look_for_changes(&mut app);
    assert!(app.services.sync_cancel.load(std::sync::atomic::Ordering::Relaxed), "the look is called off");
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    assert!(app.session.sync_progress.accounts.is_empty());
    assert!(matches!(app.sync_run, Some((_, _, false, _))), "no run of the account goes on after it");
    // Looked at again while it stops: still nothing said.
    look_for_changes(&mut app);
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    finish(&mut app, &jobs, account);
    assert!(app.session.driver.round.queue.is_empty(), "no quiet run of every folder queued");
    assert!(app.session.sync_progress.accounts.is_empty());
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    // The folder is read again, and the change goes up with that read.
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), Some(account));
    assert_eq!(count(&jobs), 2);
    let all = jobs.lock().unwrap();
    assert_eq!(all[1].request.scope, EwsScope::Light { also: vec!["PROJECTS-ID".into()] });
    assert!(!all[1].request.sends.is_empty(), "the message goes up with it");
}

/// Send/Receive asked for while the folder on screen is read by itself isn't turned down as
/// "already running": the read gives way, and the Send/Receive starts once it has stopped, as
/// the Inbox checked by itself gives way (#2367 review).
#[test]
fn send_receive_during_the_look_starts_once_it_has_stopped() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    let asked = app.execute("ui.sync", json!({})).unwrap();
    assert_eq!(asked["pending"], "folderLook");
    assert!(app.services.sync_cancel.load(std::sync::atomic::Ordering::Relaxed), "the look is called off");
    assert_eq!(count(&jobs), 1, "one run at a time");
    // A second press while it stops: the first is under way, as for any run.
    assert!(app.execute("ui.sync", json!({})).is_err());
    let last = EwsMailResult { account, email: EMAIL.into(), url: URL.into(), ..Default::default() };
    jobs.lock().unwrap()[0].tx.send(last).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert_eq!(count(&jobs), 2, "the Send/Receive starts");
    assert_eq!(jobs.lock().unwrap()[1].request.scope, EwsScope::All);
    assert!(!app.services.sync_cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(app.syncing() && !app.folder_look_running(account));
    assert!(!app.session.sync_progress.accounts.is_empty(), "Send/Receive Progress has it");
    // Nothing more is started for the folder: that run reads it.
    assert_eq!(app.folder_look_tick_at(T0 + 30_000.0), None);
    assert_eq!(count(&jobs), 2);
}

/// Stopped by the owner while it waits for the look to stop, the Send/Receive doesn't start.
#[test]
fn send_receive_waiting_for_the_look_is_stopped_with_it() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    app.execute("ui.sync", json!({})).unwrap();
    app.execute("ui.cancelSync", json!({})).unwrap();
    finish(&mut app, &jobs, account);
    assert_eq!(count(&jobs), 1);
    assert!(!app.syncing());
}

/// A folder left to a run of every folder of its account that ends without reading it (stopped
/// early by something else, or past the most a run reads) is read by itself after (#2367 review);
/// not when the owner stopped that run.
#[test]
fn a_folder_left_to_a_run_that_did_not_read_it_is_read_after() {
    let (mut app, account, projects, _, jobs) = window();
    app.start_ews_mail(account, true, &json!({})).unwrap();
    assert_eq!(show(&mut app, projects, T0), None, "left to the run");
    assert_eq!(app.folder_look_tick_at(T0 + 4_000.0), None);
    finish(&mut app, &jobs, account);
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), Some(account), "it didn't read it: read now");
    assert_eq!(jobs.lock().unwrap()[1].request.scope, EwsScope::Light { also: vec!["PROJECTS-ID".into()] });

    // Stopped by the owner: it waits to be selected again (or for the next round).
    let (mut app, account, projects, _, jobs) = window();
    app.start_ews_mail(account, true, &json!({})).unwrap();
    assert_eq!(show(&mut app, projects, T0), None);
    app.execute("ui.cancelSync", json!({})).unwrap();
    finish(&mut app, &jobs, account);
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), None);
    assert_eq!(count(&jobs), 1);
}

/// Another mailbox takes the open one's place: the runs are told no folder of the old one is on
/// screen any more (#2367 review).
#[test]
fn another_mailbox_clears_the_folder_the_runs_are_told_of() {
    let (mut app, account, projects, _, _jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    assert_eq!(app.ews_on_screen.lock().unwrap().as_str(), "PROJECTS-ID");
    app.session.replace_mailbox(Mailbox::default(), None);
    app.drop_secrets_if_replaced();
    assert!(app.ews_on_screen.lock().unwrap().is_empty());
    let _ = app.folder_look_tick_at(T0 + 5_000.0);
    assert!(app.ews_on_screen.lock().unwrap().is_empty());
    assert!(app.folder_look.running.is_none());
}

/// A folder left to a run beside the first (of its own account) that ends without reading it is
/// read after, though the first run, of another account, was called off meanwhile: whether the
/// owner stopped that run decides, not another run's stop (#2367 review).
#[test]
fn a_folder_left_to_a_run_beside_the_first_is_read_after_another_run_was_called_off() {
    let (mut app, account, projects, _, jobs) = window();
    let other = app.session.mailbox.add_account(Account {
        name: "Home".into(),
        email: "noor@home.example".into(),
        kind: AccountKind::Exchange,
        ews: Some(EwsServer { url: "https://home.example/EWS/Exchange.asmx".into(), ..Default::default() }),
        ..Default::default()
    });
    app.passwords.insert(other, "another invented password".into());
    app.start_ews_mail(other, true, &json!({})).unwrap();
    // The round's next account, this one, goes beside it: a run of every folder of it.
    app.session.driver.round.queue.push_back((account, true));
    app.ews_extra_runs();
    assert_eq!(count(&jobs), 2, "a run beside the first");
    assert!(app.ews_extra_for(account));
    assert_eq!(show(&mut app, projects, T0), None, "left to the run beside the first");
    // The first run is called off (a change of its own going up first), not by the owner.
    app.services.sync_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let last = EwsMailResult { account, email: EMAIL.into(), url: URL.into(), ..Default::default() };
    jobs.lock().unwrap()[1].tx.send(last).unwrap();
    app.poll_ews_extras(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(!app.ews_extra_for(account), "the run beside the first is over");
    assert_eq!(app.folder_look_tick_at(T0 + 4_000.0), None, "the first run is still under way");
    let home = EwsMailResult {
        account: other,
        email: "noor@home.example".into(),
        url: "https://home.example/EWS/Exchange.asmx".into(),
        ..Default::default()
    };
    jobs.lock().unwrap()[0].tx.send(home).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none());
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), Some(account), "it didn't read it: read now");
    assert_eq!(jobs.lock().unwrap()[2].request.scope, EwsScope::Light { also: vec!["PROJECTS-ID".into()] });
}

/// Send/Receive called off the look, then the owner pressed Stop: neither starts, and the folder
/// isn't read again by itself for the same selection (#2367 review).
#[test]
fn stop_after_send_receive_called_off_the_look_reads_nothing_more() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    app.execute("ui.sync", json!({})).unwrap();
    app.execute("ui.cancelSync", json!({})).unwrap();
    finish(&mut app, &jobs, account);
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), None, "not read again");
    assert_eq!(app.folder_look_tick_at(T0 + 30_000.0), None);
    assert_eq!(count(&jobs), 1);
    // Stopped after a change called it off: the same.
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    queue_one(&mut app, account);
    look_for_changes(&mut app);
    app.execute("ui.cancelSync", json!({})).unwrap();
    finish(&mut app, &jobs, account);
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), None, "not read again");
    assert_eq!(count(&jobs), 1);
}

/// Stopped by the owner, the look's end takes back the "Stopping…" Stop said; another word in the
/// status line stays (#2367 review).
#[test]
fn a_look_the_owner_stopped_leaves_no_stopping_word() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    app.execute("ui.cancelSync", json!({})).unwrap();
    assert!(!app.session.sync_status.is_empty(), "Stop says so while it stops");
    finish(&mut app, &jobs, account);
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    // A look that ends with another word in the status line leaves it.
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    app.session.sync_status = "Something else".into();
    finish(&mut app, &jobs, account);
    assert_eq!(app.session.sync_status, "Something else");
    // Ended without its last piece after Stop: no "Stopping…" either.
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    app.execute("ui.cancelSync", json!({})).unwrap();
    jobs.lock().unwrap().clear();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none());
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
}

/// A change calls the look off and the owner leaves the folder (the Calendar, say) before it has
/// stopped: the folder isn't read again, but the change goes up at the next look, not minutes
/// later; the look itself stays quiet (#2367 review).
#[test]
fn a_change_that_called_off_the_look_goes_up_after_the_folder_is_left() {
    let (mut app, account, projects, _, jobs) = window();
    assert_eq!(show(&mut app, projects, T0), Some(account));
    queue_one(&mut app, account);
    look_for_changes(&mut app);
    assert!(app.services.sync_cancel.load(std::sync::atomic::Ordering::Relaxed), "the look is called off");
    app.session.view.module = mailcraft_engine::Module::Calendar;
    let _ = app.folder_look_tick_at(T0 + 3_000.0);
    finish(&mut app, &jobs, account);
    assert!(app.session.sync_status.is_empty(), "{}", app.session.sync_status);
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), None, "the folder is no longer on screen");
    look_for_changes(&mut app);
    assert!(app.session.driver.round.queue.iter().any(|(whose, _)| *whose == account), "the change goes up now");
}

/// The same when the look then breaks off, and nothing waits but what did as it began (what called
/// it off had gone): that goes at the next look too (CodeRabbit on #3558).
#[test]
fn a_look_called_off_that_breaks_off_leaves_nothing_waiting_for_minutes() {
    let (mut app, account, projects, travel, jobs) = window();
    let server = ServerMessage { id: "M1".into(), folder: "TRAVEL-ID".into(), ..Default::default() };
    let read = Message { account, folder: travel, subject: "Tickets".into(), read: true, server: Some(server), ..Default::default() };
    app.session.mailbox.add_message(read).unwrap();
    let as_it_began = app.waiting_to_go(account);
    assert!(as_it_began > 0);
    assert_eq!(show(&mut app, projects, T0), Some(account));
    queue_one(&mut app, account);
    look_for_changes(&mut app);
    assert!(app.services.sync_cancel.load(std::sync::atomic::Ordering::Relaxed), "the look is called off");
    app.session.view.module = mailcraft_engine::Module::Calendar;
    let outbox = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let sent = app.session.mailbox.messages_in(outbox).map(|m| m.id).collect::<Vec<_>>();
    app.session.mailbox.remove_messages(&sent).unwrap();
    assert_eq!(app.waiting_to_go(account), as_it_began);
    jobs.lock().unwrap().clear();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none(), "the run is let go of");
    look_for_changes(&mut app);
    assert!(app.session.driver.round.queue.iter().any(|(whose, _)| *whose == account), "the read mark goes up now");
}

/// While the folder on screen is read by itself, Send/Receive isn't greyed: pressing it has the
/// read give way. Once one waits for it, it is, as while any run goes (#2367 review).
#[test]
fn send_receive_is_not_greyed_while_the_look_goes() {
    let (mut app, account, projects, _, _jobs) = window();
    assert!(app.enabled("ui.sync"));
    assert_eq!(show(&mut app, projects, T0), Some(account));
    assert!(app.enabled("ui.sync"), "the look gives way to it");
    app.execute("ui.sync", json!({})).unwrap();
    assert!(!app.enabled("ui.sync"), "one Send/Receive waits for it already");
    // An ordinary run under way greys it.
    let (mut app, account, _, _, _jobs) = window();
    app.start_ews_mail(account, false, &json!({})).unwrap();
    assert!(!app.enabled("ui.sync"));
}

/// A message an earlier run handed to the server, whose answer never came back, is held before the
/// light run's request is made, as at the start of any other run: it is never sent again by itself
/// (CodeRabbit on #2367).
#[test]
fn a_message_whose_sending_got_no_answer_is_held_before_the_look() {
    let (mut app, account, projects, _, jobs) = window();
    queue_one(&mut app, account);
    let outbox = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = app.session.mailbox.messages.values().find(|m| m.folder == outbox).unwrap().id;
    app.session.mailbox.message_mut(id).unwrap().sending = true;
    assert_eq!(show(&mut app, projects, T0), Some(account));
    let m = app.session.mailbox.message(id).unwrap();
    assert!(!m.sending && !m.held.is_empty(), "held for the owner");
    assert!(jobs.lock().unwrap()[0].request.sends.is_empty(), "and not sent again");
}

/// A page of another account's run with the same folder id as the folder on screen doesn't count as
/// reading it: the run it was left to didn't, so it is read after (CodeRabbit on #2367).
#[test]
fn another_accounts_run_reading_the_same_folder_id_does_not_count() {
    let (mut app, account, projects, _, jobs) = window();
    let other = app.session.mailbox.add_account(Account {
        name: "Home".into(),
        email: "noor@home.example".into(),
        kind: AccountKind::Exchange,
        ews: Some(EwsServer { url: "https://home.example/EWS/Exchange.asmx".into(), ..Default::default() }),
        ..Default::default()
    });
    app.passwords.insert(other, "another invented password".into());
    app.start_ews_mail(other, true, &json!({})).unwrap();
    app.session.driver.round.queue.push_back((account, true));
    app.ews_extra_runs();
    assert_eq!(show(&mut app, projects, T0), None, "left to the run beside the first");
    // The other account's server has a folder of the same id, and its run reads it to its end.
    let page = EwsMessagePage { folder: "PROJECTS-ID".into(), last: true, afresh: true, state: "H1".into(), ..Default::default() };
    let home = |partial: bool, pages: Vec<EwsMessagePage>| EwsMailResult {
        account: other,
        email: "noor@home.example".into(),
        url: "https://home.example/EWS/Exchange.asmx".into(),
        partial,
        pages,
        ..Default::default()
    };
    jobs.lock().unwrap()[0].tx.send(home(true, vec![page])).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    // The run it was left to ends without reading it.
    let last = EwsMailResult { account, email: EMAIL.into(), url: URL.into(), ..Default::default() };
    jobs.lock().unwrap()[1].tx.send(last).unwrap();
    app.poll_ews_extras(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    jobs.lock().unwrap()[0].tx.send(home(false, Vec::new())).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    assert!(app.sync_rx.is_none());
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), Some(account), "it wasn't read: read now");
}

/// A piece that reads the folder on screen but is refused when it is taken in read nothing: the
/// folder left to that run is read after (CodeRabbit on #2367).
#[test]
fn a_refused_piece_does_not_count_as_reading_the_folder() {
    let (mut app, account, projects, _, jobs) = window();
    app.start_ews_mail(account, true, &json!({})).unwrap();
    assert_eq!(show(&mut app, projects, T0), None, "left to the run");
    let page = EwsMessagePage { folder: "PROJECTS-ID".into(), last: true, afresh: true, state: "P1".into(), ..Default::default() };
    // For another address than the account's: the engine refuses it.
    let wrong =
        EwsMailResult { account, email: "someone@else.example".into(), url: URL.into(), partial: true, pages: vec![page], ..Default::default() };
    jobs.lock().unwrap()[0].tx.send(wrong).unwrap();
    app.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
    if app.sync_rx.is_some() {
        finish(&mut app, &jobs, account);
    }
    assert_eq!(app.folder_look_tick_at(T0 + 5_000.0), Some(account), "it wasn't read: read now");
}

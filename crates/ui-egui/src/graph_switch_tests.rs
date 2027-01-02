// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page that offers the switch to Microsoft Graph, and what the window does with the answer
//! (R3.7). Nothing here leaves this machine: the hosts are stand-ins, the mail invented.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mailcraft_engine::Session;
use mailcraft_i18n::Text;
use mailcraft_model::sync::{SyncRequest, SyncResult, Tokens};
use mailcraft_model::{AccountKind, FolderKind, GraphSwitch, Id, Message};
use serde_json::json;

use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn window(app: MailApp) -> Harness<'static, MailApp> {
    let mut harness = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    harness.run_steps(4);
    harness
}

fn says(h: &Harness<'static, MailApp>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// What the status bar says now.
fn status(h: &Harness<'static, MailApp>) -> String {
    h.state().status_msg.as_ref().map(|(said, _)| said.clone()).unwrap_or_default()
}

fn click(h: &mut Harness<'static, MailApp>, label: &str) {
    h.get_by_role_and_label(Role::Button, label).click();
    h.run_steps(4);
}

fn page(h: &Harness<'static, MailApp>) -> Option<&'static str> {
    h.state().dialog.as_ref().map(|d| d.name())
}

/// The sample mailbox, kept in a file of the test's own, with a Microsoft account on IMAP that
/// has a token at hand (and no refresh token: nothing of Graph's is asked before the switch).
fn app(name: &str) -> (MailApp, Id, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mailcraft-r37-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    s.path = Some(dir.join("mailbox.mailcraft"));
    let mut app = MailApp::new(s, Services::default());
    app.autosave = false;
    app.offer_graph_switch = true;
    let added = app.execute(
        "account.add",
        json!({"email": "owner@contoso.example", "auth": "oauth2", "provider": "microsoft", "incoming": {"host": "outlook.office365.com"}, "outgoing": {"host": "smtp.office365.com", "port": 587, "security": "starttls"}}),
    );
    let account = added.unwrap()["id"].as_u64().unwrap();
    let tokens = Tokens { access: "imap-token".into(), expires_at: mailcraft_time::now() + 3600, ..Default::default() };
    app.tokens.insert(account, tokens);
    (app, account, dir)
}

#[test]
fn the_page_is_shown_once_and_later_keeps_the_account_on_imap() {
    let (app, account, dir) = app("later");
    let mut h = window(app);
    assert_eq!(page(&h), Some("graphSwitch"));
    for line in super::wording("owner@contoso.example") {
        assert!(says(&h, line.trim_start_matches(['•', ' '])), "{line}");
    }
    assert!(says(&h, "Kept from owner@contoso.example"));
    click(&mut h, "Later");
    assert_eq!(page(&h), None);
    let a = h.state().session.mailbox.account(account).unwrap();
    assert_eq!((a.kind, a.graph_switch), (AccountKind::Imap, GraphSwitch::Later));
    assert!(status(&h).contains("stays on IMAP for now"), "{}", status(&h));
    // Not again: not in this run, nor in the next one (the answer is kept with the account).
    h.run_steps(4);
    assert_eq!(page(&h), None);
    let session = std::mem::replace(&mut h.state_mut().session, Session::empty());
    let mut again = MailApp::new(session, Services::default());
    again.autosave = false;
    again.offer_graph_switch = true;
    let h = window(again);
    assert_eq!(page(&h), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_page_closed_without_an_answer_comes_back_the_next_time() {
    let (app, account, dir) = app("closed");
    let mut h = window(app);
    assert_eq!(page(&h), Some("graphSwitch"));
    h.state_mut().dialog = None;
    h.run_steps(4);
    assert_eq!(page(&h), None, "not again in this run");
    assert_eq!(h.state().session.mailbox.account(account).unwrap().graph_switch, GraphSwitch::NotAsked);
    // And from command search, whenever the owner likes.
    h.state_mut().execute("ui.graphSwitch", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(page(&h), Some("graphSwitch"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switch_without_them_switches_at_once_and_says_what_is_in_the_backup() {
    let (mut app, account, dir) = app("without");
    // A flag changed here that the IMAP server, which can't be reached, hasn't been told.
    let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let f = app.session.mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.uid_validity) = ("INBOX".into(), 41);
    let message = Message {
        folder: inbox,
        subject: "Figures".into(),
        uid: 7,
        synced: Some(mailcraft_model::sync::RemoteFlags { uid: 7, ..Default::default() }),
        ..Default::default()
    };
    let message = app.session.mailbox.add_message(message).unwrap();
    app.session.mailbox.message_mut(message).unwrap().flag = mailcraft_model::FlagStatus::Flagged;
    app.session.mailbox.account_mut(account).unwrap().graph_switch = GraphSwitch::Switching;
    app.services.sync = Some(Box::new(|req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        tx.send(SyncResult { account: req.account.id, errors: vec!["Couldn't connect to outlook.office365.com".into()], ..Default::default() })
            .unwrap();
        rx
    }));
    let mut h = window(app);
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    h.run_steps(6);
    assert_eq!(page(&h), Some("graphSwitch"));
    assert!(says(&h, "1 change waiting for the IMAP server won't reach it; it stays in the backup copy."));
    click(&mut h, "Switch without Them");
    assert_eq!(page(&h), None);
    assert_eq!(h.state().session.mailbox.account(account).unwrap().kind, AccountKind::Microsoft);
    let backup = dir.join("mailbox (backup 2026-10-14).mailcraft");
    let kept = mailcraft_engine::io::open_path(&backup).unwrap();
    assert_eq!(kept.message(message).map(|m| m.flag), Some(mailcraft_model::FlagStatus::Flagged));
    assert!(status(&h).contains("1 change that didn't reach the IMAP server is in the copy"), "{}", status(&h));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switch_sends_what_waits_first_waits_while_offline_and_then_switches() {
    let (mut app, account, dir) = app("switch");
    // Something waits for the IMAP server: a message in the Outbox.
    let outbox = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let waiting =
        Message { folder: outbox, subject: "Minutes".into(), to: vec![mailcraft_model::Address::new("", "kit@example.org")], ..Default::default() };
    let waiting = app.session.mailbox.add_message(waiting).unwrap();
    // The IMAP host: offline until told otherwise; online, it sends what it was given.
    let offline = Arc::new(AtomicBool::new(true));
    let runs: Arc<Mutex<usize>> = Default::default();
    let (offline2, runs2) = (offline.clone(), runs.clone());
    app.services.sync = Some(Box::new(move |req: SyncRequest| {
        *runs2.lock().unwrap() += 1;
        let (tx, rx) = mpsc::channel();
        let result = if offline2.load(Ordering::Relaxed) {
            SyncResult { account: req.account.id, errors: vec!["Couldn't connect to outlook.office365.com".into()], ..Default::default() }
        } else {
            SyncResult { account: req.account.id, sent: req.outbox.iter().map(|m| m.id).collect(), ..Default::default() }
        };
        tx.send(result).unwrap();
        rx
    }));
    let mut h = window(app);
    assert_eq!(page(&h), Some("graphSwitch"));
    click(&mut h, "Switch");
    // The Send/Receive went first, and couldn't reach the server: the switch waits.
    h.run_steps(6);
    assert_eq!(*runs.lock().unwrap(), 1);
    let a = h.state().session.mailbox.account(account).unwrap();
    assert_eq!((a.kind, a.graph_switch), (AccountKind::Imap, GraphSwitch::Switching));
    assert!(status(&h).contains("waits until MailCraft can reach the server"), "{}", status(&h));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no backup yet");
    // And it offers to switch without what waits (the Outbox goes through Graph: nothing is left).
    assert_eq!(page(&h), Some("graphSwitch"));
    for line in super::waiting_wording("owner@contoso.example", 0) {
        assert!(says(&h, &line), "{line}");
    }
    click(&mut h, "Keep Waiting");
    assert_eq!(page(&h), None);
    assert_eq!(h.state().session.mailbox.account(account).unwrap().graph_switch, GraphSwitch::Switching);
    // Online again: the next Send/Receive sends it, and the switch goes ahead by itself.
    offline.store(false, Ordering::Relaxed);
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    h.run_steps(8);
    assert!(h.state().session.mailbox.message(waiting).is_none_or(|m| m.folder != outbox), "sent");
    let a = h.state().session.mailbox.account(account).unwrap();
    assert_eq!((a.kind, a.incoming.is_none()), (AccountKind::Microsoft, true));
    let backup = dir.join("mailbox (backup 2026-10-14).mailcraft");
    assert!(backup.exists());
    assert!(status(&h).contains("now uses Microsoft Graph"), "{}", status(&h));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the log has said, for the tests that look at it (one logger for the whole test run).
pub(crate) fn logged() -> &'static Mutex<Vec<String>> {
    static LINES: std::sync::OnceLock<Mutex<Vec<String>>> = std::sync::OnceLock::new();
    struct Kept;
    impl log::Log for Kept {
        fn enabled(&self, m: &log::Metadata<'_>) -> bool {
            m.level() <= log::Level::Info
        }
        fn log(&self, r: &log::Record<'_>) {
            if let Some(lines) = LINES.get() {
                lines.lock().unwrap().push(format!("{} {}", r.level(), r.args()));
            }
        }
        fn flush(&self) {}
    }
    static KEPT: Kept = Kept;
    let lines = LINES.get_or_init(|| Mutex::new(Vec::new()));
    if log::set_logger(&KEPT).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    lines
}

/// An account already kept in step through Graph, whose Graph runs all answer `answer`; the
/// sign-ins asked for are kept in `asked`, and answered with tokens.
fn on_graph(name: &str, answer: fn() -> crate::GraphResult) -> (MailApp, Id, Arc<Mutex<Vec<crate::SignInRequest>>>, Arc<Mutex<Vec<bool>>>) {
    let (mut app, account, _) = app(name);
    app.offer_graph_switch = false;
    app.dialog = None;
    // Only the runs the tests start (no round of Send/Receive by itself).
    app.session.driver.set_auto_sync(false);
    app.session.mailbox.account_mut(account).unwrap().kind = AccountKind::Microsoft;
    let refresh = Tokens { access: String::new().into(), refresh: "kept-refresh".into(), expires_at: 0, ..Default::default() };
    app.tokens.insert(account, refresh);
    app.services.sync = Some(Box::new(|_req: SyncRequest| mpsc::channel().1));
    let runs = Arc::new(Mutex::new(Vec::new()));
    let seen = runs.clone();
    app.services.graph = Some(Box::new(move |req: crate::GraphRequest| {
        seen.lock().unwrap().push(req.mail.is_some());
        let (tx, rx) = mpsc::channel();
        // The job's mail pieces end with it.
        drop(req.mail_pieces);
        tx.send(crate::GraphResult { account: req.account.id, ..answer() }).unwrap();
        rx
    }));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    // Still in the browser: the sender is kept, so the page waits until the test answers.
    let browsers = Mutex::new(Vec::new());
    app.services.sign_in = Some(Box::new(move |req: crate::SignInRequest| {
        kept.lock().unwrap().push(req);
        let (tx, rx) = mpsc::channel();
        browsers.lock().unwrap().push(tx);
        rx
    }));
    (app, account, asked, runs)
}

fn consent() -> crate::GraphResult {
    crate::GraphResult { consent_needed: true, ..Default::default() }
}

fn refused() -> crate::GraphResult {
    crate::GraphResult { sign_in_refused: true, ..Default::default() }
}

/// After the switch, a Send/Receive whose token Microsoft won't give for the mail (permission
/// needed, or the sign-in refused) asks the owner to sign in for it, never ends in silence with
/// "Sending and receiving…" left behind, and says so in the log (#124).
#[test]
fn a_graph_run_without_a_token_for_the_mail_asks_the_owner_to_sign_in() {
    let lines = logged();
    for (name, answer) in [("consent", consent as fn() -> crate::GraphResult), ("refused", refused)] {
        let (app, account, asked, runs) = on_graph(&format!("124-{name}"), answer);
        let mut h = window(app);
        h.state_mut().run("ui.sync", json!({})).unwrap();
        h.run_steps(6);
        assert_eq!(runs.lock().unwrap().as_slice(), [true], "{name}: one mail run");
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "{name}: a sign-in is asked for");
        assert!(asked[0].graph && asked[0].mail_write && asked[0].account == account, "{name}");
        assert_ne!(h.state().session.sync_status, "Sending and receiving…", "{name}");
        assert!(h.state().signing_in(), "{name}");
    }
    let lines = lines.lock().unwrap();
    assert!(
        lines.iter().any(|l| l.starts_with("WARN graph mail, account") && l.contains("needs permission for the mail; asking the owner")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("the sign-in was refused; asking the owner")), "{lines:?}");
    // Nothing of the owner in it.
    assert!(lines.iter().all(|l| !l.contains("owner@contoso.example") && !l.contains("kept-refresh")), "{lines:?}");
}

/// The same with nobody asking (Send/Receive by itself): no page is opened; the owner is told
/// what to do.
#[test]
fn a_quiet_graph_run_without_a_token_for_the_mail_says_what_to_do() {
    let (app, _, asked, _) = on_graph("124-quiet", consent);
    let mut h = window(app);
    h.state_mut().run("ui.sync", json!({"quiet": true})).unwrap();
    h.run_steps(6);
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(status(&h), "Sign in to Microsoft again to get the mail of owner@contoso.example: press Send/Receive");
    assert_ne!(h.state().session.sync_status, "Sending and receiving…");
    assert!(!h.state().syncing());
}

/// Once the owner has signed in, the mail run goes ahead with the new sign-in; when Microsoft
/// still says no, the owner is told, and not sent to its page again and again.
#[test]
fn after_signing_in_the_mail_run_goes_ahead() {
    let (app, account, asked, runs) = on_graph("124-after", consent);
    let mut h = window(app);
    h.state_mut().run("ui.sync", json!({})).unwrap();
    h.run_steps(6);
    assert_eq!(asked.lock().unwrap().len(), 1);
    // The browser comes back with tokens: the window takes them, and runs the mail again.
    let (tx, rx) = mpsc::channel();
    tx.send(Ok(Tokens {
        access: "graph-token".into(),
        refresh: "new-refresh".into(),
        expires_at: mailcraft_time::now() + 3600,
        ..Default::default()
    }))
    .unwrap();
    h.state_mut().signing_in.as_mut().unwrap().rx = rx;
    h.run_steps(6);
    assert_eq!(runs.lock().unwrap().as_slice(), [true, true]);
    assert!(h.state().graph_tokens.contains_key(&account));
    // (The stand-in says no to every run.)
    assert_eq!(asked.lock().unwrap().len(), 1, "no second trip to Microsoft's page");
    assert!(!h.state().signing_in());
    assert!(status(&h).starts_with("Signed in, but Microsoft still won't let MailCraft read the mail of owner@contoso.example"), "{}", status(&h));
    assert_ne!(h.state().session.sync_status, "Sending and receiving…");
    // The owner's own Send/Receive after that asks once more.
    h.state_mut().run("ui.sync", json!({})).unwrap();
    h.run_steps(6);
    assert_eq!(asked.lock().unwrap().len(), 2);
    assert!(!status(&h).starts_with("Signed in, but"), "what the last run said is over: {}", status(&h));
}

/// A host that writes the copy in the background: the test says when it is done, and how.
type Done = Arc<Mutex<Option<(std::path::PathBuf, mailcraft_model::Mailbox, mpsc::Sender<Result<(), Text>>)>>>;

fn copying_host(app: &mut MailApp) -> Done {
    let pending: Done = Arc::default();
    let kept = pending.clone();
    app.services.write_copy = Some(Box::new(move |_, path, mailbox| {
        let (tx, rx) = mpsc::channel();
        *kept.lock().unwrap() = Some((path, mailbox, tx));
        rx
    }));
    pending
}

/// While the copy of the mailbox is written (off the window's thread), the page says so with a
/// spinner and nothing has changed; the switch is made once the copy is on disk (#118).
#[test]
fn the_page_says_the_copy_is_being_saved_and_the_switch_waits_for_it() {
    let (mut app, account, dir) = app("copying");
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    assert_eq!(page(&h), Some("graphSwitch"));
    assert!(says(&h, "Saving a copy of your mailbox before the switch…"));
    assert!(h.state().session.mailbox.account(account).unwrap().on_imap_with_microsoft(), "nothing changes before the copy is saved");
    assert!(h.state_mut().switch_to_graph(account, "switch").is_err(), "one copy at a time");
    h.run_steps(4);
    assert!(says(&h, "Saving a copy of your mailbox before the switch…"));
    // The host writes it, and says so.
    let (path, mailbox, tx) = pending.lock().unwrap().take().unwrap();
    assert_eq!(path, dir.join("mailbox (backup 2026-10-14).mailcraft"));
    assert_eq!(mailbox.account(account).map(|a| a.graph_switch), Some(GraphSwitch::NotAsked));
    mailcraft_engine::store::save_single(&path, &mailbox).unwrap();
    tx.send(Ok(())).unwrap();
    h.run_steps(6);
    assert_eq!(page(&h), None);
    assert_eq!(h.state().session.mailbox.account(account).unwrap().kind, AccountKind::Microsoft);
    assert!(status(&h).contains("mailbox (backup 2026-10-14).mailcraft"), "{}", status(&h));
    // The engine took that copy and wrote no other.
    assert!(!dir.join("mailbox (backup 2026-10-14, 2).mailcraft").exists());
    assert!(h.state().session.graph_switch_backup.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy that can't be written changes nothing: the account stays on IMAP, and the status bar
/// says why.
#[test]
fn a_copy_that_cant_be_written_leaves_the_account_on_imap() {
    let (mut app, account, dir) = app("copy-fails");
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    let (_, _, tx) = pending.lock().unwrap().take().unwrap();
    tx.send(Err(Text::verbatim("/home/ada/mail/copy.mailcraft: No space left on device"))).unwrap();
    h.run_steps(6);
    assert_eq!(page(&h), Some("refused"));
    let a = h.state().session.mailbox.account(account).unwrap();
    assert!(a.on_imap_with_microsoft());
    assert_ne!(a.graph_switch, GraphSwitch::Switching);
    assert!(status(&h).contains("couldn't be written, so nothing was changed (copy.mailcraft: No space left on device)"), "{}", status(&h));
    // A host that gave up says as much.
    let pending = copying_host(h.state_mut());
    h.state_mut().switch_to_graph(account, "switch").unwrap();
    drop(pending.lock().unwrap().take());
    h.run_steps(6);
    assert!(h.state().session.mailbox.account(account).unwrap().on_imap_with_microsoft());
    assert!(status(&h).contains("stopped unexpectedly"), "{}", status(&h));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The mailbox changes, as when its owner flags another message.
fn change(h: &mut Harness<'static, MailApp>) {
    let id = h.state().session.mailbox.messages.values().find(|m| m.flag == mailcraft_model::FlagStatus::None).unwrap().id;
    h.state_mut().execute("mail.flag", json!({"id": id})).unwrap();
}

/// The host is done with the copy it was asked for: where it is, and the mailbox in it.
fn written(pending: &Done) -> (std::path::PathBuf, mailcraft_model::Mailbox) {
    let (path, mailbox, tx) = pending.lock().unwrap().take().expect("a copy is being written");
    mailcraft_engine::store::save_single(&path, &mailbox).unwrap();
    tx.send(Ok(())).unwrap();
    (path, mailbox)
}

/// What changed while the copy was written isn't in it: it is written again, over the first, before
/// the switch (#3336 review).
#[test]
fn a_mailbox_that_changed_while_its_copy_was_written_is_copied_again() {
    let (mut app, account, dir) = app("copy-changed");
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    change(&mut h);
    let (first, _) = written(&pending);
    h.run_steps(4);
    assert!(h.state().session.mailbox.account(account).unwrap().on_imap_with_microsoft(), "the copy is out of date");
    assert!(says(&h, "Saving a copy of your mailbox before the switch…"));
    // (A page closed meanwhile stays closed.)
    h.state_mut().set_dialog(None);
    change(&mut h);
    let _ = written(&pending);
    h.run_steps(4);
    assert_eq!(page(&h), None);
    let now = h.state().session.mailbox.messages.clone();
    let (last, copy) = written(&pending);
    assert!(last == first && copy.messages == now);
    h.run_steps(6);
    assert_eq!(h.state().session.mailbox.account(account).unwrap().kind, AccountKind::Microsoft);
    assert!(status(&h).contains("mailbox (backup 2026-10-14).mailcraft"), "{}", status(&h));
    assert!(!dir.join("mailbox (backup 2026-10-14, 2).mailcraft").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mailbox_that_never_rests_is_not_copied_for_ever() {
    let (mut app, account, dir) = app("copy-restless");
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    let mut copies = 0;
    while pending.lock().unwrap().is_some() && copies < 20 {
        change(&mut h);
        let _ = written(&pending);
        copies += 1;
        h.run_steps(4);
    }
    assert_eq!(copies, 3);
    assert_eq!(page(&h), Some("refused"));
    click(&mut h, "OK");
    let a = h.state().session.mailbox.account(account).unwrap();
    assert_eq!((a.on_imap_with_microsoft(), a.graph_switch), (true, GraphSwitch::NotAsked));
    assert_eq!(
        status(&h),
        "owner@contoso.example couldn't switch to Microsoft Graph: your mailbox kept changing while the copy was being saved, so the account stays on IMAP. Try again at a quieter time"
    );
    // Asked for again, it goes on once the mailbox rests.
    h.state_mut().switch_to_graph(account, "switch").unwrap();
    let _ = written(&pending);
    h.run_steps(6);
    assert_eq!(h.state().session.mailbox.account(account).unwrap().kind, AccountKind::Microsoft);
    assert!(!dir.join("mailbox (backup 2026-10-14, 2).mailcraft").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// What came to wait for the IMAP server while the copy was written goes there before the next one.
#[test]
fn what_waits_since_the_copy_was_begun_goes_to_the_server_before_the_next() {
    let (mut app, account, dir) = app("copy-waits");
    app.services.sync = Some(Box::new(|req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        tx.send(SyncResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    let session = &mut h.state_mut().session;
    let outbox = session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = session.mailbox.add_message(Message { account, folder: outbox, subject: "On its way".into(), ..Default::default() }).unwrap();
    session.mailbox_changed();
    let (first, _) = written(&pending);
    h.run_steps(6);
    assert!(pending.lock().unwrap().is_none(), "not while something waits");
    assert_eq!(h.state().session.mailbox.account(account).unwrap().graph_switch, GraphSwitch::Switching);
    // Sent: the switch goes on by itself.
    let session = &mut h.state_mut().session;
    session.mailbox.messages.remove(&id);
    session.mailbox_changed();
    h.run_steps(6);
    assert_eq!(written(&pending).0, first);
    h.run_steps(6);
    assert_eq!(h.state().session.mailbox.account(account).unwrap().kind, AccountKind::Microsoft);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mailbox_too_large_for_the_copy_says_so_plainly() {
    let (mut app, account, dir) = app("copy-large");
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    let (_, _, tx) = pending.lock().unwrap().take().unwrap();
    tx.send(Err(mailcraft_engine::cmd::graph_switch::too_large())).unwrap();
    h.run_steps(6);
    assert!(h.state().session.mailbox.account(account).unwrap().on_imap_with_microsoft());
    assert_eq!(
        status(&h),
        "owner@contoso.example couldn't switch to Microsoft Graph: your mailbox is too large for the copy that is saved first, so nothing was changed"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// One that had waited for its server isn't left waiting for it: the server was reached (#3336 review).
#[test]
fn a_copy_that_cant_be_written_ends_a_switch_that_waited() {
    let (mut app, account, dir) = app("copy-fails-waited");
    app.session.mailbox.account_mut(account).unwrap().graph_switch = GraphSwitch::Switching;
    app.services.sync = Some(Box::new(|req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        tx.send(SyncResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    let pending = copying_host(&mut app);
    let mut h = window(app);
    h.run_steps(4);
    let (_, _, tx) = pending.lock().unwrap().take().expect("nothing waits any more: it goes ahead by itself");
    tx.send(Err(Text::verbatim("part of the message \"Figures\" can't be read"))).unwrap();
    h.run_steps(6);
    assert!(status(&h).contains("part of the message \"Figures\" can't be read"), "{}", status(&h));
    assert_eq!(page(&h), Some("refused"));
    click(&mut h, "OK");
    let a = h.state().session.mailbox.account(account).unwrap();
    assert_eq!((a.on_imap_with_microsoft(), a.graph_switch), (true, GraphSwitch::NotAsked));
    // The next Send/Receive doesn't write another; asked for by its owner, it is the first question.
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    h.run_steps(6);
    assert!(pending.lock().unwrap().is_none());
    h.state_mut().execute("ui.graphSwitch", json!({})).unwrap();
    h.run_steps(2);
    assert!(!super::waiting_wording("owner@contoso.example", 0).iter().any(|line| says(&h, line)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run whose mail came a piece at a time, as every run of the desktop host's does, ended
/// without a word in the log that the mail didn't come: it did, before the job's own answer.
#[test]
fn a_run_whose_mail_came_in_pieces_doesnt_say_it_ended_without_the_mail() {
    let lines = logged();
    let (app, account, _, runs) = on_graph("streamed", crate::GraphResult::default);
    let mut h = window(app);
    h.state_mut().services.graph = Some(Box::new(move |req: crate::GraphRequest| {
        let (tx, rx) = mpsc::channel();
        if let Some(to) = &req.mail_pieces {
            let piece = mailcraft_model::sync::GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() };
            to.send(piece).unwrap();
        }
        drop(req.mail_pieces);
        tx.send(crate::GraphResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    h.state_mut().run("ui.sync", json!({})).unwrap();
    h.run_steps(6);
    assert!(runs.lock().unwrap().is_empty(), "the test's own host answered");
    assert!(!h.state().syncing());
    assert_ne!(h.state().session.sync_status, "Sending and receiving…");
    let said = format!("graph mail, account {account}: the run ended without the mail");
    assert!(lines.lock().unwrap().iter().all(|l| !l.contains(&said)), "{:?}", lines.lock().unwrap());
}

/// The mailbox of `app`, built the same way again: an account of the same id, in the same state.
fn same_mailbox_again() -> mailcraft_model::Mailbox {
    let (other, _, _) = app("again");
    other.session.mailbox.clone()
}

#[test]
fn a_copy_written_for_a_mailbox_that_was_replaced_switches_nobody() {
    let (mut app, account, dir) = app("swap-copy");
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(Some(rx));
    app.services.write_copy = Some(Box::new(move |_, _, _| rx.lock().unwrap().take().unwrap_or_else(|| mpsc::channel().1)));
    app.switch_to_graph(account, "switchWithout").unwrap();
    assert!(app.graph_switch_copy.is_some());
    // Another file is opened, with an account of the same id that is on IMAP with Microsoft.
    app.session.replace_mailbox(same_mailbox_again(), None);
    app.drop_secrets_if_replaced();
    tx.send(Ok(())).ok();
    app.poll_graph_switch_copy();
    assert!(app.graph_switch_copy.is_none() && app.session.graph_switch_backup.is_none());
    assert!(app.session.mailbox.account(account).is_some_and(|a| a.on_imap_with_microsoft()), "switched without being asked");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_copy_that_finishes_after_a_swap_the_window_has_not_noticed_yet_is_dropped() {
    let (mut app, account, dir) = app("swap-late");
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(Some(rx));
    app.services.write_copy = Some(Box::new(move |_, _, _| rx.lock().unwrap().take().unwrap_or_else(|| mpsc::channel().1)));
    app.switch_to_graph(account, "switchWithout").unwrap();
    app.session.replace_mailbox(same_mailbox_again(), None);
    tx.send(Ok(())).unwrap();
    app.poll_graph_switch_copy();
    assert!(app.session.mailbox.account(account).is_some_and(|a| a.on_imap_with_microsoft()), "switched without being asked");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_mailbox_waiting_for_its_servers_to_be_confirmed_starts_no_switch() {
    let (mut app, account, dir) = app("unconfirmed");
    if let Some(a) = app.session.mailbox.accounts.iter_mut().find(|a| a.id == account) {
        a.graph_switch = GraphSwitch::Switching;
    }
    app.unconfirmed = true;
    app.tick_graph_switch();
    assert!(app.graph_switch_tried.is_empty());
    assert!(app.session.mailbox.account(account).is_some_and(|a| a.on_imap_with_microsoft()));
    let _ = std::fs::remove_dir_all(dir);
}

/// While changes to mail that came with a mailbox file wait for the owner, no switch goes ahead by itself
/// and none is offered.
#[test]
fn nothing_of_the_switch_starts_while_a_files_changes_wait() {
    for held in [true, false] {
        let (mut app, account, dir) = app(&format!("held-{held}"));
        app.session.mailbox.from_file.mail = held;
        app.tick_graph_switch();
        assert_eq!(app.dialog.is_none(), held, "offered");
        app.set_dialog(None);
        app.session.mailbox.account_mut(account).unwrap().graph_switch = GraphSwitch::Switching;
        app.tick_graph_switch();
        assert_eq!(app.graph_switch_tried.is_empty(), held, "gone ahead with");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// An IMAP host whose runs answer when the test says so: each run's request and its sender.
type Runs = Arc<Mutex<Vec<(SyncRequest, mpsc::Sender<SyncResult>)>>>;

fn slow_imap(app: &mut MailApp) -> Runs {
    let runs: Runs = Arc::default();
    let kept = runs.clone();
    app.services.sync = Some(Box::new(move |req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push((req, tx));
        rx
    }));
    // (A host that can sign in again: runs start by themselves.)
    app.services.sign_in = Some(Box::new(|_| mpsc::channel().1));
    runs
}

/// A piece of the run `req` asked for that brings one new message into the Inbox.
fn brings(req: &SyncRequest, subject: &str, partial: bool) -> SyncResult {
    let message = Message { subject: subject.into(), message_id: "late@example.org".into(), uid: 12, ..Default::default() };
    let delta = mailcraft_model::sync::FolderDelta {
        remote: "INBOX".into(),
        kind: FolderKind::Inbox,
        uid_validity: 7,
        uid_seen: 12,
        new: vec![message],
        ..Default::default()
    };
    let server = req.account.sign_in_server(false);
    SyncResult { account: req.account.id, email: req.account.email.clone(), server, folders: vec![delta], partial, ..Default::default() }
}

fn on_imap(h: &Harness<'static, MailApp>, account: Id) -> bool {
    h.state().session.mailbox.account(account).unwrap().on_imap_with_microsoft()
}

fn with_subject(mb: &mailcraft_model::Mailbox, subject: &str) -> usize {
    mb.messages.values().filter(|m| m.subject == subject).count()
}

/// Switch pressed under a Send/Receive waits for its end, and what the run brings is in the copy.
#[test]
fn switch_waits_for_the_run_under_way() {
    let (mut app, account, dir) = app("under-a-run");
    app.session.driver.set_auto_sync(false);
    let runs = slow_imap(&mut app);
    let mut h = window(app);
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    assert_eq!(page(&h), Some("graphSwitch"));
    click(&mut h, "Switch");
    assert_eq!(page(&h), None);
    assert!(on_imap(&h, account), "switched under the run");
    assert_eq!(h.state().session.mailbox.account(account).unwrap().graph_switch, GraphSwitch::Switching);
    assert!(status(&h).contains("as soon as the Send/Receive or sign-in under way has ended"), "{}", status(&h));
    // The command itself, by an agent or a script, is refused.
    let refused = h.state_mut().execute("account.graphSwitch", json!({"account": account, "answer": "switch"})).unwrap_err();
    assert!(refused.contains("is under way"), "{refused}");
    let (req, tx) = runs.lock().unwrap().pop().unwrap();
    tx.send(brings(&req, "Late news", true)).unwrap();
    h.run_steps(4);
    assert!(on_imap(&h, account), "switched between two pieces");
    tx.send(SyncResult { account, ..Default::default() }).unwrap();
    h.run_steps(8);
    assert!(!on_imap(&h, account), "{}", status(&h));
    let now = &h.state().session.mailbox;
    assert_eq!(with_subject(now, "Late news"), 0, "it comes down through Graph");
    let copy = mailcraft_engine::io::open_path(&dir.join("mailbox (backup 2026-10-14).mailcraft")).unwrap();
    assert_eq!(with_subject(&copy, "Late news"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same with something waiting for the server: a run of the account takes it there first.
#[test]
fn what_waits_goes_with_a_run_of_its_own_after_the_one_under_way() {
    let (mut app, account, dir) = app("under-a-run-waits");
    app.session.driver.set_auto_sync(false);
    let runs = slow_imap(&mut app);
    let mut h = window(app);
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    let session = &mut h.state_mut().session;
    let outbox = session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let to = vec![mailcraft_model::Address::new("", "kit@example.org")];
    let id = session.mailbox.add_message(Message { account, folder: outbox, to, subject: "On its way".into(), ..Default::default() }).unwrap();
    click(&mut h, "Switch");
    let (_, tx) = runs.lock().unwrap().pop().unwrap();
    tx.send(SyncResult { account, ..Default::default() }).unwrap();
    h.run_steps(6);
    assert!(on_imap(&h, account));
    let (req, tx) = runs.lock().unwrap().pop().expect("a run that takes it along");
    assert_eq!(req.outbox.iter().map(|m| m.id).collect::<Vec<_>>(), [id]);
    tx.send(SyncResult { account, sent: vec![id], ..Default::default() }).unwrap();
    h.run_steps(8);
    assert!(!on_imap(&h, account), "{}", status(&h));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switch_without_them_is_refused_under_a_run() {
    let (mut app, account, dir) = app("without-under-a-run");
    app.session.driver.set_auto_sync(false);
    let runs = slow_imap(&mut app);
    let mut h = window(app);
    h.state_mut().set_dialog(None);
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    for (command, answer) in [("ui.switchToGraph", "switchWithout"), ("account.graphSwitch", "switchwithout")] {
        let refused = h.state_mut().execute(command, json!({"account": account, "answer": answer})).unwrap_err();
        assert!(refused.contains("wait for it to end, or stop it"), "{command}: {refused}");
        assert!(on_imap(&h, account), "{command}");
    }
    // The run over, it goes ahead.
    runs.lock().unwrap().clear();
    h.run_steps(2);
    h.state_mut().execute("ui.switchToGraph", json!({"account": account, "answer": "switchWithout"})).unwrap();
    assert!(!on_imap(&h, account));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The owner closes the page and goes on: no round that comes due puts the copy out of date, and
/// none starts that the switch would be made under. Once the copy has come to an end, whichever, the
/// account's Send/Receive goes on.
#[test]
fn no_send_receive_starts_while_the_copy_is_written_and_then_it_goes_on() {
    for (n, end) in ["written", "failed", "stopped"].into_iter().enumerate() {
        let (mut app, account, dir) = app(&format!("copy-quiet-{n}"));
        let pending = copying_host(&mut app);
        let runs = slow_imap(&mut app);
        let mut h = window(app);
        assert!(runs.lock().unwrap().is_empty(), "the page is up");
        click(&mut h, "Switch");
        h.state_mut().set_dialog(None);
        h.run_steps(8);
        assert!(runs.lock().unwrap().is_empty(), "a round started by itself");
        for params in [json!({"account": account}), json!({}), json!({"account": account, "quiet": true})] {
            let refused = h.state_mut().execute("ui.sync", params).unwrap_err();
            assert!(refused.contains("is being saved before the switch"), "{refused}");
        }
        assert!(runs.lock().unwrap().is_empty());
        match end {
            "written" => drop(written(&pending)),
            "failed" => drop(pending.lock().unwrap().take().unwrap().2.send(Err(Text::verbatim("No space left on device")))),
            _ => drop(pending.lock().unwrap().take()),
        }
        h.run_steps(8);
        // (Why it failed is in a message box, and a round waits for what is open to close.)
        if end != "written" {
            click(&mut h, "OK");
            h.run_steps(4);
        }
        assert!(pending.lock().unwrap().is_none(), "{end}: one copy was enough");
        assert_eq!(on_imap(&h, account), end != "written", "{end}");
        assert!(h.state().graph_switch_copy.is_none(), "{end}");
        if end != "written" {
            assert_eq!(runs.lock().unwrap().len(), 1, "{end}: the round that was due");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The last gate: with a run under way after all, the finished copy waits for its end, and what the
/// run brought has it written again.
#[test]
fn a_finished_copy_waits_for_a_run_that_is_under_way() {
    let (mut app, account, dir) = app("copy-last-gate");
    app.session.driver.set_auto_sync(false);
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    let (tx, rx) = mpsc::channel();
    let opening = h.state().session.openings();
    h.state_mut().sync_rx = Some(crate::MailRun::Imap { account, opening, rx });
    let _ = written(&pending);
    h.run_steps(4);
    assert!(on_imap(&h, account), "switched under the run");
    let req = h.state().session.mailbox.account(account).cloned().unwrap();
    let req = SyncRequest { account: req, ..Default::default() };
    tx.send(brings(&req, "Late news", false)).unwrap();
    h.run_steps(6);
    assert!(on_imap(&h, account));
    let (_, copy) = written(&pending);
    assert_eq!(with_subject(&copy, "Late news"), 1);
    h.run_steps(6);
    assert!(!on_imap(&h, account));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Why the copy can't be made is said in the window's language, and a message's subject isn't logged.
#[test]
fn why_the_copy_failed_is_said_in_the_windows_language() {
    // (The window's language is the whole test run's.)
    let _language = crate::i18n::RestoreLanguage::hold();
    let lines = logged();
    let (mut app, account, dir) = app("copy-said");
    app.ui.language = "de".into();
    let pending = copying_host(&mut app);
    let mut h = window(app);
    h.state_mut().execute("ui.switchToGraph", json!({"account": account, "answer": "switch"})).unwrap();
    let (_, _, tx) = pending.lock().unwrap().take().unwrap();
    let why = mailcraft_i18n::said!(
        "part of the message \"{subject}\" in {folder} of {account} can't be read, so nothing was changed. You can switch once you have deleted it permanently, but that deletes it on its mail server too, which may still have all of it",
        subject = "Zahlen 4711",
        folder = mailcraft_i18n::Arg::folder("Inbox"),
        account = "owner@contoso.example"
    );
    let german = why.in_lang(mailcraft_i18n::Lang::German);
    assert_ne!(german, why.to_string(), "it is in the catalogue");
    tx.send(Err(why.clone())).unwrap();
    h.run_steps(6);
    assert!(status(&h).contains(&german), "{}", status(&h));
    assert!(lines.lock().unwrap().iter().all(|l| !l.contains("Zahlen 4711")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy being written, for the tests that only look at the hold: it is under way for as long as
/// the sender is kept.
pub(crate) fn a_copy(app: &MailApp, account: Id) -> (super::Copying, mpsc::Sender<Result<(), Text>>) {
    let (tx, rx) = mpsc::channel();
    let (opening, rev) = (app.session.openings(), app.session.rev());
    (super::Copying { account, answer: "switch".into(), path: "backup.mailcraft".into(), opening, rev, rx }, tx)
}

/// Every run that is asked for is answered, with what it was given to send sent, until `account` is
/// on Graph. What was on the page meanwhile, if anything.
fn until_switched(h: &mut Harness<'static, MailApp>, account: Id, runs: &Runs) -> Option<&'static str> {
    let mut shown = None;
    for _ in 0..40 {
        shown = shown.or(page(h));
        if !on_imap(h, account) {
            return shown;
        }
        for (req, tx) in std::mem::take(&mut *runs.lock().unwrap()) {
            let sent = req.outbox.iter().map(|m| m.id).collect();
            let _ = tx.send(SyncResult { account: req.account.id, sent, ..Default::default() });
        }
        h.run_steps(1);
    }
    panic!("it never switched: {}", status(h));
}

/// Puts a message into `account`'s Outbox: something waits for the server.
fn on_its_way(h: &mut Harness<'static, MailApp>, account: Id) -> Id {
    let mb = &mut h.state_mut().session.mailbox;
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let to = vec![mailcraft_model::Address::new("", "kit@example.org")];
    mb.add_message(Message { account, folder: outbox, to, subject: "On its way".into(), ..Default::default() }).unwrap()
}

/// With nothing waiting for the server, a run the owner stops, or one that had a problem with a
/// folder, isn't said to be a server out of reach: nothing opens, and the switch goes on (#3335).
#[test]
fn a_run_that_was_stopped_or_had_a_problem_doesnt_hold_a_switch_nothing_waits_for() {
    for stop in [true, false] {
        let (mut app, account, dir) = app(&format!("run-over-{stop}"));
        let runs = slow_imap(&mut app);
        let mut h = window(app);
        h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
        click(&mut h, "Switch");
        // The page, looked up meanwhile, says what it waits for and no more.
        h.state_mut().execute("ui.graphSwitch", json!({"account": account})).unwrap();
        h.run_steps(2);
        assert!(says(&h, "as soon as the Send/Receive or sign-in under way has ended"));
        assert!(!says(&h, "can't reach its IMAP server") && !says(&h, "Switch without Them"));
        click(&mut h, "Keep Waiting");
        let (_, tx) = runs.lock().unwrap().pop().unwrap();
        let over = if stop {
            h.state_mut().execute("ui.cancelSync", json!({})).unwrap();
            SyncResult { account, stopped: true, ..Default::default() }
        } else {
            SyncResult { account, errors: vec!["Couldn't read the folder Plans".into()], ..Default::default() }
        };
        tx.send(over).unwrap();
        h.run_steps(1);
        assert!(!status(&h).contains("can reach the server"), "{}", status(&h));
        assert_eq!(until_switched(&mut h, account, &runs), None, "a page opened (stopped: {stop})");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The automatic Send/Receive calls a long run off so that what waits can go: that is no server out
/// of reach either, and the switch follows once it has gone (#3335).
#[test]
fn a_run_called_off_for_what_waits_opens_no_page_and_the_switch_follows() {
    let (mut app, account, dir) = app("called-off");
    let runs = slow_imap(&mut app);
    let mut h = window(app);
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    let (req, tx) = runs.lock().unwrap().pop().unwrap();
    // It is bringing mail down.
    tx.send(brings(&req, "Late news", true)).unwrap();
    h.run_steps(2);
    let id = on_its_way(&mut h, account);
    click(&mut h, "Switch");
    let cancel = h.state().services.sync_cancel.clone();
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !cancel.load(Ordering::Relaxed) {
        assert!(std::time::Instant::now() < give_up, "the run wasn't called off");
        std::thread::sleep(std::time::Duration::from_millis(50));
        h.run_steps(1);
    }
    tx.send(SyncResult { account, stopped: true, ..Default::default() }).unwrap();
    h.run_steps(3);
    assert_eq!(page(&h), None, "{}", status(&h));
    assert!(on_imap(&h, account));
    assert_eq!(runs.lock().unwrap()[0].0.outbox.iter().map(|m| m.id).collect::<Vec<_>>(), [id]);
    assert_eq!(until_switched(&mut h, account, &runs), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another account's mail is still being downloaded whole: no batch of it starts while the copy is
/// written, which each would put out of date, and it goes on after (#3335).
#[test]
fn no_background_download_starts_while_the_copy_is_written_and_then_it_goes_on() {
    let (mut app, account, dir) = app("copy-downloads");
    app.session.driver.set_auto_sync(false);
    let other = app.execute("account.add", json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64();
    let other = other.unwrap();
    app.passwords.insert(other, "an invented password".into());
    let inbox = app.session.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    let f = app.session.mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.uid_validity) = ("INBOX".into(), 7);
    let partly = Message { account: other, folder: inbox, uid: 42, received: NOW, unfetched: true, ..Default::default() };
    app.session.mailbox.add_message(partly).unwrap();
    let pending = copying_host(&mut app);
    app.switch_to_graph(account, "switch").unwrap();
    type Batches = Arc<Mutex<Vec<(bool, mpsc::Sender<mailcraft_model::sync::GraphFetchResult>)>>>;
    let batches: Batches = Arc::default();
    let kept = batches.clone();
    app.services.imap_fetch = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push((job.request.background, tx));
        rx
    }));
    let mut h = window(app);
    h.run_steps(8);
    assert!(batches.lock().unwrap().is_empty(), "a batch started under the copy");
    let _ = written(&pending);
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while batches.lock().unwrap().is_empty() {
        assert!(std::time::Instant::now() < give_up, "it never went on");
        h.run_steps(1);
    }
    assert!(!on_imap(&h, account), "one copy was enough");
    assert!(batches.lock().unwrap()[0].0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Later, said while the copy is written (by an agent or a script: the page has no such button
/// then), is kept to: no switch follows, and Send/Receive goes on once the copy has ended (#3335).
#[test]
fn later_said_while_the_copy_is_written_stops_the_switch() {
    for (command, named) in [("ui.switchToGraph", true), ("account.graphSwitch", true), ("account.graphSwitch", false)] {
        let (mut app, account, dir) = app(&format!("copy-later-{command}-{named}"));
        app.session.driver.set_auto_sync(false);
        // (It was Later before as well: the answer, not a change of it, is what counts.)
        app.session.mailbox.account_mut(account).unwrap().graph_switch = GraphSwitch::Later;
        let pending = copying_host(&mut app);
        let mut h = window(app);
        h.state_mut().execute("ui.switchToGraph", json!({"account": account, "answer": "switch"})).unwrap();
        let params = if named { json!({"account": account, "answer": "later"}) } else { json!({"answer": "later"}) };
        h.state_mut().execute(command, params).unwrap();
        h.run_steps(2);
        assert_eq!(page(&h), None, "the page that said it would switch");
        let (path, _) = written(&pending);
        h.run_steps(6);
        assert!(on_imap(&h, account), "{command}");
        assert!(pending.lock().unwrap().is_none() && h.state().graph_switch_copy.is_none(), "{command}: copied again");
        // The owner thinks again: the copy takes the place of the one that wasn't used.
        h.state_mut().execute("ui.switchToGraph", json!({"account": account, "answer": "switch"})).unwrap();
        assert_eq!(written(&pending).0, path);
        h.run_steps(6);
        assert!(!on_imap(&h, account), "{}", status(&h));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Another account's Switch during a copy is refused with the reason and isn't noted; asked again
/// after it, it is made (#3335).
#[test]
fn a_second_accounts_switch_waits_for_the_first_ones_copy() {
    let (mut app, account, dir) = app("copy-second");
    app.session.driver.set_auto_sync(false);
    let second = app.execute(
        "account.add",
        json!({"email": "second@contoso.example", "auth": "oauth2", "provider": "microsoft", "incoming": {"host": "outlook.office365.com"}, "outgoing": {"host": "smtp.office365.com", "port": 587, "security": "starttls"}}),
    );
    let second = second.unwrap()["id"].as_u64().unwrap();
    let pending = copying_host(&mut app);
    let mut h = window(app);
    h.state_mut().set_dialog(None);
    h.state_mut().execute("ui.switchToGraph", json!({"account": account, "answer": "switch"})).unwrap();
    for command in ["ui.switchToGraph", "account.graphSwitch"] {
        let refused = h.state_mut().execute(command, json!({"account": second, "answer": "switch"})).unwrap_err();
        assert!(refused.contains("is being saved for a switch already"), "{command}: {refused}");
    }
    assert_eq!(h.state().session.mailbox.account(second).unwrap().graph_switch, GraphSwitch::NotAsked);
    let _ = written(&pending);
    h.run_steps(6);
    assert!(!on_imap(&h, account) && on_imap(&h, second), "{}", status(&h));
    h.state_mut().execute("ui.switchToGraph", json!({"account": second, "answer": "switch"})).unwrap();
    let _ = written(&pending);
    h.run_steps(6);
    assert!(!on_imap(&h, second), "{}", status(&h));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another mailbox takes the place of the one being copied: the hold is over at once, whether the
/// copy ends or not (#3335).
#[test]
fn the_hold_ends_with_the_mailbox_it_was_for() {
    let (mut app, account, dir) = app("copy-replaced");
    app.session.driver.set_auto_sync(false);
    let pending = copying_host(&mut app);
    let runs = slow_imap(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    assert!(h.state_mut().execute("ui.sync", json!({"account": account})).is_err());
    h.state_mut().session.replace_mailbox(same_mailbox_again(), None);
    h.run_steps(2);
    assert!(h.state().graph_switch_copy.is_none(), "still held");
    h.state_mut().set_dialog(None);
    let tokens = Tokens { access: "imap-token".into(), expires_at: mailcraft_time::now() + 3600, ..Default::default() };
    h.state_mut().tokens.insert(account, tokens);
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    assert_eq!(runs.lock().unwrap().len(), 1);
    assert!(on_imap(&h, account));
    drop(pending);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Working offline, a switch with something waiting for the server stays noted, with nothing made or
/// opened; back online what waits goes first and the switch follows (#3335).
#[test]
fn offline_a_switch_with_something_waiting_waits_until_mailcraft_is_online_again() {
    let (mut app, account, dir) = app("offline");
    let runs = slow_imap(&mut app);
    app.session.prefs.offline = true;
    let mut h = window(app);
    on_its_way(&mut h, account);
    click(&mut h, "Switch");
    h.state_mut().set_dialog(None);
    h.run_steps(8);
    assert!(on_imap(&h, account) && runs.lock().unwrap().is_empty());
    assert_eq!(page(&h), None);
    assert_eq!(h.state().session.mailbox.account(account).unwrap().graph_switch, GraphSwitch::Switching);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no backup yet");
    h.state_mut().session.prefs.offline = false;
    h.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    assert_eq!(until_switched(&mut h, account, &runs), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Why a switch whose copy couldn't be saved failed is in a message box, which stays until its owner
/// closes it: the status bar cuts it and lets it go. The box waits while something is being typed or
/// something else is open, and comes once (#3335).
#[test]
fn a_copy_that_failed_says_why_in_a_message_box_that_waits_its_turn() {
    let (mut app, account, dir) = app("box-copy");
    app.session.driver.set_auto_sync(false);
    let pending = copying_host(&mut app);
    let mut h = window(app);
    click(&mut h, "Switch");
    h.state_mut().set_dialog(None);
    h.state_mut().execute("ui.focusSearch", json!({})).unwrap();
    h.run_steps(4);
    assert!(h.ctx.text_edit_focused(), "the owner is typing a search");
    let (_, _, tx) = pending.lock().unwrap().take().unwrap();
    tx.send(Err(Text::verbatim("/home/ada/mail/copy.mailcraft: No space left on device"))).unwrap();
    h.run_steps(6);
    assert!(status(&h).contains("No space left on device"), "{}", status(&h));
    assert_eq!(page(&h), None, "over what is being typed");
    // Something else is open by the time the typing ends.
    h.state_mut().set_dialog(Some(crate::dialogs::Dialog::Refused { text: "Something else".into() }));
    h.ctx.memory_mut(|m| m.stop_text_input());
    h.run_steps(4);
    assert!(says(&h, "Something else") && !says(&h, "No space left on device)"));
    click(&mut h, "OK");
    h.run_steps(4);
    assert_eq!(page(&h), Some("refused"));
    let said = "owner@contoso.example couldn't switch to Microsoft Graph: the copy of the mailbox couldn't be written, so nothing was changed (copy.mailcraft: No space left on device)";
    assert!(says(&h, said));
    // It stays, whatever the status bar says since, and once closed it is over.
    h.state_mut().status("Another word");
    h.run_steps(20);
    assert!(says(&h, said));
    click(&mut h, "OK");
    h.run_steps(8);
    assert_eq!(page(&h), None);
    assert!(on_imap(&h, account));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A switch that fails at once says why in the message box too. Tried again by itself after each
/// Send/Receive, it opens no other; asked for again by its owner, it does (#3335).
#[test]
fn a_switch_that_fails_at_once_opens_one_message_box() {
    let (mut app, account, dir) = app("box-at-once");
    app.session.driver.set_auto_sync(false);
    // (A mailbox that isn't kept in a file has nowhere for its copy.)
    app.session.path = None;
    let mut h = window(app);
    // (Read first: a question that just came up isn't answered yet.)
    h.run_steps(45);
    click(&mut h, "Switch");
    h.run_steps(2);
    assert_eq!(page(&h), Some("refused"));
    assert!(says(&h, "couldn't switch to Microsoft Graph: save the mailbox to a file first"));
    click(&mut h, "OK");
    // (As it is where the switch was noted under a run.)
    h.state_mut().session.mailbox.account_mut(account).unwrap().graph_switch = GraphSwitch::Switching;
    for _ in 0..3 {
        h.state_mut().graph_switch_after_sync(account, false);
        h.state_mut().status_msg = None;
        h.run_steps(4);
        assert!(status(&h).contains("save the mailbox to a file first"), "it was tried again: {}", status(&h));
        assert_eq!(page(&h), None, "box after box");
    }
    h.state_mut().set_dialog(Some(crate::dialogs::Dialog::GraphSwitch { account }));
    h.state_mut().session.mailbox.account_mut(account).unwrap().graph_switch = GraphSwitch::NotAsked;
    h.run_steps(45);
    click(&mut h, "Switch");
    h.run_steps(2);
    assert_eq!(page(&h), Some("refused"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What an agent or a script asks for is answered to them: no message box, at once or once the copy
/// failed, nor when it is tried again by itself (#3335).
#[test]
fn a_called_switch_that_fails_opens_no_message_box() {
    for command in ["ui.switchToGraph", "account.graphSwitch"] {
        let (mut app, account, dir) = app(&format!("box-called-{command}"));
        app.session.driver.set_auto_sync(false);
        app.session.path = None;
        let mut h = window(app);
        h.state_mut().set_dialog(None);
        let refused = h.state_mut().execute(command, json!({"account": account, "answer": "switch"})).unwrap_err();
        assert!(refused.contains("save the mailbox to a file first"), "{command}: {refused}");
        h.run_steps(8);
        assert_eq!(page(&h), None, "{command}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    let (mut app, account, dir) = app("box-called-copy");
    app.session.driver.set_auto_sync(false);
    let pending = copying_host(&mut app);
    let mut h = window(app);
    h.state_mut().set_dialog(None);
    h.state_mut().execute("ui.switchToGraph", json!({"account": account, "answer": "switch"})).unwrap();
    drop(pending.lock().unwrap().take());
    h.run_steps(8);
    assert!(status(&h).contains("stopped unexpectedly"), "{}", status(&h));
    assert_eq!(page(&h), None);
    // A call while the owner's own copy is written doesn't take their box away.
    h.state_mut().set_dialog(Some(crate::dialogs::Dialog::GraphSwitch { account }));
    h.run_steps(45);
    click(&mut h, "Switch");
    for command in ["ui.switchToGraph", "account.graphSwitch"] {
        h.state_mut().execute(command, json!({"account": account, "answer": "switch"})).unwrap_err();
    }
    drop(pending.lock().unwrap().take());
    h.run_steps(8);
    assert_eq!(page(&h), Some("refused"));
    let _ = std::fs::remove_dir_all(&dir);
}

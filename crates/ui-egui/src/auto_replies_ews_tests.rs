// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Info › Automatic Replies for an Exchange server account (#2110): the EWS host is asked
//! with the account's own server and password, a change goes as for a Microsoft account, nothing
//! goes without the password, a password the server turns down is forgotten, and the dialog shows
//! what the server has. Hosts are fakes; every address is invented.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::Id;
use mailcraft_model::auto_replies::{AutoReplies, AutoReplyStatus, EwsAutoRepliesRequest, ExternalAudience};
use serde_json::json;

use egui_kittest::kittest::Queryable as _;

use crate::auto_replies::{AutoRepliesResult, Draft, EwsAutoRepliesJob};
use crate::{MailApp, Services};

const OWNER: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";
const NOW: i64 = 1_791_993_600;

type Jobs = Arc<Mutex<Vec<(EwsAutoRepliesRequest, String)>>>;
type Answers = Arc<Mutex<VecDeque<AutoRepliesResult>>>;

fn window() -> (MailApp, Id, Answers, Jobs) {
    let mut app = MailApp::new(Session::at(mailcraft_model::Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(true);
    let added = app.execute("account.add", json!({"email": OWNER, "kind": "exchange", "ews": {"url": URL, "username": "CORP\\ada"}})).unwrap();
    let owner = added["id"].as_u64().unwrap();
    app.passwords.insert(owner, "pw-1".into());
    let (answers, jobs): (Answers, Jobs) = Default::default();
    let (to_answer, log) = (answers.clone(), jobs.clone());
    app.services.ews_auto_replies = Some(Box::new(move |job: EwsAutoRepliesJob| {
        log.lock().unwrap().push((job.request.clone(), job.secret.to_string()));
        let (tx, rx) = mpsc::channel();
        tx.send(to_answer.lock().unwrap().pop_front().unwrap_or_default()).unwrap();
        rx
    }));
    (app, owner, answers, jobs)
}

fn away() -> AutoReplies {
    AutoReplies {
        status: Some(AutoReplyStatus::AlwaysEnabled),
        internal_reply_message: Some("<html><body><p>Away this week.</p></body></html>".into()),
        external_reply_message: Some("Out of the office<br>Back on Monday".into()),
        external_audience: Some(ExternalAudience::ContactsOnly),
        ..Default::default()
    }
}

fn read(app: &mut MailApp, owner: Id, answers: &Answers) {
    answers.lock().unwrap().push_back(AutoRepliesResult { account: owner, setting: Some(away()), ..Default::default() });
    assert!(app.auto_replies_tick_at(0.0));
    app.poll_auto_replies();
}

fn said(app: &MailApp) -> String {
    app.status_msg.clone().unwrap_or_default().0
}

#[test]
fn a_read_goes_to_the_account_s_own_server_with_its_password() {
    let (mut app, owner, answers, jobs) = window();
    read(&mut app, owner, &answers);
    let (request, secret) = jobs.lock().unwrap()[0].clone();
    assert_eq!((request.account, request.url.as_str(), request.username.as_str(), request.email.as_str()), (owner, URL, "CORP\\ada", OWNER));
    assert_eq!((request.change, secret.as_str()), (None, "pw-1"));
    assert_eq!(app.auto_replies_on(), vec![owner]);
    let (line, again) = app.auto_replies_line(owner).unwrap();
    assert!(again.is_none() && line.contains("on, until you turn them off"), "{line}");
    // No permission is asked for an Exchange server account: nothing about one in File › Info.
    assert!(app.auto_replies_sync_part(owner).is_none());
}

#[test]
fn a_change_goes_as_the_dialog_says_and_is_said() {
    let (mut app, owner, answers, jobs) = window();
    read(&mut app, owner, &answers);
    let done = AutoReplies { status: Some(AutoReplyStatus::Disabled), ..away() };
    answers.lock().unwrap().push_back(AutoRepliesResult { account: owner, setting: Some(done), changed: true, ..Default::default() });
    app.execute("account.setAutomaticReplies", json!({"account": owner, "status": "disabled"})).unwrap();
    app.poll_auto_replies();
    let (request, _) = jobs.lock().unwrap().last().cloned().unwrap();
    assert_eq!(request.change.and_then(|c| c.status), Some(AutoReplyStatus::Disabled));
    assert_eq!(said(&app), "Automatic replies are off");
    assert!(app.auto_replies_on().is_empty());
}

#[test]
fn nothing_goes_without_the_password_and_a_change_says_so() {
    let (mut app, owner, answers, jobs) = window();
    read(&mut app, owner, &answers);
    app.passwords.clear();
    app.execute("account.setAutomaticReplies", json!({"account": owner, "status": "disabled"})).unwrap();
    assert_eq!(jobs.lock().unwrap().len(), 1, "only the first read");
    assert!(said(&app).contains("password"), "{}", said(&app));
}

#[test]
fn a_password_the_server_turns_down_is_forgotten() {
    let (mut app, owner, answers, _) = window();
    answers.lock().unwrap().push_back(AutoRepliesResult {
        account: owner,
        auth_refused: true,
        error: "Couldn't read the automatic replies: the server turned the password down".into(),
        ..Default::default()
    });
    assert!(app.auto_replies_tick_at(0.0));
    app.poll_auto_replies();
    assert!(!app.passwords.contains_key(&owner));
    let (line, _) = app.auto_replies_line(owner).unwrap();
    assert!(line.contains("couldn't be read") && line.contains("password"), "{line}");
}

/// One turned down for the user name the account had before, the same password given again since,
/// says nothing of the sign-in it has now (#1556 review).
#[test]
fn a_password_turned_down_for_another_user_name_is_kept_and_marks_nothing() {
    let (mut app, owner, answers, _) = window();
    answers.lock().unwrap().push_back(AutoRepliesResult { account: owner, auth_refused: true, ..Default::default() });
    assert!(app.auto_replies_tick_at(0.0));
    app.session.mailbox.account_mut(owner).unwrap().ews.as_mut().unwrap().username = "CORP\\other".into();
    app.poll_auto_replies();
    assert!(app.passwords.contains_key(&owner));
    assert!(!app.session.mailbox.account(owner).unwrap().sign_in_needed);
}

#[test]
fn the_organisation_s_no_is_said() {
    let (mut app, owner, answers, _) = window();
    read(&mut app, owner, &answers);
    answers.lock().unwrap().push_back(AutoRepliesResult {
        account: owner,
        setting: Some(away()),
        write_denied: true,
        error: "refused".into(),
        ..Default::default()
    });
    app.execute("account.setAutomaticReplies", json!({"account": owner, "status": "disabled"})).unwrap();
    app.poll_auto_replies();
    assert!(said(&app).contains("your organisation doesn't let MailCraft change them"), "{}", said(&app));
}

#[test]
fn the_dialog_shows_what_the_exchange_server_has() {
    let (mut app, owner, answers, _) = window();
    read(&mut app, owner, &answers);
    let draft = Draft::open(&mut app, &json!({"account": owner})).unwrap();
    assert!(draft.filled && draft.editable(&app) && draft.on && draft.contacts_only);
    assert!(draft.internal.contains("Away this week.") && !draft.internal.contains('<'), "{}", draft.internal);
    assert!(draft.external.contains("Out of the office\nBack on Monday"), "{}", draft.external);

    app.execute("ui.dialog", json!({"name": "automaticReplies", "account": owner})).unwrap();
    app.session.driver.set_auto_sync(false);
    let mut h =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(6);
    assert!(h.query_by_label("Automatic Replies - ada@example.org").is_some());
    assert!(h.query_by_label_contains("Send automatic replies").is_some());
}

#[test]
fn a_change_that_went_through_is_said_as_made_when_the_read_after_it_failed() {
    // #2255 review: replies were off; the owner turns them on, the server takes it, and the read
    // after it fails. The status says what was set, never what was known before.
    let (mut app, owner, answers, _) = window();
    answers.lock().unwrap().push_back(AutoRepliesResult {
        account: owner,
        setting: Some(AutoReplies { status: Some(AutoReplyStatus::Disabled), ..away() }),
        ..Default::default()
    });
    assert!(app.auto_replies_tick_at(0.0));
    app.poll_auto_replies();
    assert!(app.auto_replies_on().is_empty());
    answers.lock().unwrap().push_back(AutoRepliesResult {
        account: owner,
        changed: true,
        error: "Couldn't read the automatic replies: the server's answer can't be read".into(),
        ..Default::default()
    });
    app.execute("account.setAutomaticReplies", json!({"account": owner, "status": "alwaysEnabled"})).unwrap();
    app.poll_auto_replies();
    assert_eq!(said(&app), "Automatic replies are on");
    // What File › Info shows is the read's trouble, never a change that failed.
    let (line, _) = app.auto_replies_line(owner).unwrap();
    assert!(line.contains("couldn't be read") && !line.contains("Couldn't change"), "{line}");
}

#[test]
fn a_read_without_the_password_says_where_the_replies_are_shown() {
    let (mut app, owner, _, jobs) = window();
    app.passwords.clear();
    assert!(!app.auto_replies_tick_at(0.0));
    assert!(jobs.lock().unwrap().is_empty());
    // Said in File › Info and in the dialog, never in the status bar each time it is tried.
    let (line, _) = app.auto_replies_line(owner).unwrap();
    assert!(line.contains("password is needed first: press Send/Receive"), "{line}");
    assert!(app.status_msg.is_none());
    // Once a password is typed, the read goes, and the line no longer asks for it.
    app.passwords.insert(owner, "pw-2".into());
    let (line, _) = app.auto_replies_line(owner).unwrap();
    assert!(!line.contains("password"), "{line}");
    assert!(app.auto_replies_tick_at(1.0));
    assert_eq!(jobs.lock().unwrap()[0].1, "pw-2");
}

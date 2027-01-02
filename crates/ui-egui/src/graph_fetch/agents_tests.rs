// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An agent reading a message of which only its server's preview is here (older than its account's
//! mail to keep offline): the message is downloaded first, on a way of its own, and the agent gets
//! the whole of it; when it can't be, the agent is told so, never handed the preview as the message.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::{GraphFetchResult, GraphFetched, ServerMessage, Tokens};
use mailcraft_model::{Body, FolderKind, Message};

use super::agents::{MOST, WAIT_MS};
use super::*;
use crate::Services;
use crate::control::{ControlRequest, Outcome};

type Jobs = Arc<Mutex<Vec<(GraphFetchJob, mpsc::Sender<GraphFetchResult>)>>>;

const NOW: i64 = 1_791_993_600;
/// Received well before the account's mail to keep offline (twelve months).
const OLD: i64 = NOW - 400 * 86_400;

/// The whole of each message: its text, and a file.
fn whole(id: &str) -> Vec<u8> {
    format!(
        "From: someone@example.org\r\nSubject: Old\r\nMessage-ID: <{id}@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nAll of {id}, enclosed.\r\n--b\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"plan.bin\"\r\n\r\nPLAN\r\n--b--\r\n"
    )
    .into_bytes()
}

/// A window with a Microsoft account whose Inbox holds `n` old messages of which only the
/// headers and preview are here, signed in, and a host that keeps every job for the test to answer.
fn window(n: usize) -> (MailApp, Vec<Id>, Jobs) {
    let mut app = MailApp::new(Session::at(mailcraft_model::Mailbox::default(), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let account = app.execute("account.add", json!({"email": "one@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let ids = (0..n)
        .map(|k| {
            let message = Message {
                account,
                folder: inbox,
                subject: "Old".into(),
                date: OLD,
                received: OLD,
                unfetched: true,
                attachments_on_server: true,
                body: Body { text: "A preview".into(), html: None },
                server: Some(ServerMessage { id: format!("AAOLD{k}"), folder: "inbox".into(), size: 2_000, ..Default::default() }),
                ..Default::default()
            };
            app.session.mailbox.add_message(message).unwrap()
        })
        .collect();
    let tokens = Tokens { access: "stand-in".into(), refresh: "r".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
    app.seed_graph_token(account, tokens);
    app.session.view.folder = inbox;
    // (Nothing in the background: what is fetched is what is asked for.)
    app.session.sync_progress.full_paused = true;
    let jobs: Jobs = Default::default();
    let kept = jobs.clone();
    app.services.graph_fetch = Some(Box::new(move |job: GraphFetchJob| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push((job, tx));
        rx
    }));
    (app, ids, jobs)
}

/// An agent's `command`, as the bridge sends it, and where its answer comes.
fn agent(app: &mut MailApp, command: &str, params: Value) -> (Outcome, mpsc::Receiver<Value>) {
    let (request, answer) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
    let request = request.from_agent(Vec::new());
    let out = crate::agent_gate::screen(app, &request, &[]).unwrap();
    (out, answer)
}

fn pending(out: &Outcome) -> bool {
    matches!(out, Outcome::Pending)
}

fn done(out: Outcome) -> Value {
    match out {
        Outcome::Done(v) => v,
        _ => panic!("not answered at once"),
    }
}

/// The server ids the host was asked for, job by job.
fn asked(jobs: &Jobs) -> Vec<Vec<String>> {
    jobs.lock().unwrap().iter().map(|(job, _)| job.request.ids.clone()).collect()
}

/// The jobs asking for `server` come whole (or as `answer` says, when given).
fn answer(jobs: &Jobs, server: &str, answer: Option<GraphFetchResult>) {
    let mut all = jobs.lock().unwrap();
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *all).into_iter().partition(|(job, _)| job.request.ids.iter().any(|i| i == server));
    *all = rest;
    for (job, tx) in mine {
        let result = answer.clone().unwrap_or_else(|| GraphFetchResult {
            account: job.request.account,
            email: job.request.email.clone(),
            fetched: job.request.ids.iter().map(|id| GraphFetched { id: id.clone(), mime: whole(id) }).collect(),
            ..Default::default()
        });
        let _ = tx.send(GraphFetchResult { account: job.request.account, email: job.request.email.clone(), ..result });
    }
}

#[test]
fn an_agent_reading_an_old_message_gets_the_whole_of_it() {
    let (mut app, ids, jobs) = window(1);
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": ids[0]}));
    assert!(pending(&out), "waits for the download");
    assert_eq!(asked(&jobs), [["AAOLD0"]]);
    assert!(reply.try_recv().is_err(), "no answer before the message is here");
    answer(&jobs, "AAOLD0", None);
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let got = &v["result"];
    assert!(got["body"].as_str().unwrap().contains("All of AAOLD0, enclosed."), "{got}");
    assert!(got.get("bodyWithheld").is_none() && got.get("notDownloaded").is_none(), "{got}");
    assert_eq!(got["attachments"][0]["name"], "plan.bin");
    assert!(!app.session.mailbox.message(ids[0]).unwrap().unfetched);
    assert!(!app.fetching.busy());
}

/// The same of an Exchange server account (EWS), whose old mail is downloaded by its own host.
#[test]
fn an_agent_reading_an_old_message_of_an_exchange_account_gets_the_whole_of_it() {
    let mut app = MailApp::new(Session::at(mailcraft_model::Mailbox::default(), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let added = app.execute(
        "account.add",
        json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}}),
    );
    let ada = added.unwrap()["id"].as_u64().unwrap();
    app.passwords.insert(ada, "invented-password".into());
    app.session.sync_progress.full_paused = true;
    let inbox = app.session.mailbox.folder_of_kind(ada, FolderKind::Inbox).unwrap();
    let old = Message {
        account: ada,
        folder: inbox,
        subject: "Old".into(),
        received: OLD,
        unfetched: true,
        body: Body { text: "A preview".into(), html: None },
        server: Some(ServerMessage { id: "M0".into(), folder: "F1".into(), ..Default::default() }),
        ..Default::default()
    };
    let id = app.session.mailbox.add_message(old).unwrap();
    let jobs: Arc<Mutex<Vec<(crate::ews_mail::EwsFetchJob, mpsc::Sender<GraphFetchResult>)>>> = Default::default();
    let kept = jobs.clone();
    app.services.ews_fetch = Some(Box::new(move |job: crate::ews_mail::EwsFetchJob| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push((job, tx));
        rx
    }));
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": id}));
    assert!(pending(&out));
    let (job, tx) = jobs.lock().unwrap().pop().unwrap();
    assert_eq!(job.request.ids, ["M0"]);
    assert!(!job.request.background, "asked for at once, not as the background's");
    let fetched = vec![GraphFetched { id: "M0".into(), mime: whole("M0") }];
    tx.send(GraphFetchResult { account: ada, email: job.request.email.clone(), fetched, ..Default::default() }).unwrap();
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert!(v["result"]["body"].as_str().unwrap().contains("All of M0, enclosed."), "{v}");
    assert_eq!(v["result"]["attachments"][0]["name"], "plan.bin");
}

#[test]
fn an_agent_saving_an_attachment_of_an_old_message_gets_its_bytes() {
    let (mut app, ids, jobs) = window(1);
    let (out, reply) = agent(&mut app, "mail.saveAttachment", json!({"id": ids[0], "index": 0}));
    assert!(pending(&out));
    answer(&jobs, "AAOLD0", None);
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["result"]["data"], mailcraft_engine::cmd::base64_encode(b"PLAN"), "{v}");
}

#[test]
fn an_agents_read_leaves_the_owners_download_alone() {
    let (mut app, ids, jobs) = window(2);
    // The owner's Reply waits for its message.
    let r = app.run("mail.reply", json!({"id": ids[0]})).unwrap();
    assert_eq!(r["pending"], "download");
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": ids[1]}));
    assert!(pending(&out));
    assert_eq!(asked(&jobs), [["AAOLD0"], ["AAOLD1"]], "each on its own");
    answer(&jobs, "AAOLD1", None);
    app.poll_agent_reads();
    assert_eq!(reply.try_recv().unwrap()["ok"], true);
    // The owner's is still under way, and the Reply still waits for it.
    assert!(app.fetching.fetching(ids[0]));
    assert!(app.session.driver.fetch.then.is_some());
    assert!(app.session.compose.is_none());
    answer(&jobs, "AAOLD0", None);
    app.drive_fetch();
    assert!(app.session.compose.is_some(), "the Reply went on once its message came");
}

#[test]
fn not_signed_in_an_agent_gets_the_preview_said_to_be_one() {
    let (mut app, ids, jobs) = window(1);
    app.graph_tokens.clear();
    let v = done(agent(&mut app, "mail.get", json!({"id": ids[0]})).0);
    assert_eq!(v["ok"], true, "{v}");
    let got = &v["result"];
    assert_eq!(got["body"], "A preview");
    assert_eq!(got["bodyWithheld"], mailcraft_engine::cmd::BODY_PREVIEW_ONLY);
    assert_eq!(got["attachmentsOnServer"], true);
    assert!(got["notDownloaded"].as_str().unwrap().contains("signed in"), "{got}");
    // A command that needs what isn't here does nothing, and says why.
    let v = done(agent(&mut app, "mail.saveAttachment", json!({"id": ids[0], "index": 0})).0);
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("Nothing was done"), "{v}");
    assert!(asked(&jobs).is_empty());
}

#[test]
fn working_offline_nothing_is_downloaded_for_an_agent() {
    let (mut app, ids, jobs) = window(1);
    app.session.prefs.offline = true;
    let v = done(agent(&mut app, "mail.get", json!({"id": ids[0]})).0);
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("offline"), "{v}");
    assert!(asked(&jobs).is_empty());
}

#[test]
fn a_server_that_doesnt_answer_in_time_is_called_off_and_said() {
    let (mut app, ids, jobs) = window(1);
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": ids[0]}));
    assert!(pending(&out));
    app.poll_agent_reads_at(now_ms() + WAIT_MS / 2.0);
    assert!(reply.try_recv().is_err(), "still waiting");
    app.poll_agent_reads_at(now_ms() + WAIT_MS + 1.0);
    let v = reply.try_recv().unwrap();
    assert_eq!(v["result"]["bodyWithheld"], mailcraft_engine::cmd::BODY_PREVIEW_ONLY);
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("in time"), "{v}");
    assert!(jobs.lock().unwrap()[0].0.cancel.load(Ordering::Relaxed), "the download is called off");
    assert!(!app.fetching.busy());
}

#[test]
fn a_message_its_server_no_longer_has_is_said_to_be_gone() {
    let (mut app, ids, jobs) = window(1);
    let (out, reply) = agent(&mut app, "mail.saveAttachment", json!({"id": ids[0], "index": 0}));
    assert!(pending(&out));
    answer(&jobs, "AAOLD0", Some(GraphFetchResult { missing: vec!["AAOLD0".into()], ..Default::default() }));
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("no longer has it"), "{v}");
}

#[test]
fn another_mailbox_calls_an_agents_read_off() {
    let (mut app, ids, jobs) = window(1);
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": ids[0]}));
    assert!(pending(&out));
    app.fetching.forget();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("another mailbox"), "{v}");
    assert!(jobs.lock().unwrap()[0].0.cancel.load(Ordering::Relaxed));
}

#[test]
fn only_so_many_reads_wait_at_once() {
    let (mut app, ids, jobs) = window(MOST + 1);
    for id in &ids[..MOST] {
        assert!(pending(&agent(&mut app, "mail.get", json!({"id": id})).0));
    }
    let v = done(agent(&mut app, "mail.get", json!({"id": ids[MOST]})).0);
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("too many"), "{v}");
    assert_eq!(asked(&jobs).len(), MOST);
}

/// Downloads given up on may still be under way: they count against the most at once until they
/// end, whether too slow or another mailbox was opened (#3099 review).
#[test]
fn reads_given_up_on_count_until_their_downloads_end() {
    let (mut app, ids, jobs) = window(MOST + 1);
    for id in &ids[..MOST - 1] {
        assert!(pending(&agent(&mut app, "mail.get", json!({"id": id})).0));
    }
    app.poll_agent_reads_at(now_ms() + WAIT_MS + 1.0);
    assert!(app.fetching.agents.is_empty() && !app.fetching.busy());
    assert!(pending(&agent(&mut app, "mail.get", json!({"id": ids[MOST - 1]})).0));
    app.fetching.forget();
    let v = done(agent(&mut app, "mail.get", json!({"id": ids[MOST]})).0);
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("too many"), "{v}");
    assert_eq!(asked(&jobs).len(), MOST);
    // Once the first has ended (its server answered), there is room for one more.
    answer(&jobs, "AAOLD0", None);
    assert!(pending(&agent(&mut app, "mail.get", json!({"id": ids[MOST]})).0));
}

/// A read that leaves the message to the selection reads the message that was selected when it
/// was asked, though another is selected while it downloads; one it names is read as named
/// (#3099 review).
#[test]
fn a_read_of_the_selection_stays_with_the_message_it_was_asked_of() {
    let (mut app, ids, jobs) = window(3);
    app.execute("mail.select", json!({"id": ids[0]})).unwrap();
    let (out, reply) = agent(&mut app, "mail.get", json!({}));
    assert!(pending(&out));
    assert_eq!(asked(&jobs), [["AAOLD0"]]);
    app.execute("mail.select", json!({"id": ids[2]})).unwrap();
    answer(&jobs, "AAOLD0", None);
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["result"]["id"], ids[0], "{v}");
    assert!(v["result"]["body"].as_str().unwrap().contains("All of AAOLD0, enclosed."), "{v}");
    // Nor is another message said not to have been downloaded.
    app.execute("mail.select", json!({"id": ids[1]})).unwrap();
    let (out, reply) = agent(&mut app, "mail.get", json!({}));
    assert!(pending(&out));
    app.execute("mail.select", json!({"id": ids[2]})).unwrap();
    answer(&jobs, "AAOLD1", Some(GraphFetchResult { missing: vec!["AAOLD1".into()], ..Default::default() }));
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["result"]["id"], ids[1], "{v}");
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("no longer has it"), "{v}");
    // A message named is read as named.
    let (out, reply) = agent(&mut app, "mail.viewSource", json!({"id": ids[2]}));
    assert!(pending(&out));
    answer(&jobs, "AAOLD2", None);
    app.poll_agent_reads();
    assert_eq!(reply.try_recv().unwrap()["ok"], true);
}

/// So does one asked for by the command's own name with no parameters at all (`null`), as an
/// agent may send it straight to the control channel (#3099 review).
#[test]
fn a_read_of_the_selection_by_its_own_name_with_no_parameters_stays_with_its_message() {
    let (mut app, ids, jobs) = window(2);
    app.execute("mail.select", json!({"id": ids[0]})).unwrap();
    let (request, reply) = ControlRequest::new("mail.get", Value::Null);
    let request = request.from_agent(Vec::new());
    assert!(pending(&crate::agent_gate::screen(&mut app, &request, &[]).unwrap()));
    assert_eq!(asked(&jobs), [["AAOLD0"]]);
    app.execute("mail.select", json!({"id": ids[1]})).unwrap();
    answer(&jobs, "AAOLD0", Some(GraphFetchResult { missing: vec!["AAOLD0".into()], ..Default::default() }));
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["result"]["id"], ids[0], "{v}");
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("no longer has it"), "{v}");
}

#[test]
fn a_whole_message_is_read_at_once() {
    let (mut app, ids, jobs) = window(1);
    app.session.mailbox.message_mut(ids[0]).unwrap().unfetched = false;
    let v = done(agent(&mut app, "mail.get", json!({"id": ids[0]})).0);
    assert_eq!(v["ok"], true);
    assert!(asked(&jobs).is_empty());
}

/// A message its server wouldn't give whole for its size: the agent is told how large a message
/// is downloaded, a Microsoft account's and an Exchange server's.
#[test]
fn an_agent_is_told_the_largest_message_downloaded_when_one_is_too_large() {
    let (mut app, ids, jobs) = window(1);
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": ids[0]}));
    assert!(pending(&out));
    let refused = vec!["AAOLD0".to_owned()];
    answer(&jobs, "AAOLD0", Some(GraphFetchResult { failed: refused.clone(), too_large: refused, ..Default::default() }));
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["result"]["notDownloaded"], "it is larger than 160 MB, the most MailCraft downloads from a Microsoft account", "{v}");
    // An Exchange server account's.
    let mut app = MailApp::new(Session::at(mailcraft_model::Mailbox::default(), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let added = app.execute(
        "account.add",
        json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}}),
    );
    let ada = added.unwrap()["id"].as_u64().unwrap();
    app.passwords.insert(ada, "invented-password".into());
    app.session.sync_progress.full_paused = true;
    let inbox = app.session.mailbox.folder_of_kind(ada, FolderKind::Inbox).unwrap();
    let old = Message {
        account: ada,
        folder: inbox,
        subject: "Holiday photos".into(),
        received: OLD,
        unfetched: true,
        body: Body { text: "A preview".into(), html: None },
        server: Some(ServerMessage { id: "M0".into(), folder: "F1".into(), ..Default::default() }),
        ..Default::default()
    };
    let id = app.session.mailbox.add_message(old).unwrap();
    let jobs: Arc<Mutex<Vec<(crate::ews_mail::EwsFetchJob, mpsc::Sender<GraphFetchResult>)>>> = Default::default();
    let kept = jobs.clone();
    app.services.ews_fetch = Some(Box::new(move |job: crate::ews_mail::EwsFetchJob| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push((job, tx));
        rx
    }));
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": id}));
    assert!(pending(&out));
    let (job, tx) = jobs.lock().unwrap().pop().unwrap();
    let refused = vec!["M0".to_owned()];
    tx.send(GraphFetchResult { account: ada, email: job.request.email.clone(), failed: refused.clone(), too_large: refused, ..Default::default() })
        .unwrap();
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["result"]["notDownloaded"], "it is larger than 150 MB, the most MailCraft downloads from an Exchange server", "{v}");
}

/// Work Offline turned on while an agent's message is being downloaded: the download is called
/// off, what it brings all the same isn't taken in, and the agent is told why it has the preview
/// (#3099 review).
#[test]
fn work_offline_calls_off_the_downloads_under_way_for_agents() {
    let (mut app, ids, jobs) = window(2);
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": ids[0]}));
    assert!(pending(&out));
    let (out, saving) = agent(&mut app, "mail.saveAttachment", json!({"id": ids[1], "index": 0}));
    assert!(pending(&out));
    app.execute("sync.offline", json!({"value": true})).unwrap();
    assert!(jobs.lock().unwrap().iter().all(|(job, _)| job.cancel.load(Ordering::Relaxed)), "called off at once");
    // (The first came all the same, before the next frame.)
    answer(&jobs, "AAOLD0", None);
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert_eq!(v["result"]["body"], "A preview", "{v}");
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("offline"), "{v}");
    let v = saving.try_recv().unwrap();
    assert!(v["ok"] == false && v["error"].as_str().unwrap().contains("offline"), "{v}");
    assert!(ids.iter().all(|id| app.session.mailbox.message(*id).unwrap().unfetched), "nothing of it was taken in");
    assert!(!app.fetching.busy());
}

/// Nor is it taken in when the owner is back online before the window looked at it.
#[test]
fn a_download_called_off_by_work_offline_stays_called_off_once_back_online() {
    let (mut app, ids, jobs) = window(1);
    let (out, reply) = agent(&mut app, "mail.get", json!({"id": ids[0]}));
    assert!(pending(&out));
    app.execute("sync.offline", json!({"value": true})).unwrap();
    app.execute("sync.offline", json!({"value": false})).unwrap();
    answer(&jobs, "AAOLD0", None);
    app.poll_agent_reads();
    let v = reply.try_recv().unwrap();
    assert!(v["result"]["notDownloaded"].as_str().unwrap().contains("offline"), "{v}");
    assert!(app.session.mailbox.message(ids[0]).unwrap().unfetched);
}

/// `mail.details` reads the header alone, which is here: when the message can't be downloaded it
/// answers from that, as it did before an agent's read waited for the download, and says why there
/// is no more (#3099 review).
#[test]
fn details_answer_from_the_header_that_is_here_when_the_message_cannot_be_downloaded() {
    let (mut app, ids, jobs) = window(1);
    app.session.mailbox.message_mut(ids[0]).unwrap().headers = vec![("Return-Path".into(), "<bounce@example.org>".into())];
    let header = |v: &Value| {
        assert_eq!(v["ok"], true, "{v}");
        assert!(v["result"]["source"].as_str().unwrap().contains("bounce@example.org"), "{v}");
        assert!(v["result"]["summary"].as_array().unwrap().iter().any(|line| line["key"] == "returnPath"), "{v}");
        v["result"]["notDownloaded"].as_str().unwrap().to_owned()
    };
    // The server can't be reached.
    let (out, reply) = agent(&mut app, "mail.details", json!({"id": ids[0]}));
    assert!(pending(&out));
    answer(&jobs, "AAOLD0", Some(GraphFetchResult { offline: true, ..Default::default() }));
    app.poll_agent_reads();
    assert!(header(&reply.try_recv().unwrap()).contains("couldn't be reached"));
    // Not signed in, and working offline.
    app.graph_tokens.clear();
    assert!(header(&done(agent(&mut app, "mail.details", json!({"id": ids[0]})).0)).contains("signed in"));
    app.session.prefs.offline = true;
    assert!(header(&done(agent(&mut app, "mail.details", json!({"id": ids[0]})).0)).contains("offline"));
    // The source, body and all, stays out of reach.
    let v = done(agent(&mut app, "mail.viewSource", json!({"id": ids[0]})).0);
    assert_eq!(v["ok"], false, "{v}");
}

/// MailCraft closes while an agent waits for a message: it is told that nothing was carried out, at
/// once, and the download is called off.
#[test]
fn closing_answers_the_reads_that_wait_for_their_message() {
    let (mut app, ids, jobs) = window(2);
    let waiting: Vec<_> = [("mail.get", json!({"id": ids[0]})), ("mail.saveAttachment", json!({"id": ids[1], "index": 0}))]
        .into_iter()
        .map(|(command, params)| {
            let (out, reply) = agent(&mut app, command, params);
            assert!(pending(&out));
            (command, reply)
        })
        .collect();
    // (One came, and wasn't taken in yet: its command didn't run either.)
    answer(&jobs, "AAOLD0", None);
    app.save_on_exit().unwrap();
    for (command, reply) in waiting {
        let v = reply.try_recv().unwrap();
        assert_eq!((&v["ok"], &v["reason"]), (&json!(false), &json!("notTakenIn")), "{v}");
        let why = v["error"].as_str().unwrap();
        assert!(why.contains("closed") && why.contains("was not carried out") && why.contains(command), "{v}");
        assert!(reply.try_recv().is_err(), "once");
    }
    assert!(app.fetching.agents.is_empty());
    assert!(jobs.lock().unwrap().iter().all(|(job, _)| job.cancel.load(Ordering::Relaxed)));
}

/// Check again keeps a message's text and files while its bytes are waited for: an agent reads them as
/// they are, offline too.
#[test]
fn a_message_checked_again_is_read_without_its_download() {
    let (mut app, ids, jobs) = window(1);
    let m = app.session.mailbox.message_mut(ids[0]).unwrap();
    m.original_wanted = true;
    m.attachments.push(mailcraft_model::Attachment { name: "plan.bin".into(), data: b"PLAN".to_vec().into(), ..Default::default() });
    app.session.prefs.offline = true;
    let v = done(agent(&mut app, "mail.get", json!({"id": ids[0]})).0);
    assert!(v["result"].get("bodyWithheld").is_none() && v["result"].get("notDownloaded").is_none(), "{v}");
    let v = done(agent(&mut app, "mail.saveAttachment", json!({"id": ids[0], "index": 0})).0);
    assert_eq!(v["ok"], true, "{v}");
    assert!(jobs.lock().unwrap().is_empty());
}

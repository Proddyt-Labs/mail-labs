// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Your organisation (File > Options > Mail): an Exchange server account's server is asked once,
//! by itself, what else its mailbox takes mail at, and again when the owner asks; what it says
//! is kept on the account and counts for the External tag. The host is a stand-in that answers as
//! told.
//!
//! The people, domains and addresses are invented.

use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::{EwsAddressList, EwsResolveResult};
use mailcraft_model::{Id, Mailbox};
use serde_json::json;

use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// A window with one Exchange server account whose password was typed, and a host that counts
/// the downloads of the whole address list and answers each with `own` as the account's own
/// entry's other addresses (`None`: the list has no entry of the account's).
fn window(own: Option<Vec<&'static str>>) -> (MailApp, Id, Arc<Mutex<usize>>) {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    let added = app
        .execute(
            "account.add",
            json!({"email": "avery@lumen.example", "kind": "exchange", "ews": {"url": "https://exchange.lumen.example/EWS/Exchange.asmx"}}),
        )
        .unwrap();
    let account = added["id"].as_u64().unwrap();
    app.passwords.insert(account, "an invented password".into());
    let downloads = Arc::new(Mutex::new(0usize));
    let count = downloads.clone();
    app.services.ews_resolve = Some(Box::new(move |job| {
        let (tx, rx) = std::sync::mpsc::channel();
        if job.request.address_list {
            *count.lock().unwrap() += 1;
            let own_addresses = own.as_ref().map(|l| l.iter().map(|a| a.to_string()).collect::<Vec<_>>());
            let list = EwsAddressList { name: "Address list".into(), sequence: 3, own_addresses: own_addresses.clone(), ..Default::default() };
            tx.send(EwsResolveResult { account: job.request.account, address_list: Some(list), own_addresses, ..Default::default() }).unwrap();
        }
        rx
    }));
    (app, account, downloads)
}

fn poll(app: &mut MailApp) {
    let ctx = egui::Context::default();
    app.poll_address_book(&ctx);
    app.poll_address_book(&ctx);
}

fn tagged_external(app: &mut MailApp, account: Id, from: &str) -> bool {
    let folder = app.session.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    let m = mailcraft_model::Message { account, folder, from: mailcraft_model::Address::new("Jordan Lee", from), uid: 3, ..Default::default() };
    app.session.sender_warnings(&m, false).iter().any(|w| w.kind() == "external")
}

#[test]
fn the_server_is_asked_once_by_itself_and_what_it_says_is_kept() {
    let (mut app, account, downloads) = window(Some(vec!["Avery@Corvid.example", "aq@brightfield.example"]));
    assert!(tagged_external(&mut app, account, "jordan@corvid.example"));
    // Not in People: the list is downloaded for the organisation alone.
    poll(&mut app);
    assert_eq!(*downloads.lock().unwrap(), 1);
    let kept = app.session.mailbox.account(account).and_then(|a| a.server_addresses.clone());
    assert_eq!(kept, Some(vec!["avery@corvid.example".to_string(), "aq@brightfield.example".to_string()]));
    assert!(!tagged_external(&mut app, account, "jordan@corvid.example"));
    // Said once: not asked again by itself, and nothing for Undo to take back.
    poll(&mut app);
    poll(&mut app);
    assert_eq!(*downloads.lock().unwrap(), 1);
    assert!(app.session.mailbox.account(account).is_some_and(|a| a.server_addresses.is_some()));
}

#[test]
fn an_account_with_no_entry_of_its_own_is_asked_again_only_a_while_later() {
    let (mut app, account, downloads) = window(None);
    poll(&mut app);
    poll(&mut app);
    assert_eq!(*downloads.lock().unwrap(), 1);
    assert_eq!(app.session.mailbox.account(account).and_then(|a| a.server_addresses.clone()), None);
}

#[test]
fn read_from_server_asks_again_at_once() {
    let (mut app, account, downloads) = window(Some(vec!["avery@corvid.example"]));
    poll(&mut app);
    assert_eq!(*downloads.lock().unwrap(), 1);
    assert_eq!(app.run("ui.readOrganisation", json!({})).unwrap(), json!({"accounts": [account]}));
    poll(&mut app);
    assert_eq!(*downloads.lock().unwrap(), 2);
    poll(&mut app);
    assert_eq!(*downloads.lock().unwrap(), 2, "once a press");
    assert!(app.run("ui.readOrganisation", json!({"account": 999})).is_err());
}

#[test]
fn nothing_is_asked_while_working_offline() {
    let (mut app, _, downloads) = window(Some(vec!["avery@corvid.example"]));
    app.execute("sync.offline", json!({"value": true})).unwrap();
    poll(&mut app);
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(*downloads.lock().unwrap(), 0);
}

#[test]
fn the_row_shows_the_domains_from_the_owners_addresses_and_those_added() {
    let (mut app, account, _) = window(Some(vec!["avery@corvid.example"]));
    poll(&mut app);
    app.run("mail.setOrganisationDomains", json!({"domains": ["harbor.example"]})).unwrap();
    let (from_addresses, added) = super::domains(&mut app);
    let fixed: Vec<(&str, Vec<&str>)> = from_addresses.iter().map(|(d, a)| (d.as_str(), a.iter().map(String::as_str).collect())).collect();
    assert_eq!(fixed, [("corvid.example", vec!["avery@corvid.example"]), ("lumen.example", vec!["avery@lumen.example"])]);
    assert_eq!(added, ["harbor.example"]);
    assert!(app.session.mailbox.account(account).is_some());
}

/// What the stand-in host was asked for the whole list: the generation held, and whether the list
/// held has no entry of the account's own; with each job's cancel.
type Asked = Arc<Mutex<Vec<(Option<u32>, bool, Arc<std::sync::atomic::AtomicBool>)>>>;
/// The answers of downloads held back, to be given when the test says.
type Held = Arc<Mutex<Vec<std::sync::mpsc::Sender<EwsResolveResult>>>>;

/// [`window`] with a host that writes down what it was asked and answers each download with what
/// `answer` makes of its number (from 0) and request, or holds it back (`None`).
fn window_answering(
    answer: impl Fn(usize, &mailcraft_model::sync::EwsResolveRequest) -> Option<EwsResolveResult> + Send + Sync + 'static,
) -> (MailApp, Id, Asked, Held) {
    let (mut app, account, _) = window(None);
    let (asked, held): (Asked, Held) = (Arc::default(), Arc::default());
    let (log, keep) = (asked.clone(), held.clone());
    app.services.ews_resolve = Some(Box::new(move |job| {
        let (tx, rx) = std::sync::mpsc::channel();
        if job.request.address_list {
            let n = {
                let mut log = log.lock().unwrap();
                log.push((job.request.address_list_held, job.request.own_not_held, job.cancel.clone()));
                log.len() - 1
            };
            match answer(n, &job.request) {
                Some(result) => tx.send(result).unwrap(),
                None => keep.lock().unwrap().push(tx),
            }
        }
        rx
    }));
    (app, account, asked, held)
}

/// The list of generation 3, whose entry of the account's own says `own`.
fn list(account: Id, own: Option<Vec<&str>>) -> EwsResolveResult {
    let own_addresses = own.map(|l| l.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    let list = EwsAddressList { name: "Address list".into(), sequence: 3, own_addresses: own_addresses.clone(), ..Default::default() };
    EwsResolveResult { account, address_list: Some(list), own_addresses, ..Default::default() }
}

fn said(app: &MailApp, account: Id) -> Option<Vec<String>> {
    app.session.mailbox.account(account).and_then(|a| a.server_addresses.clone())
}

/// A domain of the owner's own addresses that the owner added too keeps its fixed chip (with the
/// addresses), and the one added can still be taken away.
#[test]
fn a_domain_both_of_an_address_and_added_keeps_its_fixed_chip() {
    let (mut app, _, _) = window(Some(vec!["avery@corvid.example"]));
    poll(&mut app);
    app.run("mail.setOrganisationDomains", json!({"domains": ["corvid.example", "lumen.example"]})).unwrap();
    let (from_addresses, added) = super::domains(&mut app);
    assert_eq!(from_addresses.get("corvid.example"), Some(&vec!["avery@corvid.example".to_string()]));
    assert_eq!(from_addresses.get("lumen.example"), Some(&vec!["avery@lumen.example".to_string()]));
    assert_eq!(added, ["corvid.example", "lumen.example"]);
}

/// The host is told which download nobody asked for: the owner isn't asked for a password that one
/// is turned down with (#2325).
#[test]
fn the_host_is_told_which_download_nobody_asked_for() {
    let quiet: Arc<Mutex<Vec<bool>>> = Arc::default();
    let log = quiet.clone();
    let (mut app, _, _, _) = window_answering(move |_, request| {
        log.lock().unwrap().push(request.quiet);
        Some(list(request.account, Some(vec!["avery@corvid.example"])))
    });
    poll(&mut app);
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(*quiet.lock().unwrap(), [true, false]);
}

/// A read again that fails is said, though an earlier one was read; what that one said stays.
#[test]
fn a_read_again_that_fails_is_said_though_an_earlier_one_was_read() {
    let (mut app, account, _, _) = window_answering(|n, request| {
        Some(if n == 0 {
            list(request.account, Some(vec!["avery@corvid.example"]))
        } else {
            EwsResolveResult {
                account: request.account,
                error: Some("Couldn't download the organisation's address book: refused".into()),
                ..Default::default()
            }
        })
    });
    poll(&mut app);
    assert!(super::organisation_errors(&app).is_empty());
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(super::organisation_errors(&app), ["Couldn't download the organisation's address book: refused"]);
    assert_eq!(said(&app, account), Some(vec!["avery@corvid.example".to_string()]));
}

/// A failed read's reason, and as many domains as an owner may add, stay within a small window.
/// (Pictures of both when `MAILCRAFT_SHOTS_DIR` names a folder.)
#[test]
fn a_failed_read_and_many_domains_stay_within_a_small_window() {
    use egui_kittest::kittest::Queryable as _;
    let why = "Couldn't download the organisation's address book: the server refused it.";
    for (name, size, count) in [("error", egui::vec2(1280.0, 800.0), 1), ("many", egui::vec2(900.0, 640.0), 40)] {
        let (mut app, _, _, _) = window_answering(move |n, request| {
            Some(if n == 0 {
                list(request.account, Some(vec!["avery@corvid.example"]))
            } else {
                EwsResolveResult { account: request.account, error: Some(why.into()), ..Default::default() }
            })
        });
        poll(&mut app);
        app.run("ui.readOrganisation", json!({})).unwrap();
        poll(&mut app);
        let added: Vec<String> = (1..=count).map(|n| format!("branch-{n}.harbor.example")).collect();
        app.run("mail.setOrganisationDomains", json!({"domains": added})).unwrap();
        app.execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .with_size(size)
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, app: &mut MailApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(6);
        harness.get_by_label("Your organisation").scroll_to_me();
        harness.run_steps(6);
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            harness.render().unwrap().save(std::path::Path::new(&dir).join(format!("organisation-{name}.png"))).unwrap();
        }
        for label in added.iter().map(String::as_str).chain([why, "lumen.example"]) {
            let rect = harness.get_by_label(label).rect();
            assert!(rect.width() > 0.0 && rect.left() >= 0.0 && rect.right() <= size.x, "{name}: {label}: {rect:?}");
        }
    }
}

/// An `account` that names no account is refused, not taken for every account.
#[test]
fn an_account_that_is_not_one_is_refused() {
    let (mut app, _, _) = window(Some(vec!["avery@corvid.example"]));
    for bad in [json!({"account": "999"}), json!({"account": -1}), json!({"account": "avery"}), json!({"account": 0}), json!({"account": null})] {
        assert!(app.run("ui.readOrganisation", bad.clone()).is_err(), "{bad}");
    }
    assert!(app.organisation_asked.is_empty());
}

/// Read from server while a download is under way (which set out before it) is not used up by
/// it: the list is asked for again once that one has come.
#[test]
fn read_from_server_during_a_download_asks_again_once_it_has_come() {
    let (mut app, account, asked, held) = window_answering(|_, _| None);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1);
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1, "one download at a time");
    let first = held.lock().unwrap().remove(0);
    first.send(list(account, Some(vec!["avery@corvid.example"]))).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2);
    assert!(app.organisation_asked.is_empty());
}

/// Work Offline lets a download under way go (its job is called off), and it is asked for again
/// at once when Work Offline is off.
#[test]
fn work_offline_lets_a_download_go_and_it_is_asked_again_once_online() {
    let (mut app, _, asked, _) = window_answering(|_, _| None);
    poll(&mut app);
    assert!(app.downloading_address_list());
    app.execute("sync.offline", json!({"value": true})).unwrap();
    assert!(!app.downloading_address_list());
    assert!(asked.lock().unwrap()[0].2.load(std::sync::atomic::Ordering::Relaxed), "the job is called off");
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1);
    app.execute("sync.offline", json!({"value": false})).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2);
}

/// Read from server with the generation held still published: the request says whether the list
/// held has an entry of the account's own (when it hasn't, the host looks its address up); when
/// it has, what it says is what the server says.
#[test]
fn read_from_server_with_the_list_held_unchanged() {
    for own in [None, Some(vec!["avery@corvid.example"])] {
        let first = own.clone();
        let (mut app, account, asked, _) = window_answering(move |n, request| {
            Some(if n == 0 {
                list(request.account, first.clone())
            } else {
                EwsResolveResult { account: request.account, address_list_unchanged: true, ..Default::default() }
            })
        });
        poll(&mut app);
        // (Forgotten meanwhile, as when the account became another mailbox and back.)
        app.session.mailbox.account_mut(account).unwrap().server_addresses = None;
        app.run("ui.readOrganisation", json!({})).unwrap();
        poll(&mut app);
        let log: Vec<(Option<u32>, bool)> = asked.lock().unwrap().iter().map(|(held, own, _)| (*held, *own)).collect();
        assert_eq!(log, [(None, false), (Some(3), own.is_none())]);
        let expected = own.map(|l| l.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert_eq!(said(&app, account), expected);
    }
}

/// Read from server for an account whose server has said what else its mailbox takes mail at,
/// People not showing its list: Work Offline lets the download go, and the ask is kept, so it is
/// asked for again once Work Offline is off.
#[test]
fn read_from_server_let_go_by_work_offline_is_asked_again_once_online() {
    let (mut app, account, asked, _) = window_answering(|n, request| (n == 0).then(|| list(request.account, Some(vec!["avery@corvid.example"]))));
    poll(&mut app);
    assert_eq!(said(&app, account), Some(vec!["avery@corvid.example".to_string()]));
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2);
    assert!(app.downloading_address_list());
    app.execute("sync.offline", json!({"value": true})).unwrap();
    assert!(asked.lock().unwrap()[1].2.load(std::sync::atomic::Ordering::Relaxed), "the job is called off");
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2);
    app.execute("sync.offline", json!({"value": false})).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 3);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 3, "once a press");
}

/// What a download the server turned the password down for comes back with.
fn refused(account: Id) -> EwsResolveResult {
    let error = Some("Couldn't download the organisation's address book: the server turned the password down".to_string());
    EwsResolveResult { account, error, auth_refused: true, ..Default::default() }
}

/// A read by itself that the server turns the password down for keeps the password and asks for
/// no sign-in (the account's mail, which signs in the same way, says whether it is wrong); the
/// refusal is said in File > Options > Mail, and the read is not tried again a minute later.
#[test]
fn a_read_by_itself_turned_down_keeps_the_password_and_asks_nothing() {
    let (mut app, account, asked, _) = window_answering(|_, request| Some(refused(request.account)));
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert_eq!(app.passwords.get(&account).map(mailcraft_model::secret::Secret::as_str), Some("an invented password"));
    assert!(!app.jmap_refused.contains(&account) && !app.ews_refused.contains(&account), "no sign-in asked for");
    assert_eq!(super::organisation_errors(&app), ["Couldn't download the organisation's address book: the server turned the password down"]);
    // (Tried two minutes ago.)
    for held in &mut app.address_lists {
        held.at_ms -= crate::address_book::RETRY_MS * 2.0;
    }
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1, "not tried again with the same password a minute later");
}

/// A read the owner asked for (Read from server) that the server turns the password down for
/// forgets it, as every other refusal of the account's password does.
#[test]
fn a_read_asked_for_turned_down_forgets_the_password() {
    let (mut app, account, asked, _) = window_answering(|n, request| {
        Some(if n == 0 { list(request.account, Some(vec!["avery@corvid.example"])) } else { refused(request.account) })
    });
    poll(&mut app);
    assert!(app.passwords.contains_key(&account));
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2);
    assert!(!app.passwords.contains_key(&account) && app.jmap_refused.contains(&account));
    assert_eq!(said(&app, account), Some(vec!["avery@corvid.example".to_string()]));
}

/// A download that failed (each way it can), with the look-up of the account's own address
/// answering `own`.
fn failed(account: Id, kind: usize, own: Option<Vec<&str>>) -> EwsResolveResult {
    let (why, lasting, auth_refused) = match kind {
        0 => ("the server publishes none for this account", true, false),
        1 => ("it is larger than MailCraft downloads", true, false),
        2 => ("the file the server sent can't be read", true, false),
        3 => ("the server couldn't be reached", false, false),
        _ => ("the server turned the password down", false, true),
    };
    let own_looked_up = own.is_some();
    EwsResolveResult {
        account,
        error: Some(format!("Couldn't download the organisation's address book: {why}")),
        address_list_lasting: lasting,
        auth_refused,
        own_addresses: own.map(|l| l.iter().map(|a| a.to_string()).collect()),
        own_looked_up,
        ..Default::default()
    }
}

/// What the address list's own entry of the account said stays whatever way a later download
/// fails: the look-up of its own address, which answers with fewer, doesn't replace it, and why
/// the download failed is said.
#[test]
fn a_failed_read_keeps_what_the_address_list_said() {
    let fuller = vec!["avery@corvid.example", "aq@brightfield.example", "avery@harbor.example"];
    for kind in 0..5 {
        let first = fuller.clone();
        let (mut app, account, _, _) = window_answering(move |n, request| {
            Some(if n == 0 { list(request.account, Some(first.clone())) } else { failed(request.account, kind, Some(vec!["avery@corvid.example"])) })
        });
        poll(&mut app);
        app.run("ui.readOrganisation", json!({})).unwrap();
        poll(&mut app);
        assert_eq!(said(&app, account), Some(fuller.iter().map(|a| a.to_string()).collect()), "{kind}");
        assert_eq!(super::organisation_errors(&app).len(), 1, "{kind}: why it failed is said");
    }
}

/// With nothing said by the address list, the look-up of the account's own address fills it.
#[test]
fn a_look_up_fills_an_account_with_nothing_said() {
    let (mut app, account, _, _) = window_answering(|_, request| Some(failed(request.account, 0, Some(vec!["avery@corvid.example"]))));
    poll(&mut app);
    assert_eq!(said(&app, account), Some(vec!["avery@corvid.example".to_string()]));
    assert!(super::organisation_errors(&app).is_empty());
}

/// Read from server for an account whose server has said what else its mailbox takes mail at,
/// with no password at hand: why it didn't go is said, nothing is asked while there is none, and
/// the read goes once one has been typed.
#[test]
fn read_from_server_without_a_password_goes_once_one_is_typed() {
    let (mut app, account, asked, _) = window_answering(|_, request| Some(list(request.account, Some(vec!["avery@corvid.example"]))));
    poll(&mut app);
    assert_eq!(said(&app, account), Some(vec!["avery@corvid.example".to_string()]));
    let password = app.passwords.remove(&account).unwrap();
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert_eq!(super::organisation_errors(&app).len(), 1, "why it didn't go is said");
    app.passwords.insert(account, password);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2, "once a press");
    assert!(super::organisation_errors(&app).is_empty());
}

/// Read from server kept for later (Work Offline was on) is the mailbox's it was pressed in:
/// another mailbox opened meanwhile, whose account has the same id and whose server has said, is
/// not read again for it.
#[test]
fn read_from_server_kept_for_later_is_not_another_mailboxs() {
    let (mut app, account, asked, _) = window_answering(|_, request| Some(list(request.account, Some(vec!["avery@corvid.example"]))));
    poll(&mut app);
    assert_eq!(said(&app, account), Some(vec!["avery@corvid.example".to_string()]));
    app.execute("sync.offline", json!({"value": true})).unwrap();
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    // The same file opened again: its account has the same id, and what its server said. Its
    // servers confirmed and its password typed, as the owner's own would be.
    let same = app.session.mailbox.clone();
    app.session.replace_mailbox(same, None);
    app.drop_secrets_if_replaced();
    app.confirm_servers().unwrap();
    app.passwords.insert(account, "an invented password".into());
    app.execute("sync.offline", json!({"value": false})).unwrap();
    poll(&mut app);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1, "nobody asked to read this mailbox's account again");
    assert!(app.organisation_asked.is_empty());
}

/// Read from server kept for later is the account's as it was then: pointed at another server
/// meanwhile, the account is another mailbox, which the ask is not for.
#[test]
fn read_from_server_kept_for_later_goes_when_the_account_is_another_mailbox() {
    let (mut app, account, _, _) = window_answering(|_, request| Some(list(request.account, Some(vec!["avery@corvid.example"]))));
    poll(&mut app);
    app.execute("sync.offline", json!({"value": true})).unwrap();
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(app.organisation_asked.len(), 1);
    app.execute("account.edit", json!({"id": account, "ews": {"url": "https://exchange.corvid.example/EWS/Exchange.asmx"}})).unwrap();
    poll(&mut app);
    assert!(app.organisation_asked.is_empty());
}

/// Read from server in a mailbox whose servers aren't confirmed yet reaches no server, and is kept
/// until they are: it goes then.
#[test]
fn read_from_server_waits_for_the_servers_to_be_confirmed() {
    let (mut app, account, asked, _) = window_answering(|_, request| Some(list(request.account, Some(vec!["avery@corvid.example"]))));
    poll(&mut app);
    assert_eq!(said(&app, account), Some(vec!["avery@corvid.example".to_string()]));
    app.session.path = Some(std::path::PathBuf::from("crafted-organisation.mailcraft"));
    app.judge_mailbox();
    assert!(app.unconfirmed);
    app.run("ui.readOrganisation", json!({})).unwrap();
    poll(&mut app);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert_eq!(app.organisation_asked.len(), 1, "kept until the servers are confirmed");
    app.confirm_servers().unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2, "once a press");
    assert!(app.organisation_asked.is_empty());
}

/// Every download tried so far made two minutes older.
fn two_minutes_later(app: &mut MailApp) {
    for held in &mut app.address_lists {
        held.at_ms -= crate::address_book::RETRY_MS * 2.0;
    }
}

/// The Address Book opened after a read by itself was turned down is the owner asking: the list is
/// asked for at once, not a day later, and once, however often the window is drawn. Turned down
/// again, it is a read asked for: the password is forgotten and a sign-in asked for, and nothing
/// more goes while the book stays open, or is left and opened again.
#[test]
fn the_address_book_opened_after_a_read_by_itself_was_turned_down_tries_once() {
    let (mut app, account, asked, held) = window_answering(|n, request| (n == 0).then(|| refused(request.account)));
    poll(&mut app);
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1, "by itself, it waits a day");
    assert!(app.passwords.contains_key(&account));
    app.run("people.addressBook", json!({})).unwrap();
    for _ in 0..5 {
        poll(&mut app);
    }
    assert_eq!(asked.lock().unwrap().len(), 2, "the book opened asks at once, one at a time");
    let second = held.lock().unwrap().remove(0);
    second.send(refused(account)).unwrap();
    for _ in 0..5 {
        poll(&mut app);
    }
    assert!(!app.passwords.contains_key(&account) && app.jmap_refused.contains(&account), "treated as a read asked for");
    two_minutes_later(&mut app);
    poll(&mut app);
    app.execute("view.mail", json!({})).unwrap();
    assert_eq!(app.address_book_shown(), None);
    poll(&mut app);
    app.run("people.addressBook", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 2, "one try only");
}

/// The Address Book opened while a read by itself is still out: that one, turned down, forgets
/// nothing, and the book's own try follows it.
#[test]
fn the_address_book_opened_during_a_read_by_itself_tries_after_it_is_turned_down() {
    let (mut app, account, asked, held) = window_answering(|_, _| None);
    poll(&mut app);
    app.run("people.addressBook", json!({})).unwrap();
    poll(&mut app);
    assert_eq!(asked.lock().unwrap().len(), 1, "one download at a time");
    let first = held.lock().unwrap().remove(0);
    first.send(refused(account)).unwrap();
    poll(&mut app);
    assert!(app.passwords.contains_key(&account));
    assert_eq!(asked.lock().unwrap().len(), 2);
}

/// The Address Book's try that fails another way (the server couldn't be reached) forgets nothing
/// and isn't tried again each time the window is drawn.
#[test]
fn the_address_books_try_that_fails_another_way_is_not_repeated_at_once() {
    let (mut app, account, asked, _) =
        window_answering(|n, request| Some(if n == 0 { refused(request.account) } else { failed(request.account, 3, None) }));
    poll(&mut app);
    app.run("people.addressBook", json!({})).unwrap();
    for _ in 0..5 {
        poll(&mut app);
    }
    assert_eq!(asked.lock().unwrap().len(), 2);
    assert!(app.passwords.contains_key(&account));
}

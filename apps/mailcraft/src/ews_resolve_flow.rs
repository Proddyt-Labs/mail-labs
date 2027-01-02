// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Check Names with an Exchange server account's address list (#1262), the whole way: the window,
//! the host's own runner (`ews_runner::run_resolve`) and `mailcraft_net::https`, to a loopback
//! server that answers with the strict stand-in. Nothing here leaves the machine; every name and
//! address is invented.

use std::sync::Arc;
use std::time::Duration;

use mailcraft_engine::Session;
use mailcraft_ews::standin::StandIn;
use mailcraft_ews::standin_directory::Person;
use mailcraft_model::{Id, Mailbox};
use mailcraft_ui_egui::{MailApp, Services};
use serde_json::json;

use crate::ews_mail_flow::{ME, NOW, PASSWORD, USER, send_receive, serve};

/// A window with one Exchange server account on `url`, the host's own look-up, and a message being
/// written to `to`.
fn window(url: &str, to: &str) -> (MailApp, Id) {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let (ctx, run_ctx) = (egui::Context::default(), egui::Context::default());
    app.services.ews = Some(Box::new(move |job| crate::ews_runner::run_mail(job, &run_ctx)));
    app.services.ews_resolve = Some(Box::new(move |job| crate::ews_runner::run_resolve(job, &ctx)));
    let added = app.execute("account.add", json!({"email": ME, "kind": "exchange", "ews": {"url": url, "username": USER}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    app.execute("mail.new", json!({"account": account, "to": to})).unwrap();
    (app, account)
}

/// A Send/Receive the password was typed for; what the server was asked in it is forgotten.
fn signed_in(app: &mut MailApp, account: Id, standin: &StandIn) {
    send_receive(app, json!({"account": account, "password": PASSWORD}));
    standin.state().requests.clear();
}

/// Check Names pressed by the owner, to the end of its look-up.
fn check_names(app: &mut MailApp) {
    app.run("compose.checkNames", json!({})).unwrap();
    for _ in 0..5_000 {
        app.poll_resolving();
        if !app.resolving_names() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the look-up didn't end");
}

fn to_line(app: &MailApp) -> String {
    app.session.compose.as_ref().map(|c| c.to.clone()).unwrap_or_default()
}

#[test]
fn names_are_looked_up_in_the_address_list_and_nothing_else_is_asked() {
    let server = serve();
    server.standin.state().directory = vec![
        Person { department: "Engines".into(), ..Person::new("Grace Hopper", "grace@example.org") },
        Person::new("Ada Byron", "ada.byron@example.org"),
        Person::new("Ada Lovelace", "ada.lovelace@example.org"),
    ];
    let (mut app, account) = window(&server.url, "grace; ada; nobody");
    signed_in(&mut app, account, &server.standin);
    check_names(&mut app);
    assert_eq!(to_line(&app), "Grace Hopper <grace@example.org>; ada; nobody");
    assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("checkNames"));
    // One ResolveNames for each name as typed, and nothing that writes.
    let state = server.standin.state();
    assert!(state.writes.is_empty());
    let asked: Vec<&str> = state.requests.iter().filter(|r| r.operation == "ResolveNames").map(|r| r.body.as_str()).collect();
    assert_eq!(asked.len(), 3, "{:?}", state.requests.iter().map(|r| &r.operation).collect::<Vec<_>>());
    assert!(asked[0].contains("<m:UnresolvedEntry>grace</m:UnresolvedEntry>"));
    // (Besides them only the first request, with no body and no credential, which asks how to sign in.)
    assert!(
        state.requests.iter().all(|r| r.operation == "ResolveNames" || r.body.is_empty()),
        "{:?}",
        state.requests.iter().map(|r| &r.operation).collect::<Vec<_>>()
    );
}

#[test]
fn a_password_the_server_turns_down_is_said_and_nothing_is_put_in() {
    let server = serve();
    server.standin.state().directory = vec![Person::new("Grace Hopper", "grace@example.org")];
    let (mut app, account) = window(&server.url, "grace");
    signed_in(&mut app, account, &server.standin);
    // The password is changed on the server meanwhile.
    server.standin.state().authorization = mailcraft_ews::Secret::basic(USER, "a new password").unwrap().expose().to_owned();
    check_names(&mut app);
    assert_eq!(to_line(&app), "grace");
    let said = app.status_msg.as_ref().map(|(text, _)| text.clone()).unwrap_or_default();
    assert!(said.contains("turned the password down"), "{said}");
    assert!(!said.contains(&server.url) && !said.contains(USER));
}

/// A server that takes the sign-in and then refuses the address book's file (401) has not turned
/// the password down: it is never forgotten for that, and the file is not asked for again the
/// next minute. A password that is wrong is still said to be.
#[test]
fn an_address_book_the_server_wont_show_is_not_a_password_turned_down() {
    let server = serve();
    server.standin.state().oab.refuse = Some(("OAB file", 401));
    let (app, account) = window(&server.url, "");
    let request = mailcraft_engine::cmd::ews_mail::ews_address_list_request(&app.session, account).unwrap();
    let download = |password: &str| crate::ews_runner::run_resolve_with(&request, password, &Arc::default());
    let result = download(PASSWORD);
    assert!(!result.auth_refused && result.address_list_lasting && result.address_list.is_none());
    let said = result.error.unwrap_or_default();
    assert!(said.ends_with("the server doesn't let this account read it"), "{said}");
    let asked: Vec<String> = server.standin.state().requests.iter().map(|r| r.operation.clone()).filter(|o| !o.is_empty()).collect();
    assert_eq!(asked, ["Autodiscover", "oab.xml", "OAB file"]);
    let result = download("not the password");
    assert!(result.auth_refused && !result.address_list_lasting);
}

/// People's Address Book of a server that publishes no Offline Address Book: what is typed in the
/// search box is looked up in the address list, and who is found is shown with how they are
/// reached; the home number the server also holds is not kept.
#[test]
fn the_address_book_searches_the_address_list_for_what_is_typed() {
    let server = serve();
    server.standin.state().oab.published = false;
    server.standin.state().directory = vec![
        Person {
            title: "Controller".into(),
            phone: "+1 555 0100".into(),
            mobile: "+1 555 0199".into(),
            office: "Building 2".into(),
            home: "+1 555 0123".into(),
            ..Person::new("Grace Hopper", "grace@example.org")
        },
        Person { kind: "PublicDL".into(), ..Person::new("Graceful Team", "team@example.org") },
    ];
    let (mut app, account) = window(&server.url, "");
    signed_in(&mut app, account, &server.standin);
    app.run("people.addressBook", json!({"account": account})).unwrap();
    app.type_people_search("grace");
    let ctx = egui::Context::default();
    for _ in 0..5_000 {
        app.poll_address_book(&ctx);
        if !app.address_book_found().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let found = app.address_book_found().to_vec();
    let names: Vec<&str> = found.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Grace Hopper", "Graceful Team"]);
    assert_eq!((found[0].phone.as_str(), found[0].mobile.as_str(), found[0].office.as_str()), ("+1 555 0100", "+1 555 0199", "Building 2"));
    assert!(!format!("{:?}", serde_json::to_value(&found).unwrap()).contains("0123"));
    // One look-up for what was typed (besides the account's own address, looked up once for its
    // organisation where there is no address book), nothing that writes, and nothing kept in the
    // mailbox.
    let state = server.standin.state();
    let own = format!("<m:UnresolvedEntry>{ME}</m:UnresolvedEntry>");
    let asked: Vec<&str> =
        state.requests.iter().filter(|r| r.operation == "ResolveNames").map(|r| r.body.as_str()).filter(|b| !b.contains(&own)).collect();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].contains("<m:UnresolvedEntry>grace</m:UnresolvedEntry>"));
    assert!(state.writes.is_empty());
    assert!(app.session.mailbox.contacts.is_empty());
}

/// People's Address Book of a server that publishes an Offline Address Book (#1393): the whole
/// list is downloaded from the account's own server, in three reads with its sign-in, everybody
/// in it is listed, and the search box narrows it without asking the server anything.
#[test]
fn the_address_book_downloads_the_whole_list_and_narrows_it_here() {
    let server = serve();
    server.standin.state().directory = vec![
        Person {
            title: "Controller".into(),
            phone: "+1 555 0100".into(),
            mobile: "+1 555 0199".into(),
            office: "Building 2".into(),
            home: "+1 555 0123".into(),
            ..Person::new("Grace Hopper", "grace@example.org")
        },
        Person { kind: "PublicDL".into(), ..Person::new("Graceful Team", "team@example.org") },
        Person::new("Ada Lovelace", "ada.lovelace@example.org"),
    ];
    let (mut app, account) = window(&server.url, "");
    signed_in(&mut app, account, &server.standin);
    app.run("people.addressBook", json!({"account": account})).unwrap();
    let ctx = egui::Context::default();
    for _ in 0..5_000 {
        app.poll_address_book(&ctx);
        if app.address_list(account).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    app.poll_address_book(&ctx);
    let names: Vec<String> = app.address_book_found().iter().map(|p| p.name.clone()).collect();
    assert_eq!(names, ["Ada Lovelace", "Grace Hopper", "Graceful Team"]);
    assert_eq!(app.address_list(account).map(|l| l.sequence), Some(7));
    let grace = &app.address_book_found()[1];
    assert_eq!(
        (grace.phone.as_str(), grace.mobile.as_str(), grace.office.as_str(), grace.title.as_str()),
        ("+1 555 0100", "+1 555 0199", "Building 2", "Controller")
    );
    assert!(!format!("{:?}", serde_json::to_value(app.address_book_found()).unwrap()).contains("0123"));
    app.type_people_search("grace");
    app.poll_address_book(&ctx);
    let names: Vec<String> = app.address_book_found().iter().map(|p| p.name.clone()).collect();
    assert_eq!(names, ["Grace Hopper", "Graceful Team"]);
    // Three reads, signed in (besides the first, bodiless, which asks how to sign in), no name looked
    // up but the account's own address (the list has no entry of its own, for its organisation),
    // nothing that writes, and nothing kept in the mailbox.
    let state = server.standin.state();
    let asked: Vec<&str> = state.requests.iter().filter(|r| r.status != 401).map(|r| r.operation.as_str()).collect();
    assert_eq!(asked, ["Autodiscover", "oab.xml", "OAB file", "ResolveNames"]);
    assert!(state.writes.is_empty());
    assert!(app.session.mailbox.contacts.is_empty());
}

/// Waits for the account's server to have said what else its mailbox takes mail at, People not
/// shown: the window asks it once by itself.
fn organisation_read(app: &mut MailApp, account: Id) -> Option<Vec<String>> {
    let ctx = egui::Context::default();
    for _ in 0..5_000 {
        app.poll_address_book(&ctx);
        if let Some(said) = app.session.mailbox.account(account).and_then(|a| a.server_addresses.clone()) {
            return Some(said);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

/// The account's own entry in the Offline Address Book says what else its mailbox takes mail at:
/// kept on the account, and nothing is looked up besides.
#[test]
fn the_organisation_comes_from_the_accounts_own_entry_in_the_address_book() {
    let server = serve();
    server.standin.state().directory = vec![
        Person { aliases: vec!["me@corvid.example".into(), "me@brightfield.example".into()], ..Person::new("Me", ME) },
        Person::new("Ada Lovelace", "ada.lovelace@example.org"),
    ];
    let (mut app, account) = window(&server.url, "");
    signed_in(&mut app, account, &server.standin);
    assert_eq!(organisation_read(&mut app, account), Some(vec!["me@corvid.example".to_string(), "me@brightfield.example".to_string()]));
    let state = server.standin.state();
    let asked: Vec<&str> = state.requests.iter().filter(|r| r.status != 401).map(|r| r.operation.as_str()).collect();
    assert_eq!(asked, ["Autodiscover", "oab.xml", "OAB file"]);
    assert!(state.writes.is_empty());
}

/// A server that publishes no address book is asked for the account's own entry by its address:
/// the schema's three addresses at most.
#[test]
fn without_an_address_book_the_accounts_own_address_is_looked_up() {
    let server = serve();
    server.standin.state().oab.published = false;
    server.standin.state().directory = vec![Person {
        aliases: vec!["me@corvid.example".into(), "me@brightfield.example".into(), "me@harbor.example".into()],
        ..Person::new("Me", ME)
    }];
    let (mut app, account) = window(&server.url, "");
    signed_in(&mut app, account, &server.standin);
    assert_eq!(organisation_read(&mut app, account), Some(vec!["me@corvid.example".to_string(), "me@brightfield.example".to_string()]));
    let state = server.standin.state();
    let looked_up: Vec<&str> = state.requests.iter().filter(|r| r.operation == "ResolveNames").map(|r| r.body.as_str()).collect();
    assert_eq!(looked_up.len(), 1);
    assert!(looked_up[0].contains(&format!("<m:UnresolvedEntry>{ME}</m:UnresolvedEntry>")));
    assert!(state.writes.is_empty());
}

/// The address book had no entry of the account's own, and its own address found nobody: once
/// the server has the entry, Read from server looks the address up again, though the server
/// publishes the generation held still (nothing is downloaded again).
#[test]
fn read_from_server_looks_the_accounts_own_address_up_again_with_the_list_unchanged() {
    let server = serve();
    server.standin.state().directory = vec![Person::new("Ada Lovelace", "ada.lovelace@example.org")];
    let (mut app, account) = window(&server.url, "");
    signed_in(&mut app, account, &server.standin);
    let ctx = egui::Context::default();
    for _ in 0..5_000 {
        app.poll_address_book(&ctx);
        if app.address_list(account).is_some() && !app.downloading_address_list() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(app.address_list(account).is_some_and(|l| l.own_addresses.is_none()));
    assert_eq!(app.session.mailbox.account(account).and_then(|a| a.server_addresses.clone()), None);
    // The server has the account's entry now, under the same generation of its address book.
    {
        let mut state = server.standin.state();
        state.directory.push(Person { aliases: vec!["me@corvid.example".into()], ..Person::new("Me", ME) });
        state.requests.clear();
    }
    app.run("ui.readOrganisation", json!({})).unwrap();
    assert_eq!(organisation_read(&mut app, account), Some(vec!["me@corvid.example".to_string()]));
    let state = server.standin.state();
    let asked: Vec<&str> = state.requests.iter().filter(|r| r.status != 401).map(|r| r.operation.as_str()).collect();
    assert_eq!(asked, ["Autodiscover", "oab.xml", "ResolveNames"]);
    assert!(state.writes.is_empty());
}

/// The look-up of the account's own address fails (the server is busy): that is said, and is
/// never taken for an address that found nobody; what the server said before is kept.
#[test]
fn a_look_up_of_the_accounts_own_address_that_fails_is_said_and_what_was_said_is_kept() {
    let server = serve();
    server.standin.state().directory = vec![Person::new("Ada Lovelace", "ada.lovelace@example.org")];
    let (mut app, account) = window(&server.url, "");
    signed_in(&mut app, account, &server.standin);
    let ctx = egui::Context::default();
    for _ in 0..5_000 {
        app.poll_address_book(&ctx);
        if app.address_list(account).is_some() && !app.downloading_address_list() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let held = app.address_list(account).map(|l| l.sequence);
    assert!(held.is_some());
    let before = vec!["me@corvid.example".to_string()];
    app.session.mailbox.account_mut(account).unwrap().server_addresses = Some(before.clone());
    server.standin.state().busy_ops = vec!["ResolveNames".into()];
    // The host, as the window asks it: the generation held, with no entry of the account's own.
    let request = mailcraft_model::sync::EwsResolveRequest {
        address_list_held: held,
        own_not_held: true,
        ..mailcraft_engine::cmd::ews_mail::ews_address_list_request(&app.session, account).unwrap()
    };
    let result = crate::ews_runner::run_resolve_with(&request, PASSWORD, &std::sync::Arc::default());
    assert!(result.address_list_unchanged);
    assert_eq!(result.own_addresses, None);
    assert!(result.error.as_deref().is_some_and(|e| e.contains("busy")), "{:?}", result.error);
    // And through the window: Read from server leaves what was said before as it was. The read
    // asked for sets out at once, and is waited for until it has come (never taken as come when
    // it is still out).
    server.standin.state().requests.clear();
    app.run("ui.readOrganisation", json!({})).unwrap();
    app.poll_address_book(&ctx);
    assert!(app.downloading_address_list(), "Read from server sets out");
    let mut came = false;
    for _ in 0..5_000 {
        app.poll_address_book(&ctx);
        if !app.downloading_address_list() {
            came = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(came, "the read asked for never came");
    // It did look the account's own address up, and the server was busy for it.
    assert!(server.standin.state().requests.iter().any(|r| r.operation == "ResolveNames"));
    assert_eq!(app.session.mailbox.account(account).and_then(|a| a.server_addresses.clone()), Some(before));
}

/// What the account's own entry in the address book said stays when a later download fails: the
/// look-up of its own address, which gives fewer, doesn't replace it (the host says the answer is
/// a look-up's).
#[test]
fn a_later_download_that_fails_keeps_what_the_address_book_said() {
    let server = serve();
    let aliases = vec!["me@corvid.example".to_string(), "me@brightfield.example".to_string(), "me@harbor.example".to_string()];
    server.standin.state().directory = vec![Person { aliases: aliases.clone(), ..Person::new("Me", ME) }];
    let (mut app, account) = window(&server.url, "");
    signed_in(&mut app, account, &server.standin);
    assert_eq!(organisation_read(&mut app, account), Some(aliases.clone()));
    server.standin.state().oab.published = false;
    let request = mailcraft_engine::cmd::ews_mail::ews_address_list_request(&app.session, account).unwrap();
    let result = crate::ews_runner::run_resolve_with(&request, PASSWORD, &std::sync::Arc::default());
    assert!(result.own_looked_up && result.own_addresses.as_ref().is_some_and(|l| l.len() < aliases.len()), "{result:?}");
    server.standin.state().requests.clear();
    app.run("ui.readOrganisation", json!({})).unwrap();
    let ctx = egui::Context::default();
    // The read asked for sets out at once, and is waited for until it has come (never taken as
    // come when it is still out).
    app.poll_address_book(&ctx);
    assert!(app.downloading_address_list(), "Read from server sets out");
    let mut came = false;
    for _ in 0..5_000 {
        app.poll_address_book(&ctx);
        if !app.downloading_address_list() {
            came = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(came, "the read asked for never came");
    // It did look the account's own address up (the address book being unpublished), and that
    // answer, with fewer, was set aside.
    assert!(server.standin.state().requests.iter().any(|r| r.operation == "ResolveNames" && r.status != 401));
    assert_eq!(app.session.mailbox.account(account).and_then(|a| a.server_addresses.clone()), Some(aliases));
}

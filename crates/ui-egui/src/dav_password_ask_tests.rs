// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asking for the password of an account's calendar servers (#209, D7).

use mailcraft_engine::Session;
use mailcraft_model::Id;
use serde_json::json;

use crate::dav_password_ask::DavPasswordAsk;
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;
const CAL: &str = "https://dav.example.org";
/// Another server, with calendars too.
const CARD: &str = "https://cards.example.org";

fn app(separate: bool, second: &str) -> (MailApp, Id) {
    let session = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let mut a = MailApp::new(session, Services::default());
    a.autosave = false;
    a.session.dav_enabled = true;
    let id = a.execute("account.add", json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute(
        "account.davSet",
        json!({"id": id, "calendarHomes": [format!("{CAL}/cal/ada/"), format!("{second}/more/ada/")], "separatePassword": separate}),
    )
    .unwrap();
    mailcraft_engine::cmd::dav_account::answer_sending(&mut a.session, id, Some(true), Some(true)).unwrap();
    (a, id)
}

#[test]
fn servers_with_a_password_of_their_own_ask_for_it_once_for_each_origin() {
    let (a, id) = app(true, CAL);
    assert_eq!(a.dav_origins_wanting_password(id), vec![CAL.to_string()], "one server: one password");
    let (a, id) = app(true, CARD);
    let mut wanted = a.dav_origins_wanting_password(id);
    wanted.sort();
    assert_eq!(wanted, vec![CARD.to_string(), CAL.to_string()]);
}

/// A contacts server is asked for like a calendar server, unless the account's contacts aren't read
/// there (#209).
#[test]
fn a_contacts_server_is_asked_for_when_contacts_are_read_there() {
    let (mut a, id) = app(true, CAL);
    a.execute("account.davSet", json!({"id": id, "contactHomes": [format!("{CARD}/card/ada/")]})).unwrap();
    let mut wanted = a.dav_origins_wanting_password(id);
    wanted.sort();
    assert_eq!(wanted, vec![CARD.to_string(), CAL.to_string()]);
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Exchange;
    assert_eq!(a.dav_origins_wanting_password(id), vec![CAL.to_string()], "its own server keeps its contacts");
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Imap;
    a.execute("account.davSet", json!({"id": id, "calendarHomes": []})).unwrap();
    assert_eq!(a.dav_origins_wanting_password(id), vec![CARD.to_string()]);
}

#[test]
fn nothing_is_asked_for_the_mail_password_while_the_feature_is_off_or_once_one_is_held() {
    let (a, id) = app(false, CAL);
    assert!(a.dav_origins_wanting_password(id).is_empty(), "they take the mail password");
    let (mut a, id) = app(true, CAL);
    a.session.dav_enabled = false;
    assert!(a.dav_origins_wanting_password(id).is_empty());
    assert!(a.execute("ui.dialog", json!({"name": "davPassword", "id": id})).is_err() || a.dialog.is_none());
    a.session.dav_enabled = true;
    assert!(a.hold_dav_password(id, CAL, "own"));
    assert!(a.dav_origins_wanting_password(id).is_empty());
}

#[test]
fn what_is_typed_is_held_for_its_origin_and_tried_at_once() {
    let (mut a, id) = app(true, CARD);
    a.execute("ui.dialog", json!({"name": "davPassword", "id": id})).unwrap();
    assert!(a.dialog.is_some());
    let mut ask = DavPasswordAsk::open(&a, id).unwrap();
    for (origin, password, _) in &mut ask.fields {
        *password = if origin == CAL { "cal".into() } else { String::new() };
    }
    a.dav.next = f64::MAX;
    assert!(ask.give(&mut a));
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("cal"));
    assert_eq!(a.dav_password(id, CARD), None, "an empty field gives nothing");
    assert_eq!(a.dav.next, 0.0, "the next job may start now");
    assert_eq!(a.dav_origins_wanting_password(id), vec![CARD.to_string()]);
}

#[test]
fn a_password_that_has_to_wait_for_a_forget_keeps_what_was_typed_and_the_dialog_says_so() {
    let (mut a, id) = app(true, CARD);
    let mut ask = DavPasswordAsk::open(&a, id).unwrap();
    for (origin, password, _) in &mut ask.fields {
        *password = if origin == CAL { "cal".into() } else { "card".into() };
    }
    // The old password under the contacts' name is still being removed.
    let card = MailApp::dav_secret_key(a.session.mailbox.account(id).unwrap(), CARD).unwrap();
    a.dav_forget_queue.push(card);
    assert!(!ask.give(&mut a), "the dialog stays open");
    assert!(ask.waiting);
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("cal"));
    let left: Vec<(&str, &str)> = ask.fields.iter().map(|(o, p, _)| (o.as_str(), p.as_str())).collect();
    assert!(left.contains(&(CAL, "")), "a held one is emptied");
    assert!(left.contains(&(CARD, "card")), "the one that waits is kept");
    // Once the forget is done, OK holds it.
    a.dav_forget_queue.clear();
    assert!(ask.give(&mut a));
    assert_eq!(a.dav_password(id, CARD).as_deref(), Some("card"));
}

#[test]
fn the_dialog_goes_when_another_mailbox_takes_the_place_of_this_one() {
    let (mut a, id) = app(true, CARD);
    a.execute("ui.dialog", json!({"name": "davPassword", "id": id})).unwrap();
    assert!(matches!(a.dialog, Some(crate::dialogs::Dialog::DavPassword(_))));
    // Another file, whose account may have the same id: what is typed would be held for it.
    let other = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0).mailbox;
    a.session.replace_mailbox(other, None);
    a.drop_secrets_if_replaced();
    assert!(a.dialog.is_none());
}

/// Settings an account of its kind may not have are never used: File › Info asks for no password
/// for them (#2419).
#[test]
fn nothing_is_asked_for_an_account_that_may_have_no_calendar_server() {
    let (mut a, id) = app(true, CAL);
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Microsoft;
    assert!(a.session.mailbox.account(id).unwrap().dav.is_some());
    assert!(a.dav_origins_wanting_password(id).is_empty());
    assert!(DavPasswordAsk::open(&a, id).is_none());
}

/// What was typed for one user, or for a server the system vouches for, isn't held for what the
/// settings name by the time OK is pressed, on the same server or not.
#[test]
fn what_is_typed_is_held_only_for_the_settings_it_was_asked_for() {
    for change in [json!({}), json!({"username": "grace"}), json!({"trusted": "ab".repeat(32)})] {
        let (mut a, id) = app(true, CAL);
        let mut ask = DavPasswordAsk::open(&a, id).unwrap();
        for (_, password, _) in &mut ask.fields {
            *password = "invented-password".into();
        }
        let dav = a.session.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap();
        if let Some(user) = change["username"].as_str() {
            dav.username = user.into();
        }
        if let Some(pin) = change["trusted"].as_str() {
            dav.trusted = pin.into();
        }
        assert!(ask.give(&mut a), "the dialog closes");
        let same = change == json!({});
        assert_eq!(a.dav_passwords.values().any(|held| held.as_str() == "invented-password"), same, "{change}");
        let said = a.status_msg.as_ref().map(|(said, _)| said.clone()).unwrap_or_default();
        assert_eq!(said.contains("nothing was sent"), !same, "{change}: {said}");
    }
}

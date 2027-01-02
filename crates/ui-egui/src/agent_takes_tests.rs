// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A window's command that takes the first account, or what is selected, is asked about as such: the
//! question names it, and what an agent's call names is what the command gets.

use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_engine::agent::{self, Verdict};
use mailcraft_model::{Id, OAuth, OAuthProvider};
use serde_json::{Value, json};

use crate::agent_gate::answer;
use crate::agent_takes::named;
use crate::control::ControlRequest;
use crate::dialogs::Dialog;
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

/// Two accounts that read over IMAP and sign in with Microsoft.
fn app() -> (MailApp, [Id; 2]) {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let mut add = |email: &str| {
        let params = json!({"email": email, "incoming": {"host": "outlook.office365.com"}});
        let id = a.execute("account.add", params).unwrap()["id"].as_u64().unwrap();
        a.session.mailbox.account_mut(id).unwrap().oauth = Some(OAuth { provider: OAuthProvider::Microsoft, ..Default::default() });
        id
    };
    let two = [add("first@example.org"), add("second@example.org")];
    (a, two)
}

fn question(a: &MailApp, id: &str, params: Value) -> String {
    match agent::check(&a.session, id, &named(a, id, params.clone()), &[]) {
        Verdict::Ask(_, what) => what,
        other => panic!("{id} {params}: {other:?}"),
    }
}

const ACCOUNTS: &[&str] =
    &["ui.graphSwitch", "ui.switchToGraph", "ui.connectMicrosoft", "ui.checkCalendar", "ui.connectFavorites", "ui.adminConsent", "ui.signInAgain"];

#[test]
fn a_command_that_takes_the_first_account_names_it() {
    let (a, [first, second]) = app();
    for id in ACCOUNTS {
        for params in [json!({}), Value::Null, json!({"account": null})] {
            assert_eq!(named(&a, id, params.clone())["account"], json!(first), "{id}");
            assert!(question(&a, id, params).contains("first@example.org"), "{id}");
        }
        // The one named, however its number is written, is the one the window gets.
        for given in [json!(second), json!(second as f64)] {
            let params = named(&a, id, json!({"account": given}));
            assert_eq!(params["account"].as_u64(), Some(second), "{id}");
            let what = question(&a, id, params);
            assert!(what.contains("second@example.org") && !what.contains("first@example.org"), "{id}: {what}");
        }
        // One that can't be read stays, and is refused.
        for given in [json!("7"), json!(0), json!(-1), json!(12.5)] {
            let params = named(&a, id, json!({"account": given}));
            assert_eq!(params["account"], given, "{id}");
            assert!(matches!(agent::check(&a.session, id, &params, &[]), Verdict::Refuse(_)), "{id} {given}");
        }
    }
}

#[test]
fn the_selected_meeting_and_the_message_being_read_are_named() {
    let (mut a, _) = app();
    let event = *a.session.mailbox.events.keys().next().unwrap();
    a.session.mailbox.event_mut(event).unwrap().title = "Budget".into();
    a.session.sel.event = Some(event);
    assert!(question(&a, "ui.joinMeeting", json!({})).contains("Budget"));
    let message = *a.session.mailbox.messages.keys().next().unwrap();
    a.execute("mail.select", json!({"id": message})).unwrap();
    a.session.mailbox.message_mut(message).unwrap().subject = "Pictures inside".into();
    for id in ["ui.downloadPictures", "ui.retryPictures"] {
        assert!(question(&a, id, json!({})).contains("Pictures inside"), "{id}");
    }
}

#[test]
fn a_question_with_no_account_to_take_leaves_no_gap() {
    let a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    let what = question(&a, "ui.switchToGraph", json!({}));
    assert!(what.contains("(none is there to switch)") && !what.contains("  "), "{what}");
}

/// Whose pictures are always fetched is the sender the question named, whoever's message is read by then.
#[test]
fn the_sender_whose_pictures_are_always_fetched_is_named() {
    for params in [json!({}), json!({"value": true}), json!({"sender": null})] {
        let (mut a, _) = app();
        let ids: Vec<Id> = a.session.mailbox.messages.keys().copied().take(2).collect();
        for (id, from) in ids.iter().zip(["shown@shop.example", "other@shop.example"]) {
            a.session.mailbox.message_mut(*id).unwrap().from.email = from.into();
        }
        a.execute("mail.select", json!({"id": ids[0]})).unwrap();
        let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": "ui.alwaysDownloadPictures", "params": params}));
        crate::control::handle(&mut a, &egui::Context::default(), &req.from_agent(Vec::new()));
        assert!(a.asking[0].what.contains("shown@shop.example"), "{}", a.asking[0].what);
        a.execute("mail.select", json!({"id": ids[1]})).unwrap();
        answer(&mut a, true);
        assert!(!a.ui.picture_senders.iter().any(|s| s == "other@shop.example"), "{:?}", a.ui.picture_senders);
        // One the call names is the one, and so is the sender of a message it names.
        for (given, who) in [
            (json!({"sender": "named@shop.example"}), "named@shop.example"),
            (json!({"domain": "kite.example"}), "kite.example"),
            (json!({"message": ids[0]}), "shown@shop.example"),
        ] {
            let what = question(&a, "ui.alwaysDownloadPictures", given);
            assert!(what.contains(who) && !what.contains("other@shop.example"), "{what}");
        }
    }
}

/// The window acts on the second account when it is named as `N.0`, by an agent's call as the gate hands
/// it on and by a script's as it was written: never on the first.
#[test]
fn the_window_acts_on_the_account_named_however_its_number_is_written() {
    for id in ["ui.graphSwitch", "ui.connectMicrosoft", "ui.adminConsent"] {
        for gate in [true, false] {
            let (mut a, [_, second]) = app();
            let asked = Arc::new(Mutex::new(Vec::new()));
            let to = asked.clone();
            a.services.sign_in = Some(Box::new(move |r| {
                to.lock().unwrap().push(r.account);
                mpsc::channel().1
            }));
            let to = asked.clone();
            a.services.admin_consent = Some(Box::new(move |r| {
                to.lock().unwrap().push(r.account);
                mpsc::channel().1
            }));
            let given = json!({"account": second as f64});
            assert!(given["account"].as_u64().is_none(), "written with a point");
            let params = if gate { named(&a, id, given) } else { given };
            let answer = a.execute(id, params).unwrap();
            assert_eq!(answer["account"], json!(second), "{id}, {gate}");
            let on = match &a.dialog {
                Some(Dialog::GraphSwitch { account }) => vec![*account],
                _ => asked.lock().unwrap().clone(),
            };
            assert_eq!(on, [second], "{id}, {gate}");
        }
    }
}

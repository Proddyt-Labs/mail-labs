// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Encrypt stop in the window (#30 part 7): Send with Encrypt on and a recipient without a
//! Public key opens the stop for the owner's press and sends nothing; the same Send from a
//! command or an agent is refused by the engine; Send unencrypted is a button, not a parameter.

use mailcraft_engine::Session;
use serde_json::json;

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::public_keys::{KeySource, PublicKey};

use crate::dialogs::Dialog;
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut session = Session::empty();
    session.clock.now = Some(NOW);
    let mut app = MailApp::new(session, Services::default());
    app.autosave = false;
    app.run("account.add", json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap();
    app.run("mail.new", json!({"to": "kit@lumen.example", "subject": "Rota"})).unwrap();
    app.run("compose.encrypt", json!({"value": true})).unwrap();
    app
}

#[test]
fn the_owners_press_opens_the_stop_and_sends_nothing() {
    let mut app = app();
    app.by_hand = true;
    let out = app.run("compose.send", json!({})).unwrap();
    assert_eq!(out["pending"], "encryptStop");
    assert!(matches!(app.dialog, Some(Dialog::EncryptStop(_))));
    assert!(app.session.compose.is_some(), "still being written");
}

/// CodeRabbit on #1116: another mailbox opened takes the stop away with the one it was about.
#[test]
fn the_stop_goes_with_the_mailbox_it_was_about() {
    let mut app = app();
    app.by_hand = true;
    app.drop_secrets_if_replaced();
    app.run("compose.send", json!({})).unwrap();
    assert!(matches!(app.dialog, Some(Dialog::EncryptStop(_))));
    let other = app.session.mailbox.clone();
    app.session.replace_mailbox(other, None);
    app.drop_secrets_if_replaced();
    assert!(app.dialog.is_none());
}

#[test]
fn a_command_or_an_agent_is_refused_and_no_dialog_opens() {
    let mut app = app();
    app.by_hand = false;
    let e = app.run("compose.send", json!({})).unwrap_err();
    assert!(e.contains("kit@lumen.example"), "{e}");
    assert!(app.dialog.is_none());
    assert!(app.run("compose.send", json!({"unencrypted": true})).is_err(), "no parameter sends it in the clear");
}

#[test]
fn the_words_say_what_will_happen() {
    let app = app();
    let c = app.session.compose.as_ref().unwrap();
    let will = mailcraft_engine::cmd::encrypting::will_encrypt(&app.session, c);
    let (text, problem) = crate::encryption::words(&will).unwrap();
    assert!(problem && text.contains("kit@lumen.example"), "{text}");
}

const SMIME_MAYA: &[u8] = include_bytes!("../../smime/testdata/maya.enc.der");
const SMIME_KIT: &[u8] = include_bytes!("../../smime/testdata/kit.enc.der");

#[test]
fn input_the_control_channel_injected_never_sends_in_the_clear() {
    // Its click on Send unencrypted does nothing: the message stays as it is, to be Encrypted.
    let mut app = app();
    let stop = crate::encryption::before_send(&app).unwrap();
    app.driven = true;
    stop.send_unencrypted(&mut app);
    assert!(app.session.compose.is_some());
    assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(true));
    assert!(app.session.mailbox.messages.values().all(|m| m.draft || m.subject != "Rota"), "nothing was queued");
    // The owner's own click does: Encrypt is off for the message, and it goes.
    app.driven = false;
    stop.send_unencrypted(&mut app);
    assert!(app.session.compose.is_none());
    let outbox = app.session.mailbox.messages.values().find(|m| m.subject == "Rota" && !m.draft).unwrap();
    assert_eq!(outbox.encrypt, Some(false));
    assert!(outbox.encrypt_with.is_none());
}

/// Review of #1116: recipients changed while the stop was open (an agent's `compose.set`): the
/// owner's Send unencrypted was for what the stop showed, and nothing goes.
#[test]
fn send_unencrypted_is_refused_when_the_recipients_changed_while_asked() {
    for field in ["to", "cc", "bcc"] {
        let mut app = app();
        let stop = crate::encryption::before_send(&app).unwrap();
        app.session.run("compose.set", &json!({field: "eve@elsewhere.example"})).unwrap();
        stop.send_unencrypted(&mut app);
        assert!(app.session.compose.as_ref().is_some_and(|c| c.encrypt == Some(true)), "{field}");
        assert!(app.session.mailbox.messages.values().all(|m| m.draft || m.subject != "Rota"), "{field}: nothing was queued");
        assert!(app.status_msg.as_ref().is_some_and(|(said, _)| said.contains("recipients changed")), "{field}");
    }
}

#[test]
fn the_ribbons_encrypt_is_not_turned_off_by_input_the_control_channel_injected() {
    let mut app = app();
    app.driven = true;
    // Off, by value or by toggling: refused. On is not.
    assert!(app.run("compose.encrypt", json!({"value": false})).is_err());
    assert!(app.run("compose.encrypt", json!({})).is_err());
    assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(true));
    assert!(app.run("compose.encrypt", json!({"value": true})).is_ok());
    // The owner's own click turns it off.
    app.driven = false;
    assert!(app.run("compose.encrypt", json!({"value": false})).is_ok());
    assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(false));
}

#[test]
fn a_key_is_chosen_by_the_owners_hand_alone() {
    let mut app = app();
    for (der, fingerprint) in [(SMIME_MAYA, "11".repeat(32)), (SMIME_KIT, "22".repeat(32))] {
        let key = PublicKey {
            format: SignatureFormat::Smime,
            data: std::sync::Arc::new(der.to_vec()),
            fingerprint,
            not_after: 0,
            seen: NOW,
            verified: false,
            source: KeySource::Collected,
        };
        assert!(app.session.mailbox.public_keys.add("kit@lumen.example", key));
    }
    app.session.clock.now = Some(1_900_000_000);
    let stop = crate::encryption::before_send(&app).expect("several keys stop it");
    app.driven = true;
    assert!(!stop.choose(&mut app, "kit@lumen.example", &"11".repeat(32)));
    assert!(crate::encryption::before_send(&app).is_some(), "still asked");
    app.driven = false;
    assert!(stop.choose(&mut app, "kit@lumen.example", &"11".repeat(32)));
    assert!(crate::encryption::before_send(&app).is_none(), "the owner's word settles it");
    // A key removed after the stop opened: clicked, it isn't taken, and the owner is told
    // (CodeRabbit on #1116).
    app.session.mailbox.public_keys.remove("kit@lumen.example", &"22".repeat(32));
    app.status_msg = None;
    stop.chose(&mut app, "kit@lumen.example", &"22".repeat(32));
    assert!(app.status_msg.as_ref().is_some_and(|(said, _)| said.contains("wasn't taken")), "{:?}", app.status_msg);
}

#[test]
fn the_account_setting_is_changed_in_the_digital_signatures_dialog_by_the_owner_alone() {
    let mut app = app();
    let account = app.session.mailbox.accounts[0].id;
    assert!(!app.session.mailbox.account(account).unwrap().encryption.when_possible);
    // (The dialog's OK runs `account.setEncryption` unless the input was injected.)
    app.driven = true;
    assert!(!crate::digital_signatures::apply_encryption(&mut app, account, true));
    assert!(!app.session.mailbox.account(account).unwrap().encryption.when_possible);
    app.driven = false;
    assert!(crate::digital_signatures::apply_encryption(&mut app, account, true));
    assert!(app.session.mailbox.account(account).unwrap().encryption.when_possible);
}

#[test]
fn the_line_says_what_will_happen_to_the_message() {
    use mailcraft_engine::cmd::encrypting::{KeyConflict, Will};
    let say = |will: Will| crate::encryption::words(&will);
    let (text, problem) = say(Will::ClearBecause { addresses: vec!["dan@lumen.example".into()] }).unwrap();
    assert!(problem && text.contains("Goes unencrypted") && text.contains("dan@lumen.example"), "{text}");
    let (text, problem) = say(Will::Conflict {
        format: SignatureFormat::Smime,
        conflicts: vec![KeyConflict { address: "bo@lumen.example".into(), candidates: Vec::new() }],
    })
    .unwrap();
    assert!(problem && text.contains("bo@lumen.example") && text.contains("several keys"), "{text}");
    assert!(say(Will::Clear).is_none());
}

/// Review of #1116: a script on the control channel running `compose.encrypt` directly
/// (`engine.execute`, not injected input) can't turn Encrypt off either; it can turn it on.
#[test]
fn the_control_channels_engine_execute_never_turns_encrypt_off() {
    let mut app = app();
    let ctx = egui::Context::default();
    for params in [json!({"value": false}), json!({})] {
        let (req, _rx) = crate::control::ControlRequest::new("engine.execute", json!({"command": "compose.encrypt", "params": params}));
        assert!(matches!(crate::control::handle(&mut app, &ctx, &req), crate::control::Outcome::Done(ref v) if v["ok"] == json!(false)));
        assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(true));
    }
    // Nor named as the method itself.
    let (req, _rx) = crate::control::ControlRequest::new("compose.encrypt", json!({"value": false}));
    assert!(matches!(crate::control::handle(&mut app, &ctx, &req), crate::control::Outcome::Done(ref v) if v["ok"] == json!(false)));
    assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(true));
    let (req, _rx) = crate::control::ControlRequest::new("engine.execute", json!({"command": "compose.encrypt", "params": {"value": true}}));
    crate::control::handle(&mut app, &ctx, &req);
    assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(true));
}

/// Review of #1116: nor is an account's Encrypt when every recipient has a key turned off by the
/// control channel, which would send a message whose Encrypt comes from it in the clear.
#[test]
fn the_control_channel_never_turns_an_accounts_encrypting_off() {
    let mut app = app();
    let ctx = egui::Context::default();
    let a = app.session.mailbox.accounts[0].id;
    app.session.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    for (method, params) in [
        ("engine.execute", json!({"command": "account.setEncryption", "params": {"account": a, "whenPossible": false}})),
        ("account.setEncryption", json!({"account": a, "whenPossible": false})),
    ] {
        let (req, _rx) = crate::control::ControlRequest::new(method, params);
        assert!(matches!(crate::control::handle(&mut app, &ctx, &req), crate::control::Outcome::Done(ref v) if v["ok"] == json!(false)));
        assert!(app.session.mailbox.accounts[0].encryption.when_possible, "{method}");
    }
}

/// CodeRabbit on #1116: nor does an agent's command, which its gate runs itself.
#[test]
fn an_agents_command_never_turns_encrypt_off() {
    let mut app = app();
    let ctx = egui::Context::default();
    let every = mailcraft_engine::agent::Class::ALL.to_vec();
    let (req, _rx) = crate::control::ControlRequest::new("engine.execute", json!({"command": "compose.encrypt", "params": {"value": false}}));
    let req = req.from_agent(every);
    assert!(matches!(crate::control::handle(&mut app, &ctx, &req), crate::control::Outcome::Done(ref v) if v["ok"] == json!(false)));
    assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(true));
}

/// CodeRabbit on #1116: the owner's Send unencrypted is for the message Send was pressed for; with
/// another made current meanwhile, nothing is turned off and nothing is sent.
#[test]
fn send_unencrypted_is_for_the_message_that_stopped_alone() {
    let mut app = app();
    let stop = crate::encryption::before_send(&app).unwrap();
    let first = app.session.compose_id().unwrap();
    app.session.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Other"})).unwrap();
    app.session.run("compose.encrypt", &json!({"value": true})).unwrap();
    assert_ne!(app.session.compose_id(), Some(first));
    stop.send_unencrypted(&mut app);
    assert_eq!(app.session.compose.as_ref().unwrap().encrypt, Some(true), "the other keeps Encrypt");
    assert!(app.session.mailbox.messages.values().all(|m| m.draft || (m.subject != "Rota" && m.subject != "Other")), "nothing was queued");
}

/// CodeRabbit on #1116: a request naming another message being written is judged by that one.
#[test]
fn the_control_channel_cant_turn_encrypt_off_for_another_message_either() {
    let mut app = app();
    let encrypted = app.session.compose_id().unwrap();
    app.session.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Plain"})).unwrap();
    app.session.run("compose.encrypt", &json!({"value": false})).unwrap();
    let ctx = egui::Context::default();
    let (req, _rx) = crate::control::ControlRequest::new(
        "engine.execute",
        json!({"command": "compose.encrypt", "params": {"compose": encrypted, "value": false}}),
    );
    assert!(matches!(crate::control::handle(&mut app, &ctx, &req), crate::control::Outcome::Done(ref v) if v["ok"] == json!(false)));
    assert_eq!(app.session.composing_by_id(encrypted).unwrap().encrypt, Some(true));
}

/// Review of #1116: the window's own Send/Receive (which reads the IMAP request itself, not through
/// the command) holds a message kept Encrypted that was put in the Outbox, with why.
#[test]
fn the_windows_send_receive_holds_a_message_kept_encrypted_in_the_outbox() {
    let mut app = app();
    let a = app.session.mailbox.accounts[0].id;
    let outbox = app.session.mailbox.folder_of_kind(a, mailcraft_model::FolderKind::Outbox).unwrap();
    let m = mailcraft_model::Message { account: a, folder: outbox, subject: "Kept".into(), sealed_draft: true, ..Default::default() };
    let id = app.session.mailbox.add_message(m).unwrap();
    app.session.driver.set_auto_sync(false);
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    app.services.sync = Some(Box::new(move |req: mailcraft_model::sync::SyncRequest| {
        seen.lock().unwrap().push(req.outbox.iter().map(|m| m.id).collect::<Vec<_>>());
        std::sync::mpsc::channel().1
    }));
    app.passwords.insert(a, "an invented password".into());
    app.run("ui.sync", json!({"account": a, "quiet": true})).unwrap();
    assert_eq!(asked.lock().unwrap().as_slice(), [Vec::<u64>::new()], "the run was asked for, without it");
    assert_eq!(app.session.mailbox.message(id).unwrap().held, mailcraft_engine::cmd::graph_send::KEPT_ENCRYPTED_HELD);
}

/// #2222 (CodeRabbit on #1116): what Encrypt will do is worked out again when the account's
/// always-sign setting changes, as what goes is planned from whether it is signed.
#[test]
fn the_line_is_worked_out_again_when_always_sign_changes() {
    use mailcraft_engine::cmd::encrypting::Will;
    let mut app = app();
    assert!(crate::encryption::shown(&mut app).is_some());
    let marker = Will::ClearBecause { addresses: vec!["marker@lumen.example".into()] };
    if let Some((_, will)) = app.encryption_shown.as_mut() {
        *will = marker;
    }
    let is_marker = |w: Option<Will>| matches!(w, Some(Will::ClearBecause { addresses }) if addresses == ["marker@lumen.example"]);
    assert!(is_marker(crate::encryption::shown(&mut app)), "(kept while nothing changed)");
    for a in &mut app.session.mailbox.accounts {
        a.signing.always = true;
    }
    assert!(!is_marker(crate::encryption::shown(&mut app)));
}

/// #2422: past the twelve addresses and keys a key conflict names, the stop says how many more
/// there are (Remove takes them too), as it does for recipients without a key.
#[test]
fn the_stop_says_how_many_conflicts_and_keys_it_doesnt_name() {
    use egui_kittest::kittest::Queryable as _;
    use mailcraft_engine::cmd::encrypting::{Candidate, KeyConflict};
    let mut app = app();
    let compose = app.session.compose_id().unwrap();
    let candidates: Vec<Candidate> = (0..14).map(|i| Candidate { fingerprint: format!("{i:040X}"), seen: NOW }).collect();
    let conflicts = (0..13).map(|i| KeyConflict { address: format!("r{i}@lumen.example"), candidates: candidates.clone() }).collect();
    let shown = (0, String::new(), String::new(), String::new(), String::new());
    app.dialog = Some(Dialog::EncryptStop(Box::new(crate::encryption::Stop {
        addresses: Vec::new(),
        conflicts,
        format: SignatureFormat::OpenPgp,
        compose,
        shown,
    })));
    let mut h =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 2000.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    assert!(h.query_by_label("+1 more recipient").is_some(), "the thirteenth address is counted");
    assert_eq!(h.query_all_by_label("+2 more keys").count(), 12, "the keys past twelve are counted, for each address named");
}

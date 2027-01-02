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

/// Nor is it for other words, another subject or another attachment than the message had when it was
/// asked: the stop comes up anew, and is for the message as it is then.
#[test]
fn send_unencrypted_asks_anew_when_the_message_changed_while_asked() {
    for (command, params) in [
        ("compose.set", json!({"body": "Other words"})),
        ("compose.set", json!({"subject": "Rota, changed"})),
        ("compose.attach", json!({"name": "plan.txt", "data": "AAAA"})),
    ] {
        let mut app = app();
        let stop = crate::encryption::before_send(&app).unwrap();
        app.session.run(command, &params).unwrap();
        stop.send_unencrypted(&mut app);
        assert!(app.session.compose.as_ref().is_some_and(|c| c.encrypt == Some(true)), "{params}");
        assert!(app.session.mailbox.messages.values().all(|m| m.draft), "{params}: nothing was queued");
        let Some(Dialog::EncryptStop(stop)) = app.dialog.take() else { panic!("{params}: not asked anew") };
        assert!(app.question_by_hand.is_none(), "{params}: to be read first");
        stop.send_unencrypted(&mut app);
        assert!(app.session.compose.is_none(), "{params}: and that is for it");
    }
    // Saving it to Drafts is no change to it.
    let mut app = app();
    let stop = crate::encryption::before_send(&app).unwrap();
    app.session.run("compose.saveDraft", &json!({})).unwrap();
    stop.send_unencrypted(&mut app);
    assert!(app.session.compose.is_none());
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
    // (The same word as Confirm address: a step an undo takes back; and no script's.)
    assert!(app.session.mailbox.public_keys.of("kit@lumen.example").iter().any(|k| k.source == KeySource::Imported));
    let v = json!({"address": "kit@lumen.example", "format": "smime", "fingerprint": "22".repeat(32)});
    assert!(crate::encryption::refused_from_outside(&app, "keys.confirm", &v).is_some());
    app.run("edit.undo", json!({})).unwrap();
    assert!(crate::encryption::before_send(&app).is_some(), "asked again");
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
    assert!(problem && text.contains("bo@lumen.example") && text.contains("which key is theirs"), "{text}");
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
    let candidates: Vec<Candidate> = (0..14).map(|i| Candidate { fingerprint: format!("{i:040X}"), seen: NOW, from_file: false }).collect();
    let conflicts = (0..13).map(|i| KeyConflict { address: format!("r{i}@lumen.example"), candidates: candidates.clone() }).collect();
    let shown = Box::new(app.session.compose.clone().unwrap());
    app.dialog = Some(Dialog::EncryptStop(Box::new(crate::encryption::Stop {
        addresses: Vec::new(),
        conflicts,
        format: SignatureFormat::OpenPgp,
        compose,
        shown,
    })));
    let mut h = crate::testing::TestWindow::new(1280.0, 2000.0).show(app);
    h.run_steps(4);
    assert!(h.query_by_label("+1 more recipient").is_some(), "the thirteenth address is counted");
    assert_eq!(h.query_all_by_label("+2 more keys").count(), 12, "the keys past twelve are counted, for each address named");
}

/// While the host looks for the owner's own key the line says so, and it is worked out again at every frame.
#[test]
fn the_line_says_that_the_owners_own_key_is_being_looked_up() {
    use mailcraft_engine::cmd::encrypting::{NotSealed, OwnKey, Sealer, Will};
    struct Looking;
    impl Sealer for Looking {
        fn seal(&self, _: SignatureFormat, _: &str, _: &[u8], _: i64) -> Result<Vec<u8>, NotSealed> {
            Err(NotSealed::LookingUp)
        }
        fn finds_own_key(&self, _: SignatureFormat, _: &str, _: i64) -> OwnKey {
            OwnKey::LookingUp
        }
    }
    let mut app = app();
    app.run("compose.set", json!({"to": "ada@mail.example"})).unwrap();
    app.session.sealer = Some(std::sync::Arc::new(Looking));
    let will = crate::encryption::shown(&mut app).unwrap();
    assert_eq!(will, Will::LookingUp);
    assert!(app.encryption_shown.is_none());
    let (text, problem) = crate::encryption::words(&will).unwrap();
    assert!(!problem && text.contains("being looked up"), "{text}");
    // (Quitting then stops, and says why: nothing is let go of, nor written down in the clear.)
    assert!(!crate::windows::compose_window::save_all_for_quit(&mut app));
    assert!(app.status_msg.as_ref().is_some_and(|(said, _)| said.contains("being looked up")), "{:?}", app.status_msg);
}

/// The owner has no key of their own, and the message isn't drawn (the Calendar is in front): the background save
/// that waits for the look comes as soon as it has ended or is given up on, not five minutes later, when what was
/// found is too old again and a new look begins.
#[test]
fn a_message_that_isnt_drawn_is_saved_once_the_look_for_the_owners_own_key_is_over() {
    use mailcraft_engine::cmd::encrypting::{NotSealed, OwnKey, Sealer};
    /// A look that takes so many seconds, found none, and holds for two minutes, as the host's does.
    struct Takes(i64, std::sync::Mutex<Option<i64>>);
    impl Sealer for Takes {
        fn seal(&self, form: SignatureFormat, address: &str, _: &[u8], now: i64) -> Result<Vec<u8>, NotSealed> {
            Err(if self.finds_own_key(form, address, now) == OwnKey::LookingUp { NotSealed::LookingUp } else { "none found".into() })
        }
        fn finds_own_key(&self, _: SignatureFormat, _: &str, now: i64) -> OwnKey {
            let mut began = self.1.lock().unwrap();
            if began.is_none_or(|at| now - at >= self.0 + 120) {
                *began = Some(now);
            }
            if began.is_some_and(|at| now - at < self.0) { OwnKey::LookingUp } else { OwnKey::NotFound }
        }
    }
    for lasts in [1, 120] {
        let mut app = app();
        app.run("view.calendar", json!({})).unwrap();
        app.session.sealer = Some(std::sync::Arc::new(Takes(lasts, Default::default())));
        app.session.compose.as_mut().unwrap().dirty = true;
        let ctx = egui::Context::default();
        let tried_again = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let asked = tried_again.clone();
        ctx.set_request_repaint_callback(move |i| {
            asked.fetch_or(i.delay == std::time::Duration::from_secs(10), std::sync::atomic::Ordering::SeqCst);
        });
        let saved = |app: &mut MailApp, secs: i64| {
            app.session.clock.now = Some(NOW + secs);
            app.draft_autosave_tick(&ctx);
            app.session.mailbox.messages.values().any(|m| m.draft && m.subject == "Rota")
        };
        assert!(!saved(&mut app, 0) && !saved(&mut app, 300), "{lasts}: the look begins");
        assert!(tried_again.load(std::sync::atomic::Ordering::SeqCst), "{lasts}: the window draws itself again");
        assert!(lasts == 1 || !saved(&mut app, 300 + lasts - 1), "{lasts}: still looking");
        assert!(saved(&mut app, 300 + lasts), "{lasts}: over");
        assert!(!app.session.compose.as_ref().unwrap().dirty, "{lasts}");
    }
}

/// A key the owner said was Kit's by mistake, and undid: no Redo of a script's says it again, by the command or
/// by keys it injects. The owner's own Ctrl+Y does.
#[test]
fn a_scripts_redo_never_says_whose_a_key_is() {
    use crate::people_view::testing;
    let mut w = testing::window_on(Session::empty().mailbox, "view.mail");
    let key = PublicKey {
        format: SignatureFormat::Smime,
        data: std::sync::Arc::new(SMIME_KIT.to_vec()),
        fingerprint: "11".repeat(32),
        not_after: 0,
        seen: NOW,
        verified: false,
        source: KeySource::Collected,
    };
    let app = w.state_mut();
    app.session.mailbox.public_keys.add("kit@lumen.example", key);
    app.execute("keys.confirm", json!({"address": "kit@lumen.example", "format": "smime", "fingerprint": "11".repeat(32)})).unwrap();
    app.execute("edit.undo", json!({})).unwrap();
    let ctx = w.ctx.clone();
    for (method, params) in [
        ("engine.execute", json!({"command": "edit.redo"})),
        ("edit.redo", json!({})),
        ("ui.key", json!({"key": "Y", "command": true, "ctrl": true})),
    ] {
        let (req, _reply) = crate::ControlRequest::new(method, params);
        let _ = crate::control::handle(w.state_mut(), &ctx, &req);
        for _ in 0..4 {
            let mut raw = std::mem::take(w.input_mut());
            w.state_mut().raw_input_hook(&mut raw);
            *w.input_mut() = raw;
            w.step();
        }
        assert_eq!(w.state().session.mailbox.public_keys.of("kit@lumen.example")[0].source, KeySource::Collected, "{method}");
        assert!(w.state().session.can_redo(), "{method}: the step is still the owner's to take");
    }
    // (The injected one was refused in a box, which has the keyboard until it is closed.)
    let Some(Dialog::Refused { text }) = &w.state().dialog else { panic!("the injected key was refused in a box") };
    assert!(text.contains("whose a Public key is"), "{text}");
    w.state_mut().set_dialog(None);
    w.run_steps(3);
    let mac = cfg!(target_os = "macos");
    w.key_press_modifiers(egui::Modifiers { alt: false, ctrl: !mac, mac_cmd: mac, command: true, shift: false }, egui::Key::Y);
    let mut raw = std::mem::take(w.input_mut());
    w.state_mut().raw_input_hook(&mut raw);
    *w.input_mut() = raw;
    w.run_steps(3);
    assert_eq!(w.state().session.mailbox.public_keys.of("kit@lumen.example")[0].source, KeySource::Imported);
}

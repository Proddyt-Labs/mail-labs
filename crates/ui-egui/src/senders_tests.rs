// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Folder › Clean Up › Senders (#1207, part 3): the list of a folder's senders, and what its
//! buttons hand on once it has closed.
//!
//! The people, lists and hosts are invented.

use egui_kittest::kittest::Queryable;
use mailcraft_engine::Session;
use mailcraft_model::{Address, FolderKind, Mailbox, Message};
use serde_json::json;

use crate::dialogs::Dialog;
use crate::{MailApp, Services};

fn window(app: MailApp) -> egui_kittest::Harness<'static, MailApp> {
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(2);
    harness
}

const NOW: i64 = 1_791_993_600;

/// The hop at which the account's server took the mail in: what it wrote of it lies above.
const INTAKE: &str = "from mail.sender.example (mail.sender.example [198.51.100.7]) by mx.example.org with ESMTPS id 1";

/// A window on Avery's mailbox whose Inbox has mail from three senders: two from the list (one
/// read), one from a shop, one unvouched from a "bank". The ids, in that order.
fn app() -> (MailApp, Vec<u64>) {
    let mut mailbox = Mailbox::with_local_account("Avery Quinn", "avery@lumen-works.example");
    for account in &mut mailbox.accounts {
        account.kind = mailcraft_model::AccountKind::Imap;
        account.incoming = Some(mailcraft_model::Server { host: "imap.example.org".into(), port: 993, security: mailcraft_model::Security::Tls });
    }
    let inbox = mailbox.inbox().unwrap();
    let mail = [
        ("letter@news.example", "<https://news.example/leave>", true, true, 7_200),
        ("letter@news.example", "<https://news.example/leave>", true, false, 3_600),
        ("deals@shop.example", "<mailto:leave@shop.example>", true, false, 5_000),
        ("alerts@bank.example", "<https://bank.example/u>", false, false, 100),
    ];
    let mut ids = Vec::new();
    for (n, (from, list, vouched, read, ago)) in mail.into_iter().enumerate() {
        let domain = from.rsplit_once('@').map_or("", |(_, d)| d);
        let mut headers = vec![("List-Unsubscribe".to_string(), list.to_string())];
        if vouched {
            headers.push(("Authentication-Results".into(), format!("mx.example.org; dmarc=pass header.from={domain}")));
        }
        // What the account's server wrote lies above the hop where it took the mail in.
        headers.push(("Received".into(), INTAKE.into()));
        let m = Message {
            folder: inbox,
            from: Address::new("", from),
            subject: format!("issue {n}"),
            uid: n as u32 + 1,
            date: NOW - ago,
            read,
            headers,
            // Split as a message read by this version is.
            hops_kept: true,
            ..Message::default()
        };
        ids.push(mailbox.add_message(m).unwrap());
    }
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.session.view.folder = inbox;
    (app, ids)
}

fn senders(app: &mut MailApp) -> &mut crate::senders::Senders {
    match &mut app.dialog {
        Some(Dialog::Senders(d)) => d,
        _ => panic!("Senders isn't open"),
    }
}

#[test]
fn the_ribbon_button_opens_the_senders_of_the_folder_in_view() {
    let (mut app, _) = app();
    // Run by the owner, the command is a dialog; scripts and agents get the list itself.
    app.run("mail.senders", json!({})).unwrap();
    let d = senders(&mut app);
    let listed: Vec<(&str, u64, u64)> = d.rows.iter().map(|r| (r.sender.as_str(), r.messages, r.unread)).collect();
    assert_eq!(listed, [("letter@news.example", 2, 1), ("alerts@bank.example", 1, 1), ("deals@shop.example", 1, 1)]);
    // As many messages: the newest first. The bank's mail offers nothing, and says why.
    assert!(d.rows[1].way.is_none() && !d.rows[1].why.is_empty());
    let said = app.execute("mail.senders", json!({})).unwrap();
    assert_eq!(said["senders"].as_array().map(Vec::len), Some(3));
    let mut harness = window(app);
    harness.run_steps(2);
    assert!(harness.query_all_by_label_contains("Senders in").next().is_some());
    assert!(harness.query_all_by_label("deals@shop.example").next().is_some());
}

#[test]
fn unsubscribe_asks_about_each_ticked_senders_newest_message() {
    let (mut app, ids) = app();
    app.run("mail.senders", json!({})).unwrap();
    let d = senders(&mut app);
    d.ticked.extend(["letter@news.example".to_string(), "deals@shop.example".to_string(), "alerts@bank.example".to_string()]);
    // The bank's mail offers nothing, and the list only a page of its own, opened from one of its
    // messages: only the shop's request by mail goes ahead.
    if let Some(Dialog::Senders(d)) = &app.dialog {
        assert_eq!(d.to_unsubscribe(&app), [ids[2]]);
    }
    let mut harness = window(app);
    harness.run_steps(2);
    harness.get_by_label("Unsubscribe").click();
    harness.run_steps(3);
    // Senders has closed, and the question of `ui.unsubscribeMany` is the one shown.
    match &harness.state().dialog {
        Some(Dialog::Confirm { command, params, .. }) => {
            assert_eq!(command, "ui.unsubscribeMany");
            assert_eq!(params["ids"], json!([ids[2]]));
        }
        _ => panic!("no question was asked"),
    }
}

#[test]
fn delete_all_takes_every_message_of_the_ticked_senders_to_deleted_items() {
    let (mut app, ids) = app();
    app.run("mail.senders", json!({})).unwrap();
    senders(&mut app).ticked.insert("letter@news.example".to_string());
    let mut harness = window(app);
    harness.run_steps(2);
    harness.get_by_label("Delete All").click();
    harness.run_steps(3);
    let app = harness.state();
    let deleted = app.session.mailbox.folders.iter().find(|f| f.kind == FolderKind::Deleted).map(|f| f.id).unwrap();
    let folder_of = |id: u64| app.session.mailbox.message(id).map(|m| m.folder);
    assert_eq!((folder_of(ids[0]), folder_of(ids[1])), (Some(deleted), Some(deleted)));
    assert_ne!(folder_of(ids[2]), Some(deleted), "the other senders' mail stays");
    assert!(app.dialog.is_none());
}

#[test]
fn move_all_selects_their_messages_and_asks_where() {
    let (mut app, ids) = app();
    app.run("mail.senders", json!({})).unwrap();
    senders(&mut app).ticked.insert("letter@news.example".to_string());
    let mut harness = window(app);
    harness.run_steps(2);
    harness.get_by_label("Move All…").click();
    harness.run_steps(3);
    let app = harness.state();
    let mut selected = app.session.sel.messages.clone();
    selected.sort_unstable();
    assert_eq!(selected, [ids[0], ids[1]]);
    assert!(matches!(&app.dialog, Some(d) if d.name() == "moveItems"));
}

/// In conversation view, a conversation that holds mail of a ticked sender and of one not ticked:
/// Move All moves the ticked sender's messages, never the rest of their conversation (a selected
/// conversation's row stands for all of it).
#[test]
fn move_all_in_conversation_view_moves_only_the_ticked_senders_messages() {
    let (mut app, ids) = app();
    let inbox = app.session.view.folder;
    let account = app.session.mailbox.folder(inbox).unwrap().account;
    let archive = app.session.mailbox.add_folder(account, None, "Kept").unwrap();
    // The shop's mail, and a friend's message it is linked with: one conversation.
    let shop = ids[2];
    app.session.mailbox.message_mut(shop).unwrap().message_id = "deal-1@shop.example".into();
    let friend = app
        .session
        .mailbox
        .add_message(Message {
            folder: inbox,
            from: Address::new("Rowan", "rowan@people.example"),
            subject: "Re: issue 2".into(),
            in_reply_to: "deal-1@shop.example".into(),
            references: vec!["deal-1@shop.example".into()],
            uid: 9,
            // Older: the shop's message is the newest, so the conversation's row is its row.
            date: NOW - 6_000,
            ..Message::default()
        })
        .unwrap();
    app.session.view.conversations = true;
    app.run("mail.senders", json!({})).unwrap();
    senders(&mut app).ticked.insert("deals@shop.example".to_string());
    let mut harness = window(app);
    harness.run_steps(2);
    harness.get_by_label("Move All…").click();
    harness.run_steps(3);
    let Some(Dialog::MoveItems(d)) = harness.state_mut().dialog.as_mut() else { panic!("Move Items is open") };
    d.mark(archive);
    harness.run_steps(2);
    harness.query_all(egui_kittest::kittest::By::new().role(egui::accesskit::Role::Button).label("OK")).next().expect("an OK button").click();
    harness.run_steps(4);
    let app = harness.state();
    let folder_of = |id: u64| app.session.mailbox.message(id).map(|m| m.folder);
    assert_eq!(folder_of(shop), Some(archive), "the ticked sender's message moved");
    assert_eq!(folder_of(friend), Some(inbox), "the unticked sender's answer in its conversation stays");
}

#[test]
fn a_sender_unsubscribed_from_is_left_out_whichever_message_it_was_and_a_failed_one_is_tried_again() {
    use crate::reading::unsubscribe::{Outcome, say};
    let (mut app, ids) = app();
    app.run("mail.senders", json!({})).unwrap();
    senders(&mut app).ticked.insert("deals@shop.example".to_string());
    let to_unsubscribe = |app: &MailApp| match &app.dialog {
        Some(Dialog::Senders(d)) => d.to_unsubscribe(app),
        _ => panic!("Senders isn't open"),
    };
    say(&mut app, ids[2], Outcome::Failed("refused".into()));
    assert_eq!(to_unsubscribe(&app), [ids[2]], "a failed one can be tried again");
    say(&mut app, ids[2], Outcome::Queued);
    assert!(to_unsubscribe(&app).is_empty());
    // New mail from the shop: its row's newest message is another, and the sender is still left out.
    let inbox = app.session.view.folder;
    let newer = Message {
        folder: inbox,
        from: Address::new("", "Deals@Shop.example"),
        subject: "issue 5".into(),
        uid: 9,
        date: NOW,
        headers: vec![
            ("List-Unsubscribe".into(), "<mailto:leave@shop.example>".into()),
            ("Authentication-Results".into(), "mx.example.org; dmarc=pass header.from=shop.example".into()),
            ("Received".into(), INTAKE.into()),
        ],
        hops_kept: true,
        ..Message::default()
    };
    let newer = app.session.mailbox.add_message(newer).unwrap();
    app.run("mail.senders", json!({})).unwrap();
    senders(&mut app).ticked.insert("deals@shop.example".to_string());
    assert_eq!(senders(&mut app).rows.iter().find(|r| r.sender == "deals@shop.example").map(|r| r.newest), Some(newer));
    assert!(to_unsubscribe(&app).is_empty());
}

#[test]
fn a_ticked_sender_whose_message_went_since_the_list_was_counted_doesnt_fail_the_others() {
    let (mut app, ids) = app();
    app.run("mail.senders", json!({})).unwrap();
    let all: Vec<String> = senders(&mut app).rows.iter().map(|r| r.sender.clone()).collect();
    senders(&mut app).ticked.extend(all);
    let to_unsubscribe = |app: &MailApp| match &app.dialog {
        Some(Dialog::Senders(d)) => d.to_unsubscribe(app),
        _ => panic!("Senders isn't open"),
    };
    assert_eq!(to_unsubscribe(&app), [ids[2]]);
    // The shop's message goes for good (a sync) while Senders is open: it isn't asked about.
    app.session.mailbox.remove_message(ids[2]).unwrap();
    assert!(to_unsubscribe(&app).is_empty(), "a message gone is left out, not sent to fail the others");
}

#[test]
fn a_page_only_opened_doesnt_keep_a_sender_from_being_unsubscribed_by_mail() {
    use crate::reading::unsubscribe::{Outcome, say};
    let (mut app, ids) = app();
    app.run("mail.senders", json!({})).unwrap();
    senders(&mut app).ticked.insert("deals@shop.example".to_string());
    // Its page was opened from a message: nothing says it was done there.
    say(&mut app, ids[2], Outcome::Opened);
    match &app.dialog {
        Some(Dialog::Senders(d)) => assert_eq!(d.to_unsubscribe(&app), [ids[2]]),
        _ => panic!("Senders isn't open"),
    }
}

#[test]
fn more_messages_than_one_command_takes_are_refused_whole_never_cut_short() {
    let max = mailcraft_engine::p::MAX_IDS;
    let all: Vec<u64> = (1..=max as u64).collect();
    assert_eq!(crate::senders::whole(all.clone()), Ok(all));
    let over: Vec<u64> = (1..=max as u64 + 1).collect();
    let why = crate::senders::whole(over).unwrap_err();
    assert!(why.contains("100001") && why.contains("100000"), "{why}");
}

#[test]
fn delete_all_and_move_all_over_the_limit_do_nothing_and_say_why_in_the_dialog() {
    let (mut app, ids) = app();
    let inbox = app.session.view.folder;
    for n in 0..mailcraft_engine::p::MAX_IDS {
        let m =
            Message { folder: inbox, from: Address::new("", "letter@news.example"), uid: 100 + n as u32, date: NOW - 10_000, ..Message::default() };
        app.session.mailbox.add_message(m).unwrap();
    }
    app.run("mail.senders", json!({})).unwrap();
    senders(&mut app).ticked.insert("letter@news.example".to_string());
    let mut harness = window(app);
    harness.run_steps(2);
    for button in ["Delete All", "Move All…"] {
        harness.get_by_label(button).click();
        harness.run_steps(3);
        assert!(harness.query_all_by_label_contains("Nothing was done").next().is_some(), "{button}");
        let app = harness.state();
        assert!(matches!(app.dialog, Some(Dialog::Senders(_))), "{button}: the dialog stays open");
        assert!(app.session.mailbox.message(ids[0]).is_some_and(|m| m.folder == inbox), "{button}: nothing moved");
        assert!(app.session.sel.messages.len() < 2, "{button}: nothing selected");
    }
}

#[test]
fn a_long_sender_name_leaves_how_to_unsubscribe_in_the_window() {
    let (mut app, _) = app();
    // Wide characters too: as many of them take twice the room.
    let long = "A very long sender name that goes on and on, 長い名前の送信者がずっと続きます ".repeat(4);
    let inbox = app.session.view.folder;
    let m = Message { folder: inbox, from: Address::new(long.trim(), "long@names.example"), uid: 40, date: NOW, ..Message::default() };
    app.session.mailbox.add_message(m).unwrap();
    app.run("mail.senders", json!({})).unwrap();
    let mut harness = window(app);
    harness.run_steps(2);
    let title = harness.get_by_label_contains("Senders in").rect();
    let head = harness.get_by_label("How to unsubscribe").rect();
    assert!(head.right() <= title.left() + crate::senders::WIDTH + 1.0, "{head:?} past the dialog from {title:?}");
}

#[test]
fn a_name_cut_short_on_its_row_is_whole_on_hover_and_still_cleaned() {
    let long = format!("{}\u{202E}evil", "N".repeat(300));
    let (label, tip) = super::label_and_tip(&long, 200);
    assert_eq!(label.chars().count(), 200);
    assert!(label.ends_with('…'));
    assert_eq!(tip, format!("{}evil", "N".repeat(300)), "whole, the format character gone");
    // A hostile one is still capped.
    let (_, tip) = super::label_and_tip(&"x".repeat(100_000), 320);
    assert_eq!(tip.chars().count(), super::TIP_MOST);
}

#[test]
fn the_dialog_is_not_opened_when_the_engine_refuses_and_the_refusal_is_said() {
    let (mut app, _) = app();
    app.session.view.folder = 999_999;
    assert!(app.run("mail.senders", json!({})).is_err());
    assert!(app.dialog.is_none());
    assert!(app.status_msg.is_some(), "the refusal is said in the status bar");
}

#[test]
fn replacing_the_mailbox_closes_senders_and_move_all() {
    let (mut app, _) = app();
    app.run("mail.senders", json!({})).unwrap();
    assert!(matches!(app.dialog, Some(Dialog::Senders(_))));
    app.execute("file.new", json!({})).ok();
    assert!(!matches!(app.dialog, Some(Dialog::Senders(_) | Dialog::MoveItems(_))));
}

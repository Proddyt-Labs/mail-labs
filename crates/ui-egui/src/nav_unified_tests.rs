// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! All Accounts at the top of the folder pane (#625): only with two accounts, and a click on All
//! Inboxes lists every account's Inbox, its row the one highlighted.

use egui_kittest::kittest::Queryable;

use super::tests::window;
use super::*;

fn click(harness: &mut egui_kittest::Harness<'static, MailApp>, pos: Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.step();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
    harness.run_steps(2);
}

#[test]
fn all_accounts_shows_with_two_accounts_and_all_inboxes_lists_both() {
    let mut harness = window();
    // One account: no All Accounts.
    assert!(harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).is_none());
    let work = harness.state_mut().session.mailbox.add_account(mailcraft_model::Account {
        name: "Work".into(),
        email: "me@work.example".into(),
        ..Default::default()
    });
    let work_inbox = harness.state().session.mailbox.folder_of_kind(work, FolderKind::Inbox).unwrap();
    let m = mailcraft_model::Message { folder: work_inbox, subject: "From work".into(), date: 1_791_990_000, ..Default::default() };
    harness.state_mut().session.mailbox.add_message(m).unwrap();
    harness.run_steps(3);
    let heading = harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).expect("All Accounts with two accounts");
    let mine = harness.state().session.mailbox.accounts.first().unwrap().id;
    assert!(heading.max.y <= harness.state().hit.rect("folderHeading", mine).unwrap().min.y, "at the top");
    // All Inboxes is its first row.
    let row = harness.state().hit.rect("unifiedFolder", 0).unwrap();
    click(&mut harness, row.center());
    let app = harness.state_mut();
    assert_eq!(mailcraft_engine::unified::of(&app.session), Some(FolderKind::Inbox));
    let rows = app.session.rows();
    let accounts: std::collections::HashSet<Id> = rows.iter().filter_map(|r| app.session.mailbox.message(r.id)).map(|m| m.account).collect();
    assert_eq!(accounts.len(), 2, "both accounts' mail in one list");
    assert_eq!(app.title_stem(), "All Inboxes");
}

/// Empty Folder is greyed over every account's Deleted Items (#625): the ribbon can't say whose;
/// a folder's own menu names it, and the command empties a named folder.
#[test]
fn empty_folder_is_greyed_over_all_deleted_items() {
    let mut harness = window();
    let app = harness.state_mut();
    app.session.mailbox.add_account(mailcraft_model::Account { name: "Work".into(), email: "me@work.example".into(), ..Default::default() });
    app.execute("view.allAccounts", serde_json::json!({"kind": "deleted"})).unwrap();
    assert!(!app.enabled("folder.empty"));
    // Nothing is filled in for it: run without a folder, it refuses.
    assert!(app.execute("folder.empty", serde_json::json!({})).is_err());
}

fn right_click(harness: &mut egui_kittest::Harness<'static, MailApp>, pos: Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.step();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
    harness.run_steps(2);
}

/// All Inboxes goes among the Favorites from its right-click menu (#2904): its row there has its
/// unread count, opens every account's Inbox, is highlighted with the row under All Accounts, and
/// its own menu takes it out again. No account's folder is marked a favourite for it.
#[test]
fn all_inboxes_is_added_to_favorites_from_its_menu_and_opens_from_there() {
    let mut harness = window();
    let work = harness.state_mut().session.mailbox.add_account(mailcraft_model::Account {
        name: "Work".into(),
        email: "me@work.example".into(),
        ..Default::default()
    });
    let work_inbox = harness.state().session.mailbox.folder_of_kind(work, FolderKind::Inbox).unwrap();
    let m = mailcraft_model::Message { folder: work_inbox, subject: "From work".into(), date: 1_791_990_000, ..Default::default() };
    harness.state_mut().session.mailbox.add_message(m).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("unifiedFavorite", 0).is_none());
    let favorites_before: Vec<Id> = harness.state().session.mailbox.folders.iter().filter(|f| f.favorite).map(|f| f.id).collect();

    let row = harness.state().hit.rect("unifiedFolder", 0).unwrap();
    right_click(&mut harness, row.center());
    harness.get_by_label("Add to Favorites").click();
    harness.run_steps(3);
    assert_eq!(harness.state().session.mailbox.all_accounts_favorites, [FolderKind::Inbox]);
    let favorites_after: Vec<Id> = harness.state().session.mailbox.folders.iter().filter(|f| f.favorite).map(|f| f.id).collect();
    assert_eq!(favorites_after, favorites_before, "no folder is marked for it");

    // Under the Favorites heading, below All Accounts.
    let heading = harness.state().hit.rect("folderHeading", FAVORITES).expect("a Favorites heading");
    let favorite = harness.state().hit.rect("unifiedFavorite", 0).expect("All Inboxes under Favorites");
    assert!(favorite.min.y >= heading.max.y);
    assert!(favorite.min.y > row.max.y);
    click(&mut harness, favorite.center());
    assert_eq!(mailcraft_engine::unified::of(&harness.state().session), Some(FolderKind::Inbox));
    assert_eq!(harness.state().title_stem(), "All Inboxes");

    // Its own menu takes it out.
    let favorite = harness.state().hit.rect("unifiedFavorite", 0).unwrap();
    right_click(&mut harness, favorite.center());
    harness.get_by_label("Remove from Favorites").click();
    harness.run_steps(3);
    assert!(harness.state().session.mailbox.all_accounts_favorites.is_empty());
    assert!(harness.state().hit.rect("unifiedFavorite", 0).is_none());
}

/// The pictures for the pull request (#2904), in both themes, when `MAILCRAFT_SHOTS_DIR` names a
/// folder: All Inboxes' right-click menu, then All Inboxes and All Sent Items under Favorites with
/// All Inboxes open.
#[test]
fn shots() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let dir = std::path::Path::new(&dir);
    let save = |w: &mut egui_kittest::Harness<'static, MailApp>, name: &str| {
        for theme in ["light", "dark"] {
            w.state_mut().execute("ui.theme", serde_json::json!({"value": theme})).unwrap();
            w.run_steps(4);
            w.render().unwrap().save(dir.join(format!("{name}-{theme}.png"))).unwrap();
        }
    };
    let mut w = window();
    let work = w.state_mut().session.mailbox.add_account(mailcraft_model::Account {
        name: "Work".into(),
        email: "me@work.example".into(),
        ..Default::default()
    });
    let work_inbox = w.state().session.mailbox.folder_of_kind(work, FolderKind::Inbox).unwrap();
    let m = mailcraft_model::Message {
        folder: work_inbox,
        from: mailcraft_model::Address::new("Sam Lee", "sam@work.example"),
        subject: "Rota for next week".into(),
        date: 1_791_990_000,
        ..Default::default()
    };
    w.state_mut().session.mailbox.add_message(m).unwrap();
    w.run_steps(3);
    let row = w.state().hit.rect("unifiedFolder", 0).unwrap();
    right_click(&mut w, row.center());
    save(&mut w, "all-inboxes-menu");
    w.event(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    w.run_steps(3);
    for kind in ["inbox", "sent"] {
        w.state_mut().execute("folder.favorite", serde_json::json!({"allAccounts": kind, "value": true})).unwrap();
    }
    w.state_mut().execute("view.allAccounts", serde_json::json!({"kind": "inbox"})).unwrap();
    w.run_steps(4);
    save(&mut w, "all-inboxes-favorite");
}

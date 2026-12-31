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

/// View › Layout turns All Accounts off: it leaves the pane, and the list it stood for goes back to
/// that folder on its own. On until then, and the choice is saved with the settings.
#[test]
fn all_accounts_is_turned_off_from_the_view_tab() {
    let mut harness = window();
    harness.state_mut().session.mailbox.add_account(mailcraft_model::Account {
        name: "Work".into(),
        email: "me@work.example".into(),
        ..Default::default()
    });
    harness.run_steps(3);
    assert!(harness.state().ui.show_all_accounts);
    assert!(harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).is_some());
    harness.state_mut().execute("view.allAccounts", serde_json::json!({"kind": "inbox"})).unwrap();
    assert!(mailcraft_engine::unified::of(&harness.state().session).is_some());

    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": false})).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).is_none());
    assert!(harness.state().hit.rect("unifiedFolder", 0).is_none());
    assert!(mailcraft_engine::unified::of(&harness.state().session).is_none(), "back on an account's own folder");
    assert_eq!(serde_json::to_value(harness.state().prefs()).unwrap()["showAllAccounts"], false);

    // Turned off with another module in front, that module stays.
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": true})).unwrap();
    harness.state_mut().execute("view.allAccounts", serde_json::json!({"kind": "inbox"})).unwrap();
    harness.state_mut().execute("view.search", serde_json::json!({"query": "budget"})).unwrap();
    harness.state_mut().execute("view.calendar", serde_json::json!({})).unwrap();
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": false})).unwrap();
    assert_eq!(harness.state().session.view.module, mailcraft_engine::Module::Calendar, "the Calendar stays in front");
    assert_eq!(harness.state().session.view.search, "", "the search typed in that list goes with it");
    assert!(mailcraft_engine::unified::of(&harness.state().session).is_none());
    harness.state_mut().execute("view.mail", serde_json::json!({})).unwrap();

    // Without `value` it turns over.
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({})).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).is_some());
}

/// Hidden in the folder pane, All Accounts isn't put in view by `view.allAccounts` either (command
/// search, the CLI, an agent): it is refused, and the refusal says why. Shown, it is put in view.
#[test]
fn hidden_all_accounts_is_refused_with_the_reason() {
    let mut harness = window();
    harness.state_mut().session.mailbox.add_account(mailcraft_model::Account {
        name: "Work".into(),
        email: "me@work.example".into(),
        ..Default::default()
    });
    harness.run_steps(3);
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": false})).unwrap();
    let folder = harness.state().session.view.folder;
    let refused = harness.state_mut().execute("view.allAccounts", serde_json::json!({"kind": "inbox"})).unwrap_err();
    assert!(refused.contains("All Accounts is hidden in the Folder Pane"), "{refused}");
    assert!(mailcraft_engine::unified::of(&harness.state().session).is_none(), "not in view");
    assert_eq!(harness.state().session.view.folder, folder, "the folder in view stays");
    assert!(!harness.state().enabled("view.allAccounts"), "greyed in command search");

    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": true})).unwrap();
    harness.state_mut().execute("view.allAccounts", serde_json::json!({"kind": "inbox"})).unwrap();
    assert_eq!(mailcraft_engine::unified::of(&harness.state().session), Some(FolderKind::Inbox));
}

/// The pin is `ui.pinFavorites`: `value` sets it, none turns it over, anything else is refused.
#[test]
fn the_pin_is_a_command() {
    let mut harness = window();
    assert!(!harness.state().ui.pin_favorites);
    let answer = harness.state_mut().execute("ui.pinFavorites", serde_json::json!({"value": true})).unwrap();
    assert_eq!(answer, serde_json::json!({"value": true}));
    assert!(harness.state().ui.pin_favorites);
    harness.state_mut().execute("ui.pinFavorites", serde_json::json!({})).unwrap();
    assert!(!harness.state().ui.pin_favorites, "turned over");
    assert!(harness.state_mut().execute("ui.pinFavorites", serde_json::json!({"value": "yes"})).is_err());
    assert!(!harness.state().ui.pin_favorites, "left as it was");
    assert!(crate::UI_COMMANDS.iter().any(|c| c.0 == "ui.pinFavorites"), "in command search");
}

/// Without Favorites the pin sits on the All Accounts heading and keeps All Accounts at the top
/// while the folders under it scroll (#2359).
#[test]
fn the_pin_keeps_all_accounts_in_view_when_there_are_no_favorites() {
    let mut harness = window();
    {
        let mb = &mut harness.state_mut().session.mailbox;
        mb.add_account(mailcraft_model::Account { name: "Work".into(), email: "me@work.example".into(), ..Default::default() });
        let ids: Vec<Id> = mb.folders.iter().map(|f| f.id).collect();
        for id in ids {
            mb.folder_mut(id).unwrap().favorite = false;
        }
        mb.search_favorites.clear();
    }
    // A pane too short for its folders.
    harness.set_size(egui::vec2(1280.0, 400.0));
    harness.run_steps(3);
    assert!(harness.state().hit.rect("folderHeading", FAVORITES).is_none(), "no Favorites heading");
    let all = harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).unwrap();
    let pin = harness.state().hit.rect("favoritesPin", 0).expect("the pin is on All Accounts");
    assert!(all.y_range().contains(pin.center().y) && pin.min.x >= all.max.x, "on the heading's line, at its right: {all:?} {pin:?}");
    // Folded, its unread count stands left of the pin.
    harness.state_mut().ui.collapsed_folders.push(ALL_ACCOUNTS);
    harness.run_steps(3);
    let count = harness.state().hit.rect("headingCount", ALL_ACCOUNTS).expect("All Accounts folded shows its unread");
    assert!(count.max.x <= pin.min.x, "the count {count:?} under the pin {pin:?}");
    harness.state_mut().ui.collapsed_folders.retain(|id| *id != ALL_ACCOUNTS);
    harness.run_steps(3);
    click(&mut harness, pin.center());
    assert!(harness.state().ui.pin_favorites);

    let mine = harness.state().session.mailbox.accounts.first().unwrap().id;
    let heading = harness.state().hit.rect("folderHeading", mine).unwrap();
    harness.event(egui::Event::PointerMoved(heading.center()));
    harness.step();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -3.0 * ROW_H),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    harness.run_steps(3);
    let scrolled = harness.state().hit.rect("folderHeading", mine).unwrap();
    assert!(scrolled.min.y < heading.min.y - ROW_H, "the folders scrolled: {heading:?} -> {scrolled:?}");
    assert_eq!(harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).unwrap(), all, "All Accounts stayed");
}

/// A window with two accounts, All Inboxes the only favourite.
fn only_all_inboxes() -> egui_kittest::Harness<'static, MailApp> {
    let mut harness = window();
    let mb = &mut harness.state_mut().session.mailbox;
    mb.add_account(mailcraft_model::Account { name: "Work".into(), email: "me@work.example".into(), ..Default::default() });
    for f in mb.folders.iter_mut() {
        f.favorite = false;
    }
    mb.search_favorites.clear();
    mb.all_accounts_favorites = vec![FolderKind::Inbox];
    harness.run_steps(3);
    harness
}

/// All Inboxes as the only favourite (#2904) has the Favorites heading, with the pin on it.
#[test]
fn all_inboxes_alone_among_the_favorites_has_the_heading_and_the_pin() {
    let mut harness = only_all_inboxes();
    let heading = harness.state().hit.rect("folderHeading", FAVORITES).expect("a Favorites heading");
    let favorite = harness.state().hit.rect("unifiedFavorite", 0).expect("All Inboxes under it");
    assert!(favorite.min.y >= heading.max.y);
    let pin = harness.state().hit.rect("favoritesPin", 0).expect("the pin");
    assert!(heading.y_range().contains(pin.center().y), "on the Favorites heading: {heading:?} {pin:?}");
    // The same with the All Accounts section hidden.
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": false})).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("folderHeading", ALL_ACCOUNTS).is_none());
    assert!(harness.state().hit.rect("folderHeading", FAVORITES).is_some() && harness.state().hit.rect("favoritesPin", 0).is_some());
    assert!(harness.state().hit.rect("unifiedFavorite", 0).is_some());
}

/// Hiding All Accounts hides its section alone: All Inboxes among the Favorites still opens, stays
/// in view when the section goes, and opens again at the next start; a kind that is no favourite
/// is refused.
#[test]
fn a_favorite_of_all_accounts_works_with_the_section_hidden() {
    let mut harness = only_all_inboxes();
    let hide = serde_json::json!({"value": false});
    harness.state_mut().execute("ui.showAllAccounts", hide.clone()).unwrap();
    harness.run_steps(3);
    let favorite = harness.state().hit.rect("unifiedFavorite", 0).unwrap();
    click(&mut harness, favorite.center());
    assert_eq!(mailcraft_engine::unified::of(&harness.state().session), Some(FolderKind::Inbox));
    assert!(harness.state().enabled("view.allAccounts"));
    assert!(harness.state_mut().execute("view.allAccounts", serde_json::json!({"kind": "sent"})).is_err());

    // Hidden while it is in view: it stays. All Sent Items, no favourite, doesn't.
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": true})).unwrap();
    harness.state_mut().execute("ui.showAllAccounts", hide.clone()).unwrap();
    assert_eq!(mailcraft_engine::unified::of(&harness.state().session), Some(FolderKind::Inbox));
    let prefs = serde_json::to_string(&harness.state().prefs()).unwrap();
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": true})).unwrap();
    harness.state_mut().execute("view.allAccounts", serde_json::json!({"kind": "sent"})).unwrap();
    harness.state_mut().execute("ui.showAllAccounts", hide).unwrap();
    assert_eq!(mailcraft_engine::unified::of(&harness.state().session), None);

    // The next start: again where it is a favourite, the usual folder where it isn't.
    let mut next = only_all_inboxes();
    next.state_mut().apply_prefs(serde_json::from_str(&prefs).unwrap());
    assert!(!next.state().ui.show_all_accounts);
    assert_eq!(mailcraft_engine::unified::of(&next.state().session), Some(FolderKind::Inbox));
    let mut other = only_all_inboxes();
    other.state_mut().session.mailbox.all_accounts_favorites.clear();
    other.state_mut().apply_prefs(serde_json::from_str(&prefs).unwrap());
    assert_eq!(mailcraft_engine::unified::of(&other.state().session), None);
}

/// Pinned, All Inboxes among the Favorites stays above the folders that scroll, and opens there.
#[test]
fn a_favorite_of_all_accounts_is_kept_in_the_pinned_part() {
    let mut harness = only_all_inboxes();
    harness.state_mut().execute("ui.showAllAccounts", serde_json::json!({"value": false})).unwrap();
    harness.state_mut().execute("ui.pinFavorites", serde_json::json!({"value": true})).unwrap();
    harness.set_size(egui::vec2(1280.0, 400.0));
    harness.run_steps(3);
    let mine = harness.state().session.mailbox.accounts.first().unwrap().id;
    let favorite = harness.state().hit.rect("unifiedFavorite", 0).unwrap();
    let heading = harness.state().hit.rect("folderHeading", mine).unwrap();
    harness.event(egui::Event::PointerMoved(heading.center()));
    harness.step();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -3.0 * ROW_H),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    harness.run_steps(3);
    assert!(harness.state().hit.rect("folderHeading", mine).unwrap().min.y < heading.min.y - ROW_H, "the folders scrolled");
    assert_eq!(harness.state().hit.rect("unifiedFavorite", 0), Some(favorite), "the favourite stayed");
    click(&mut harness, favorite.center());
    assert_eq!(mailcraft_engine::unified::of(&harness.state().session), Some(FolderKind::Inbox));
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

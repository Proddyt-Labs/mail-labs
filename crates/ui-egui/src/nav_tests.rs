// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder pane: what it lists, its counts and its chevrons.

use egui_kittest::kittest::Queryable;
use mailcraft_engine::Session;

use super::*;
use crate::Services;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn names(folders: &[&Folder]) -> Vec<String> {
    folders.iter().map(|f| f.name.clone()).collect()
}

/// A standard folder still called by its default name, or the server's folder of its kind,
/// is named in the interface language; one the owner named keeps its name; English shows
/// every folder by its own name. What is kept never changes.
#[test]
fn folders_are_named_in_the_interface_language_by_their_kind() {
    let folder = |name: &str, kind: FolderKind, remote: &str| Folder { name: name.into(), kind, remote: remote.into(), ..Default::default() };
    assert_eq!(named_by(&folder("Inbox", FolderKind::Inbox, "")), Some(Named::Kind(FolderKind::Inbox)));
    assert_eq!(named_by(&folder("Sent Items", FolderKind::Sent, "")), Some(Named::Kind(FolderKind::Sent)));
    assert_eq!(named_by(&folder("Old mail", FolderKind::Archive, "")), None);
    assert_eq!(named_by(&folder("Sent Mail", FolderKind::Sent, "[Gmail]/Sent Mail")), Some(Named::Kind(FolderKind::Sent)));
    assert_eq!(named_by(&folder(mailcraft_model::IMPORTED, FolderKind::Custom, "")), Some(Named::Imported));
    assert_eq!(named_by(&folder("Imported", FolderKind::Custom, "Imported")), None);
    assert_eq!(named_by(&folder("Projects", FolderKind::Custom, "")), None);
    assert_eq!(mailcraft_model::IMPORTED, "Imported", "the text `folder_name` translates");
    // (The tests' window is in English: every folder by its own name.)
    assert_eq!(folder_name(&folder("Sent Mail", FolderKind::Sent, "[Gmail]/Sent Mail")), "Sent Mail");
    // A tangled tree still ends.
    let mut mb = Mailbox::default();
    mb.folders.push(Folder { id: 1, parent: Some(2), ..folder("a", FolderKind::Custom, "") });
    mb.folders.push(Folder { id: 2, parent: Some(1), ..folder("b", FolderKind::Custom, "") });
    assert!(folder_path(&mb, 1).split('/').count() <= 33);
}

/// The folders of `account` under `parent` (`None`: its top level), in the pane's order.
fn ordered(mailbox: &Mailbox, account: Id, parent: Option<Id>) -> Vec<&Folder> {
    let mut list: Vec<&Folder> = mailbox.folders.iter().filter(|f| f.account == account && f.parent == parent).collect();
    sort_as_listed(&mut list, parent.is_none());
    list
}

/// Inbox, Drafts, Sent Items and Deleted Items lead; everything else, the other standard
/// folders among it, follows by name whatever its case; subfolders are by name alone.
#[test]
fn folders_are_listed_leading_four_then_by_name() {
    let mut mb = Mailbox::with_local_account("Avery Quinn", "avery@lumen.example");
    let account = mb.accounts.first().unwrap().id;
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    for name in ["Zebra", "apple", "Banana", "outings", "Projects", "receipts"] {
        mb.add_folder(account, None, name).unwrap();
    }
    for name in ["beta", "Alpha", "delta", "Charlie"] {
        mb.add_folder(account, Some(inbox), name).unwrap();
    }
    assert_eq!(
        names(&ordered(&mb, account, None)),
        [
            "Inbox",
            "Drafts",
            "Sent Items",
            "Deleted Items",
            "apple",
            "Archive",
            "Banana",
            "Junk Email",
            "Outbox",
            "outings",
            "Projects",
            "receipts",
            "Zebra"
        ]
    );
    assert_eq!(names(&ordered(&mb, account, Some(inbox))), ["Alpha", "beta", "Charlie", "delta"]);

    // Depth first, each level in that order, and nothing from under a folded folder.
    let charlie = mb.folders.iter().find(|f| f.name == "Charlie").unwrap().id;
    mb.add_folder(account, Some(charlie), "two").unwrap();
    mb.add_folder(account, Some(charlie), "One").unwrap();
    let listed = |folded: &[Id]| {
        visible(&mb, folded, account).iter().map(|(f, depth, has_children)| (f.name.clone(), *depth, *has_children)).collect::<Vec<_>>()
    };
    let open = listed(&[]);
    let head: Vec<(&str, usize, bool)> = open.iter().take(8).map(|(n, d, c)| (n.as_str(), *d, *c)).collect();
    assert_eq!(
        head,
        [
            ("Inbox", 0, true),
            ("Alpha", 1, false),
            ("beta", 1, false),
            ("Charlie", 1, true),
            ("One", 2, false),
            ("two", 2, false),
            ("delta", 1, false),
            ("Drafts", 0, false)
        ]
    );
    assert_eq!(listed(&[charlie]).len(), open.len() - 2);
    assert_eq!(listed(&[inbox]).iter().filter(|(_, depth, _)| *depth > 0).count(), 0);

    // Another account's folders are its own, in the same order.
    let other = mb.add_account(mailcraft_model::Account { name: "studio".into(), ..Default::default() });
    mb.add_folder(other, None, "aardvark").unwrap();
    assert_eq!(names(&ordered(&mb, other, None)).iter().take(5).collect::<Vec<_>>(), ["Inbox", "Drafts", "Sent Items", "Deleted Items", "aardvark"]);
    assert_eq!(ordered(&mb, account, None).len(), 13);
}

/// A mailbox may come from anywhere: folders nested without end, in a ring, or by the thousand
/// are listed up to a point and no further.
#[test]
fn a_hostile_folder_tree_is_listed_up_to_a_point() {
    let mut mb = Mailbox::with_local_account("Avery Quinn", "avery@lumen.example");
    let account = mb.accounts.first().unwrap().id;
    let mut parent = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    for i in 0..3 * MAX_DEPTH {
        let id = mb.add_folder(account, None, &format!("level {i}")).unwrap();
        mb.folder_mut(id).unwrap().parent = Some(parent);
        parent = id;
    }
    let rows = visible(&mb, &[], account);
    assert_eq!(rows.iter().map(|(_, depth, _)| *depth).max(), Some(MAX_DEPTH));

    // Two folders that are each other's parent hang from nothing: neither is listed.
    let a = mb.add_folder(account, None, "ring a").unwrap();
    let b = mb.add_folder(account, None, "ring b").unwrap();
    mb.folder_mut(a).unwrap().parent = Some(b);
    mb.folder_mut(b).unwrap().parent = Some(a);
    let me = mb.add_folder(account, None, "ring of one").unwrap();
    mb.folder_mut(me).unwrap().parent = Some(me);
    assert!(!visible(&mb, &[], account).iter().any(|(f, _, _)| f.name.starts_with("ring")));

    for i in 0..MAX_ROWS + 50 {
        mb.folders.push(Folder { id: 1_000_000 + i as Id, account, name: format!("f{i}"), ..Default::default() });
    }
    assert_eq!(visible(&mb, &[], account).len(), MAX_ROWS);
}

/// Unread mail is a bold number; Drafts, Outbox and Junk Email show all they hold, in square
/// brackets; sent and deleted mail shows nothing.
#[test]
fn counts_are_unread_or_a_total_in_brackets() {
    assert_eq!(Count::of(FolderKind::Inbox, 9, 4), Count::Unread(4));
    assert_eq!(Count::of(FolderKind::Custom, 9, 4).text(), "4");
    assert_eq!(Count::of(FolderKind::Archive, 9, 0), Count::Nothing);
    assert_eq!(Count::of(FolderKind::Drafts, 3, 0), Count::Total(3));
    assert_eq!(Count::of(FolderKind::Junk, 28, 5).text(), "[28]");
    assert_eq!(Count::of(FolderKind::Outbox, 1, 1).text(), "[1]");
    assert_eq!(Count::of(FolderKind::Drafts, 0, 0).text(), "");
    assert_eq!(Count::of(FolderKind::Sent, 5, 5), Count::Nothing);
    assert_eq!(Count::of(FolderKind::Deleted, 5, 5), Count::Nothing);

    // The counts behind them, against the mailbox's own counting.
    let mut s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let counts = s.folder_counts();
    let mb = &s.mailbox;
    assert!(mb.folders.iter().any(|f| mb.unread_count(f.id) > 0));
    for f in &mb.folders {
        let held = counts.folder(f.id);
        assert_eq!((held.total, held.unread), (mb.count(f.id), mb.unread_count(f.id)), "{}", f.name);
    }
}

/// A folder's name is bold while it holds unread mail, selected or not, and regular again once
/// all of it is read; a total in brackets alone doesn't make it bold; the selected one always is (#2199).
#[test]
fn a_folder_with_unread_mail_has_its_name_in_bold() {
    let (strong, plain) = (bold(NAME_SIZE), regular(NAME_SIZE));
    assert_ne!(strong, plain);
    assert_eq!(name_font(Count::of(FolderKind::Custom, 9, 3), false), strong);
    assert_eq!(name_font(Count::of(FolderKind::Inbox, 9, 1), false), strong);
    assert_eq!(name_font(Count::of(FolderKind::Inbox, 9, 0), false), plain);
    assert_eq!(name_font(Count::of(FolderKind::Drafts, 4, 0), false), plain);
    assert_eq!(name_font(Count::of(FolderKind::Junk, 28, 5), false), plain);
    assert_eq!(name_font(Count::of(FolderKind::Sent, 5, 5), false), plain);
    assert_eq!(name_font(Count::Unread(0), false), plain);
    assert_eq!(name_font(Count::Nothing, true), strong);
    assert_eq!(name_font(Count::of(FolderKind::Junk, 28, 5), true), strong);
}

/// The texts the folder pane paints, one frame of it.
fn painted_texts(app: &mut MailApp) -> Vec<String> {
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| folder_pane(app, ui));
    out.textures_delta.clear();
    out.shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect()
}

/// #2932: Junk Email's pill is what it holds, drawn in square brackets, so it is never taken for
/// unread mail: Mark All as Read leaves it as it was, while the Inbox's unread number is drawn
/// alone and goes when its mail is read.
#[test]
fn junk_emails_total_is_drawn_in_brackets_and_stays_after_mark_all_as_read() {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    let mb = &app.session.mailbox;
    let account = mb.accounts.first().unwrap().id;
    let junk = mb.folder_of_kind(account, FolderKind::Junk).unwrap();
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let held = mb.count(junk);
    assert!(held > 0 && mb.unread_count(junk) > 0, "the sample's Junk Email holds unread mail");
    let unread = mb.unread_count(inbox);
    assert!(unread > 0);
    let shown = |texts: &[String], text: &str| texts.iter().filter(|t| *t == text).count();
    let texts = painted_texts(&mut app);
    assert!(shown(&texts, &format!("[{held}]")) > 0, "{texts:?}");
    let before = shown(&texts, &unread.to_string());
    assert!(before > 0, "{texts:?}");

    for folder in [junk, inbox] {
        app.execute("mail.markAllRead", serde_json::json!({"folder": folder})).unwrap();
    }
    assert_eq!(app.session.mailbox.unread_count(junk), 0);
    let texts = painted_texts(&mut app);
    assert!(shown(&texts, &format!("[{held}]")) > 0, "Junk Email still holds {held}: {texts:?}");
    // (The Inbox is a row under Favorites too: its number goes from both.)
    assert!(shown(&texts, &unread.to_string()) < before, "the Inbox's unread number is gone: {texts:?}");
}

pub(crate) fn window() -> egui_kittest::Harness<'static, MailApp> {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    // The sample has reminders due, and their window would lie over the top of the pane.
    let _ = harness.state_mut().execute("ui.dismissReminder", serde_json::json!({"all": true}));
    harness.run_steps(3);
    harness
}

fn click(harness: &mut egui_kittest::Harness<'static, MailApp>, pos: Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.step();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
    harness.run_steps(2);
}

/// Two accounts' Inboxes among the Favorites say which account each is, as in a search of every
/// mailbox; under each account's own heading they stay plain Inbox.
#[test]
fn two_accounts_inboxes_among_the_favorites_are_told_apart() {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    let mb = &mut app.session.mailbox;
    let first = mb.inbox().unwrap();
    let work = mb.add_account(mailcraft_model::Account { name: "Work".into(), email: "me@work.example".into(), ..Default::default() });
    let second = mb.folder_of_kind(work, FolderKind::Inbox).unwrap();
    for id in [first, second] {
        app.execute("folder.favorite", serde_json::json!({"id": id, "value": true})).unwrap();
    }
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| folder_pane(&mut app, ui));
    out.textures_delta.clear();
    let texts: Vec<String> = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "Inbox - Work"), "{texts:?}");
    let mine = app.session.mailbox.accounts.first().unwrap();
    let mine = if mine.name.trim().is_empty() { mine.email.trim() } else { mine.name.trim() };
    assert!(texts.iter().any(|t| *t == format!("Inbox - {mine}")), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Inbox"), "each account's own tree keeps the plain name: {texts:?}");
}

/// The pane lists the folders in order down the screen, one row each, further in at each level.
#[test]
fn rows_go_down_the_pane_in_order() {
    let harness = window();
    let app = harness.state();
    let account = app.session.mailbox.accounts.first().unwrap().id;
    let rows = visible(&app.session.mailbox, &[], account);
    assert!(rows.iter().any(|(_, depth, _)| *depth == 2), "the sample has folders two levels down");
    // A favourite's first row is the one under Favorites: look at the others.
    let listed: Vec<Rect> = rows.iter().filter(|(f, _, _)| !f.favorite).map(|(f, _, _)| app.hit.rect("folder", f.id).unwrap()).collect();
    assert!(listed.len() > 5);
    for pair in listed.windows(2) {
        assert!(pair[1].min.y >= pair[0].max.y - 0.5, "{pair:?}");
        assert!((pair[0].height() - ROW_H).abs() < 0.01, "{pair:?}");
    }
    // Favourites are above the account's heading, the account's own rows under it.
    let heading = app.hit.rect("folderHeading", account).unwrap();
    let favorites = app.hit.rect("folderHeading", FAVORITES).unwrap();
    assert!(favorites.max.y <= heading.min.y);
    assert!(listed.iter().all(|r| r.min.y >= heading.max.y - 0.5));
    let favorite = app.session.mailbox.folders.iter().find(|f| f.favorite).unwrap().id;
    let row = app.hit.rect("folder", favorite).unwrap();
    assert!(row.min.y >= favorites.max.y - 0.5 && row.max.y <= heading.min.y + 0.5);
}

/// With the pin on the Favorites heading on, the Favorites stay at the top of the pane while the
/// folders under them scroll; off (as it starts), they scroll with them.
#[test]
fn the_favorites_stay_put_when_pinned_and_scroll_when_not() {
    for pinned in [true, false] {
        let mut harness = window();
        harness.state_mut().ui.pin_favorites = pinned;
        // A pane too short for its folders.
        harness.set_size(egui::vec2(1280.0, 400.0));
        harness.run_steps(3);
        let account = harness.state().session.mailbox.accounts.first().unwrap().id;
        let favorites = harness.state().hit.rect("folderHeading", FAVORITES).unwrap();
        let heading = harness.state().hit.rect("folderHeading", account).unwrap();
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
        let scrolled = harness.state().hit.rect("folderHeading", account).unwrap();
        assert!(scrolled.min.y < heading.min.y - ROW_H, "the folders scrolled: {heading:?} -> {scrolled:?}");
        let now = harness.state().hit.rect("folderHeading", FAVORITES).unwrap();
        assert_eq!(now == favorites, pinned, "pinned {pinned}: {favorites:?} -> {now:?}");
    }
}

/// A drag near the bottom edge of the pinned Favorites scrolls them, as it does the folders under (#2359).
#[test]
fn a_drag_near_the_edge_of_the_pinned_favorites_scrolls_them() {
    let mut harness = window();
    {
        let mb = &mut harness.state_mut().session.mailbox;
        let ids: Vec<Id> = mb.folders.iter().map(|f| f.id).collect();
        for id in ids {
            mb.folder_mut(id).unwrap().favorite = true;
        }
    }
    harness.state_mut().ui.pin_favorites = true;
    // A pane too short for its Favorites: they take 40% of it at most, and scroll.
    harness.set_size(egui::vec2(1280.0, 400.0));
    harness.run_steps(3);
    let account = harness.state().session.mailbox.accounts.first().unwrap().id;
    let favorites = harness.state().hit.rect("folderHeading", FAVORITES).unwrap();
    let below = harness.state().hit.rect("folderHeading", account).unwrap();
    // The pointer is down at the bottom edge of the pinned part (above the 7 px rule under it), a folder dragged there.
    let at = pos2(favorites.center().x, below.min.y - 7.0 - 4.0);
    harness.event(egui::Event::PointerMoved(at));
    harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    let ctx = harness.ctx.clone();
    for _ in 0..4 {
        egui::DragAndDrop::set_payload(&ctx, FolderDrag { id: 1, favorite: true });
        harness.step();
    }
    let now = harness.state().hit.rect("folderHeading", FAVORITES).unwrap();
    assert!(now.min.y < favorites.min.y - 1.0, "the pinned Favorites scrolled: {favorites:?} -> {now:?}");
}

/// The pin is off until it is clicked, which does not fold the Favorites; a second click turns it off,
/// and the choice is saved with the settings.
#[test]
fn the_pin_on_the_favorites_heading_toggles_and_is_remembered() {
    let mut harness = window();
    assert!(!harness.state().ui.pin_favorites);
    let pin = harness.state().hit.rect("favoritesPin", 0).unwrap();
    click(&mut harness, pin.center());
    assert!(harness.state().ui.pin_favorites);
    assert!(!harness.state().ui.collapsed_folders.contains(&FAVORITES), "the pin is not the heading");
    let saved = serde_json::to_string(&harness.state().prefs()).unwrap();
    let restored: crate::UiState = serde_json::from_str(&saved).unwrap();
    assert!(restored.pin_favorites);
    let pin = harness.state().hit.rect("favoritesPin", 0).unwrap();
    click(&mut harness, pin.center());
    assert!(!harness.state().ui.pin_favorites);
}

/// A click on the Favorites heading or on an account's folds what is under it away, another
/// brings it back, and the choice is saved with the settings.
#[test]
fn headings_fold_and_the_settings_remember() {
    let mut harness = window();
    let account = harness.state().session.mailbox.accounts.first().unwrap().id;
    let drafts = harness.state().session.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let at = |h: &egui_kittest::Harness<'static, MailApp>, kind: &str, id: Id| h.state().hit.rect(kind, id);
    assert!(at(&harness, "folder", drafts).is_some());
    let before = at(&harness, "folderHeading", account).unwrap();

    // Favorites folded: the account's heading moves up to where the favourites were.
    let favorites = at(&harness, "folderHeading", FAVORITES).unwrap();
    click(&mut harness, favorites.center());
    assert!(harness.state().ui.collapsed_folders.contains(&FAVORITES));
    let after = at(&harness, "folderHeading", account).unwrap();
    assert!(after.min.y < before.min.y - ROW_H, "{before:?} -> {after:?}");
    assert!(at(&harness, "folder", drafts).is_some(), "the account's folders stay");

    // The account folded: none of its folders is listed.
    click(&mut harness, after.center());
    assert!(harness.state().ui.collapsed_folders.contains(&account));
    assert!(harness.state().session.mailbox.folders.iter().all(|f| at(&harness, "folder", f.id).is_none()));

    // Saved, and restored into another window.
    let saved = serde_json::to_string(&harness.state().prefs()).unwrap();
    let restored: crate::UiState = serde_json::from_str(&saved).unwrap();
    assert!(restored.collapsed_folders.contains(&FAVORITES) && restored.collapsed_folders.contains(&account));

    // And back.
    let heading = at(&harness, "folderHeading", account).unwrap();
    click(&mut harness, heading.center());
    assert!(!harness.state().ui.collapsed_folders.contains(&account));
    assert!(at(&harness, "folder", drafts).is_some());
    let favorites = at(&harness, "folderHeading", FAVORITES).unwrap();
    click(&mut harness, favorites.center());
    assert!(harness.state().ui.collapsed_folders.is_empty());
}

/// The button at the top of the pane puts it away; a narrow strip stays, with the button that
/// brings it back.
#[test]
fn the_pane_hides_and_its_strip_brings_it_back() {
    let mut harness = window();
    let inbox = harness.state().session.view.folder;
    let shown = |h: &egui_kittest::Harness<'static, MailApp>| h.state().session.view.folder_pane;
    assert!(shown(&harness) && harness.state().hit.rect("folderPaneShow", 0).is_none());
    let wide = harness.state().hit.rect("folderHeading", FAVORITES).unwrap().width();
    let hide = harness.state().hit.rect("folderPaneHide", 0).unwrap();
    click(&mut harness, hide.center());
    assert!(!shown(&harness));
    assert!(harness.state().hit.rect("folder", inbox).is_none() && harness.state().hit.rect("folderPaneHide", 0).is_none());
    let show = harness.state().hit.rect("folderPaneShow", 0).unwrap();
    assert!(show.max.x - hide.min.x < 0.0 && show.width() < wide, "the strip is at the pane's left edge, and narrow: {show:?}");
    assert!((show.center().y - hide.center().y).abs() < 0.5, "where the other button was");
    click(&mut harness, show.center());
    assert!(shown(&harness) && harness.state().hit.rect("folder", inbox).is_some());
}

/// A click on a folder's row shows that folder; a click on its chevron folds its subfolders
/// away and leaves the folder in view alone.
#[test]
fn a_row_selects_and_its_chevron_folds() {
    let mut harness = window();
    let account = harness.state().session.mailbox.accounts.first().unwrap().id;
    let (inbox, drafts) = {
        let mb = &harness.state().session.mailbox;
        (mb.folder_of_kind(account, FolderKind::Inbox).unwrap(), mb.folder_of_kind(account, FolderKind::Drafts).unwrap())
    };
    let child = harness.state().session.mailbox.folders.iter().find(|f| f.parent == Some(inbox) && !f.favorite).unwrap().id;
    let row = harness.state().hit.rect("folder", drafts).unwrap();
    click(&mut harness, row.center());
    assert_eq!(harness.state().session.view.folder, drafts);

    // The Inbox is a favourite too: its row in the account's list is the one with the chevron.
    let heading = harness.state().hit.rect("folderHeading", account).unwrap();
    let child_row = harness.state().hit.rect("folder", child).unwrap();
    let inbox_row = Rect::from_min_size(pos2(child_row.min.x, heading.max.y), vec2(child_row.width(), ROW_H));
    click(&mut harness, pos2(inbox_row.min.x + CHEVRON_X, inbox_row.center().y));
    assert!(harness.state().ui.collapsed_folders.contains(&inbox));
    assert_eq!(harness.state().session.view.folder, drafts, "the chevron doesn't select");
    assert!(harness.state().hit.rect("folder", child).is_none());
    click(&mut harness, pos2(inbox_row.min.x + CHEVRON_X, inbox_row.center().y));
    assert!(harness.state().hit.rect("folder", child).is_some());
}

/// Over an account, a dragged account goes in the gap above it in its upper half and below it in
/// its lower half; above the first (over Favorites) in the first gap, below the last in the last.
#[test]
fn an_account_dragged_goes_in_the_nearest_gap() {
    let block = |account: Id, top: f32| Block { account, top, line: top + 9.5 };
    let blocks = [block(1, 100.0), block(2, 148.0), block(3, 196.0)];
    let end = 400.0;
    for (y, gap) in [(50.0, 0), (110.0, 0), (130.0, 1), (150.0, 1), (190.0, 2), (250.0, 2), (350.0, 3), (900.0, 3)] {
        assert_eq!(gap_at(&blocks, end, y), gap, "at {y}");
    }
    assert_eq!(gap_at(&[], end, 10.0), 0);
}

/// A folder in view is highlighted in its account's list and under Favorites, whichever of the
/// two was picked (the same folder); the folder of another account with the same name is not, a
/// folder that is no favourite has no copy to mark, and a saved search takes the Favorites' mark.
#[test]
fn a_folder_in_view_is_marked_in_its_account_and_under_favorites() {
    let mut harness = window();
    let first = harness.state().session.mailbox.accounts[0].id;
    let second = harness.state_mut().session.run("account.add", &serde_json::json!({"email": "work@example.org"})).unwrap()["id"].as_u64().unwrap();
    let mb = &harness.state().session.mailbox;
    let (inbox_a, inbox_b) = (mb.folder_of_kind(first, FolderKind::Inbox).unwrap(), mb.folder_of_kind(second, FolderKind::Inbox).unwrap());
    assert_ne!(inbox_a, inbox_b);
    let marked = |favorite_row: bool, favorite_selected: bool, current: Id| -> Vec<Id> {
        mb.folders.iter().filter(|f| row_on(favorite_row, favorite_selected, f.id, current)).map(|f| f.id).collect()
    };
    // The inbox of the first account in view (picked from either place): its row in the account
    // and its favourite are marked, the second account's inbox of the same name is not.
    assert_eq!(marked(false, true, inbox_a), [inbox_a]);
    assert_eq!(marked(true, true, inbox_a), [inbox_a]);
    assert_eq!(marked(true, true, inbox_b), [inbox_b]);
    // No favourite for the folder in view (`favorite_selected` is false): only its row in the account.
    assert_eq!(marked(false, false, inbox_a), [inbox_a]);
    assert!(marked(true, false, inbox_a).is_empty());
    // Under All Accounts nothing is in view as a folder (`current` 0): no row anywhere.
    assert!(marked(false, true, 0).is_empty() && marked(true, true, 0).is_empty());
}

/// The pointer pressed at `from` and moved to `to` a step a frame, still held.
fn press_and_move(harness: &mut egui_kittest::Harness<'static, MailApp>, from: Pos2, to: Pos2) {
    harness.run_steps(45);
    harness.event(egui::Event::PointerMoved(from));
    harness.step();
    harness.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    harness.step();
    for k in 1..=6 {
        harness.event(egui::Event::PointerMoved(from + (to - from) * (k as f32 / 6.0)));
        harness.step();
    }
}

fn let_go(harness: &mut egui_kittest::Harness<'static, MailApp>, at: Pos2) {
    harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    harness.run_steps(3);
}

/// #702: an account is dragged by its heading to another place of the folder pane, and stays
/// there; Escape, or letting go outside the pane, leaves it where it was; a click on the heading
/// still folds it; the Favorites' heading doesn't drag (nor does a shared mailbox's, which goes
/// with its account: `crates/model/src/account_order_tests.rs`).
#[test]
fn an_account_is_dragged_up_the_folder_pane() {
    let mut harness = window();
    let first = harness.state().session.mailbox.accounts[0].id;
    let mut add = |email: &str| harness.state_mut().session.run("account.add", &serde_json::json!({"email": email})).unwrap()["id"].as_u64().unwrap();
    let (work, family) = (add("work@example.org"), add("family@example.org"));
    for id in [first, work, family] {
        harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": id})).unwrap();
    }
    harness.run_steps(3);
    let order = |h: &egui_kittest::Harness<'static, MailApp>| owners(&h.state().session.mailbox);
    let heading = |h: &egui_kittest::Harness<'static, MailApp>, id: Id| h.state().hit.rect("folderHeading", id).unwrap();
    // Family into the upper half of Work's block: the line shows above Work while it is held.
    let from = heading(&harness, family).center();
    let to = pos2(from.x, heading(&harness, work).min.y + 6.0);
    press_and_move(&mut harness, from, to);
    assert!(harness.state().hit.rect("accountGap", 1).is_some(), "the line in the gap above Work");
    let_go(&mut harness, to);
    assert_eq!(order(&harness), [first, family, work]);
    assert_eq!(harness.state().session.mailbox.default_account().map(|a| a.id), Some(first));
    assert!(harness.state().hit.rect("accountGap", 1).is_none(), "no line once let go");

    // Escape, then letting go: nothing moves.
    let from = heading(&harness, work).center();
    let to = pos2(from.x, heading(&harness, first).min.y + 4.0);
    press_and_move(&mut harness, from, to);
    assert!(harness.state().hit.rect("accountGap", 0).is_some());
    harness.event(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    harness.step();
    let_go(&mut harness, to);
    assert_eq!(order(&harness), [first, family, work]);
    // Let go over the message list: nothing moves either.
    let outside = pos2(heading(&harness, work).max.x + 200.0, heading(&harness, first).center().y);
    press_and_move(&mut harness, from, outside);
    let_go(&mut harness, outside);
    assert_eq!(order(&harness), [first, family, work]);

    // The Favorites' heading doesn't drag.
    let favorites = heading(&harness, FAVORITES).center();
    press_and_move(&mut harness, favorites, to);
    assert!(egui::DragAndDrop::payload::<AccountDrag>(&harness.ctx).is_none());
    let_go(&mut harness, to);
    assert_eq!(order(&harness), [first, family, work]);

    // A click on a heading still unfolds it.
    let at = heading(&harness, work).center();
    click(&mut harness, at);
    assert!(!harness.state().ui.collapsed_folders.contains(&work));
}

/// With one account of the owner's own there is nothing to put it beside: its heading doesn't drag.
#[test]
fn a_lone_account_doesnt_drag() {
    let mut harness = window();
    let first = harness.state().session.mailbox.accounts[0].id;
    let from = harness.state().hit.rect("folderHeading", first).unwrap().center();
    press_and_move(&mut harness, from, from + vec2(0.0, -60.0));
    assert!(egui::DragAndDrop::payload::<AccountDrag>(&harness.ctx).is_none());
    let_go(&mut harness, from + vec2(0.0, -60.0));
}

/// #702: an agent's question comes up over the window while an account is held: letting go over
/// it moves nothing, and no line is drawn under it.
#[test]
fn an_account_let_go_over_an_agents_question_stays() {
    let mut harness = window();
    let first = harness.state().session.mailbox.accounts[0].id;
    let mut add = |email: &str| harness.state_mut().session.run("account.add", &serde_json::json!({"email": email})).unwrap()["id"].as_u64().unwrap();
    let (work, family) = (add("work@example.org"), add("family@example.org"));
    for id in [first, work, family] {
        harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": id})).unwrap();
    }
    harness.run_steps(3);
    let heading = |h: &egui_kittest::Harness<'static, MailApp>, id: Id| h.state().hit.rect("folderHeading", id).unwrap();
    let from = heading(&harness, family).center();
    let to = pos2(from.x, heading(&harness, work).min.y + 6.0);
    press_and_move(&mut harness, from, to);
    assert!(harness.state().hit.rect("accountGap", 1).is_some());
    // An agent allowed nothing in advance asks to remove an account.
    let (req, _rx) = crate::control::ControlRequest::new("engine.execute", serde_json::json!({"command": "account.remove", "params": {"id": work}}));
    let ctx = harness.ctx.clone();
    let _ = crate::control::handle(harness.state_mut(), &ctx, &req.from_agent(Vec::new()));
    assert!(!harness.state().asking.is_empty(), "the agent is asking");
    harness.run_steps(3);
    assert!(harness.state().hit.rect("accountGap", 1).is_none(), "no line under the question");
    let_go(&mut harness, to);
    assert_eq!(owners(&harness.state().session.mailbox), [first, work, family]);
    crate::agent_gate::answer(harness.state_mut(), false);
    harness.run_steps(2);
    assert_eq!(owners(&harness.state().session.mailbox), [first, work, family]);
}

/// #702: Move Up and Move Down name the account to go before, the end for the last; none at the
/// ends, and none for an account that isn't the owner's own (a shared mailbox).
#[test]
fn move_up_and_down_name_the_place() {
    let own = [1, 2, 3];
    assert_eq!(move_before(&own, 2, true), Some(Some(1)));
    assert_eq!(move_before(&own, 3, true), Some(Some(2)));
    assert_eq!(move_before(&own, 1, true), None, "the first goes no higher");
    assert_eq!(move_before(&own, 1, false), Some(Some(3)));
    assert_eq!(move_before(&own, 2, false), Some(None), "the second of three goes last");
    assert_eq!(move_before(&own, 3, false), None, "the last goes no lower");
    assert_eq!(move_before(&own, 99, true), None);
    assert_eq!(move_before(&[], 1, false), None);
}

/// #702: a drag near the top of the pane in view scrolls up, near the bottom down, faster at the
/// edge; in between, and with the pointer well outside, as at the edge at most.
#[test]
fn a_drag_near_an_edge_of_the_pane_scrolls_it() {
    let pane = Rect::from_min_max(pos2(0.0, 100.0), pos2(200.0, 500.0));
    assert_eq!(edge_scroll(pane, 300.0), 0.0);
    assert_eq!(edge_scroll(pane, 100.0 + ROW_H), 0.0);
    assert!(edge_scroll(pane, 102.0) > edge_scroll(pane, 115.0) && edge_scroll(pane, 115.0) > 0.0);
    assert!(edge_scroll(pane, 498.0) < edge_scroll(pane, 485.0) && edge_scroll(pane, 485.0) < 0.0);
    assert_eq!(edge_scroll(pane, 50.0), edge_scroll(pane, 100.0));
    assert_eq!(edge_scroll(pane, 900.0), edge_scroll(pane, 500.0));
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

/// #702: an account's right-click menu moves it up or down the pane, as a drag does; at the top
/// Move Up does nothing. A lone account's menu doesn't offer them.
#[test]
fn an_accounts_menu_moves_it_up_and_down() {
    let mut harness = window();
    let first = harness.state().session.mailbox.accounts[0].id;
    // Alone, nothing to move it beside.
    let at = harness.state().hit.rect("folderHeading", first).unwrap().center();
    right_click(&mut harness, at);
    assert!(harness.query_by_label("Move Up").is_none());
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);

    let mut add = |email: &str| harness.state_mut().session.run("account.add", &serde_json::json!({"email": email})).unwrap()["id"].as_u64().unwrap();
    let (work, family) = (add("work@example.org"), add("family@example.org"));
    for id in [first, work, family] {
        harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": id})).unwrap();
    }
    harness.run_steps(3);
    let order = |h: &egui_kittest::Harness<'static, MailApp>| owners(&h.state().session.mailbox);
    let menu = |h: &mut egui_kittest::Harness<'static, MailApp>, id: Id, label: &str| {
        let at = h.state().hit.rect("folderHeading", id).unwrap().center();
        right_click(h, at);
        h.get_by_label(label).click();
        h.run_steps(3);
    };
    menu(&mut harness, family, "Move Up");
    assert_eq!(order(&harness), [first, family, work]);
    menu(&mut harness, first, "Move Down");
    assert_eq!(order(&harness), [family, first, work]);
    menu(&mut harness, first, "Move Down");
    assert_eq!(order(&harness), [family, work, first]);
    // Already at the top: greyed, and nothing moves.
    menu(&mut harness, family, "Move Up");
    assert_eq!(order(&harness), [family, work, first]);
    assert_eq!(harness.state().session.mailbox.default_account().map(|a| a.id), Some(first));
}

/// Gmail's categories under a Gmail account's Inbox (#911) are rows the keyboard reaches: each
/// read out with its unread count, the arrow keys go from one to the next, and Enter shows it.
#[test]
fn gmail_categories_are_reached_and_chosen_with_the_keyboard() {
    use mailcraft_model::sync::{FolderDelta, SyncResult};
    use mailcraft_model::{GmailCategory, Message};
    let mut harness = window();
    let app = harness.state_mut();
    let servers = serde_json::json!({"email": "ada@mail.example", "incoming": {"host": "imap.gmail.com"}, "outgoing": {"host": "smtp.gmail.com"}});
    let account = app.execute("account.add", servers).unwrap()["id"].as_u64().unwrap();
    let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let new: Vec<Message> = [GmailCategory::Primary, GmailCategory::Social, GmailCategory::Promotions]
        .into_iter()
        .zip(1..)
        .map(|(category, uid)| Message { uid, subject: format!("Message {uid}"), gmail_category: Some(category), ..Default::default() })
        .collect();
    let delta =
        FolderDelta { id: Some(inbox), remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 3, new, ..Default::default() };
    app.execute("sync.apply", serde_json::json!({"result": SyncResult { account, folders: vec![delta], ..Default::default() }})).unwrap();
    harness.run_steps(4);
    harness.get_by_role_and_label(egui::accesskit::Role::TreeItem, "Social, 1 unread").focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowDown);
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert_eq!(harness.state().session.view.gmail, Some((inbox, GmailCategory::Promotions)));
    assert_eq!(mailcraft_engine::gmail::in_view(&harness.state().session), Some(GmailCategory::Promotions));
}

/// #1514: a folder let go over the upper half of a row beside it goes before that row, over the
/// lower half after it; over itself, or over one it doesn't move among, nothing.
#[test]
fn a_folder_dragged_goes_before_or_after_the_row() {
    let peers = [1, 2, 3, 4];
    assert_eq!(drop_before(&peers, 4, 2, true), Some(Some(2)));
    assert_eq!(drop_before(&peers, 1, 2, false), Some(Some(3)));
    assert_eq!(drop_before(&peers, 1, 4, false), Some(None), "after the last: last");
    assert_eq!(drop_before(&peers, 2, 2, true), None);
    assert_eq!(drop_before(&peers, 9, 2, true), None);
    assert_eq!(drop_before(&peers, 1, 9, true), None);
    assert_eq!(drop_before(&[], 1, 2, true), None);
}

/// Three folders of the sample's first account at its top level, Zz Alpha, Zz Beta and Zz Gamma, with the
/// Favorites folded away; their ids and the account's.
fn three_folders(harness: &mut egui_kittest::Harness<'static, MailApp>) -> (Id, [Id; 3]) {
    let account = harness.state().session.mailbox.accounts[0].id;
    let mut new = |name: &str| {
        harness.state_mut().session.run("folder.new", &serde_json::json!({"name": name, "account": account, "parent": null})).unwrap()["id"]
            .as_u64()
            .unwrap()
    };
    // (Named to come last, side by side.)
    let ids = [new("Zz Alpha"), new("Zz Beta"), new("Zz Gamma")];
    harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": FAVORITES})).unwrap();
    harness.run_steps(3);
    (account, ids)
}

/// #1514: a folder is dragged among the folders beside it and stays where it was let go; its
/// right-click menu moves it up and down; the Inbox moves like the others.
#[test]
fn a_folder_is_dragged_and_moved_with_its_menu() {
    let mut harness = window();
    let (account, [alpha, beta, gamma]) = three_folders(&mut harness);
    let order = |h: &egui_kittest::Harness<'static, MailApp>| -> Vec<Id> {
        h.state().session.mailbox.reorder_siblings(alpha).into_iter().filter(|id| [alpha, beta, gamma].contains(id)).collect()
    };
    assert_eq!(order(&harness), [alpha, beta, gamma]);
    let row = |h: &egui_kittest::Harness<'static, MailApp>, id: Id| h.state().hit.rect("folder", id).unwrap();
    // Gamma into the upper half of Alpha's row: the line shows while it is held, and it goes first.
    let from = row(&harness, gamma).center();
    let to = pos2(from.x, row(&harness, alpha).min.y + 4.0);
    press_and_move(&mut harness, from, to);
    assert!(harness.state().hit.rect("folderGap", alpha).is_some(), "the line above Alpha");
    let_go(&mut harness, to);
    assert_eq!(order(&harness), [gamma, alpha, beta]);
    // The menu.
    let menu = |h: &mut egui_kittest::Harness<'static, MailApp>, id: Id, label: &str| {
        let at = h.state().hit.rect("folder", id).unwrap().center();
        right_click(h, at);
        h.get_by_label(label).click();
        h.run_steps(3);
    };
    menu(&mut harness, beta, "Move Up");
    assert_eq!(order(&harness), [gamma, beta, alpha]);
    menu(&mut harness, gamma, "Move Down");
    assert_eq!(order(&harness), [beta, gamma, alpha]);
    // Deleted Items dragged under the last folder, and Sent Items moved up with its menu.
    let of = |kind| harness.state().session.mailbox.folder_of_kind(account, kind).unwrap();
    let (drafts, sent, deleted) = (of(FolderKind::Drafts), of(FolderKind::Sent), of(FolderKind::Deleted));
    let from = row(&harness, deleted).center();
    let to = pos2(from.x, row(&harness, alpha).max.y - 4.0);
    press_and_move(&mut harness, from, to);
    assert!(harness.state().hit.rect("folderGap", alpha).is_some(), "the line under Alpha");
    let_go(&mut harness, to);
    menu(&mut harness, sent, "Move Up");
    let all = harness.state().session.mailbox.reorder_siblings(deleted);
    let at = |id: Id| all.iter().position(|f| *f == id).unwrap();
    assert_eq!((at(deleted), at(sent) + 1), (at(alpha) + 1, at(drafts)));
}

/// #1514: the Favorites kept in MailCraft move with their menu too.
#[test]
fn a_favorite_is_moved_with_its_menu() {
    let mut harness = window();
    let (account, [alpha, beta, _]) = three_folders(&mut harness);
    for id in [alpha, beta] {
        harness.state_mut().session.run("folder.favorite", &serde_json::json!({"id": id, "value": true})).unwrap();
    }
    // The Favorites shown, the account folded: each favourite's row is its only one.
    for id in [FAVORITES, account] {
        harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": id})).unwrap();
    }
    harness.run_steps(3);
    let own = |h: &egui_kittest::Harness<'static, MailApp>| mailcraft_engine::cmd::folder::own_favorites(&h.state().session);
    let last_two = |v: Vec<Id>| v.into_iter().rev().take(2).collect::<Vec<_>>();
    assert_eq!(last_two(own(&harness)), [beta, alpha]);
    let at = harness.state().hit.rect("folder", beta).unwrap().center();
    right_click(&mut harness, at);
    harness.get_by_label("Move Up").click();
    harness.run_steps(3);
    assert_eq!(last_two(own(&harness)), [alpha, beta]);
}

/// #1950: a folded account shows the unread mail of its rows beside its name (not Junk Email's,
/// nor sent or deleted mail), and nothing once it is open again or when none of it is unread;
/// a screen reader hears it with the name.
#[test]
fn a_folded_account_shows_its_unread_mail() {
    use mailcraft_model::Message;
    let mut harness = window();
    let app = harness.state_mut();
    let work = app.execute("account.add", serde_json::json!({"email": "me@work.example"})).unwrap()["id"].as_u64().unwrap();
    let mb = &app.session.mailbox;
    let (inbox, junk, sent) = (
        mb.folder_of_kind(work, FolderKind::Inbox).unwrap(),
        mb.folder_of_kind(work, FolderKind::Junk).unwrap(),
        mb.folder_of_kind(work, FolderKind::Sent).unwrap(),
    );
    let projects = app.execute("folder.new", serde_json::json!({"name": "Projects", "parent": inbox})).unwrap()["id"].as_u64().unwrap();
    for (folder, read) in [(inbox, false), (inbox, false), (inbox, true), (projects, false), (junk, false), (sent, false)] {
        let m = Message { folder, subject: "Synthetic".into(), read, date: NOW - 60, ..Default::default() };
        app.session.mailbox.add_message(m).unwrap();
    }
    let name = heading_name(app, app.session.mailbox.account(work).unwrap());
    harness.run_steps(3);
    // Open, its rows show what is unread, and its heading doesn't.
    assert!(harness.state().hit.rect("headingCount", work).is_none());
    assert!(harness.query_by_label(&format!("{name}, 3 unread")).is_none());

    harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": work})).unwrap();
    harness.run_steps(3);
    let pill = harness.state().hit.rect("headingCount", work).expect("a count on the folded heading");
    let heading = harness.state().hit.rect("folderHeading", work).unwrap();
    assert!(heading.contains_rect(pill) && pill.min.x > heading.center().x, "flush right on the heading");
    // Two in the Inbox and one in Projects; Junk Email's and Sent Items' don't count.
    harness.get_by_label(&format!("{name}, 3 unread"));

    // All of it read: nothing to show.
    let app = harness.state_mut();
    let ids: Vec<Id> = app.session.mailbox.messages.values().filter(|m| m.account == work).map(|m| m.id).collect();
    app.execute("mail.markRead", serde_json::json!({"ids": ids})).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("headingCount", work).is_none());
    harness.get_by_label(&name);

    // Open again: no count on the heading.
    harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": work})).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("headingCount", work).is_none());
}

/// #1950: folded, All Accounts shows the unread mail of its rows (All Inboxes, All Archives)
/// together, every account's.
#[test]
fn folded_all_accounts_shows_every_accounts_unread_mail() {
    use mailcraft_model::Message;
    let mut harness = window();
    let app = harness.state_mut();
    let work = app.execute("account.add", serde_json::json!({"email": "me@work.example"})).unwrap()["id"].as_u64().unwrap();
    let inbox = app.session.mailbox.folder_of_kind(work, FolderKind::Inbox).unwrap();
    app.session.mailbox.add_message(Message { folder: inbox, subject: "Synthetic".into(), date: NOW - 60, ..Default::default() }).unwrap();
    let counts = app.session.folder_counts();
    let mb = &app.session.mailbox;
    let expected: usize = [FolderKind::Inbox, FolderKind::Archive]
        .into_iter()
        .flat_map(|kind| mailcraft_engine::unified::folders(mb, kind))
        .map(|f| counts.folder(f).unread)
        .sum();
    assert!(expected > 1, "the sample's unread mail and work's");
    app.execute("ui.toggleFolder", serde_json::json!({"id": ALL_ACCOUNTS})).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("headingCount", ALL_ACCOUNTS).is_some());
    harness.get_by_label(&format!("All Accounts, {expected} unread"));
}

/// #1950: an account's unread mail as its folded heading counts it, every folder's but Junk
/// Email's, Drafts', the Outbox's, sent and deleted mail; only for the accounts asked about.
#[test]
fn unread_by_account_counts_what_the_rows_show_unread() {
    let mut s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let counts = s.folder_counts();
    let mb = &s.mailbox;
    let account = mb.accounts[0].id;
    let all = unread_by_account(mb, &counts, |a| a == account);
    let expected: usize = mb
        .folders
        .iter()
        .filter(|f| f.account == account && matches!(f.kind, FolderKind::Inbox | FolderKind::Archive | FolderKind::Custom))
        .map(|f| mb.unread_count(f.id))
        .sum();
    assert!(expected > 0);
    assert_eq!(all.get(&account).copied(), Some(expected));
    assert!(unread_by_account(mb, &counts, |_| false).is_empty());
    assert_eq!(folded_count(0), Count::Nothing);
    assert_eq!(folded_count(4), Count::Unread(4));
}

/// #2935: a folded folder adds the unread mail of every folder under it to its own, at any depth;
/// open, it shows its own again. Junk Email keeps its total, and Favorites, where nothing is
/// folded, what the folder itself holds.
#[test]
fn a_folded_folder_shows_the_unread_mail_under_it() {
    use mailcraft_model::Message;
    let mut s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let account = s.mailbox.accounts[0].id;
    let mut new = |name: &str, parent: Option<Id>| {
        s.run("folder.new", &serde_json::json!({"name": name, "account": account, "parent": parent})).unwrap()["id"].as_u64().unwrap()
    };
    let coding = new("Coding", None);
    let git = new("Git", Some(coding));
    let deep = new("Reviews", Some(git));
    let quiet = new("Quiet", None);
    let under_quiet = new("Read", Some(quiet));
    for (folder, read) in [(coding, false), (git, false), (git, false), (git, true), (deep, false), (under_quiet, true)] {
        s.mailbox.add_message(Message { folder, subject: "Synthetic".into(), read, date: NOW - 60, ..Default::default() }).unwrap();
    }
    let counts = s.folder_counts();
    let mb = &s.mailbox;
    let shown = |folded: &[Id], id: Id| {
        let (f, held) = (mb.folder(id).unwrap(), counts.folder(id));
        Count::of(f.kind, held.total, held.unread).with_hidden(f.kind, unread_under_folded(mb, &counts, folded).get(&id).copied().unwrap_or(0))
    };
    assert_eq!((shown(&[], coding), shown(&[], git)), (Count::Unread(1), Count::Unread(2)));
    assert_eq!(shown(&[coding], coding), Count::Unread(4));
    // The inner one folded too, or alone.
    assert_eq!(shown(&[coding, git], coding), Count::Unread(4));
    assert_eq!((shown(&[git], coding), shown(&[git], git)), (Count::Unread(1), Count::Unread(3)));
    assert_eq!(shown(&[quiet], quiet), Count::Nothing, "nothing under it is unread");
    // Under a folder of another account, as a damaged file may say, it is not counted.
    let mut damaged = mb.clone();
    damaged.folder_mut(git).unwrap().account = account + 1_000;
    assert_eq!(unread_under_folded(&damaged, &counts, &[coding]).get(&coding), None);
    assert_eq!(Count::Nothing.with_hidden(FolderKind::Deleted, 7), Count::Unread(7));
    // Where a total is shown, no unread mail under it is, whether the folder is empty or not.
    assert_eq!(Count::of(FolderKind::Junk, 3, 0).with_hidden(FolderKind::Junk, 7), Count::Total(3));
    assert_eq!(Count::of(FolderKind::Junk, 0, 0).with_hidden(FolderKind::Junk, 7), Count::Nothing);
}

/// #2935: the window draws it: the number comes up beside the folder as it is folded, and goes as
/// it is opened.
#[test]
fn folding_a_folder_brings_its_number_up() {
    use mailcraft_model::Message;
    let mut harness = window();
    let (account, [alpha, ..]) = three_folders(&mut harness);
    let app = harness.state_mut();
    let under = app.execute("folder.new", serde_json::json!({"name": "Under", "account": account, "parent": alpha})).unwrap()["id"].as_u64().unwrap();
    for _ in 0..7 {
        app.session.mailbox.add_message(Message { folder: under, subject: "Synthetic".into(), date: NOW - 60, ..Default::default() }).unwrap();
    }
    // What is written on the folder's own row.
    let said = |h: &mut egui_kittest::Harness<'static, MailApp>| -> Vec<String> {
        h.run_steps(3);
        let row = h.state().hit.rect("folder", alpha).unwrap();
        let mut out = Vec::new();
        for shape in &h.output().shapes {
            if let egui::Shape::Text(t) = &shape.shape
                && row.contains(t.pos + t.galley.rect.center().to_vec2())
            {
                out.push(t.galley.text().to_string());
            }
        }
        out
    };
    assert_eq!(said(&mut harness), ["Zz Alpha"]);
    harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": alpha})).unwrap();
    let mut folded = said(&mut harness);
    folded.sort();
    assert_eq!(folded, ["7", "Zz Alpha"]);
    harness.state_mut().execute("ui.toggleFolder", serde_json::json!({"id": alpha})).unwrap();
    assert_eq!(said(&mut harness), ["Zz Alpha"]);
}

#[test]
fn an_account_is_named_as_names_are_shown_in_the_folder_pane() {
    // #454: one line, without what shows nothing; the address when the name shows nothing.
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    let id = app.session.mailbox.accounts[0].id;
    app.session.mailbox.accounts[0].name = "Work\n\u{200b}Mail".into();
    let a = app.session.mailbox.account(id).unwrap().clone();
    assert_eq!((heading_name(&app, &a).as_str(), account_label(&a).as_str(), account_title(&a).as_str()), ("Work Mail", "Work Mail", "Work Mail"));
    app.session.mailbox.accounts[0].name = "\u{200b}\u{202e}".into();
    let a = app.session.mailbox.account(id).unwrap().clone();
    assert_eq!(heading_name(&app, &a), a.email.trim());
    assert_eq!((account_label(&a).as_str(), account_title(&a).as_str()), (a.email.trim(), a.email.trim()));
    // Where the address goes beside the name, an account without one says it once.
    assert_eq!(account_name(&a), a.email.trim());
    let odd = mailcraft_model::Account { name: String::new(), email: "me\u{200b}@example.org".into(), ..Default::default() };
    assert_eq!(account_name(&odd), "me@example.org");
    let named = mailcraft_model::Account { name: "Work".into(), ..odd };
    assert_eq!(account_name(&named), "Work (me@example.org)");
    // A name as long as Account Settings keeps is all there, and a folder search finds the
    // account's folders by its last word.
    app.session.mailbox.accounts[0].name = format!("{} ProjectZephyr", "A".repeat(199));
    let a = app.session.mailbox.account(id).unwrap().clone();
    assert!(account_label(&a).ends_with(" ProjectZephyr"), "{}", account_label(&a));
    let (rows, _) = crate::ribbon::folder_rows(&app, crate::ribbon::FolderScope::EveryAccount);
    let wanted = mailcraft_model::words::fold("ProjectZephyr");
    let words = mailcraft_model::words::words("ProjectZephyr");
    assert!(rows.iter().any(|row| row.matches(&wanted, &words)));
}

/// #3173: a subfolder dragged into a gap among the top-level folders goes there, out of its
/// parent; one dragged onto its account's heading goes to the top level; and the heading's menu
/// asks for a new folder at the account's top level.
#[test]
fn a_subfolder_is_dragged_out_and_the_account_makes_top_level_folders() {
    let mut harness = window();
    let (account, [alpha, beta, _]) = three_folders(&mut harness);
    let sub = |h: &mut egui_kittest::Harness<'static, MailApp>, name: &str| {
        h.state_mut().session.run("folder.new", &serde_json::json!({"name": name, "parent": alpha})).unwrap()["id"].as_u64().unwrap()
    };
    let (one, two) = (sub(&mut harness, "One"), sub(&mut harness, "Two"));
    harness.run_steps(3);
    let row = |h: &egui_kittest::Harness<'static, MailApp>, id: Id| h.state().hit.rect("folder", id).unwrap();
    // One into the upper half of Beta's row: the line shows, and it goes before Beta, at the top level.
    let from = row(&harness, one).center();
    let to = pos2(from.x, row(&harness, beta).min.y + 4.0);
    press_and_move(&mut harness, from, to);
    assert!(harness.state().hit.rect("folderGap", beta).is_some(), "the line above Beta");
    let_go(&mut harness, to);
    let mb = &harness.state().session.mailbox;
    assert_eq!(mb.folder(one).unwrap().parent, None);
    let siblings = mb.reorder_siblings(beta);
    let at = |id: Id| siblings.iter().position(|s| *s == id).unwrap();
    assert_eq!(at(one) + 1, at(beta));
    // Two onto the account's heading: the top level.
    let from = row(&harness, two).center();
    let to = harness.state().hit.rect("folderHeading", account).unwrap().center();
    press_and_move(&mut harness, from, to);
    assert!(harness.state().hit.rect("folderHeadingDrop", account).is_some(), "the heading shows it takes it");
    let_go(&mut harness, to);
    assert_eq!(harness.state().session.mailbox.folder(two).unwrap().parent, None);
    // One into the gap after the last folder of the top level: last, whatever its name.
    let one = sub(&mut harness, "A first name");
    harness.run_steps(3);
    let last = *harness.state().session.mailbox.reorder_siblings(beta).last().unwrap();
    let from = row(&harness, one).center();
    let to = pos2(from.x, row(&harness, last).max.y - 4.0);
    press_and_move(&mut harness, from, to);
    let_go(&mut harness, to);
    let mb = &harness.state().session.mailbox;
    assert_eq!((mb.folder(one).unwrap().parent, mb.reorder_siblings(beta).last()), (None, Some(&one)));
    // Inbox doesn't drag onto the heading.
    let inbox = harness.state().session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    assert!(!moves_to(&harness.state().session.mailbox, harness.state().session.mailbox.folder(inbox).unwrap(), account, None));
    // The heading's menu: New Folder… at the account's top level.
    let at = harness.state().hit.rect("folderHeading", account).unwrap().center();
    right_click(&mut harness, at);
    harness.get_by_label("New Folder…").click();
    harness.run_steps(3);
    assert!(matches!(
        harness.state().dialog,
        Some(crate::dialogs::Dialog::Folder { mode: crate::dialogs::FolderMode::New { parent: None, account: Some(a) }, .. }) if a == account
    ));
}

/// #3173: a gap is offered only where `folder.move` takes the folder.
#[test]
fn a_gap_the_mailbox_would_refuse_is_not_offered() {
    let mut harness = window();
    let (account, [alpha, beta, _]) = three_folders(&mut harness);
    let new = |h: &mut egui_kittest::Harness<'static, MailApp>, name: &str, parent: Id| -> Id {
        h.state_mut().session.run("folder.new", &serde_json::json!({"name": name, "parent": parent})).unwrap()["id"].as_u64().unwrap()
    };
    let to = |h: &egui_kittest::Harness<'static, MailApp>, id: Id, parent: Id| {
        let mb = &h.state().session.mailbox;
        let offered = moves_to(mb, mb.folder(id).unwrap(), account, Some(parent));
        assert_eq!(offered, mb.clone().move_folder(id, Some(parent)).is_ok(), "{id} into {parent}");
        offered
    };
    let sub = new(&mut harness, "Sub", alpha);
    let under = new(&mut harness, "Under", sub);
    assert!(to(&harness, sub, beta) && !to(&harness, sub, under), "not into itself");
    // Its name is taken there.
    let same = new(&mut harness, "sub", beta);
    assert!(!to(&harness, sub, beta));
    harness.state_mut().session.mailbox.folder_mut(same).unwrap().name = "Other".into();
    assert!(to(&harness, sub, beta));
    // A place that only holds others' folders.
    harness.state_mut().session.mailbox.folder_mut(beta).unwrap().holds_only = true;
    assert!(!to(&harness, sub, beta));
    harness.state_mut().session.mailbox.folder_mut(beta).unwrap().holds_only = false;
    // Too deep for it with what it holds, while a folder alone still fits.
    let mut deepest = beta;
    while let Ok(made) = harness.state_mut().session.run("folder.new", &serde_json::json!({"name": "Deep", "parent": deepest})) {
        deepest = made["id"].as_u64().unwrap();
    }
    let above = harness.state().session.mailbox.folder(deepest).unwrap().parent.unwrap();
    assert!(!to(&harness, sub, above) && to(&harness, under, above));
}

/// #3173: a subfolder an IMAP server has isn't dragged to another level, as the server wouldn't be
/// told (#2664); one that is only here is.
#[test]
fn an_imap_servers_subfolder_isnt_dragged_to_another_level() {
    let mut harness = window();
    let (account, [alpha, beta, _]) = three_folders(&mut harness);
    let mb = &mut harness.state_mut().session.mailbox;
    mb.accounts.iter_mut().find(|a| a.id == account).unwrap().kind = mailcraft_model::AccountKind::Imap;
    let sub = harness.state_mut().session.run("folder.new", &serde_json::json!({"name": "Sub", "parent": alpha})).unwrap()["id"].as_u64().unwrap();
    let to = |h: &egui_kittest::Harness<'static, MailApp>, parent: Option<Id>| {
        let mb = &h.state().session.mailbox;
        moves_to(mb, mb.folder(sub).unwrap(), account, parent)
    };
    assert!(to(&harness, None) && to(&harness, Some(beta)));
    harness.state_mut().session.mailbox.folder_mut(sub).unwrap().remote = "Zz Alpha/Sub".into();
    assert!(!to(&harness, None) && !to(&harness, Some(beta)));
    // Nor by letting go of it on the account's heading.
    harness.run_steps(3);
    let from = harness.state().hit.rect("folder", sub).unwrap().center();
    let heading = harness.state().hit.rect("folderHeading", account).unwrap().center();
    press_and_move(&mut harness, from, heading);
    assert!(harness.state().hit.rect("folderHeadingDrop", account).is_none());
    let_go(&mut harness, heading);
    assert_eq!(harness.state().session.mailbox.folder(sub).unwrap().parent, Some(alpha));
}

/// A total is its brackets and digits alone, with no pill under them.
#[test]
fn a_total_has_no_pill() {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    let mut h =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    let shapes = &h.output().shapes;
    let totals: Vec<egui::Rect> = shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with('[') => Some(t.galley.mesh_bounds.translate(t.pos.to_vec2())),
            _ => None,
        })
        .collect();
    assert!(!totals.is_empty(), "the sample has a Drafts or Junk Email total");
    let pill = |of: egui::Rect| {
        shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill.a() > 0 && r.rect.height() == 18.0 && r.rect.contains(of.center())))
    };
    assert!(totals.iter().all(|t| !pill(*t)), "{totals:?}");
}

/// Every row of the pane the keyboard comes to shows it, a folder's and a saved search's as the
/// others do. (With `MAILCRAFT_SHOTS_DIR` set, the window is saved with the ring on each kind of
/// row, light and dark.)
#[test]
fn a_folder_and_a_saved_search_show_that_the_keyboard_is_on_them() {
    for theme in ["light", "dark"] {
        let mut harness = window();
        let app = harness.state_mut();
        app.execute("ui.theme", json!({"value": theme})).unwrap();
        app.execute("search.favorite", json!({"name": "From Ada", "query": "from:ada", "scope": "everywhere"})).unwrap();
        harness.run_steps(4);
        let saved = harness.state().session.mailbox.search_favorites.first().unwrap().id;
        let drafts = harness.state().session.mailbox.folders.iter().find(|f| f.kind == FolderKind::Drafts).unwrap().id;
        let inbox = harness.state().session.view.folder;
        let rows = [("searchFavorite", saved, "saved-search"), ("folder", drafts, "folder"), ("folder", inbox, "folder-selected")];
        let accent = Tokens::get(&harness.ctx).accent;
        // Whether a ring is drawn in `row`, and whether the keyboard is on it.
        let look = |harness: &egui_kittest::Harness<'static, MailApp>, row: Rect| {
            let ringed = harness
                .output()
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Rect(r) if r.stroke == Stroke::new(1.5, accent) && row.contains_rect(r.rect)));
            let focused = harness.ctx.memory(|m| m.focused()).and_then(|id| harness.ctx.read_response(id)).is_some_and(|r| r.rect == row);
            (ringed, focused)
        };
        let mut found = [false; 3];
        for _ in 0..120 {
            harness.key_press(egui::Key::Tab);
            harness.run_steps(2);
            for ((kind, id, name), found) in rows.iter().zip(&mut found) {
                let row = harness.state().hit.rect(kind, *id).unwrap();
                let (ringed, focused) = look(&harness, row);
                assert_eq!(ringed, focused, "{theme}: {name}");
                if focused && !*found {
                    *found = true;
                    if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
                        harness.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}-{theme}.png"))).unwrap();
                    }
                }
            }
            if found == [true; 3] {
                break;
            }
        }
        assert_eq!(found, [true; 3], "{theme}: Tab comes to each");
    }
}

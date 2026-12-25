// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder tree Move Items and Copy Items choose a folder from (#2370): it opens all open or
//! down to the folder chosen, a folder's subfolders are opened and closed, a search narrows it and
//! keeps the folders above each match, a folder that can't be chosen is shown and never marked,
//! and a mailbox of thousands of folders is looked through a few thousand a frame. Every name is
//! invented.

use mailcraft_model::{Id, Mailbox};

use crate::folder_tree::{FolderTree, Opened};

/// The folders added under the local account: Clients, with Ågård Bygg (with Invoices 2026 in
/// it) and Other; and Projects, with Harbour in it.
struct Tree {
    mb: Mailbox,
    clients: Id,
    agard: Id,
    invoices: Id,
    other: Id,
    projects: Id,
    harbour: Id,
}

fn tree() -> Tree {
    let mut mb = Mailbox::with_local_account("", "");
    let account = mb.accounts[0].id;
    let clients = mb.add_folder(account, None, "Clients").unwrap();
    let agard = mb.add_folder(account, Some(clients), "Ågård Bygg").unwrap();
    let invoices = mb.add_folder(account, Some(agard), "Invoices 2026").unwrap();
    let other = mb.add_folder(account, Some(clients), "Other").unwrap();
    let projects = mb.add_folder(account, None, "Projects").unwrap();
    let harbour = mb.add_folder(account, Some(projects), "Harbour").unwrap();
    Tree { mb, clients, agard, invoices, other, projects, harbour }
}

fn folder_tree(t: &Tree, opened: Opened, marked: Option<Id>, fixed: &[Id]) -> FolderTree {
    let (rows, _) = crate::ribbon::account_folder_rows(&t.mb, t.mb.accounts.iter().collect());
    FolderTree::new(rows, opened, marked, fixed.iter().copied().collect())
}

/// Searches for `text` and looks through every folder, as the frames that follow typing do.
fn search(tree: &mut FolderTree, text: &str) {
    tree.search(text);
    while tree.scan() {}
}

#[test]
fn it_opens_every_folder_or_only_the_way_to_the_one_chosen() {
    let t = tree();
    let mut all = folder_tree(&t, Opened::All, None, &[]);
    let seen = all.shown_folders();
    for id in [t.clients, t.agard, t.invoices, t.other, t.projects, t.harbour] {
        assert!(seen.contains(&id), "{id} is shown when every folder is open");
    }
    let mut down = folder_tree(&t, Opened::Down(Some(t.invoices)), Some(t.invoices), &[]);
    let seen = down.shown_folders();
    for id in [t.clients, t.agard, t.invoices, t.other, t.projects] {
        assert!(seen.contains(&id), "{id} is shown: on the way to the folder chosen, or at the top");
    }
    assert!(!seen.contains(&t.harbour), "a folder not on the way to the one chosen stays closed");
    assert_eq!(down.marked(), Some(t.invoices));
}

#[test]
fn closing_a_folder_hides_its_subfolders_and_opening_shows_them() {
    let t = tree();
    let mut tree = folder_tree(&t, Opened::All, Some(t.invoices), &[]);
    tree.set_open(t.clients, false);
    let seen = tree.shown_folders();
    assert!(seen.contains(&t.clients) && seen.contains(&t.projects));
    for id in [t.agard, t.invoices, t.other] {
        assert!(!seen.contains(&id), "{id} is under a closed folder");
    }
    assert_eq!(tree.marked(), None, "a folder no longer shown isn't marked");
    tree.set_open(t.clients, true);
    assert!(tree.shown_folders().contains(&t.invoices), "opened again: shown again");
}

#[test]
fn a_search_narrows_the_tree_and_keeps_the_folders_above_each_match() {
    let t = tree();
    let mut tree = folder_tree(&t, Opened::All, None, &[]);
    // Case and accents aside.
    search(&mut tree, "AGARD");
    let seen = tree.shown_folders();
    assert_eq!(seen, vec![t.clients, t.agard, t.invoices], "the matches and the folder above them, in order");
    assert_eq!(tree.marked(), Some(t.agard), "the first match is marked");
    search(&mut tree, "invoices 2026");
    assert_eq!(tree.shown_folders(), vec![t.clients, t.agard, t.invoices]);
    assert_eq!(tree.marked(), Some(t.invoices));
    search(&mut tree, "no such folder");
    assert!(tree.shown_folders().is_empty());
    assert_eq!(tree.marked(), None);
    // Cleared: the whole tree again.
    search(&mut tree, "harbour");
    search(&mut tree, "");
    assert!(tree.shown_folders().contains(&t.other));
    assert_eq!(tree.marked(), Some(t.harbour), "the folder marked stays marked");
}

#[test]
fn a_search_never_marks_a_folder_that_can_t_be_chosen() {
    let t = tree();
    let mut tree = folder_tree(&t, Opened::All, Some(t.agard), &[t.agard]);
    assert_eq!(tree.marked(), None, "a folder that can't be chosen isn't marked when the tree opens");
    assert!(!tree.offers(t.agard) && tree.offers(t.invoices) && !tree.offers(987_654));
    search(&mut tree, "agard");
    assert!(tree.shown_folders().contains(&t.agard), "shown, for the folders under it");
    assert_eq!(tree.marked(), Some(t.invoices), "the first match that can be chosen is marked");
    assert!(!tree.mark(t.agard), "nor can it be marked by a click");
}

#[test]
fn a_search_is_capped_and_without_control_characters() {
    let t = tree();
    let mut tree = folder_tree(&t, Opened::All, None, &[]);
    search(&mut tree, &format!("{}\u{0}\n", "x".repeat(10_000)));
    assert!(tree.query().chars().count() <= 120);
    assert!(!tree.query().chars().any(char::is_control));
    assert!(tree.shown_folders().is_empty());
}

/// A mailbox of ten thousand folders: a search looks through at most a few thousand a frame,
/// and the tree opens with only the folders on the way to the one chosen open.
#[test]
fn thousands_of_folders_are_searched_a_few_thousand_a_frame() {
    let mut mb = Mailbox::with_local_account("", "");
    let account = mb.accounts[0].id;
    let mut last = 0;
    let mut first_parent = 0;
    for p in 0..100 {
        let parent = mb.add_folder(account, None, &format!("Year {p:03}")).unwrap();
        if p == 0 {
            first_parent = parent;
        }
        for i in 0..100 {
            last = mb.add_folder(account, Some(parent), &format!("Case{p:03}x{i:03}")).unwrap();
        }
    }
    let accounts = mb.accounts.iter().collect();
    let (rows, _) = crate::ribbon::account_folder_rows(&mb, accounts);
    assert!(rows.len() > 10_000);
    let mut tree = FolderTree::new(rows, Opened::Down(Some(last)), Some(last), Default::default());
    let seen = tree.shown_folders();
    assert!(seen.contains(&last) && seen.contains(&first_parent));
    assert!(seen.len() < 300, "only the way to the folder chosen is open: {}", seen.len());
    tree.search("CASE099X099");
    let mut frames = 0;
    while tree.scan() {
        frames += 1;
        assert!(frames < 10, "the search ends");
    }
    // (Over ten thousand folders, a frame's share at a time: three frames, the last one ending it.)
    assert!(frames >= 2, "{frames}");
    assert_eq!(tree.marked(), Some(last));
    assert_eq!(tree.shown_folders().len(), 2, "the match and the folder above it");
}

/// A search that marks a folder inside a closed folder, then cleared: the folders above the one
/// it marked are opened, so that it stays shown and marked; the other folders stay closed.
#[test]
fn clearing_a_search_opens_the_way_to_the_folder_it_marked() {
    let t = tree();
    let mut tree = folder_tree(&t, Opened::Down(None), None, &[]);
    assert!(!tree.shown_folders().contains(&t.harbour), "Projects opens closed");
    search(&mut tree, "harbour");
    assert_eq!(tree.marked(), Some(t.harbour));
    search(&mut tree, "");
    let seen = tree.shown_folders();
    assert!(seen.contains(&t.projects) && seen.contains(&t.harbour), "the way to the folder marked is open: {seen:?}");
    assert!(!seen.contains(&t.agard), "a folder not on that way stays closed");
    assert_eq!(tree.marked(), Some(t.harbour), "the folder marked stays marked");
}

/// The keyboard goes to a folder that can't be chosen (Move Items' folder in view), so that Right
/// opens it and Left closes it, but that folder is never the one chosen.
#[test]
fn the_keyboard_opens_a_folder_that_can_t_be_chosen() {
    let t = tree();
    let mut tree = folder_tree(&t, Opened::Down(None), None, &[t.clients]);
    // (Down through the account's own folders to Clients.)
    let mut steps = 0;
    while tree.cursor() != Some(t.clients) {
        tree.press(egui::Key::ArrowDown);
        steps += 1;
        assert!(steps < 20, "Down reaches Clients, though it can't be chosen");
    }
    assert_eq!(tree.marked(), None, "it isn't the folder chosen");
    tree.press(egui::Key::ArrowRight);
    assert!(tree.shown_folders().contains(&t.agard), "Right opens it");
    tree.press(egui::Key::ArrowDown);
    // (Its first subfolder as listed: Other, which sorts before Ågård Bygg.)
    assert_eq!((tree.cursor(), tree.marked()), (Some(t.other), Some(t.other)), "the folder under it can be chosen");
    tree.press(egui::Key::ArrowLeft);
    assert_eq!((tree.cursor(), tree.marked()), (Some(t.clients), None), "Left goes up to the folder above, not chosen");
    tree.press(egui::Key::ArrowLeft);
    assert!(!tree.shown_folders().contains(&t.agard), "Left closes it");
    assert!(!tree.mark(t.clients), "a click doesn't mark it");
}

/// Ten thousand folders: a hundred years of a hundred cases. The first year and the last case.
fn bulk() -> (Mailbox, Id, Id) {
    let mut mb = Mailbox::with_local_account("", "");
    let account = mb.accounts[0].id;
    let (mut first_parent, mut last) = (0, 0);
    for p in 0..100 {
        let parent = mb.add_folder(account, None, &format!("Year {p:03}")).unwrap();
        if p == 0 {
            first_parent = parent;
        }
        for i in 0..100 {
            last = mb.add_folder(account, Some(parent), &format!("Case{p:03}x{i:03}")).unwrap();
        }
    }
    (mb, first_parent, last)
}

fn bulk_tree(mb: &Mailbox, opened: Opened, marked: Option<Id>, fixed: &[Id]) -> FolderTree {
    let (rows, _) = crate::ribbon::account_folder_rows(mb, mb.accounts.iter().collect());
    FolderTree::new(rows, opened, marked, fixed.iter().copied().collect())
}

/// While a search is still looking through the folders (a few thousand a frame), nothing is
/// chosen, not even the folder marked before it, which it may hide: OK and Enter wait for it.
#[test]
fn nothing_is_chosen_while_a_search_is_looking() {
    let (mb, first_parent, last) = bulk();
    let mut tree = bulk_tree(&mb, Opened::Down(None), Some(first_parent), &[]);
    assert_eq!(tree.marked(), Some(first_parent));
    tree.search("CASE099X099");
    assert!(tree.scan(), "more to look through after a frame");
    assert!(!tree.searched());
    assert_eq!(tree.marked(), None, "a folder the search will hide isn't chosen meanwhile");
    while tree.scan() {}
    assert_eq!(tree.marked(), Some(last), "the search done, its match is chosen");
}

/// The tree drawn in a dialog, which spaces its lines 8 apart: whether the folder named `name`
/// is drawn in the list's view (the list is 320 high, under the search box), after a few frames.
fn drawn_in_view(tree: FolderTree, name: &str) -> bool {
    use egui_kittest::kittest::Queryable as _;
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(600.0, 700.0)).build_ui_state(
            |ui, tree: &mut FolderTree| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                tree.ui(ui, &crate::theme::Tokens::light(), 320.0, false);
            },
            tree,
        );
    harness.run_steps(3);
    let found =
        harness.query_all(egui_kittest::kittest::By::new().role(egui::accesskit::Role::ListBoxOption).label_contains(name)).next().map(|n| n.rect());
    found.is_some_and(|r| r.min.y >= 0.0 && r.max.y <= 400.0)
}

/// A folder marked far down a long list is scrolled to and drawn: the list places its rows as
/// far apart as scrolling to one counts them, whatever spacing the dialog has.
#[test]
fn a_folder_marked_far_down_is_drawn_in_view() {
    let (mb, _, last) = bulk();
    let tree = bulk_tree(&mb, Opened::All, Some(last), &[]);
    assert!(drawn_in_view(tree, "Case099x099"), "the folder marked, the last of ten thousand, is in view");
    let middle = mb.folders.iter().find(|f| f.name == "Case050x050").unwrap().id;
    let tree = bulk_tree(&mb, Opened::All, Some(middle), &[]);
    assert!(drawn_in_view(tree, "Case050x050"), "a folder in the middle is in view");
}

/// The tree opens scrolled to the folder it opens the way to (Move Items' folder in view), also
/// when nothing is marked and that folder can't be chosen; it stays unchosen.
#[test]
fn it_opens_scrolled_to_the_folder_it_opens_the_way_to() {
    let (mb, _, last) = bulk();
    let tree = bulk_tree(&mb, Opened::All, None, &[last]);
    assert!(!drawn_in_view(tree, "Case099x099"), "with nothing to scroll to, the end of the list isn't in view");
    let tree = bulk_tree(&mb, Opened::Down(Some(last)), None, &[last]);
    assert_eq!(tree.marked(), None);
    assert!(drawn_in_view(tree, "Case099x099"), "the folder in view is scrolled to");
}

/// What a frame of the tree drawn in a dialog gave back: the folder chosen, if one was.
struct Drawn {
    tree: FolderTree,
    chosen: Option<Id>,
}

/// Double-clicks the row named `name` where it was drawn last frame, first starting a search
/// for `search` if given, and draws one more frame.
fn double_click(harness: &mut egui_kittest::Harness<'_, Drawn>, name: &str, search: Option<&str>) {
    use egui_kittest::kittest::Queryable as _;
    let by = egui_kittest::kittest::By::new().role(egui::accesskit::Role::ListBoxOption).label_contains(name);
    let at = harness.query_all(by).next().map(|n| n.rect().center()).unwrap();
    if let Some(text) = search {
        harness.state_mut().tree.search(text);
    }
    // (All in one frame: the harness would draw a frame for each event queued with `event`, and
    // every frame looks through more of the folders.)
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(at));
    for pressed in [true, false, true, false] {
        events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    harness.state_mut().chosen = None;
    harness.step();
}

/// A double click while a search is still looking through the folders chooses nothing, as OK
/// and Enter don't: the search may yet hide the folder. Once it has looked everywhere, a double
/// click chooses the folder.
#[test]
fn a_double_click_chooses_nothing_while_a_search_is_looking() {
    // (Twenty thousand folders: five frames of a search, so it is still looking at the click.)
    let mut mb = Mailbox::with_local_account("", "");
    let account = mb.accounts[0].id;
    for p in 0..200 {
        let parent = mb.add_folder(account, None, &format!("Year {p:03}")).unwrap();
        for i in 0..100 {
            mb.add_folder(account, Some(parent), &format!("Case{p:03}x{i:03}")).unwrap();
        }
    }
    let fifth = mb.folders.iter().find(|f| f.name == "Case000x005").unwrap().id;
    let mut tree = bulk_tree(&mb, Opened::All, None, &[]);
    tree.search("Case000x00");
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(600.0, 700.0)).build_ui_state(
            |ui, drawn: &mut Drawn| {
                if let Some(chosen) = drawn.tree.ui(ui, &crate::theme::Tokens::light(), 320.0, false) {
                    drawn.chosen = Some(chosen);
                }
            },
            Drawn { tree, chosen: None },
        );
    harness.run_steps(10);
    assert!(harness.state().tree.searched());
    // (The same search again, started in the frame of the click: its first frame finds Year 000's
    // cases again, so the match is on the line it was on.)
    double_click(&mut harness, "Case000x005", Some("Case000x00"));
    assert!(!harness.state().tree.searched(), "the search is still looking at the click");
    assert_eq!(harness.state().chosen, None, "a double click during the search chooses nothing");
    harness.run_steps(10);
    assert!(harness.state().tree.searched());
    double_click(&mut harness, "Case000x005", None);
    assert_eq!(harness.state().chosen, Some(fifth), "the search done, a double click chooses the folder");
}

/// Clicks the arrow of the folder named `name` (a folder at the top, not under another) and
/// presses Enter, both in one frame, in a tree drawn with `marked` marked: what Enter chose.
fn close_and_enter(t: &Tree, name: &str, marked: Id) -> Option<Id> {
    use egui_kittest::kittest::Queryable as _;
    struct Frame {
        drawn: Drawn,
        enter: bool,
    }
    let tree = folder_tree(t, Opened::All, Some(marked), &[]);
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(600.0, 900.0)).build_ui_state(
            |ui, f: &mut Frame| {
                let enter = std::mem::take(&mut f.enter);
                if let Some(chosen) = f.drawn.tree.ui(ui, &crate::theme::Tokens::light(), 800.0, enter) {
                    f.drawn.chosen = Some(chosen);
                }
            },
            Frame { drawn: Drawn { tree, chosen: None }, enter: false },
        );
    harness.run_steps(3);
    let by = egui_kittest::kittest::By::new().role(egui::accesskit::Role::ListBoxOption).label(name);
    let row = harness.query_all(by).next().map(|n| n.rect()).unwrap();
    // (The arrow of a folder at the top: 6 in from the row's left, an indent wide.)
    let at = egui::pos2(row.min.x + 14.0, row.center().y);
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(at));
    for pressed in [true, false] {
        events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    harness.state_mut().enter = true;
    harness.step();
    let state = harness.state_mut();
    assert!(!state.drawn.tree.shown_folders().contains(&t.harbour), "the click closed {name}");
    state.drawn.chosen
}

/// Closing a folder and pressing Enter in the same frame doesn't choose a folder the click hid,
/// and still chooses the folder marked when it stays shown.
#[test]
fn enter_with_a_click_that_closes_a_folder_never_chooses_a_hidden_one() {
    let t = tree();
    assert_eq!(close_and_enter(&t, "Projects", t.harbour), None, "Harbour, hidden under Projects, isn't chosen");
    assert_eq!(close_and_enter(&t, "Projects", t.projects), Some(t.projects), "Projects, still shown, is chosen");
    assert_eq!(close_and_enter(&t, "Projects", t.invoices), Some(t.invoices), "a folder elsewhere, still shown, is chosen");
}

/// Two accounts' folders, each tree under its account's name: the local one's, and Work's with
/// four and a half thousand cases in a hundred years, each case with its letters: more folders
/// than a search looks through in two frames.
fn two_accounts() -> (Mailbox, Id) {
    use mailcraft_model::Account;
    let mut mb = Mailbox::with_local_account("", "");
    let local = mb.accounts[0].id;
    let kept = mb.add_folder(local, None, "Kept cases").unwrap();
    mb.add_folder(local, Some(kept), "Case 7").unwrap();
    let work = mb.add_account(Account { name: "Work".into(), email: "me@work.example".into(), ..Default::default() });
    let mut last = 0;
    for p in 0..100 {
        let year = mb.add_folder(work, None, &format!("Year {p:02}")).unwrap();
        for i in 0..45 {
            let case = mb.add_folder(work, Some(year), &format!("Case {p:02}-{i:02}")).unwrap();
            last = mb.add_folder(work, Some(case), "Letters").unwrap();
        }
    }
    (mb, last)
}

/// A search adds to the lines shown as it looks through the next folders: after every frame they
/// are the lines made afresh from what it has found, the accounts' names in their places (#2376
/// review).
#[test]
fn the_lines_a_search_adds_frame_by_frame_are_the_lines_made_afresh() {
    let (mb, last) = two_accounts();
    let (rows, several) = crate::ribbon::account_folder_rows(&mb, mb.accounts.iter().collect());
    assert!(several && rows.len() > 2 * crate::folder_tree::SCAN_PER_FRAME);
    for text in ["case", "letters", "7", "year 29", "case 03-1", "case 99-44", "nothing like it", "e"] {
        let mut tree = FolderTree::new(rows.clone(), Opened::Down(Some(last)), Some(last), Default::default());
        tree.search(text);
        let mut frames = 0;
        loop {
            let more = tree.scan();
            let (added, afresh) = tree.lines_afresh();
            assert_eq!(added, afresh, "{text:?}, frame {frames}");
            frames += 1;
            if !more {
                break;
            }
        }
        assert!(frames >= 3, "{text:?}: {frames}");
    }
}

/// While a search looks through the folders, making the lines shown goes through no row it
/// hasn't just looked at: a frame's work goes with the folders it looks at, not with all of them.
#[test]
fn a_search_never_goes_through_every_folder_at_each_frame() {
    let (mb, _, last) = bulk();
    let mut tree = bulk_tree(&mb, Opened::Down(Some(last)), Some(last), &[]);
    let rows = tree.listed().len();
    tree.shown_folders();
    let before = tree.walked();
    tree.search("case");
    let mut frames = 0;
    while tree.scan() {
        tree.shown_folders();
        frames += 1;
    }
    let shown = tree.shown_folders();
    assert!(frames >= 2, "{frames}");
    assert_eq!(shown.len(), 10_100, "every case and every year above one");
    assert_eq!(tree.walked() - before, 0, "the lines were added to, never made again");
    // Opening a folder while searching makes them again, from the folders looked at only.
    tree.search("year 001");
    tree.scan();
    tree.set_open(last, false);
    tree.shown_folders();
    assert!(tree.walked() - before <= rows);
}

/// Two accounts of the same name are told apart above their trees: a heading has the account's
/// address after its name when the two differ, and an account named by its address shows it once
/// (#2376 review).
#[test]
fn accounts_of_the_same_name_have_their_addresses_in_their_headings() {
    use egui_kittest::kittest::Queryable as _;
    use mailcraft_model::Account;
    let mut mb = Mailbox::with_local_account("", "");
    for (name, email) in [("Work", "anna@one.example"), ("Work", "anna@two.example"), ("", "anna@three.example")] {
        let account = mb.add_account(Account { name: name.into(), email: email.into(), ..Default::default() });
        mb.add_folder(account, None, "Kept").unwrap();
    }
    let (rows, several) = crate::ribbon::account_folder_rows(&mb, mb.accounts.iter().collect());
    assert!(several);
    let headings: Vec<String> = rows.iter().filter_map(|r| r.heading.clone()).collect();
    assert_eq!(headings[1..], ["Work (anna@one.example)", "Work (anna@two.example)", "anna@three.example"], "{headings:?}");
    let tree = FolderTree::new(rows, Opened::All, None, Default::default());
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(600.0, 1100.0)).build_ui_state(
            |ui, tree: &mut FolderTree| {
                tree.ui(ui, &crate::theme::Tokens::light(), 1000.0, false);
            },
            tree,
        );
    harness.run_steps(3);
    for heading in ["Work (anna@one.example)", "Work (anna@two.example)", "anna@three.example"] {
        assert!(harness.query_by_label(heading).is_some(), "the heading {heading} is drawn");
    }
}

/// A folder picked by a click or a key while a search is still looking through thousands of
/// folders stays picked when the search ends: the search marks its first match only when nothing
/// was picked meanwhile (#2376 review).
#[test]
fn a_folder_picked_while_a_search_looks_stays_picked_when_it_ends() {
    let (mb, _, _) = bulk();
    let picked = mb.folders.iter().find(|f| f.name == "Case001x005").unwrap().id;
    let mut tree = bulk_tree(&mb, Opened::Down(None), None, &[]);
    tree.search("case0");
    assert!(tree.scan(), "more to look through after a frame");
    assert!(tree.mark(picked), "a folder the first frame found can be clicked");
    while tree.scan() {}
    assert_eq!(tree.marked(), Some(picked), "the click is kept, not replaced by the first match");

    let mut tree = bulk_tree(&mb, Opened::Down(None), None, &[]);
    tree.search("case0");
    assert!(tree.scan());
    tree.press(egui::Key::ArrowDown);
    tree.press(egui::Key::ArrowDown);
    let keyed = tree.cursor();
    assert!(keyed.is_some());
    while tree.scan() {}
    assert_eq!(tree.marked(), keyed, "the folder the keys went to is kept");

    let mut tree = bulk_tree(&mb, Opened::Down(None), None, &[]);
    search(&mut tree, "case0");
    let first = mb.folders.iter().find(|f| f.name == "Case000x000").unwrap().id;
    assert_eq!(tree.marked(), Some(first), "with nothing picked, the search marks its first match");
}

/// With nothing marked, Down and Up go on from the folder the tree opened at (Move Items'
/// folder in view, where the list is scrolled to), not from the top or the end (#2376 review).
#[test]
fn down_and_up_with_nothing_marked_start_from_the_folder_in_view() {
    let t = tree();
    let mut tree = folder_tree(&t, Opened::Down(Some(t.agard)), None, &[]);
    let shown = tree.shown_folders();
    let at = shown.iter().position(|id| *id == t.agard).unwrap();
    tree.press(egui::Key::ArrowDown);
    assert_eq!(tree.cursor(), shown.get(at + 1).copied(), "Down goes to the folder after the one in view");
    let mut tree = folder_tree(&t, Opened::Down(Some(t.agard)), None, &[]);
    tree.press(egui::Key::ArrowUp);
    assert_eq!(tree.cursor(), shown.get(at - 1).copied(), "Up goes to the folder above the one in view");
    assert!(at > 1 && at + 1 < shown.len(), "the folder in view is neither at the top nor at the end");
    let mut tree = folder_tree(&t, Opened::Down(None), None, &[]);
    tree.press(egui::Key::ArrowDown);
    assert_eq!(tree.cursor(), tree.shown_folders().first().copied(), "with no folder in view, Down starts at the top");
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2727: the Folders view, as in Outlook. A place of its own after Tasks in the switch between
//! the modules; Mail's folder pane with an icon before each folder, and under each account, and
//! under what is kept on this computer, the calendars, contacts and tasks, each opening in its
//! module.

use egui::PointerButton;
use mailcraft_engine::Module;
use mailcraft_model::{Calendar, Rights};
use serde_json::json;

use crate::nav::ON_THIS_COMPUTER;
use crate::people_view::testing::{self, Window};

/// The sample, with a second calendar kept on this computer, hidden, and Mail in front.
fn window() -> (Window, u64) {
    let mut mailbox = mailcraft_engine::sample::mailbox(testing::now(), 0);
    let id = mailbox.alloc_id();
    mailbox.calendars.push(Calendar { id, name: "Birthdays".into(), visible: false, rights: Rights::Edit, ..Calendar::default() });
    let mut w = testing::window_on(mailbox, "view.mail");
    let _ = w.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    w.run_steps(3);
    (w, id)
}

fn folders(w: &mut Window) {
    w.state_mut().execute("view.folders", json!({})).unwrap();
    w.run_steps(3);
}

/// The command: Mail, with the pane as the Folders view; another module, or Mail, leaves it.
#[test]
fn the_folders_view_is_mail_and_another_module_leaves_it() {
    let (mut w, _) = window();
    w.state_mut().execute("view.calendar", json!({})).unwrap();
    folders(&mut w);
    let view = &w.state().session.view;
    assert_eq!((view.module, view.folder_list), (Module::Mail, true));
    for (id, module) in
        [("view.calendar", Module::Calendar), ("view.people", Module::People), ("view.tasks", Module::Tasks), ("view.mail", Module::Mail)]
    {
        folders(&mut w);
        w.state_mut().execute(id, json!({})).unwrap();
        let view = &w.state().session.view;
        assert_eq!((view.module, view.folder_list), (module, false), "{id}");
    }
    // Any other way out of Mail too: View › Day, Go to Date.
    for (id, params) in [("view.day", json!({})), ("view.goToDate", json!({"date": "2026-12-01"}))] {
        folders(&mut w);
        w.state_mut().execute(id, params).unwrap();
        let view = &w.state().session.view;
        assert_eq!((view.module, view.folder_list), (Module::Calendar, false), "{id}");
    }
}

/// The button after Tasks in the bar down the window's edge: Folders, lit in place of Mail.
#[test]
fn the_bar_has_a_folders_button_after_tasks() {
    let (mut w, _) = window();
    let mail = w.state().hit.rect("module", 0).expect("Mail in the bar");
    let tasks = w.state().hit.rect("module", 3).expect("Tasks in the bar");
    let button = w.state().hit.rect("module", 4).expect("Folders in the bar");
    assert!(button.min.y >= tasks.max.y - 0.5, "under Tasks, {button:?}");
    testing::click(&mut w, button.center(), PointerButton::Primary, 1);
    assert!(w.state().session.view.folder_list, "the Folders view");
    assert_eq!(w.state().session.view.module, Module::Mail);
    testing::click(&mut w, mail.center(), PointerButton::Primary, 1);
    assert!(!w.state().session.view.folder_list, "Mail as it was");
}

/// Only the Folders view lists the calendars, contacts and tasks; plain Mail's pane is as it was.
#[test]
fn the_pane_lists_calendars_contacts_and_tasks_only_in_the_folders_view() {
    let (mut w, birthdays) = window();
    let listed = |w: &Window| {
        let hit = &w.state().hit;
        (hit.rect("folderCalendar", birthdays).is_some(), hit.rect("folderContacts", 0).is_some(), hit.rect("folderTasks", 0).is_some())
    };
    assert_eq!(listed(&w), (false, false, false), "plain Mail");
    assert!(w.state().hit.rect("folderHeading", ON_THIS_COMPUTER).is_none());
    folders(&mut w);
    assert_eq!(listed(&w), (true, true, true), "the Folders view");
    // Under a heading of their own, after the accounts' folders.
    let heading = w.state().hit.rect("folderHeading", ON_THIS_COMPUTER).expect("On this computer");
    let inbox = w.state().session.view.folder;
    let folder = w.state().hit.rect("folder", inbox).expect("the folder in view");
    assert!(heading.min.y > folder.max.y, "{heading:?} under {folder:?}");
    // Folded away like any other heading.
    w.state_mut().execute("ui.toggleFolder", json!({"id": ON_THIS_COMPUTER})).unwrap();
    w.run_steps(3);
    assert_eq!(listed(&w), (false, false, false), "folded");
    w.state_mut().execute("view.mail", json!({})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("folderHeading", ON_THIS_COMPUTER).is_none(), "plain Mail again");
}

/// A calendar's row opens the calendar with it shown; the contacts' row opens People on the
/// contacts kept here; the tasks' row opens Tasks on the tasks kept here.
#[test]
fn a_row_opens_its_module_on_it() {
    let (mut w, birthdays) = window();
    folders(&mut w);
    let r = w.state().hit.rect("folderCalendar", birthdays).unwrap();
    testing::click(&mut w, r.center(), PointerButton::Primary, 1);
    let s = &w.state().session;
    assert_eq!(s.view.module, Module::Calendar);
    assert!(s.mailbox.calendars.iter().any(|c| c.id == birthdays && c.visible), "shown");
    folders(&mut w);
    let r = w.state().hit.rect("folderContacts", 0).unwrap();
    testing::click(&mut w, r.center(), PointerButton::Primary, 1);
    let s = &w.state().session;
    assert_eq!((s.view.module, s.view.people_account), (Module::People, mailcraft_model::AccountChoice::Here));
    folders(&mut w);
    let r = w.state().hit.rect("folderTasks", 0).unwrap();
    testing::click(&mut w, r.center(), PointerButton::Primary, 1);
    let s = &w.state().session;
    assert_eq!((s.view.module, s.view.task_account), (Module::Tasks, mailcraft_model::AccountChoice::Here));
}

/// A calendar's row picks it, as a click on its name in Calendar does: it is the one worked in,
/// and in front of the calendars it lies over.
#[test]
fn a_calendar_row_picks_the_calendar() {
    let (mut w, birthdays) = window();
    let other = w.state().session.mailbox.calendars.iter().find(|c| c.id != birthdays).map(|c| c.id).expect("the sample's calendar");
    for (id, params) in [
        ("calendar.showCalendar", json!({"id": other, "value": true})),
        ("calendar.showCalendar", json!({"id": birthdays, "value": true})),
        ("view.overlay", json!({})),
        ("view.frontCalendar", json!({"calendar": other})),
    ] {
        w.state_mut().execute(id, params).unwrap();
    }
    assert_eq!(w.state().session.view.overlay_front, other);
    folders(&mut w);
    let r = w.state().hit.rect("folderCalendar", birthdays).unwrap();
    testing::click(&mut w, r.center(), PointerButton::Primary, 1);
    let view = &w.state().session.view;
    assert_eq!((view.module, view.in_calendar, view.overlay_front), (Module::Calendar, birthdays, birthdays));
}

/// The Folders view is the pane, so it shows even where the owner hid Mail's folder pane; their
/// choice stays for Mail.
#[test]
fn the_folders_view_shows_the_pane_the_owner_hid() {
    let (mut w, birthdays) = window();
    w.state_mut().execute("view.folderPane", json!({"value": false})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("folderPaneShow", 0).is_some(), "the strip");
    folders(&mut w);
    assert!(w.state().hit.rect("folderCalendar", birthdays).is_some(), "the pane");
    assert!(!w.state().session.view.folder_pane, "still hidden for Mail");
    w.state_mut().execute("view.mail", json!({})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("folderPaneShow", 0).is_some(), "the strip again");
}

/// In the Folders view, hiding the folder pane, by the button at its top or the ribbon's Folder
/// Pane, leaves the view for Mail with the pane hidden, as everywhere else.
#[test]
fn hiding_the_pane_leaves_the_folders_view() {
    let (mut w, _) = window();
    folders(&mut w);
    let hide = w.state().hit.rect("folderPaneHide", 0).expect("the hide button");
    testing::click(&mut w, hide.center(), PointerButton::Primary, 1);
    let view = &w.state().session.view;
    assert!(!view.folder_list && !view.folder_pane, "out of the Folders view, pane hidden");
    assert!(w.state().hit.rect("folderPaneShow", 0).is_some(), "the strip");

    // The ribbon's Folder Pane, which shows checked in the Folders view, does the same.
    folders(&mut w);
    w.state_mut().execute("view.folderPane", json!({})).unwrap();
    let view = &w.state().session.view;
    assert!(!view.folder_list && !view.folder_pane, "a toggle hides it too");
}

/// Its contacts folders are listed as People lists them: the account's own first, without the
/// account's name, which is just above them, then those others shared; a folder with no name is
/// called Contacts, never Calendar.
#[test]
fn contacts_folders_are_named_and_ordered_as_in_people() {
    use mailcraft_model::contact_sync::{ContactFolder, FolderOwner};
    let (mut w, _) = window();
    let s = &mut w.state_mut().session;
    let account = s.mailbox.accounts[0].id;
    s.mailbox.accounts[0].kind = mailcraft_model::AccountKind::Jmap;
    let mut add = |name: &str, remote: &str, owner: FolderOwner| {
        let id = s.mailbox.alloc_id();
        s.mailbox.contact_folders.push(ContactFolder { id, account, name: name.into(), remote: remote.into(), owner, ..Default::default() });
        id
    };
    let shared = add("Contacts", "", FolderOwner::Person("ada@example.org".into()));
    let blank = add("  ", "b", FolderOwner::Own);
    let main = add("Contacts", "", FolderOwner::Own);
    folders(&mut w);
    let hit = &w.state().hit;
    let y = |id| hit.rect("folderContacts", id).expect("listed").min.y;
    assert!(y(main) < y(blank) && y(blank) < y(shared), "own first, the main one first, then shared");
    let mb = &w.state().session.mailbox;
    let name = |id| crate::people_view::folder_name_in_account(mb, id);
    assert_eq!((name(main), name(blank)), ("Contacts".to_string(), "Contacts".to_string()));
    assert!(name(shared).contains("ada@example.org"), "{}", name(shared));
}

/// It lists only the calendars Calendar lists in its own pane, so a click never picks one that
/// Calendar can't show.
#[test]
fn only_the_calendars_calendar_lists() {
    let (mut w, birthdays) = window();
    let s = &mut w.state_mut().session;
    let mut last = 0;
    for n in 0..250 {
        last = s.mailbox.alloc_id();
        s.mailbox.calendars.push(Calendar { id: last, name: format!("Extra {n}"), rights: Rights::Edit, ..Calendar::default() });
    }
    folders(&mut w);
    let hit = &w.state().hit;
    assert!(hit.rect("folderCalendar", birthdays).is_some(), "one Calendar lists");
    assert!(hit.rect("folderCalendar", last).is_none(), "one past what Calendar lists");
}

/// Its keyboard shortcut is Outlook's: Ctrl+6 (Cmd+6 on a Mac).
#[test]
fn ctrl_6_opens_it() {
    let (mut w, _) = window();
    let ctrl = egui::Modifiers::COMMAND;
    for pressed in [true, false] {
        w.input_mut().events.push(egui::Event::Key { key: egui::Key::Num6, physical_key: None, pressed, repeat: false, modifiers: ctrl });
    }
    w.run_steps(3);
    assert!(w.state().session.view.folder_list, "the Folders view");
}

/// The pictures for the pull request, in both themes, when `MAILCRAFT_SHOTS_DIR` names a folder.
#[test]
fn shots() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let dir = std::path::Path::new(&dir);
    let (mut w, _) = window();
    folders(&mut w);
    for theme in ["light", "dark"] {
        w.state_mut().execute("ui.theme", json!({"value": theme})).unwrap();
        w.run_steps(4);
        w.render().unwrap().save(dir.join(format!("folders-view-{theme}.png"))).unwrap();
    }
}

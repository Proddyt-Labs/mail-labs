// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Names as they are kept (#454): a folder's, a calendar's, a rule's or a signature's goes through
//! the names crate's step, a category's keeps its server's spelling, and a mailbox opened again
//! is cleaned the same way without anything going up to its server as a change.

use crate::remote::{CalendarsDownload, RemoteCalendar, category_name};
use crate::*;

#[test]
fn a_name_is_one_line_of_words_and_shows_all_it_has() {
    // Words a line break or a tab parted stay parted, by one space.
    assert_eq!(clean_name("Project\nApollo").as_deref(), Some("Project Apollo"));
    assert_eq!(clean_name("  Project \t\r\n  Apollo  ").as_deref(), Some("Project Apollo"));
    // What shows nothing goes; a control character that isn't white space goes without a space.
    assert_eq!(clean_name("Pro\u{200b}jects\u{202e}").as_deref(), Some("Projects"));
    assert_eq!(clean_name("Pro\u{7}jects").as_deref(), Some("Projects"));
    // A joiner inside a word, and an emoji's selector, are part of what shows.
    assert_eq!(clean_name("👩\u{200d}💻 Code ❤\u{fe0f}").as_deref(), Some("👩\u{200d}💻 Code ❤\u{fe0f}"));
    // Nothing that shows is no name.
    for nothing in ["", " \t\n ", "\u{200b}\u{feff}", "\u{3164}"] {
        assert_eq!(clean_name(nothing), None, "{nothing:?}");
    }
    // Invisible characters don't take up the length.
    let hidden = format!("{}Apollo", "\u{200b}".repeat(MAX_NAME * 2));
    assert_eq!(clean_name(&hidden).as_deref(), Some("Apollo"));
    assert_eq!(clean_name(&"x".repeat(500)).map(|s| s.chars().count()), Some(MAX_NAME));
}

#[test]
fn a_category_keeps_its_servers_spelling() {
    // A server finds a category by its name: two spaces and what shows nothing stay.
    for kept in ["Team  A", "Team\u{200f} A", "Proj\u{200b}ect"] {
        assert_eq!(category_name(kept).as_deref(), Some(kept));
    }
    // One line, as the server's list is kept (#661), and trimmed.
    assert_eq!(category_name("  A\tB\n").as_deref(), Some("A B"));
    assert_eq!(category_name(" \t "), None);
    assert_eq!(category_name(&"x".repeat(500)).map(|s| s.chars().count()), Some(MAX_NAME));
}

#[test]
fn a_category_with_two_spaces_on_the_list_is_the_one_a_message_gets() {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "ada@example.org");
    let account = mb.accounts[0].id;
    mb.set_category(account, "Team  A", Rgb(1, 2, 3)).unwrap();
    mb.set_category(account, "Team  A", Rgb(4, 5, 6)).unwrap();
    let named: Vec<&str> = mb.categories_of(account).iter().map(|c| c.name.as_str()).filter(|n| n.starts_with("Team")).collect();
    assert_eq!(named, ["Team  A"]);
    assert_eq!(mb.category_of(account, "Team  A").map(|c| c.color), Some(Rgb(4, 5, 6)));
    mb.repair();
    assert!(mb.category_of(account, "Team  A").is_some(), "opening the mailbox again keeps the server's spelling");
}

#[test]
fn a_folder_of_a_server_named_with_nothing_that_shows_is_still_one() {
    assert_eq!(listed_folder_name("\u{200b}").as_deref(), Some("Folder"));
    assert_eq!(listed_folder_name("\u{3164}\u{3164}").as_deref(), Some("Folder"));
    assert_eq!(listed_folder_name("  Team \n Projects ").as_deref(), Some("Team Projects"));
    // No name at all is none, as a name typed here would be.
    for nothing in ["", " ", " \u{7}\n "] {
        assert_eq!(listed_folder_name(nothing), None, "{nothing:?}");
    }
}

#[test]
fn opening_a_mailbox_cleans_a_folders_name_and_the_servers_with_it() {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "ada@example.org");
    let account = mb.accounts[0].id;
    let server = |name: &str| Some(ServerFolder { id: format!("F-{name}"), name: name.into(), ..Default::default() });
    // As an earlier version kept them: the server's name, and the folder's, alike.
    mb.folders.push(Folder { id: 900, account, name: "Team  Projects".into(), server: server("Team  Projects"), ..Default::default() });
    mb.folders.push(Folder { id: 901, account, name: "\u{200b}".into(), server: server("\u{200b}"), ..Default::default() });
    // Renamed here, and the server not told yet: the rename still goes.
    mb.folders.push(Folder { id: 902, account, name: "New  name".into(), server: server("Old name"), ..Default::default() });
    // On this computer only.
    mb.folders.push(Folder { id: 903, account, name: "Line\nbreak".into(), ..Default::default() });
    mb.repair();
    let names = |id: Id| mb.folder(id).map(|f| (f.name.clone(), f.server.as_ref().map(|s| s.name.clone())));
    assert_eq!(names(900), Some(("Team Projects".into(), Some("Team Projects".into()))));
    assert_eq!(names(901), Some(("Folder".into(), Some("Folder".into()))));
    assert_eq!(names(902), Some(("New name".into(), Some("Old name".into()))));
    assert_eq!(names(903), Some(("Line break".into(), None)));
    // The name the server's list gives it now is the one it has: nothing is a rename.
    for (id, listed) in [(900, "Team  Projects"), (901, "\u{200b}")] {
        assert_eq!(listed_folder_name(listed), mb.folder(id).map(|f| f.name.clone()));
    }
}

#[test]
fn a_servers_calendars_and_the_people_of_its_events_are_named_as_names_are() {
    let mut download = CalendarsDownload {
        account: 1,
        complete: true,
        calendars: vec![RemoteCalendar {
            id: "C1".into(),
            name: " Team\n\u{200b}Calendar ".into(),
            group: "My  Calendars".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    download.tidy();
    assert_eq!((download.calendars[0].name.as_str(), download.calendars[0].group.as_str()), ("Team Calendar", "My Calendars"));
    let mut event = remote::RemoteEvent {
        uid: "u1".into(),
        organizer: Some(Address::new("Bo\t Marsh\u{200b}", "bo@example.org")),
        attendees: vec![Attendee { address: Address::new("Ada \u{202e}Lovelace", "ada@example.org"), ..Default::default() }],
        ..Default::default()
    };
    event.tidy();
    assert_eq!(event.organizer.as_ref().map(|o| o.name.as_str()), Some("Bo Marsh"));
    assert_eq!(event.attendees.first().map(|a| a.address.name.as_str()), Some("Ada Lovelace"));
}

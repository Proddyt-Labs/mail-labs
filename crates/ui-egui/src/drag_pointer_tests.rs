// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pointer during a message drag (#430).

use egui::CursorIcon;

use crate::drag_pointer::{copy_key, drag_pointer, movable};

#[test]
fn a_folder_that_takes_the_drag_shows_the_arrow_and_anything_else_not_allowed() {
    assert_eq!(drag_pointer(Some(true), false), CursorIcon::Default);
    assert_eq!(drag_pointer(Some(false), false), CursorIcon::NotAllowed);
    assert_eq!(drag_pointer(None, false), CursorIcon::NotAllowed);
}

/// With the copy key held, a folder that takes the messages shows the copy pointer (#1772); one
/// that refuses them, or no folder, is still "not allowed".
#[test]
fn with_the_copy_key_a_folder_that_takes_the_drag_shows_the_copy_pointer() {
    assert_eq!(drag_pointer(Some(true), true), CursorIcon::Copy);
    assert_eq!(drag_pointer(Some(false), true), CursorIcon::NotAllowed);
    assert_eq!(drag_pointer(None, true), CursorIcon::NotAllowed);
}

#[test]
fn the_copy_key_is_ctrl_and_option_on_a_mac() {
    let mac = cfg!(target_os = "macos");
    assert_eq!(copy_key(egui::Modifiers::CTRL), !mac);
    assert_eq!(copy_key(egui::Modifiers::ALT), mac);
    assert!(!copy_key(egui::Modifiers::NONE) && !copy_key(egui::Modifiers::SHIFT));
}

#[test]
fn the_drag_pointer_is_never_the_four_arrow_move_cursor() {
    for over in [None, Some(false), Some(true)] {
        for copy in [false, true] {
            assert!(!matches!(drag_pointer(over, copy), CursorIcon::Grabbing | CursorIcon::Grab | CursorIcon::Move | CursorIcon::AllScroll));
        }
    }
}

#[test]
fn a_folder_takes_only_messages_that_are_not_in_it() {
    let mb = mailcraft_engine::sample::mailbox(1_791_993_600, 0);
    let m = mb.messages.values().next().expect("sample has mail");
    let (id, here) = (m.id, m.folder);
    let elsewhere = mb.folders.iter().find(|f| f.id != here).expect("two folders").id;
    assert!(movable(&mb, &[id], here).is_empty());
    assert_eq!(movable(&mb, &[id], elsewhere), vec![id]);
    assert!(movable(&mb, &[u64::MAX], here).is_empty());
}

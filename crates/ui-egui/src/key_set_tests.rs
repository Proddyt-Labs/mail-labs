// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whatever shows a key or acts on one goes by the key set in force (#2833): the main window, one
//! where a message is being written, an appointment's, the tooltips and the list of commands an
//! agent reads. (The menu bar: `menubar/tests.rs`; a message's window of the system's, which has
//! its keys to itself: `windows/message_actions_tests.rs`.)

use egui::{Event, Key, Modifiers};
use mailcraft_engine::keys::KeySet;
use serde_json::{Value, json};

use crate::keys::{combo, key_name, parse};
use crate::people_view::testing::{self, Window};

/// A set of the tests' own: no key in it is the command's own.
const OTHER: KeySet = KeySet::new(&[
    ("mail.forward", "Mod+Shift+F"),
    ("mail.reply", "Mod+J"),
    ("view.search", "Mod+F"),
    ("compose.send", "Mod+Shift+D / Mod+Alt+D"),
    ("compose.saveDraft", "Mod+J"),
]);
const SETS: [KeySet; 2] = [KeySet::OUTLOOK, OTHER];
const SHIFT_COMMAND: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

/// The sample mailbox with `module` in front and the keys of `set`, and no reminder over it.
fn window(module: &str, set: KeySet) -> Window {
    let mut h = testing::window(module);
    h.state_mut().session.use_key_set(set);
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    h
}

fn run(h: &mut Window, command: &str, params: Value) -> Value {
    let answer = h.state_mut().execute(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
    h.run_steps(3);
    answer
}

fn press(h: &mut Window, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
    }
    h.run_steps(3);
}

/// How many windows of their own are open.
fn windows(h: &Window) -> usize {
    crate::windows::inspect(h.state()).as_array().map_or(0, Vec::len)
}

/// The subjects of the messages being written.
fn writing(h: &Window) -> Vec<String> {
    h.state().session.all_composing().map(|c| c.subject.clone()).collect()
}

fn first_message(h: &mut Window) -> u64 {
    h.state_mut().session.rows().first().map(|r| r.id).unwrap()
}

#[test]
fn the_main_window_runs_the_keys_of_the_set() {
    for (set, forwards, doesnt) in [(KeySet::OUTLOOK, Modifiers::COMMAND, SHIFT_COMMAND), (OTHER, SHIFT_COMMAND, Modifiers::COMMAND)] {
        let mut h = window("view.mail", set);
        let id = first_message(&mut h);
        run(&mut h, "mail.select", json!({"id": id}));
        press(&mut h, Key::F, doesnt);
        assert!(writing(&h).is_empty(), "{set:?}");
        press(&mut h, Key::F, forwards);
        // (⌘F went to the search box in the other set, which has the keyboard now: a key with ⌘
        // works from there too.)
        assert!(matches!(&writing(&h)[..], [s] if s.starts_with("FW:")), "{set:?}: {:?}", writing(&h));
    }
}

#[test]
fn a_message_written_in_a_window_is_saved_and_sent_by_the_keys_of_the_set() {
    let keys = [(KeySet::OUTLOOK, Key::S, (Key::Enter, Modifiers::COMMAND)), (OTHER, Key::J, (Key::D, SHIFT_COMMAND))];
    for (n, (set, save, (send, held))) in keys.into_iter().enumerate() {
        let mut h = window("view.mail", set);
        let message = json!({"to": "ada@example.org", "subject": "Plans", "body": "Here they are."});
        let compose = run(&mut h, "mail.new", message)["compose"].as_u64().unwrap();
        run(&mut h, "ui.openWindow", json!({"compose": compose}));
        let (_, other_save, (other_send, other_held)) = keys[1 - n];
        let drafts = |h: &Window| h.state().session.composing_by_id(compose).map(|c| c.draft.is_some());
        press(&mut h, other_save, Modifiers::COMMAND);
        press(&mut h, other_send, other_held);
        assert_eq!(drafts(&h), Some(false), "{set:?}: the other set's keys do nothing");
        press(&mut h, save, Modifiers::COMMAND);
        assert_eq!(drafts(&h), Some(true), "{set:?}: saved");
        press(&mut h, send, held);
        assert_eq!(drafts(&h), None, "{set:?}: sent");
    }
}

#[test]
fn an_appointment_window_is_saved_and_closed_by_the_keys_of_the_set() {
    let keys = [(KeySet::OUTLOOK, Key::S, (Key::Enter, Modifiers::COMMAND)), (OTHER, Key::J, (Key::D, SHIFT_COMMAND))];
    for (n, (set, save, (send, held))) in keys.into_iter().enumerate() {
        let mut h = window("view.calendar", set);
        let before = h.state().session.mailbox.events.len();
        let saved = |h: &Window| h.state().session.mailbox.events.len() - before;
        let (_, other_save, (other_send, other_held)) = keys[1 - n];
        run(&mut h, "ui.openWindow", json!({"new": "appointment"}));
        testing::text(&mut h, "Lunch");
        press(&mut h, other_save, Modifiers::COMMAND);
        press(&mut h, other_send, other_held);
        assert_eq!((saved(&h), windows(&h)), (0, 1), "{set:?}: the other set's keys do nothing");
        press(&mut h, save, Modifiers::COMMAND);
        assert_eq!((saved(&h), windows(&h)), (1, 1), "{set:?}: saved, and open");
        press(&mut h, send, held);
        assert_eq!((saved(&h), windows(&h)), (1, 0), "{set:?}: closed");
        // Each alternative counts, not the first alone; Alt+S is the window's in every set.
        let second = if set == OTHER { (Key::D, Modifiers::COMMAND | Modifiers::ALT) } else { (Key::S, Modifiers::ALT) };
        for (title, (key, held)) in [("Dinner", second), ("Tea", (Key::S, Modifiers::ALT))] {
            run(&mut h, "ui.openWindow", json!({"new": "appointment"}));
            testing::text(&mut h, title);
            press(&mut h, key, held);
            assert_eq!(windows(&h), 0, "{set:?}: {title}");
        }
        assert_eq!(saved(&h), 3, "{set:?}");
    }
}

#[test]
fn tooltips_and_the_list_of_commands_say_the_keys_of_the_set() {
    for (set, key) in [(KeySet::OUTLOOK, "Mod+F"), (OTHER, "Mod+Shift+F")] {
        let h = window("view.mail", set);
        assert_eq!(crate::widgets::shortcut_text(h.state(), "mail.forward"), crate::widgets::key_text(key));
        let all = crate::control::commands(h.state());
        assert_eq!(all.as_array().unwrap().iter().find(|c| c["id"] == "mail.forward").unwrap()["shortcut"], key);
    }
}

/// A key is found by comparing what was pressed, as [`combo`] writes it, with what a set says: one
/// written another way (`Mod+Alt+Shift+K` for `Mod+Shift+Alt+K`) would never be found.
#[test]
fn every_key_of_every_set_is_written_as_a_key_press_is() {
    let s = mailcraft_engine::Session::empty();
    for set in KeySet::ALL.iter().copied().chain(SETS) {
        for c in s.registry.all() {
            for k in set.each(c) {
                let (mut held, key) = parse(k).unwrap_or_else(|| panic!("{}: \"{k}\" is no key", c.id));
                // (⌃ with ⌘ is a Mac's alone, and said as such.)
                held.mac_cmd = held.command && held.ctrl;
                assert_eq!(combo(held, key_name(key).unwrap()), k, "{}", c.id);
            }
        }
    }
    for wrong in ["", "Mod+", "+", "Mod+Foo", "Foo+R", "Mod++R", "R+Mod", "Mod+r"] {
        assert_eq!(parse(wrong), None, "{wrong:?}");
    }
}

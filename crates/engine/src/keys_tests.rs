// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sets of keyboard shortcuts (#2833): what a set changes, and that what it doesn't is Outlook's.

use crate::Session;
use crate::keys::KeySet;

const OTHER: KeySet = KeySet::new(&[("mail.forward", "Mod+Shift+F / F8"), ("mail.archive", ""), ("mail.toggleRead", "Mod+Shift+U")]);

#[test]
fn every_command_has_its_own_keys_unless_another_set_is_asked_for() {
    let s = Session::empty();
    assert_eq!(s.key_set(), KeySet::OUTLOOK);
    assert_eq!(KeySet::default(), KeySet::OUTLOOK);
    assert!(KeySet::ALL.contains(&KeySet::OUTLOOK));
    for c in s.registry.all() {
        assert_eq!(s.key_set().of(c), c.shortcut, "{}", c.id);
    }
}

#[test]
fn a_set_changes_the_keys_it_names_and_no_others() {
    let mut s = Session::empty();
    s.use_key_set(OTHER);
    let keys = s.key_set();
    let of = |id: &str| keys.of(s.registry.get(id).unwrap());
    assert_eq!((of("mail.forward"), of("mail.archive"), of("mail.toggleRead")), ("Mod+Shift+F / F8", "", "Mod+Shift+U"));
    for c in s.registry.all().iter().filter(|c| OTHER.changes().iter().all(|(id, _)| *id != c.id)) {
        assert_eq!(keys.of(c), c.shortcut, "{}", c.id);
    }
    // Each alternative is a key of the command, however it is written; no key is none, not "".
    let forward = s.registry.get("mail.forward").unwrap();
    assert_eq!(keys.each(forward).collect::<Vec<_>>(), ["Mod+Shift+F", "F8"]);
    assert!(keys.has(forward, "mod+shift+f") && keys.has(forward, "F8") && !keys.has(forward, "Mod+F"));
    let archive = s.registry.get("mail.archive").unwrap();
    assert!(keys.each(archive).next().is_none() && !keys.has(archive, "") && !keys.has(archive, "Backspace"));
    // A key finds the command that has it in the set.
    let found = |key: &str| s.registry.by_shortcut(key, keys).map(|c| c.id);
    assert_eq!((found("Mod+Shift+F"), found("Backspace"), found("Mod+R")), (Some("mail.forward"), None, Some("mail.reply")));
}

/// An agent reads the keys the owner has (`engine.commands`).
#[test]
fn the_list_of_commands_gives_the_keys_of_the_set() {
    let s = Session::empty();
    let key = |set: KeySet, id: &str| {
        let list = s.registry.describe(set);
        list.as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()["shortcut"].as_str().unwrap().to_string()
    };
    assert_eq!((key(KeySet::OUTLOOK, "mail.forward"), key(OTHER, "mail.forward")), ("Mod+F".to_string(), "Mod+Shift+F / F8".to_string()));
    assert_eq!((key(KeySet::OUTLOOK, "mail.archive"), key(OTHER, "mail.archive")), ("Backspace".to_string(), String::new()));
    assert_eq!(key(OTHER, "mail.reply"), "Mod+R");
}

/// Every set there is: each command it names is one there is, named once, and none has a key that
/// another command of its module has.
#[test]
fn every_set_names_commands_there_are_and_binds_no_key_twice() {
    let s = Session::empty();
    for set in KeySet::ALL {
        let mut named = std::collections::HashSet::new();
        for (id, _) in set.changes() {
            assert!(s.registry.get(id).is_some(), "there is no command {id}");
            assert!(named.insert(id), "{id} twice");
        }
        let mut seen: std::collections::HashMap<String, &str> = std::collections::HashMap::new();
        for c in s.registry.all() {
            for key in set.each(c) {
                // The same key may serve different modules (Delete in mail, people and tasks).
                let scope = c.id.split('.').next().unwrap();
                if let Some(other) = seen.insert(format!("{scope}:{}", key.to_lowercase()), c.id) {
                    panic!("{key} is bound to both {other} and {}", c.id);
                }
            }
        }
    }
}

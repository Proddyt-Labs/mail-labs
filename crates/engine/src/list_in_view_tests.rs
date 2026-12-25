// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The messages a search looks at ([`crate::list::messages_in_view`]) are those a walk over
//! every message finds in view ([`crate::list::in_view`]), in the order it meets them, for every
//! scope, from every folder, whether or not the session has the folders counted (#2594).

use mailcraft_model::Id;

use crate::*;

const NOW: i64 = 1_791_993_600;

/// What a walk over every message finds in view, in the order it meets them.
fn walked(s: &Session) -> Vec<Id> {
    let in_view = crate::list::in_view(s);
    s.mailbox.messages.values().filter(|m| in_view(m)).map(|m| m.id).collect()
}

fn looked_at(s: &Session) -> Vec<Id> {
    crate::list::messages_in_view(s).map(|m| m.id).collect()
}

#[test]
fn a_search_looks_at_what_a_walk_over_every_message_finds_in_view_in_its_order() {
    let mut s = Session::at(sample::mailbox(NOW, 0), NOW, 0);
    // A message in every folder, Deleted Items and Junk E-mail among them, so each scope leaves
    // out or takes in something of its own.
    let template = s.mailbox.messages.values().find(|m| !m.draft).map(|m| (**m).clone()).unwrap();
    let folders: Vec<Id> = s.mailbox.folders.iter().map(|f| f.id).collect();
    for (i, folder) in folders.iter().enumerate() {
        let mut m = template.clone();
        (m.id, m.folder, m.subject) = (0, *folder, format!("invoice {i}"));
        s.mailbox.add_message(m).unwrap();
    }
    s.view.search = "invoice".into();
    for counted in [false, true] {
        if counted {
            let _ = s.folder_counts();
        }
        for folder in &folders {
            s.view.folder = *folder;
            for scope in [Scope::Folder, Scope::Subfolders, Scope::Mailbox, Scope::Everywhere] {
                s.view.scope = scope;
                assert_eq!(s.fresh_counts().is_some(), counted);
                assert_eq!(looked_at(&s), walked(&s), "{scope:?} from folder {folder}, counted: {counted}");
            }
        }
    }
}

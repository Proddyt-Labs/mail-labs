// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's changes to a contacts server's contacts while the folder of its cards can't be used:
//! what waits goes on waiting, and nothing new is begun that couldn't go up.

use super::*;

#[test]
fn a_change_waits_while_the_folder_of_cards_is_not_one_of_its_own() {
    let mut d = desk("linked");
    d.set("title", "Analyst");
    let (documents, elsewhere) = (crate::store::dav_dir(d.s.path.as_deref().unwrap()), d.dir.join("elsewhere"));
    crate::dav_raw::settle();
    std::fs::rename(&documents, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &documents).unwrap();
    for _ in 0..3 {
        assert!(d.send(Wire::Fine).is_empty());
    }
    assert!(d.said.is_empty(), "{:?}", d.said);
    assert_eq!((d.here().title.as_str(), d.note().unsure.is_none()), ("Analyst", true), "it waits, never sent");
    // Another is refused before anything of it is here.
    let id = d.ada();
    d.s.mailbox.contact_changes.clear();
    let before = d.s.mailbox.clone();
    let refused = d.s.run("people.edit", &json!({"id": id, "notes": "X"})).unwrap_err().to_string();
    assert!(refused.contains("Put a folder back in its place") && d.s.mailbox == before, "{refused}");
}

#[test]
fn a_change_that_waited_goes_up_once_the_folder_of_cards_is_back() {
    let mut d = desk("linked-back");
    d.set("title", "Analyst");
    let (documents, elsewhere) = (crate::store::dav_dir(d.s.path.as_deref().unwrap()), d.dir.join("elsewhere"));
    crate::dav_raw::settle();
    std::fs::rename(&documents, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &documents).unwrap();
    assert!(d.send(Wire::Fine).is_empty());
    std::fs::remove_file(&documents).unwrap();
    std::fs::rename(&elsewhere, &documents).unwrap();
    d.settle();
    assert!(d.server.one().contains("TITLE:Analyst") && d.server.one().contains(ODD));
}

/// Only the folder of the contact's own account keeps its change waiting: another's says nothing of its card.
#[test]
fn a_change_that_can_t_go_is_told_whatever_is_in_another_accounts_place() {
    let mut d = desk("linked-other");
    d.set("title", "Analyst");
    crate::dav_raw::settle();
    let documents = crate::store::dav_dir(d.s.path.as_deref().unwrap());
    std::fs::remove_dir_all(documents.join(d.id.to_string())).unwrap();
    let mut other = d.s.mailbox.account(d.id).unwrap().clone();
    other.id = d.id + 1_000;
    let place = documents.join(other.id.to_string());
    d.s.mailbox.accounts.push(other);
    std::fs::create_dir(d.dir.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(d.dir.join("elsewhere"), &place).unwrap();
    let ask = d.ask();
    assert!(ask.writes.is_empty() && d.s.mailbox.contact_changes.is_empty(), "given up, and told");
}

/// A change whose card couldn't come along to where the mailbox is kept from then on isn't given up: the card is
/// looked at on its server first, and the change goes up in that.
#[test]
fn a_change_whose_card_stays_behind_waits_for_it_to_be_looked_at_again() {
    let mut d = desk("linked-behind");
    d.set("title", "Analyst");
    let (documents, elsewhere) = (crate::store::dav_dir(d.s.path.as_deref().unwrap()), d.dir.join("elsewhere"));
    crate::dav_raw::settle();
    d.s.run("file.save", &json!({})).unwrap();
    std::fs::rename(&documents, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &documents).unwrap();
    let said = d.s.run("file.save", &json!({"path": d.dir.join("new.mailcraft").to_string_lossy()})).unwrap();
    assert_eq!(said["waiting"], 1, "{said}");
    // As it is on disk.
    d.s.mailbox = crate::store::open(d.s.path.as_ref().unwrap()).unwrap().mailbox;
    assert_eq!(d.s.mailbox.contact_changes.len(), 1);
    d.settle();
    d.settle();
    assert!(d.server.one().contains("TITLE:Analyst") && d.server.one().contains(ODD), "{}", d.server.one());
    assert!(d.said.is_empty() && d.s.mailbox.contact_changes.is_empty(), "{:?}", d.said);
}

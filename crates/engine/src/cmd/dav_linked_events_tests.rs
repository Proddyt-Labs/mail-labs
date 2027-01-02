// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's changes to a calendar server's events while the folder of its documents can't be used:
//! what waits goes on waiting, and nothing new is begun that couldn't go up.

use super::*;

#[test]
fn a_change_waits_while_the_folder_of_documents_is_not_one_of_its_own() {
    let (mut s, id, e, dir) = theirs_kept("linked");
    let file = s.path.clone().unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    let (documents, elsewhere) = (crate::store::dav_dir(&file), dir.join("elsewhere"));
    crate::dav_raw::settle();
    std::fs::rename(&documents, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &documents).unwrap();
    assert!(updates(&mut s, id).is_empty(), "nothing is read from there");
    let said = apply(&mut s, id, None, vec![read(vec![], false, true, "t2")]);
    assert_eq!((said["kept"].clone(), s.mailbox.event_changes.len()), (json!([]), 1), "not given up");
    assert_eq!(titles(&s), ["Meins"]);
    // A read that brings the server's documents still brings its events; what is said of the folder is
    // what is said of any whose documents can't be let go of.
    apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server")), change("b.ics", "\"1\"", &event("b", 3, "B"))], true, true, "t3")],
    );
    assert_eq!((titles(&s), s.mailbox.event_changes.len()), (vec!["B".to_string(), "Meins".into()], 1));
    crate::dav_raw::settle();
    let said = s.take_refused_documents();
    assert!(said.named.len() == 1 && said.named[0].folder.ends_with("mailbox.mailcraft.dav"), "{said:?}");
    assert!(said.named[0].said.contains("Put a folder back in its place"), "{said:?}");
    // One more change is refused before anything of it is here, and so is a deletion.
    let b = s.mailbox.events.values().find(|e| e.title == "B").unwrap().id;
    for (command, params) in [("calendar.edit", json!({"id": b, "title": "C"})), ("calendar.delete", json!({"id": b}))] {
        let refused = s.run(command, &params).unwrap_err().to_string();
        assert!(refused.contains("Put a folder back in its place") && refused.contains("mailbox.mailcraft.dav"), "{refused}");
        assert!(!refused.contains("try again"), "that wouldn't help: {refused}");
    }
    assert_eq!((titles(&s), s.mailbox.event_changes.len()), (vec!["B".to_string(), "Meins".into()], 1));
    // With the folder back, the change goes up.
    std::fs::remove_file(&documents).unwrap();
    std::fs::rename(&elsewhere, &documents).unwrap();
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].body.contains("SUMMARY:Meins") && up[0].body.contains("X-APPLE-TRAVEL-ADVISORY-BEHAVIOR"), "{up:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// It is the folder that is in the way that is named, not the one it is in.
#[test]
fn the_folder_that_is_in_the_way_is_named() {
    let (mut s, id, e, dir) = theirs_kept("linked-named");
    let documents = crate::store::dav_dir(s.path.as_ref().unwrap()).join(id.to_string());
    crate::dav_raw::settle();
    std::fs::rename(&documents, dir.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), &documents).unwrap();
    apply(&mut s, id, Some(listing()), vec![read(vec![], false, true, "t2")]);
    crate::dav_raw::settle();
    let said = s.take_refused_documents();
    assert!(said.named.len() == 1 && said.named[0].folder.ends_with(format!("mailbox.mailcraft.dav/{id}")), "{said:?}");
    let refused = s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap_err().to_string();
    assert!(refused.contains(&documents.display().to_string()), "{refused}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A category isn't renamed or removed while the document of an event that carries it can't be looked at:
/// its server would never hear of it.
#[test]
fn a_category_isn_t_renamed_or_removed_meanwhile() {
    let (mut s, id, _, dir) = theirs_kept("linked-category");
    s.run("category.set", &json!({"name": "Rot", "color": "#ff0000"})).unwrap();
    let doc = event("c", 4, "C").replace("SUMMARY", "CATEGORIES:Rot\r\nSUMMARY");
    apply(&mut s, id, None, vec![read(vec![change("c.ics", "\"1\"", &doc)], false, true, "t2")]);
    let documents = crate::store::dav_dir(s.path.as_ref().unwrap());
    crate::dav_raw::settle();
    std::fs::rename(&documents, dir.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), &documents).unwrap();
    s.run("category.set", &json!({"name": "Leer", "color": "#00ff00"})).unwrap();
    for (command, params) in [("category.rename", json!({"from": "Rot", "to": "Blau"})), ("category.remove", json!({"name": "Rot"}))] {
        let refused = s.run(command, &params).unwrap_err().to_string();
        assert!(refused.contains("Put a folder back in its place") && refused.contains(&documents.display().to_string()), "{refused}");
        assert!(s.mailbox.events.values().any(|e| e.categories == ["Rot"]) && s.mailbox.event_changes.is_empty());
        assert!(s.mailbox.categories_of(id).iter().any(|c| c.name == "Rot"));
    }
    // One no such event carries is.
    s.run("category.rename", &json!({"from": "Leer", "to": "Voll"})).unwrap();
    // With the folder back, so is that one, and its server is told.
    std::fs::remove_file(&documents).unwrap();
    std::fs::rename(dir.join("elsewhere"), &documents).unwrap();
    s.run("category.rename", &json!({"from": "Rot", "to": "Grau"})).unwrap();
    assert_eq!(s.mailbox.event_changes.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// With the mailbox's own folder exchanged for another, a change that waits goes on waiting and nothing is done in
/// the other folder; where its folder is found again it goes up from there; and it goes along to where the
/// mailbox is kept from then on.
#[test]
fn a_change_that_waits_goes_along_to_where_the_mailbox_is_kept() {
    for (name, found) in [("beside", true), ("away", false)] {
        let (mut s, id, e, was) = theirs_kept(&format!("exchanged-{name}"));
        crate::dav_raw::settle();
        // (In a folder of the test's own: the system's temporary one may hold any number of others.)
        let root = was.with_file_name(format!("{}-root", was.file_name().unwrap().to_string_lossy()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        let dir = root.join("mail");
        std::fs::rename(&was, &dir).unwrap();
        let file = dir.join("mailbox.mailcraft");
        s.path = Some(file.clone());
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        crate::dav_raw::settle();
        s.run("file.save", &json!({})).unwrap();
        let (other, far, kept) = (root.join("other"), root.join("far"), root.join("kept"));
        for d in [&other, &far, &kept] {
            std::fs::create_dir(d).unwrap();
        }
        let theirs = other.join(crate::store::dav_dir(&file).file_name().unwrap()).join(id.to_string());
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("a".repeat(64)), "theirs").unwrap();
        // (In another folder than before it isn't looked for.)
        let went = if found { root.join("moved") } else { far.join("moved") };
        std::fs::rename(&dir, &went).unwrap();
        std::os::unix::fs::symlink(&other, &dir).unwrap();
        assert!(s.run("file.save", &json!({})).is_err());
        assert_eq!(updates(&mut s, id).len(), usize::from(found), "{name}");
        let said = apply(&mut s, id, None, vec![read(vec![], false, true, "t2")]);
        assert_eq!((said["kept"].clone(), s.mailbox.event_changes.len()), (json!([]), 1), "{name}: not given up");
        crate::dav_raw::drop_all(&s.mailbox_place().unwrap(), 99);
        crate::dav_raw::drop_all(&s.mailbox_place().unwrap(), if found { 99 } else { id });
        crate::dav_raw::settle();
        assert_eq!(std::fs::read(theirs.join("a".repeat(64))).unwrap(), b"theirs", "{name}");
        if !found {
            std::fs::remove_file(&dir).unwrap();
            std::fs::rename(&went, &dir).unwrap();
            assert_eq!(updates(&mut s, id).len(), 1, "back again");
        }
        s.run("file.save", &json!({"path": kept.join("new.mailcraft").to_string_lossy()})).unwrap();
        let up = updates(&mut s, id);
        assert!(up.len() == 1 && up[0].body.contains("SUMMARY:Meins") && up[0].body.contains("X-APPLE-TRAVEL-ADVISORY-BEHAVIOR"), "{name}: {up:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A change whose document couldn't come along to where the mailbox is kept from then on isn't given up: it is
/// said, waits for its event to be read again, after a restart too, and goes up in what the server has.
#[test]
fn a_change_whose_document_stays_behind_waits_for_it_to_be_read_again() {
    for unsaved in [false, true] {
        let (mut s, id, e, dir) = theirs_kept(&format!("behind-{unsaved}"));
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        crate::dav_raw::settle();
        s.run("file.save", &json!({})).unwrap();
        let documents = crate::store::dav_dir(s.path.as_ref().unwrap());
        std::fs::rename(&documents, dir.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), &documents).unwrap();
        if unsaved {
            crate::cmd::file::keep_unsaved(&mut s, Some(&dir)).unwrap();
        } else {
            let said = s.run("file.save", &json!({"path": dir.join("new.mailcraft").to_string_lossy()})).unwrap();
            assert_eq!(said["waiting"], 1, "{said}");
        }
        // As it is on disk.
        s.mailbox = crate::store::open(s.path.as_ref().unwrap()).unwrap().mailbox;
        assert!(updates(&mut s, id).is_empty());
        assert_eq!((titles(&s), s.mailbox.event_changes.len()), (vec!["Meins".to_string()], 1), "not given up");
        let doc = event("a", 22, "Vom Server").replace("END:VEVENT", "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Erinnerung\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT");
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t2")]);
        let up = updates(&mut s, id);
        assert!(up.len() == 1 && up[0].body.contains("SUMMARY:Meins") && up[0].body.contains("X-APPLE-TRAVEL-ADVISORY-BEHAVIOR"), "{up:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// When it can't be written that such a change waits, the mailbox isn't taken for saved.
#[test]
fn a_mailbox_whose_waiting_changes_could_not_be_written_is_not_saved() {
    let (mut s, _, e, dir) = theirs_kept("behind-unwritten");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    crate::dav_raw::settle();
    s.run("file.save", &json!({})).unwrap();
    std::fs::remove_dir_all(crate::store::dav_dir(s.path.as_ref().unwrap())).unwrap();
    let new = dir.join("new.mailcraft");
    let at = new.clone();
    crate::cmd::file::BEFORE_SECOND_SAVE.set(Some(Box::new(move || {
        // (Something nobody can write over is in its place.)
        std::fs::remove_file(&at).unwrap();
        std::fs::create_dir_all(at.join("there")).unwrap();
    })));
    s.run("file.save", &json!({"path": new.to_string_lossy()})).unwrap();
    assert!(s.dirty, "it is saved again");
    std::fs::remove_dir_all(&new).unwrap();
    s.run("file.save", &json!({})).unwrap();
    assert!(!s.dirty);
    let on_disk = crate::store::open(&new).unwrap().mailbox;
    assert!(on_disk.event_changes[0].base.as_deref().unwrap().origin.change_key.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

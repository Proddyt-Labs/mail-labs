// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox file in a folder somebody else can write, replaced while it is open by a link to a
//! file of the owner's: nothing at the end of that link is written, made or
//! removed, and an owner's own link, there from the start, goes on working.

use std::collections::BTreeMap;

use super::*;

/// Why nothing was written ([`crate::io::elsewhere_text`]).
const ELSEWHERE: &str = "now leads to another place, so nothing was written there";

/// Everything under `dir`: each file's bytes, `None` for a folder or a link.
fn everything(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                stack.push(entry.path());
            }
            out.insert(entry.path(), if kind.is_file() { Some(fs::read(entry.path()).unwrap()) } else { None });
        }
    }
    out
}

/// A folder both can write with the mailbox that is open, and the owner's own with theirs.
struct Two {
    tmp: Temp,
    path: PathBuf,
    open: Mailbox,
    own: PathBuf,
}

fn two(name: &str) -> Two {
    let tmp = Temp::new(name);
    let (shared, own) = (tmp.0.join("shared"), tmp.0.join("own"));
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir_all(&own).unwrap();
    let (path, own) = (shared.join("mailbox.mailcraft"), own.join("mailbox.mailcraft"));
    save(&path, &mailbox(8)).unwrap();
    save(&own, &mailbox(3)).unwrap();
    crate::dav_raw::settle();
    let mut open = with_budget(0, || super::super::open(&path)).unwrap().mailbox;
    change(&mut open);
    Two { tmp, path, open, own }
}

/// Something to save, content of its own among it.
fn change(mb: &mut Mailbox) {
    let inbox = mb.inbox().unwrap();
    let data = noise(900 + mb.messages.len() as u64, 20_000);
    let m = Message { folder: inbox, attachments: vec![Attachment::new("x.bin", "application/octet-stream", data)], ..Default::default() };
    mb.add_message(m).unwrap();
}

/// `at` moved aside, and a link to `to` in its place. False where links can't be made.
fn swap(at: &Path, to: &Path) -> bool {
    fs::rename(at, at.with_extension("was")).unwrap();
    link(to, at)
}

fn back(at: &Path) {
    let removed = fs::remove_file(at).or_else(|_| fs::remove_dir(at));
    removed.unwrap();
    fs::rename(at.with_extension("was"), at).unwrap();
}

#[test]
fn a_save_never_follows_a_link_put_in_the_place_of_an_open_mailbox() {
    let mut t = two("place-file");
    let notes = t.own.with_file_name("notes.txt");
    fs::write(&notes, "the owner's own words").unwrap();
    let nothing = t.own.with_file_name("nothing");
    let before = everything(t.own.parent().unwrap());
    // Another mailbox, a file that isn't one, and nothing at all at the end of it.
    for to in [t.own.clone(), notes, nothing] {
        if !swap(&t.path, &to) {
            eprintln!("links to files can't be made here");
            return;
        }
        let why = save(&t.path, &t.open).unwrap_err();
        assert!(why.contains(ELSEWHERE), "{why}");
        assert!(everything(t.own.parent().unwrap()) == before, "{}", to.display());
        back(&t.path);
    }
    // With the file back, it is saved there as before, and nothing was lost.
    save(&t.path, &t.open).unwrap();
    assert_eq!(whole(&t.path).messages.len(), 9);
    // And with the link only removed, the whole of it is written where it was.
    assert!(swap(&t.path, &t.own));
    change(&mut t.open);
    assert!(save(&t.path, &t.open).is_err());
    fs::remove_file(&t.path).unwrap();
    save(&t.path, &t.open).unwrap();
    assert_eq!(whole(&t.path).messages.len(), 10);
    assert!(everything(t.own.parent().unwrap()) == before);
}

#[test]
fn nor_one_put_in_the_place_of_its_folder() {
    let t = two("place-folder");
    let before = everything(t.own.parent().unwrap());
    // (The owner's own mailbox has the same name there.)
    let shared = t.path.parent().unwrap().to_path_buf();
    if !swap(&shared, t.own.parent().unwrap()) {
        eprintln!("links to folders can't be made here");
        return;
    }
    assert!(save(&t.path, &t.open).unwrap_err().contains(ELSEWHERE));
    assert!(everything(t.own.parent().unwrap()) == before);
    back(&shared);
    save(&t.path, &t.open).unwrap();
}

/// Whatever else writes beside a mailbox, or removes from there, does it beside the file that was
/// opened, or not at all.
#[test]
fn nothing_else_is_written_or_removed_where_such_a_link_leads() {
    for folder in [false, true] {
        let t = two(if folder { "place-rest-folder" } else { "place-rest" });
        let own = t.own.parent().unwrap().to_path_buf();
        // What a sweep would take, and documents, of the owner's mailbox.
        let stale = blob_file(&t.own, b"stale");
        fs::create_dir_all(stale.parent().unwrap()).unwrap();
        fs::write(&stale, b"stale").unwrap();
        let card = own.join("mailbox.mailcraft.dav").join("1").join("card");
        fs::create_dir_all(card.parent().unwrap()).unwrap();
        fs::write(&card, b"card").unwrap();
        fs::write(super::super::words_file(&t.own), b"words").unwrap();
        fs::write(own.join("mailbox.mailcraft.converting"), b"{}").unwrap();
        let place = crate::dav_raw::place(&t.path);
        // The word index, open since before.
        let mut index = crate::words::Index::new(Some(super::super::words_file(&t.path)));
        let word = |id: Id| crate::words::Doc::of(&Message { id, subject: format!("subject {id}"), ..Default::default() }, "words");
        index.insert(word(1), None);
        index.flush();
        assert!(super::super::words_file(&t.path).is_file());
        let before = everything(&own);
        let (at, to) = if folder { (t.path.parent().unwrap().to_path_buf(), own.clone()) } else { (t.path.clone(), t.own.clone()) };
        if !swap(&at, &to) {
            eprintln!("links can't be made here");
            return;
        }
        let same = |what: &str| assert!(everything(&own) == before, "{what}, folder: {folder}");
        assert!(sweep(&t.path, Duration::ZERO).is_err());
        same("sweep");
        let stale = ContentRef { sha256: Digest::of(b"stale").bytes(), len: 5 };
        assert_eq!(forget_when_saved(&t.path, 0, [stale]), 0);
        assert_eq!(forget_due(&t.path, u64::MAX), Swept::default());
        same("forget_due");
        let bytes = noise(77, 9_000);
        let _ = stash(&t.path, &Digest::of(&bytes), &bytes);
        same("stash");
        let _ = copy_content(&t.own, &t.path, &whole(&t.own));
        same("copy_content");
        assert_eq!(remove_unwritten(&t.path), 0);
        same("remove_unwritten");
        index.insert(word(2), None);
        index.flush();
        same("the word index");
        index.insert(word(3), None);
        index.compact();
        same("the word index written anew");
        let _ = crate::words::remove(&t.path);
        same("words removed");
        for mailbox in [&t.path, &place] {
            crate::dav_raw::drop_all(mailbox, 1);
            crate::dav_raw::retry_removals(mailbox);
            crate::dav_raw::settle();
            same("documents");
        }
        let key = seal::MailboxKey::random().unwrap();
        let id = seal::MailboxId::random().unwrap();
        let agreed = convert::Agreed::default();
        assert!(convert::encrypt(&t.path, id, &key, &agreed, &convert::ConvertProgress::default()).is_err());
        same("encrypt");
        assert!(convert::remove_left(&t.path).is_err());
        same("remove_left");
        assert!(convert::set_aside(&t.path).is_err());
        same("set_aside");
        convert::look_beside(&t.path);
        same("look_beside");
        for beside in parts_beside(&t.path) {
            assert!(fs::canonicalize(beside.parent().unwrap()).is_err() || !folder || !beside.starts_with(&own), "{}", beside.display());
        }
        drop(t.tmp);
    }
}

/// Opened through a linked folder and a link of the owner's, the mailbox goes by another name for its
/// documents: they stay where they are too when its folder is replaced.
#[test]
fn documents_are_left_alone_by_every_name_of_the_mailbox() {
    let t = two("place-names");
    let own = t.own.parent().unwrap().to_path_buf();
    let (folder, name) = (t.tmp.0.join("way"), t.path.with_file_name("name.mailcraft"));
    if !link(t.path.parent().unwrap(), &folder) || !link(&t.path, &name) {
        eprintln!("links can't be made here");
        return;
    }
    let path = folder.join("name.mailcraft");
    super::super::open(&path).unwrap();
    let place = crate::dav_raw::place(&path);
    for mailbox in ["mailbox.mailcraft", "name.mailcraft"] {
        let card = own.join(format!("{mailbox}.dav")).join("1").join("card");
        fs::create_dir_all(card.parent().unwrap()).unwrap();
        fs::write(&card, b"card").unwrap();
    }
    let before = everything(&own);
    assert!(swap(t.path.parent().unwrap(), &own));
    for mailbox in [&path, &place] {
        crate::dav_raw::drop_all(mailbox, 1);
        crate::dav_raw::retry_removals(mailbox);
        crate::dav_raw::settle();
        assert!(everything(&own) == before, "{}", mailbox.display());
    }
}

/// The window: the changes are kept, what is on disk is still read, and the mailbox can be saved
/// under another name.
#[test]
fn a_mailbox_whose_file_was_replaced_is_saved_somewhere_else() {
    let t = two("place-session");
    let before = everything(t.own.parent().unwrap());
    let mut s = Session::empty();
    s.run("file.open", &json!({"path": t.path.to_string_lossy()})).unwrap();
    let ids: Vec<Id> = s.mailbox.messages.keys().copied().collect();
    if !swap(&t.path, &t.own) {
        eprintln!("links to files can't be made here");
        return;
    }
    s.run("mail.markAllRead", &json!({})).unwrap();
    let why = s.run("file.save", &json!({})).unwrap_err().to_string();
    assert!(why.contains(ELSEWHERE), "{why}");
    assert!(s.dirty, "nothing was saved");
    let elsewhere = t.tmp.0.join("elsewhere.mailcraft");
    s.run("file.save", &json!({"path": elsewhere.to_string_lossy()})).unwrap();
    let saved = whole(&elsewhere);
    assert_eq!(saved.messages.len(), ids.len());
    assert!(ids.iter().all(|id| saved.message(*id).is_some_and(|m| m.read)));
    assert!(saved.messages.values().all(|m| m.attachments.iter().all(|a| !a.data.is_empty())));
    assert!(everything(t.own.parent().unwrap()) == before);
}

/// Reading the name ahead (File › Open, before it is chosen) isn't opening it: the mailbox that is
/// open still isn't saved over what it leads to now.
#[test]
fn reading_ahead_where_the_link_leads_opens_nothing() {
    let t = two("place-ahead");
    let before = everything(t.own.parent().unwrap());
    if !swap(&t.path, &t.own) {
        eprintln!("links to files can't be made here");
        return;
    }
    open_ahead(&t.path, &OpenProgress::default()).unwrap();
    assert!(save(&t.path, &t.open).unwrap_err().contains(ELSEWHERE));
    assert!(everything(t.own.parent().unwrap()) == before);
    // Opened (from what was read ahead or not), it is the mailbox there.
    open_ahead(&t.path, &OpenProgress::default()).unwrap();
    let mut mb = super::super::open(&t.path).unwrap().mailbox;
    assert_eq!(mb.messages.len(), 3);
    change(&mut mb);
    save(&t.path, &mb).unwrap();
    assert_eq!(whole(&t.own).messages.len(), 4);
}

/// An owner's own link, there when the mailbox is opened, is followed; one put in the place of the
/// file it leads to, or of itself, is not.
#[test]
fn an_owners_link_is_followed_and_no_other() {
    let mut t = two("place-owners");
    let before = everything(t.own.parent().unwrap());
    let name = t.tmp.0.join("link.mailcraft");
    if !link(&t.path, &name) {
        eprintln!("links to files can't be made here");
        return;
    }
    t.open = super::super::open(&name).unwrap().mailbox;
    change(&mut t.open);
    save(&name, &t.open).unwrap();
    assert!(fs::symlink_metadata(&name).unwrap().file_type().is_symlink(), "still a link");
    change(&mut t.open);
    for at in [&t.path, &name] {
        assert!(swap(at, &t.own));
        assert!(save(&name, &t.open).unwrap_err().contains(ELSEWHERE), "{}", at.display());
        assert!(everything(t.own.parent().unwrap()) == before);
        back(at);
    }
    save(&name, &t.open).unwrap();
    assert_eq!(whole(&t.path).messages.len(), 10);
}

/// A name the owner gives to save to is taken as it is then, whatever was opened by it before.
#[test]
fn a_name_given_to_save_to_is_followed_as_it_is_then() {
    let t = two("place-named");
    if !swap(&t.path, &t.own) {
        eprintln!("links to files can't be made here");
        return;
    }
    let mut s = Session::new(t.open.clone());
    load_all(&t.path, &mut s.mailbox).unwrap();
    s.run("file.save", &json!({"path": t.path.to_string_lossy()})).unwrap();
    assert_eq!(whole(&t.own).messages.len(), t.open.messages.len());
}

/// Between the look at where the file is and the writing: what is added to it goes through no link.
#[test]
fn what_is_added_to_the_file_goes_through_no_link() {
    let t = two("place-append");
    let len = fs::metadata(&t.own).unwrap().len();
    let before = fs::read(&t.own).unwrap();
    assert!(super::super::append(&t.own, len, b"").is_ok());
    if !swap(&t.path, &t.own) {
        eprintln!("links to files can't be made here");
        return;
    }
    assert!(super::super::append(&t.path, len, b"more").is_err());
    assert!(fs::read(&t.own).unwrap() == before);
}

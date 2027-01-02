// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Only a plain file of a mailbox's own is opened beside it: with a link in the place of any of them, what
//! it leads to stays as it is, nothing is made where it leads nowhere, and the mailbox opens and saves.

use super::*;

#[path = "store_followed_tests.rs"]
mod followed;
#[path = "store_ground_tests.rs"]
mod ground;

const THEIRS: &str = "Host somewhere\n  User ada\n";

/// A link at `at` to a file of somebody else's, or (`there` false) to nothing. `None` where this user
/// may make none.
fn linked(t: &Temp, at: &Path, there: bool) -> Option<PathBuf> {
    let theirs = t.0.join("theirs.txt");
    let _ = fs::remove_file(&theirs);
    if there {
        fs::write(&theirs, THEIRS).unwrap();
    }
    let _ = fs::remove_file(at);
    can_link(&theirs, at).then_some(theirs)
}

/// [`link`]; where this user may make none, that is said, past what the test runner keeps to itself: the
/// test then shows nothing.
fn can_link(target: &Path, at: &Path) -> bool {
    let made = link(target, at);
    if !made {
        let _ = writeln!(std::io::stderr(), "NOT TESTED: {} (this user can't make a link to a file)", std::thread::current().name().unwrap_or("?"));
    }
    made
}

/// Another name for the file `target` (a hard link).
#[cfg(unix)]
fn named_too(target: &Path, at: &Path) {
    let _ = fs::remove_file(at);
    fs::hard_link(target, at).unwrap();
}

/// Everything under `dir`, but for the mailbox's own files (`mailbox.mailcraft…`).
fn around(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let ours = dir.join("mailbox.mailcraft").to_string_lossy().into_owned();
    // (A link that leads nowhere has no bytes to read, and is one of those left out.)
    let others = files(dir).into_iter().map(|(f, _)| f).filter(|f| !f.to_string_lossy().starts_with(&ours));
    others.filter(|f| f.extension().is_none_or(|x| x != "lock")).map(|f| (f.clone(), fs::read(&f).unwrap())).collect()
}

/// Change something in `mb` that a save adds to the file.
fn touch(mb: &mut Mailbox) {
    let id = *mb.messages.keys().next().unwrap();
    let m = std::sync::Arc::make_mut(mb.messages.get_mut(&id).unwrap());
    m.read = !m.read;
}

const ELSEWHERE: &str = "now leads to another place, so nothing was written there";

#[track_caller]
fn untouched(theirs: &Path, there: bool, why: &str) {
    assert_eq!(fs::read_to_string(theirs).ok().as_deref(), there.then_some(THEIRS), "{why}");
}

/// The one way a file beside a mailbox is opened.
#[test]
fn a_file_is_opened_when_it_is_a_plain_one() {
    let t = Temp::new("own-file");
    let at = t.0.join("own");
    assert_eq!(open_own(&at, |o| o.write(true)).unwrap_err().kind(), std::io::ErrorKind::NotFound);
    open_own(&at, |o| o.append(true).create(true)).unwrap().write_all(b"one").unwrap();
    open_own(&at, |o| o.append(true)).unwrap().write_all(b" two").unwrap();
    assert_eq!(std::io::read_to_string(open_own(&at, |o| o.read(true)).unwrap()).unwrap(), "one two");
    let dir = t.0.join("folder");
    fs::create_dir(&dir).unwrap();
    assert!(open_own(&dir, |o| o.read(true)).is_err());
    for there in [true, false] {
        let Some(theirs) = linked(&t, &at, there) else { return };
        assert!(open_own(&at, |o| o.read(true)).is_err());
        assert!(open_own(&at, |o| o.write(true)).is_err());
        assert!(open_own(&at, |o| o.write(true).create(true).truncate(true)).is_err());
        assert!(open_own(&at, |o| o.append(true).create(true)).is_err());
        untouched(&theirs, there, "opened");
    }
}

/// With a link where a change of encryption is noted, the mailbox opens and saves, and the change counts
/// as one that can't be told.
#[test]
fn a_change_of_encryption_is_noted_in_a_file_of_its_own() {
    for (sealed, there) in [(false, true), (false, false), (true, true), (true, false)] {
        let why = format!("sealed: {sealed}, there: {there}");
        let t = Temp::new(&format!("own-marker-{sealed}-{there}"));
        let path = t.file();
        let mut mb = secret_mailbox(3);
        save(&path, &mb).unwrap();
        let key = Sealed::new();
        if sealed {
            key.encrypt(&path);
        }
        let _ = fs::create_dir(beside(&path, if sealed { PLAIN } else { seal::FOLDER }));
        let marker = beside(&path, convert::CONVERTING);
        let Some(theirs) = linked(&t, &marker, there) else { return };
        convert::look_beside(&path);
        untouched(&theirs, there, &why);
        assert!(convert::is_marker_broken(&path) && convert::left_alone(&path), "{why}");
        assert_eq!(open(&path).unwrap().mailbox.messages.len(), mb.messages.len(), "{why}");
        let id = *mb.messages.keys().next().unwrap();
        mb.messages.remove(&id);
        save(&path, &mb).unwrap();
        assert_eq!(open(&path).unwrap().mailbox.messages.len(), mb.messages.len(), "{why}");
        convert::look_beside(&path);
        untouched(&theirs, there, &why);
        // Its owner is rid of it by what the window offers.
        convert::set_aside(&path).unwrap();
        assert!(!convert::unfinished(&path), "{why}");
        untouched(&theirs, there, &why);
    }
}

/// The copy kept before the format changes, where a file can't have two names.
#[test]
fn the_copy_before_a_new_format_is_a_file_of_its_own() {
    for there in [true, false] {
        let t = Temp::new(&format!("own-before-{there}"));
        let path = t.file();
        let old = [crate::io::INDEX_MAGIC.as_slice(), &3u32.to_le_bytes(), &[0; 4]].concat();
        fs::write(&path, &old).unwrap();
        let Some(theirs) = linked(&t, &beside(&path, ".before-0.21.0.part"), there) else { return };
        let keep = || crate::store_before::keep_before_newer_format(&path, 4, "0.21.0");
        let kept = crate::test_support::without_second_names(keep).unwrap().unwrap();
        untouched(&theirs, there, "copied");
        assert!(fs::read(&kept).unwrap() == old && fs::symlink_metadata(&kept).unwrap().is_file());
        assert!(fs::symlink_metadata(beside(&path, ".before-0.21.0.part")).is_err());
    }
}

/// A link in the lock's place goes itself, and the lock is a new file: what it led to stays, and is asked
/// first, for a MailCraft before this one locks it.
#[test]
fn the_lock_is_a_file_of_its_own() {
    use crate::mailbox_lock::{Taken, lock, lock_path};
    for there in [true, false] {
        let t = Temp::new(&format!("own-lock-{there}"));
        let at = lock_path(&t.file());
        let Some(theirs) = linked(&t, &at, there) else { return };
        if there {
            let other = fs::File::open(&theirs).unwrap();
            other.lock().unwrap();
            assert_eq!(lock(&t.file()).unwrap_err(), Taken);
            assert!(fs::symlink_metadata(&at).unwrap().file_type().is_symlink());
        }
        let held = lock(&t.file()).unwrap();
        assert!(held.is_some() && fs::symlink_metadata(&at).unwrap().is_file());
        assert_eq!(lock(&t.file()).unwrap_err(), Taken);
        untouched(&theirs, there, "locked");
    }
}

/// With a link put in the place of the open mailbox's file, nothing is written where it leads, however often
/// it is saved; the mailbox can be kept elsewhere, whole; and it is saved again once its file is back.
#[test]
fn an_open_mailbox_is_never_written_where_its_name_leads_by_then() {
    for (first, to) in [(false, "a file"), (false, "a mailbox"), (false, "nothing"), (true, "a file"), (true, "a mailbox")] {
        let why = format!("saved first: {first}, to {to}");
        let t = Temp::new(&format!("own-swap-{first}-{}", to.len()));
        let path = t.file();
        let mut mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        if !first {
            end_session_for_test(&path);
            mb = open(&path).unwrap().mailbox;
        }
        let theirs = t.0.join("theirs.mailcraft");
        match to {
            "a file" => fs::write(&theirs, THEIRS).unwrap(),
            "a mailbox" => drop(save(&theirs, &secret_mailbox(3)).unwrap()),
            _ => {}
        }
        let away = t.0.join("mailbox.mailcraft.away");
        fs::rename(&path, &away).unwrap();
        if !can_link(&theirs, &path) {
            return;
        }
        let before = around(&t.0);
        for _ in 0..3 {
            touch(&mut mb);
            let said = save(&path, &mb).unwrap_err();
            assert!(said.contains(ELSEWHERE), "{why}: {said}");
            assert!(sweep(&path, Duration::ZERO).is_err(), "{why}: what its file names can't be told");
        }
        assert!(around(&t.0) == before, "{why}");
        // Kept elsewhere, it is whole.
        let new = t.0.join("new.mailcraft");
        copy_content(&path, &new, &mb).unwrap();
        save(&new, &mb).unwrap();
        let mut whole = open(&new).unwrap();
        load_all(&new, &mut whole.mailbox).unwrap();
        assert!(whole.unavailable == 0 && whole.mailbox.messages.len() == mb.messages.len(), "{why}");
        // Its file is back: saved there again.
        fs::remove_file(&path).unwrap();
        fs::rename(&away, &path).unwrap();
        save(&path, &mb).unwrap();
        assert_eq!(open(&path).unwrap().mailbox.messages.len(), mb.messages.len(), "{why}");
        assert!(around(&t.0).iter().filter(|(f, _)| f.starts_with(&theirs)).eq(before.iter().filter(|(f, _)| f.starts_with(&theirs))), "{why}");
    }
}

/// An encrypted mailbox stays known as one, with its own key, whatever its name leads to by then: kept elsewhere
/// it is encrypted as it was, and whole.
#[test]
fn an_encrypted_mailbox_whose_name_leads_elsewhere_stays_encrypted() {
    for (through, to) in [(false, "a file"), (false, "another encrypted"), (false, "nothing"), (true, "a file"), (true, "another encrypted")] {
        let why = format!("through a link: {through}, to {to}");
        let t = Temp::new(&format!("own-sealed-{through}-{}", to.len()));
        let (real, by) = (t.0.join("disk").join("real.mailcraft"), t.file());
        fs::create_dir(t.0.join("disk")).unwrap();
        let path = if through { by.clone() } else { real.clone() };
        save(&real, &secret_mailbox(5)).unwrap();
        let (key, other) = (Sealed::new(), Sealed::new());
        key.encrypt(&real);
        if through && !can_link(&real, &by) {
            return;
        }
        let mut mb = open(&path).unwrap().mailbox;
        let theirs = t.0.join("theirs.mailcraft");
        match to {
            "a file" => fs::write(&theirs, THEIRS).unwrap(),
            "another encrypted" => {
                save(&theirs, &secret_mailbox(2)).unwrap();
                other.encrypt(&theirs);
            }
            _ => {}
        }
        // (Its content is beside the file, not beside the link.)
        fs::rename(&path, t.0.join("away")).unwrap();
        if !can_link(&theirs, &path) {
            return;
        }
        touch(&mut mb);
        assert!(save(&path, &mb).unwrap_err().contains(ELSEWHERE), "{why}");
        let dir = t.0.join("kept");
        fs::create_dir(&dir).unwrap();
        let new = dir.join("new.mailcraft");
        keep_sealed(&path, &new).unwrap();
        copy_content(&path, &new, &mb).unwrap();
        chosen_anew(&new);
        save(&new, &mb).unwrap();
        assert_eq!(sealed_id(&new).unwrap(), Some(key.id), "{why}");
        clear_cache();
        let mut whole = open(&new).unwrap();
        load_all(&new, &mut whole.mailbox).unwrap();
        assert!(whole.unavailable == 0 && whole.mailbox.messages.len() == mb.messages.len(), "{why}");
        assert_nothing_in_the_clear(&dir, &whole.mailbox);
    }
}

/// A mailbox opened through a link is saved where that led, also when another program or a save of ours put a
/// new file there, or it is gone for a moment; not where the link leads later, nor in the link's own place.
#[test]
fn a_mailbox_opened_through_a_link_stays_where_the_link_led() {
    let t = Temp::new("own-through");
    let (by, dir) = (t.0.join("by.mailcraft"), t.0.join("disk"));
    fs::create_dir(&dir).unwrap();
    let real = dir.join("real.mailcraft");
    save(&real, &secret_mailbox(4)).unwrap();
    if !can_link(&real, &by) {
        return;
    }
    let mut mb = open(&by).unwrap().mailbox;
    let is_link = || fs::symlink_metadata(&by).unwrap().file_type().is_symlink();
    let mut saved = |why: &str| {
        touch(&mut mb);
        save(&by, &mb).unwrap();
        assert!(is_link() && fs::symlink_metadata(&real).unwrap().is_file(), "{why}");
        assert!(open(&real).unwrap().mailbox.messages.values().next().unwrap().read == mb.messages.values().next().unwrap().read, "{why}");
        mb.clone()
    };
    saved("as it is");
    let copy = dir.join("copy");
    fs::copy(&real, &copy).unwrap();
    fs::rename(&copy, &real).unwrap();
    saved("a new file, the same bytes");
    fs::remove_file(&real).unwrap();
    let mut mb = saved("gone for a moment");
    // The link leads elsewhere, or a file is in its place.
    let theirs = t.0.join("theirs.txt");
    fs::write(&theirs, THEIRS).unwrap();
    fs::remove_file(&by).unwrap();
    assert!(can_link(&theirs, &by));
    touch(&mut mb);
    assert!(save(&by, &mb).unwrap_err().contains(ELSEWHERE));
    untouched(&theirs, true, "another link");
    fs::remove_file(&by).unwrap();
    fs::write(&by, THEIRS).unwrap();
    assert!(save(&by, &mb).unwrap_err().contains(ELSEWHERE));
    untouched(&by, true, "a file in the link's place");
    // Opened again on purpose, it is where the link leads now.
    let other = dir.join("other.mailcraft");
    save(&other, &secret_mailbox(2)).unwrap();
    fs::remove_file(&by).unwrap();
    assert!(can_link(&other, &by));
    let mut mb = open(&by).unwrap().mailbox;
    touch(&mut mb);
    save(&by, &mb).unwrap();
    assert_eq!(open(&other).unwrap().mailbox.messages.len(), mb.messages.len());
}

/// A look into what is at its path by then, to say what opening it would do, doesn't move the open mailbox there.
#[test]
fn a_look_into_a_file_moves_no_open_mailbox() {
    let t = Temp::new("own-look");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    let mut mb = open(&path).unwrap().mailbox;
    let theirs = t.0.join("theirs.mailcraft");
    save(&theirs, &secret_mailbox(2)).unwrap();
    fs::rename(&path, t.0.join("mailbox.mailcraft.away")).unwrap();
    if !can_link(&theirs, &path) {
        return;
    }
    let before = around(&t.0);
    crate::cmd::file::servers_in(&serde_json::json!({"path": path.to_string_lossy()}));
    let _ = crate::io::open_path(&path);
    touch(&mut mb);
    assert!(save(&path, &mb).unwrap_err().contains(ELSEWHERE));
    assert!(around(&t.0) == before);
}

/// The folder the mailbox is in, exchanged for a link to another that has a mailbox of that name.
#[test]
fn a_mailbox_isn_t_written_into_another_folder_that_took_its_own_s_place() {
    let t = Temp::new("own-parent");
    let (dir, theirs) = (t.0.join("mail"), t.0.join("theirs"));
    for (dir, count) in [(&dir, 4), (&theirs, 2)] {
        fs::create_dir(dir).unwrap();
        save(&dir.join("m.mailcraft"), &secret_mailbox(count)).unwrap();
    }
    let path = dir.join("m.mailcraft");
    let mut mb = open(&path).unwrap().mailbox;
    let before = snapshot(&theirs);
    fs::rename(&dir, t.0.join("away")).unwrap();
    if !can_link(&theirs, &dir) {
        return;
    }
    touch(&mut mb);
    assert!(save(&path, &mb).unwrap_err().contains(ELSEWHERE));
    assert!(snapshot(&theirs) == before);
}

/// A link put there while a save is under way: neither that save nor the next writes where it leads.
#[test]
fn a_save_adds_to_the_mailbox_file_itself() {
    let t = Temp::new("own-append");
    let path = t.file();
    let mut mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let theirs = t.0.join("theirs.mailcraft");
    save(&theirs, &secret_mailbox(2)).unwrap();
    let before = around(&t.0);
    if !can_link(&theirs, &t.0.join("probe")) {
        return;
    }
    fs::remove_file(t.0.join("probe")).unwrap();
    let (at, to) = (path.clone(), theirs.clone());
    BEFORE_APPEND.set(Some(Box::new(move || {
        fs::remove_file(&at).unwrap();
        assert!(link(&to, &at));
    })));
    touch(&mut mb);
    assert!(save(&path, &mb).is_err());
    assert!(BEFORE_APPEND.take().is_none(), "it was added to");
    assert!(save(&path, &mb).unwrap_err().contains(ELSEWHERE));
    assert!(around(&t.0) == before);
}

/// What another program wrote into the mailbox file is kept beside it before it is written over, also when
/// that is only found as the save writes, and when the save that found it fails.
#[test]
fn what_another_program_wrote_is_kept_whenever_it_is_found() {
    let kept = |path: &Path| -> Vec<PathBuf> { kept_aside(path, &[CHANGED]) };
    let meanwhile = |path: &Path| fs::OpenOptions::new().append(true).open(path).unwrap().write_all(b"written meanwhile").unwrap();
    // Found as it is added to.
    let t = Temp::new("own-meanwhile");
    let path = t.file();
    let mut mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let at = path.clone();
    BEFORE_APPEND.set(Some(Box::new(move || meanwhile(&at))));
    touch(&mut mb);
    assert!(save(&path, &mb).unwrap_err().contains("changed while it was being saved"));
    assert!(kept(&path).is_empty());
    save(&path, &mb).unwrap();
    let copies = kept(&path);
    assert!(copies.len() == 1 && fs::read(&copies[0]).unwrap().ends_with(b"written meanwhile"), "{copies:?}");
    touch(&mut mb);
    save(&path, &mb).unwrap();
    assert_eq!(kept(&path).len(), 1, "once");
    assert_eq!(open(&path).unwrap().mailbox.messages.len(), mb.messages.len());
    // Found by a save that then fails.
    let t = Temp::new("own-meanwhile-fails");
    let path = t.file();
    save(&path, &mb).unwrap();
    meanwhile(&path);
    let (dir, away) = (blob_dir(&path), t.0.join("away"));
    fs::rename(&dir, &away).unwrap();
    fs::write(&dir, "in the way").unwrap();
    mb.messages.values_mut().for_each(|m| std::sync::Arc::make_mut(m).body.text = "new words ".repeat(2_000));
    assert!(save(&path, &mb).is_err());
    fs::remove_file(&dir).unwrap();
    fs::rename(&away, &dir).unwrap();
    save(&path, &mb).unwrap();
    let copies = kept(&path);
    assert!(copies.len() == 1 && fs::read(&copies[0]).unwrap().ends_with(b"written meanwhile"), "{copies:?}");
}

/// A file that has another name as well is somebody else's too: the note of a change of encryption is read and
/// written in none, and header lines go into a new pack.
#[cfg(unix)]
#[test]
fn a_file_with_another_name_is_not_written_into() {
    let t = Temp::new("own-names");
    let path = t.file();
    let mut mb = with_exchange_headers(4);
    save(&path, &mb).unwrap();
    let theirs = t.0.join("theirs.txt");
    fs::write(&theirs, THEIRS).unwrap();
    fs::create_dir(beside(&path, seal::FOLDER)).unwrap();
    named_too(&theirs, &beside(&path, convert::CONVERTING));
    convert::look_beside(&path);
    untouched(&theirs, true, "noted");
    assert!(convert::is_marker_broken(&path) && convert::left_alone(&path));
    // A pack.
    let dir = blob_dir(&path);
    let n = pack::current(&dir).unwrap();
    let pack = pack::on_disk(&dir).into_iter().find(|(m, _)| *m == n).unwrap().1;
    let theirs = t.0.join("theirs.pack");
    named_too(&pack, &theirs);
    let before = fs::read(&theirs).unwrap();
    let more = with_exchange_headers(9);
    for (id, m) in &more.messages {
        if !mb.messages.contains_key(id) {
            let mut m = Message::clone(m);
            m.header_block.data = format!("X-New: {id} {}\r\n", "new ".repeat(900)).into_bytes().into();
            mb.messages.insert(*id, std::sync::Arc::new(m));
        }
    }
    save(&path, &mb).unwrap();
    assert!(fs::read(&theirs).unwrap() == before);
    assert!(pack::current(&dir).unwrap() != n);
    clear_cache();
    let opened = open(&path).unwrap();
    assert_eq!((opened.unavailable, opened.mailbox.messages.len()), (0, mb.messages.len()));
}

/// Its owner is told that nothing is removed from a content folder that is a link.
#[test]
fn a_content_folder_that_is_a_link_is_told() {
    let t = Temp::new("own-content");
    let path = t.file();
    save(&path, &secret_mailbox(3)).unwrap();
    let mut s = crate::Session::empty();
    s.path = Some(path.clone());
    sweep(&path, Duration::ZERO).unwrap();
    assert!(s.take_refused_documents().named.is_empty());
    let away = t.0.join("away");
    fs::rename(blob_dir(&path), &away).unwrap();
    assert!(link(&away, &blob_dir(&path)));
    sweep(&path, Duration::ZERO).unwrap();
    let said = s.take_refused_documents().named;
    assert!(said.len() == 1 && said[0].said.contains("removes nothing from it"), "{said:?}");
}

/// What a run that stopped half way left of the documents goes the next time, however the mailbox is opened.
#[test]
fn what_was_brought_half_way_goes_when_the_mailbox_is_opened() {
    for sealed in [false, true] {
        let t = Temp::new(&format!("own-bringing-{sealed}"));
        let path = t.file();
        save(&path, &secret_mailbox(2)).unwrap();
        let key = Sealed::new();
        if sealed {
            key.encrypt(&path);
        }
        for end in [PLAIN_DAV, SEALED_DAV] {
            let left = beside(&beside(&path, end), ".bringing").join("5");
            fs::create_dir_all(&left).unwrap();
            fs::write(left.join("a".repeat(64)), "half").unwrap();
        }
        crate::dav_raw::bring(&path, &path, vault_of(&path).unwrap().as_deref());
        for end in [PLAIN_DAV, SEALED_DAV] {
            assert!(!beside(&beside(&path, end), ".bringing").exists(), "sealed: {sealed}, {end}");
        }
    }
}

/// A save that fails for a folder of content that is elsewhere says which folder, not which content.
#[test]
fn a_save_names_the_folder_of_content_in_the_way() {
    let t = Temp::new("own-named");
    let path = t.file();
    let elsewhere = t.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    for n in 0..=255u8 {
        fs::write(elsewhere.join(format!("{n:02x}")), "theirs").unwrap();
    }
    assert!(link(&elsewhere, &blob_dir(&path)));
    let said = save(&path, &secret_mailbox(3)).unwrap_err();
    assert!(said.contains(&format!("{}: ", blob_dir(&path).display())) && !said.contains("content file"), "{said}");
}

/// The mailbox of a session as the window has it, open from `path`.
fn session_at(path: &Path) -> crate::Session {
    let mut s = crate::Session::new(open(path).unwrap().mailbox);
    s.path = Some(path.to_path_buf());
    s
}

/// The mailbox kept at `path` is all of `mb`, but for `missing` pieces of content, and is encrypted with `key`.
#[track_caller]
fn is_whole(path: &Path, mb: &Mailbox, key: Option<&Sealed>, missing: usize, why: &str) {
    chosen_anew(path);
    clear_cache();
    assert_eq!(sealed_id(path).unwrap(), key.map(|k| k.id), "{why}: its key");
    let opened = open(path).unwrap();
    assert_eq!((opened.unavailable, opened.mailbox.messages.len()), (missing, mb.messages.len()), "{why}");
    let id = *mb.messages.keys().next().unwrap();
    assert_eq!(opened.mailbox.messages.get(&id).unwrap().read, mb.messages.get(&id).unwrap().read, "{why}: with the last change");
}

/// While it isn't known where a mailbox is, neither its backup nor the report of an import is written in the
/// folder that has its name; found again, they are beside it.
#[test]
fn nothing_new_is_put_beside_a_mailbox_that_is_out_of_reach() {
    for how in [Exchanged::Aside, Exchanged::Gone] {
        for t in Temp::either_way(&format!("own-out-of-reach-{how:?}")) {
            let Some((s, theirs)) = exchanged(&t, how, None, None) else { return };
            let before = snapshot(&theirs);
            let report = crate::import_pst::report::Report { file: "old.pst".into(), ..Default::default() };
            let written = crate::import_pst::write_report(&s, &report);
            let backup = crate::cmd::graph_switch::prepare_backup(&s, 1).map(|(at, _)| at);
            assert!(snapshot(&theirs) == before, "{how:?}: {written:?}");
            if how == Exchanged::Aside && cfg!(unix) {
                let own = |at: &Path| at.parent() == fs::canonicalize(t.0.join("mail (old)")).ok().as_deref();
                assert!(own(Path::new(&written.unwrap())) && own(&backup.unwrap()), "{how:?}");
            } else {
                assert_eq!(written, None, "{how:?}");
                assert!(backup.unwrap_err().to_string().contains(ELSEWHERE), "{how:?}");
            }
        }
    }
}

/// Everything under `dir` with its bytes, a lock too.
fn all_of(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    files(dir).into_iter().map(|(f, _)| (f.clone(), fs::read(&f).unwrap())).collect()
}

/// The place of the mailbox at `path` as it was noted when it was opened: nothing was asked of it since.
fn not_asked_since(path: &Path) {
    let place = take_place(path).unwrap();
    lock(places()).add(Place { away: None, sought: None, ..place });
}

/// The folder of an open mailbox, or its file, was exchanged, and the very next thing done is one that writes or
/// removes something beside it: each looks where the mailbox is first, and none does it beside the one that has
/// its name.
#[test]
fn whatever_comes_first_after_an_exchange_leaves_the_other_folder_alone() {
    use crate::dav_raw::{self, Store};
    const HREF: &str = "/cal/a.ics";
    type First = fn(&crate::Session, &Path);
    // (As a session keeps it, from when it was opened.)
    fn opened_as(path: &Path) -> PathBuf {
        lock(places()).find(&key_of(path)).unwrap().1.names.last().unwrap().path.clone()
    }
    let ways: &[(&str, First)] = &[
        ("stash", |_, path| drop(stash(path, &Digest::of(b"written ahead"), b"written ahead"))),
        ("stash messages", |_, path| {
            let mut new: Vec<Arc<Message>> = secret_mailbox(4).messages.values().cloned().collect();
            drop(stash_messages(&Written::beside(path), &mut new));
        }),
        ("sweep", |_, path| drop(sweep(path, Duration::ZERO))),
        ("forget", |_, path| {
            forget_when_saved(path, 1, [ContentRef { sha256: Digest::of(b"spare").bytes(), len: 5 }]);
            forget_due(path, 1);
        }),
        ("take away what no mailbox names", |_, path| {
            remove_unwritten(path);
        }),
        ("documents: keep", |_, path| {
            Store::open(path, 5).keep(HREF, "\"1\"", "BEGIN:VCALENDAR", 0, &std::collections::HashMap::new);
        }),
        ("documents: drop one", |_, path| dav_raw::drop_one(path, 5, HREF)),
        ("documents: drop all", |_, path| dav_raw::drop_all(path, 5)),
        ("documents: drop all, by its place", |_, path| dav_raw::drop_all(&opened_as(path), 5)),
        ("documents: sweep", |_, path| dav_raw::sweep(path, 5, &std::collections::HashSet::new())),
        ("documents: try removals again", |_, path| dav_raw::retry_removals(path)),
        ("cards: keep", |_, path| {
            crate::dav_cards::Cards::open(path, 5).keep(HREF, "\"1\"", "BEGIN:VCARD");
        }),
        ("cards: drop one", |_, path| crate::dav_cards::Cards::open(path, 5).drop_one(HREF)),
        ("cards: sweep", |_, path| crate::dav_cards::sweep(path, 5, &std::collections::HashSet::new())),
        ("words: remove", |_, path| drop(crate::words::remove(path))),
        ("words: open", |s, path| {
            let mut words = crate::words::Words::open(path, s.mailbox.messages.values().cloned().collect());
            words.wait();
            assert!(words.lock().is_some(), "it is kept in memory");
        }),
        ("look beside", |_, path| convert::look_beside(path)),
        ("look later", |_, path| convert::look_later(path)),
        ("remove what is left", |_, path| drop(convert::remove_left(path))),
        ("set it aside", |_, path| drop(convert::set_aside(path))),
        ("encrypt", |_, path| {
            let key = Sealed::new();
            drop(convert::encrypt(path, key.id, &key.key, &shown(path), &ConvertProgress::default()));
        }),
        ("decrypt", |_, path| drop(convert::decrypt(path, &Default::default(), &ConvertProgress::default()))),
        ("save", |_, path| drop(save(path, &secret_mailbox(1)))),
        ("the content of another", |_, path| {
            let other = path.ancestors().nth(2).unwrap().join("other.mailcraft");
            save(&other, &secret_mailbox(2)).unwrap();
            drop(copy_content(&other, path, &open(&other).unwrap().mailbox));
        }),
        ("the report of an import", |s, _| {
            crate::import_pst::write_report(s, &crate::import_pst::report::Report { file: "old.pst".into(), ..Default::default() });
        }),
        ("backup", |s, path| {
            if let Ok((to, copy)) = crate::cmd::graph_switch::prepare_backup(s, 1) {
                drop(save_copy(path, &to, &copy));
            }
        }),
        ("go back", |_, path| drop(crate::store_before::put_back(path, "9.9.9"))),
    ];
    // (Whether this one is encrypted, and the other; and whether there is a mailbox there.)
    let wrong = Mutex::new(Vec::new());
    let kinds = [(false, false, true), (false, false, false), (true, false, true), (true, true, true)];
    let one = |name: &str, first: First, how: Exchanged, (sealed, other_sealed, has_file): (bool, bool, bool)| {
        let why = format!("{name}, {how:?}, encrypted: {sealed}, the other: {other_sealed}, a mailbox there: {has_file}");
        let t = Temp::in_memory(&format!("own-first-{}-{how:?}-{sealed}-{other_sealed}-{has_file}", name.replace([' ', ':', ','], "-")));
        let (key, other) = (Sealed::new(), Sealed::new());
        let Some((s, theirs)) = exchanged(&t, how, sealed.then_some(&key), other_sealed.then_some(&other)) else { return };
        let (path, there) = (s.path.clone().unwrap(), theirs.join("m.mailcraft"));
        not_asked_since(&path);
        let spare = blob_file(&there, b"spare");
        fs::create_dir_all(spare.parent().unwrap()).unwrap();
        fs::write(&spare, "spare").unwrap();
        let documents = |end: &str| {
            for dir in ["5", "5/cards", "5.gone-1-2-3"] {
                let dir = beside(&there, end).join(dir);
                fs::create_dir_all(&dir).unwrap();
                for name in [dav_raw::name_of(HREF), "a".repeat(64)] {
                    fs::write(dir.join(name), "theirs").unwrap();
                }
            }
        };
        fs::write(beside(&there, WORDS), "their words").unwrap();
        fs::copy(&there, beside(&there, ".before-9.9.9")).unwrap();
        STOP_AT.set(1);
        let more = Sealed::new();
        let begun = if other_sealed {
            convert::decrypt(&there, &Default::default(), &ConvertProgress::default())
        } else {
            convert::encrypt(&there, more.id, &more.key, &shown(&there), &ConvertProgress::default())
        };
        assert!(begun.is_err());
        STOP_AT.set(0);
        assert!(convert::unfinished(&there), "{why}");
        documents(PLAIN_DAV);
        documents(SEALED_DAV);
        if !has_file {
            fs::remove_file(&there).unwrap();
        }
        let _ = fs::remove_file(crate::mailbox_lock::lock_path(&there));
        let before = all_of(&theirs);
        first(&s, &path);
        dav_raw::settle();
        let now = all_of(&theirs);
        let differs: Vec<_> = before.keys().chain(now.keys()).filter(|f| before.get(*f) != now.get(*f)).collect();
        if !differs.is_empty() {
            lock(&wrong).push(format!("{why}: {differs:?}"));
        }
    };
    let mut cases = Vec::new();
    for (name, first) in ways {
        for how in [Exchanged::Aside, Exchanged::Gone, Exchanged::File] {
            cases.extend(kinds.map(|kind| (*name, *first, how, kind)));
        }
    }
    in_turns(&cases, |&(name, first, how, kind)| one(name, first, how, kind));
    let wrong = lock(&wrong);
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

/// The index of the words is let go of while the window is out of sight, and opened again: with the mailbox's file
/// or its folder exchanged meanwhile, nothing of it is written beside the one that has its name, and an index
/// there stays as it is, whether or not it can be read.
#[test]
fn an_index_opened_again_after_an_exchange_leaves_the_other_one_alone() {
    for how in [Exchanged::File, Exchanged::Aside, Exchanged::Gone] {
        for sealed in [false, true] {
            for has_index in [false, true] {
                let why = format!("{how:?}, encrypted: {sealed}, an index there: {has_index}");
                let t = Temp::new(&format!("own-words-again-{how:?}-{sealed}-{has_index}"));
                let key = Sealed::new();
                let index = |path: &Path, mb: &Mailbox| {
                    let mut words = crate::words::Words::open(path, mb.messages.values().cloned().collect());
                    words.wait();
                    assert!(words.lock().is_some(), "{why}");
                };
                let Some((s, theirs)) = exchanged(&t, how, sealed.then_some(&key), None) else { return };
                let (path, there) = (s.path.clone().unwrap(), theirs.join("m.mailcraft"));
                if has_index {
                    index(&there, &open(&there).unwrap().mailbox);
                    assert!(words_file(&there).is_file());
                }
                not_asked_since(&path);
                let before = all_of(&theirs);
                index(&path, &s.mailbox);
                assert!(all_of(&theirs) == before, "{why}");
                assert!(!sealed || files(&t.0).iter().all(|(f, _)| f.starts_with(&theirs) || !f.to_string_lossy().ends_with(WORDS)), "{why}");
            }
        }
    }
}

/// Messages written ahead wait for a change of the encryption: with the folder moved in that time, they go where the
/// mailbox is by then.
#[cfg(unix)]
#[test]
fn messages_written_ahead_go_where_the_mailbox_is_by_then() {
    let t = Temp::new("own-ahead-waits");
    let (dir, theirs) = (t.0.join("mail"), t.0.join("theirs"));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&theirs).unwrap();
    let path = dir.join("m.mailcraft");
    save(&path, &secret_mailbox(2)).unwrap();
    session_at(&path);
    let held = form_gate().write().unwrap_or_else(std::sync::PoisonError::into_inner);
    let ahead = std::thread::spawn(move || {
        let mut new: Vec<Arc<Message>> = secret_mailbox(9).messages.values().cloned().collect();
        stash_messages(&Written::beside(&path), &mut new)
    });
    std::thread::sleep(Duration::from_millis(300));
    fs::rename(&dir, t.0.join("mail (old)")).unwrap();
    assert!(link(&theirs, &dir));
    drop(held);
    ahead.join().unwrap().unwrap();
    assert!(files(&theirs).is_empty(), "{:?}", files(&theirs));
}

/// Moves the folder `from` away, as somebody would to exchange it. Windows moves none in which a file is open, as the
/// lock or a file being written is during a save or a conversion: it can't be exchanged then, and stays.
fn moved_away(from: &Path, aside: &Path) -> bool {
    let moved = fs::rename(from, aside);
    if !cfg!(windows) {
        moved.as_ref().unwrap();
    }
    moved.is_ok()
}

/// The folder is exchanged while what the other form left is removed: that it doesn't fit is noted beside no other
/// mailbox.
#[test]
fn a_folder_exchanged_while_the_old_form_goes_gets_no_note() {
    // (Among them right before the first file goes, and between the folders of two digits.)
    for (sealed, after) in [false, true].into_iter().flat_map(|sealed| [0, 1, 2, 5, 9].map(|after| (sealed, after))) {
        let t = Temp::new(&format!("own-note-{sealed}-{after}"));
        let (dir, theirs, key) = (t.0.join("mail"), t.0.join("theirs"), Sealed::new());
        for (dir, messages) in [(&dir, 3), (&theirs, 2)] {
            fs::create_dir(dir).unwrap();
            save(&dir.join("m.mailcraft"), &secret_mailbox(messages)).unwrap();
        }
        let path = dir.join("m.mailcraft");
        if sealed {
            key.encrypt(&path);
        }
        session_at(&path);
        fs::write(beside(&theirs.join("m.mailcraft"), convert::CONVERTING), "theirs\n").unwrap();
        let before = all_of(&theirs);
        let (from, aside, to) = (dir.clone(), t.0.join("mail (old)"), theirs.clone());
        convert::WHILE_REMOVING.set(Some((
            after,
            Box::new(move || {
                if moved_away(&from, &aside) {
                    can_link(&to, &from);
                }
            }),
        )));
        let done = if sealed {
            convert::decrypt(&path, &Default::default(), &ConvertProgress::default())
        } else {
            convert::encrypt(&path, key.id, &key.key, &shown(&path), &ConvertProgress::default())
        };
        assert!(done.is_ok() && convert::WHILE_REMOVING.take().is_none());
        assert!(all_of(&theirs) == before, "encrypted: {sealed}, after {after}: {:?}", files(&theirs));
    }
}

/// The folder is exchanged while a save writes: the file as it was is kept in no other folder, and no older copy goes
/// from there.
#[test]
fn a_folder_exchanged_while_a_save_writes_keeps_its_older_copies() {
    let t = Temp::new("own-older-copies");
    let (dir, theirs) = (t.0.join("mail"), t.0.join("theirs"));
    for dir in [&dir, &theirs] {
        fs::create_dir(dir).unwrap();
        let path = dir.join("m.mailcraft");
        save(&path, &secret_mailbox(3)).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let at = crate::io::INDEX_MAGIC.len();
        bytes[at..at + 4].copy_from_slice(&(INDEX_VERSION - 1).to_le_bytes());
        fs::write(&path, bytes).unwrap();
    }
    fs::write(beside(&theirs.join("m.mailcraft"), ".before-0.1.0"), "theirs").unwrap();
    let path = dir.join("m.mailcraft");
    chosen_anew(&path);
    *lock(&shared(&path).state) = State::default();
    let mut s = session_at(&path);
    touch(&mut s.mailbox);
    let before = all_of(&theirs);
    let (from, aside, to) = (dir.clone(), t.0.join("mail (old)"), theirs.clone());
    BEFORE_KEEPING.set(Some(Box::new(move || {
        if moved_away(&from, &aside) {
            can_link(&to, &from);
        }
    })));
    let saved = save(&path, &s.mailbox);
    assert!(BEFORE_KEEPING.take().is_none(), "it was written whole");
    assert!(all_of(&theirs) == before, "{:?}", files(&theirs));
    if t.0.join("mail (old)").exists() {
        assert!(saved.unwrap_err().contains(ELSEWHERE));
    } else {
        saved.unwrap();
    }
}

/// A save under a new name that fails takes away only what it wrote: not what is in a folder that took the place of
/// that one.
#[test]
fn a_failed_save_as_removes_nothing_from_another_folder() {
    let t = Temp::new("own-failed-save-as");
    let (from, dir, theirs) = (t.file(), t.0.join("new"), t.0.join("theirs"));
    save(&from, &secret_mailbox(2)).unwrap();
    let s = session_at(&from);
    fs::create_dir(&dir).unwrap();
    let kept = beside(&theirs.join("n.mailcraft"), PLAIN_DAV).join("5");
    fs::create_dir_all(&kept).unwrap();
    fs::write(kept.join("a".repeat(64)), "theirs").unwrap();
    let before = all_of(&theirs);
    let (at, aside, to) = (dir.clone(), t.0.join("new (old)"), theirs.clone());
    BEFORE_SAVE.set(Some(Box::new(move || {
        fs::rename(&at, aside).unwrap();
        can_link(&to, &at);
    })));
    assert!(save_new(Some(&from), &dir.join("n.mailcraft"), &s.mailbox).is_err());
    assert!(BEFORE_SAVE.take().is_none());
    assert!(all_of(&theirs) == before);
}

/// Content seen only through a link in the place of one of the folders of two digits isn't there: it isn't let go of
/// from memory, and a copy of the mailbox gets its own.
#[test]
fn content_behind_a_linked_folder_of_two_digits_is_not_there() {
    let t = Temp::new("own-digits");
    let (path, to, elsewhere) = (t.file(), t.0.join("copy.mailcraft"), t.0.join("elsewhere"));
    let mb = secret_mailbox(2);
    save(&path, &mb).unwrap();
    let evicts = || mb.messages.iter().all(|(id, m)| evictable(&KeptNow::of(&path).unwrap(), *id, m).is_some_and(|lean| lean.body.html.is_none()));
    assert!(evicts());
    let named = open(&path).unwrap().mailbox;
    copy_content(&path, &to, &named).unwrap();
    for dir in [blob_dir(&path), blob_dir(&to)] {
        let moved = elsewhere.join(dir.file_name().unwrap());
        fs::create_dir_all(&moved).unwrap();
        for sub in fs::read_dir(&dir).unwrap().map(|e| e.unwrap()).filter(|e| e.file_type().unwrap().is_dir()) {
            fs::rename(sub.path(), moved.join(sub.file_name())).unwrap();
            if !can_link(&moved.join(sub.file_name()), &sub.path()) {
                return;
            }
        }
    }
    assert!(!evicts(), "it can't be read there");
    // (From a whole one: what is wanted there is written into folders of its own.)
    let whole = t.0.join("whole.mailcraft");
    save(&whole, &mb).unwrap();
    assert!(copy_content(&whole, &to, &open(&whole).unwrap().mailbox).unwrap() > 0);
    let (dir, folders) = (blob_dir(&to), Folders::new());
    assert!(kept_on_disk(&named).iter().all(|r| present(&dir, r, &folders)));
}

/// What a look at the disk found out about where a mailbox is is noted only of the place that was looked at: not over
/// one that was noted meanwhile.
#[test]
fn a_look_is_noted_only_of_the_place_it_was_at() {
    let t = Temp::new("own-noted");
    let path = t.file();
    save(&path, &secret_mailbox(1)).unwrap();
    let (id, was) = lock(places()).find(&key_of(&path)).unwrap();
    lock(places()).put(id, Place { real: Some(t.0.join("another")), ..was.clone() });
    instead_of(id, &was, Place { away: Some(t.0.join("found")), ..was.clone() });
    let (_, now) = lock(places()).find(&key_of(&path)).unwrap();
    assert!(now.away.is_none() && now.real == Some(t.0.join("another")));
    instead_of(id, &now, Place { away: Some(t.0.join("found")), ..now.clone() });
    assert_eq!(lock(places()).find(&key_of(&path)).unwrap().1.away, Some(t.0.join("found")));
}

/// Content is let go of from memory only while its own file is there, not a link to one as long.
#[test]
fn content_behind_a_link_is_not_let_go_of() {
    let t = Temp::new("own-evictable");
    let path = t.file();
    let mb = secret_mailbox(1);
    save(&path, &mb).unwrap();
    let (id, m) = mb.messages.iter().next().unwrap();
    let goes = |lean: Message| lean.body.text.is_empty() || lean.body.html.is_none() || lean.attachments.iter().any(|a| a.data.is_empty());
    assert!(evictable(&KeptNow::of(&path).unwrap(), *id, m).is_some_and(goes));
    for (n, (file, _)) in files(&blob_dir(&path)).into_iter().enumerate() {
        let moved = t.0.join(format!("moved-{n}"));
        fs::rename(&file, &moved).unwrap();
        if !link(&moved, &file) {
            return;
        }
    }
    assert!(!evictable(&KeptNow::of(&path).unwrap(), *id, m).is_some_and(goes), "in memory is the only copy that reads");
}

/// How the folder of an open mailbox comes to be another one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Exchanged {
    /// It was a link, which leads elsewhere now.
    Led,
    /// It was moved aside, and a link to another has its name.
    Aside,
    /// It is gone, and a link to another has its name.
    Gone,
    /// It stays: the mailbox file in it was moved aside, and a link to the other mailbox has its name.
    File,
}

/// A mailbox in a folder of its own, open, and that folder exchanged for `theirs`, where a mailbox of that
/// name is (encrypted with `other`, when it is). `None` where no link can be made.
fn exchanged(t: &Temp, how: Exchanged, key: Option<&Sealed>, other: Option<&Sealed>) -> Option<(crate::Session, PathBuf)> {
    let (dir, theirs, disk) = (t.0.join("mail"), t.0.join("theirs"), t.0.join("disk"));
    fs::create_dir(&theirs).unwrap();
    let there = theirs.join("m.mailcraft");
    save(&there, &secret_mailbox(2)).unwrap();
    if let Some(other) = other {
        other.encrypt(&there);
    }
    if how == Exchanged::Led {
        fs::create_dir(&disk).unwrap();
        if !can_link(&disk, &dir) {
            return None;
        }
    } else {
        fs::create_dir(&dir).unwrap();
    }
    let path = dir.join("m.mailcraft");
    save(&path, &secret_mailbox(5)).unwrap();
    if let Some(key) = key {
        key.encrypt(&path);
    }
    let mut s = session_at(&path);
    match how {
        Exchanged::Led => fs::remove_file(&dir).or_else(|_| fs::remove_dir(&dir)).unwrap(),
        Exchanged::Aside => fs::rename(&dir, t.0.join("mail (old)")).unwrap(),
        Exchanged::Gone => fs::remove_dir_all(&dir).unwrap(),
        Exchanged::File => fs::rename(&path, dir.join("m (old).mailcraft")).unwrap(),
    }
    let (to, at) = if how == Exchanged::File { (&there, &path) } else { (&theirs, &dir) };
    if !can_link(to, at) {
        return None;
    }
    touch(&mut s.mailbox);
    s.mailbox_changed();
    assert!(save(&path, &s.mailbox).unwrap_err().contains(ELSEWHERE));
    Some((s, theirs))
}

/// With the folder of an open mailbox exchanged for another, it is kept elsewhere all the same, with all that
/// can still be read, and what can't is said; nothing goes into the other folder.
#[test]
fn a_mailbox_whose_folder_was_exchanged_is_kept_elsewhere() {
    for how in [Exchanged::Led, Exchanged::Aside, Exchanged::Gone] {
        for sealed in [false, true] {
            let why = format!("{how:?}, sealed: {sealed}");
            let t = Temp::new(&format!("own-exchanged-{how:?}-{sealed}"));
            let key = Sealed::new();
            let key = sealed.then_some(&key);
            let Some((mut s, theirs)) = exchanged(&t, how, key, None) else { return };
            let before = snapshot(&theirs);
            let dir = t.0.join("kept");
            fs::create_dir(&dir).unwrap();
            let new = dir.join("new.mailcraft");
            clear_cache();
            // (The other mailbox's two messages have the very header lines of this one's first two: read there, by
            // what they are, when its own folder is gone. Not with the key of an encrypted one.)
            let blocks = blocks_on_disk(&s.mailbox).len().saturating_sub(if sealed { 0 } else { 2 });
            let r = s.run("file.saveAs", &serde_json::json!({"path": new.to_string_lossy()})).unwrap_or_else(|e| panic!("{why}: {e}"));
            // (A folder is found again where it was moved to by what it is, which only Unix tells.)
            let whole = how == Exchanged::Led || (how == Exchanged::Aside && cfg!(unix));
            let missing = r["unavailable"].as_u64().unwrap() as usize;
            assert_eq!(missing == 0, whole, "{why}: {r}");
            assert_eq!(s.path.as_deref(), Some(&*new), "{why}");
            // (Opening counts no header lines: the message is as one read before they were kept.)
            is_whole(&new, &s.mailbox, key, missing.saturating_sub(blocks), &why);
            if sealed {
                assert_nothing_in_the_clear(&dir, &s.mailbox);
            }
            assert!(snapshot(&theirs) == before, "{why}");
        }
    }
}

/// A look into what is at the place of an open encrypted mailbox by then, as for the question an agent's
/// `file.open` asks, takes nothing of its key away, nor gives it another's: its documents and the mailbox kept
/// elsewhere are encrypted with its own.
#[test]
fn a_look_takes_no_key_from_an_open_mailbox() {
    for (how, there) in
        [(Exchanged::Led, false), (Exchanged::Led, true), (Exchanged::Aside, false), (Exchanged::Aside, true), (Exchanged::Gone, false)]
    {
        let why = format!("{how:?}, another encrypted there: {there}");
        let t = Temp::new(&format!("own-key-{how:?}-{there}"));
        let (key, other) = (Sealed::new(), Sealed::new());
        let Some((mut s, theirs)) = exchanged(&t, how, Some(&key), there.then_some(&other)) else { return };
        let path = s.path.clone().unwrap();
        let before = snapshot(&theirs);
        open_to_look(&path).unwrap_or_else(|e| panic!("{why}: {e}"));
        crate::cmd::file::servers_in(&serde_json::json!({"path": path.to_string_lossy()}));
        let _ = convert::left_behind(&path);
        let _ = is_locked(&path);
        assert!(
            crate::cmd::file::servers_in(&serde_json::json!({"path": path.to_string_lossy()})) != "(the file can't be read)",
            "{why}: it can be looked at"
        );
        assert_eq!(sealed_id(&path).unwrap(), Some(key.id), "{why}: it says its own");
        assert!(!convert::removable(&path) && convert::remove_left(&path).is_err() && convert::set_aside(&path).is_err(), "{why}");
        // A document that comes in now.
        crate::dav_raw::Store::open(&path, 5).keep("/cal/a.ics", "\"1\"", SECRETS[0], 0, &HashMap::new);
        crate::dav_raw::settle();
        assert!(snapshot(&theirs) == before, "{why}: nothing is written there");
        let dir = t.0.join("kept");
        fs::create_dir(&dir).unwrap();
        let new = dir.join("new.mailcraft");
        s.run("file.saveAs", &serde_json::json!({"path": new.to_string_lossy()})).unwrap_or_else(|e| panic!("{why}: {e}"));
        assert_eq!(sealed_id(&new).unwrap(), Some(key.id), "{why}");
        for dir in [dir, t.0.join("disk"), t.0.join("mail (old)")] {
            if dir.exists() {
                assert_nothing_in_the_clear(&dir, &s.mailbox);
            }
        }
        assert!(snapshot(&theirs) == before, "{why}");
    }
}

/// A piece of content that is missing is no reason not to keep the rest elsewhere.
#[test]
fn a_mailbox_with_content_missing_is_kept_elsewhere() {
    let t = Temp::new("own-missing");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    let mut s = session_at(&path);
    let blob = files(&blob_dir(&path)).into_iter().map(|(f, _)| f).find(|f| f.file_name().unwrap().len() == 64).unwrap();
    fs::remove_file(blob).unwrap();
    let new = t.0.join("new.mailcraft");
    let r = s.run("file.save", &serde_json::json!({"path": new.to_string_lossy()})).unwrap();
    let missing = r["unavailable"].as_u64().unwrap() as usize;
    assert!(missing > 0);
    is_whole(&new, &s.mailbox, None, missing, "one gone");
}

/// The place of a mailbox saved for the first time is the one that was chosen: a link put there while its
/// content is copied isn't followed.
#[test]
fn a_first_save_follows_no_link_put_there_since() {
    // (Right after the look that found nothing there, or once its content is copied.)
    for (way, early) in ["file.save", "new", "backup"].into_iter().flat_map(|way| [(way, true), (way, false)]) {
        for (sealed, to) in [(false, "a file"), (false, "a mailbox"), (false, "nothing"), (true, "a file"), (true, "a mailbox"), (true, "nothing")] {
            let why = format!("{way}, sealed: {sealed}, to {to}, early: {early}");
            let t = Temp::new(&format!("own-first-{way}-{sealed}-{}-{early}", to.len()));
            let path = t.file();
            save(&path, &secret_mailbox(4)).unwrap();
            let key = Sealed::new();
            if sealed {
                key.encrypt(&path);
            }
            if way == "new" && sealed {
                continue;
            }
            // (`new`: kept in no file yet, with everything in memory.)
            let mut s = if way == "new" { crate::Session::new(secret_mailbox(4)) } else { session_at(&path) };
            let was = s.path.clone();
            let (new, theirs) = (t.0.join("new.mailcraft"), t.0.join("theirs"));
            match to {
                "a file" => fs::write(&theirs, THEIRS).unwrap(),
                "a mailbox" => drop(save(&theirs, &secret_mailbox(2)).unwrap()),
                _ => {}
            }
            if !can_link(&theirs, &t.0.join("mailbox.mailcraft.probe")) {
                return;
            }
            let before = fs::read(&theirs).ok();
            let (at, lead) = (new.clone(), theirs.clone());
            let hook = if early { &BEFORE_PLACE } else { &BEFORE_SAVE };
            hook.set(Some(Box::new(move || assert!(link(&lead, &at)))));
            let done = match way {
                "file.save" | "new" => s.run("file.save", &serde_json::json!({"path": new.to_string_lossy()})).map(|_| ()).map_err(|e| e.to_string()),
                _ => save_copy(&path, &new, &s.mailbox).map(|_| ()),
            };
            assert!(hook.take().is_none(), "{why}: it was saved");
            assert!(fs::read(&theirs).ok() == before, "{why}: {done:?}");
            assert!(!beside(&theirs, PLAIN).exists() || to == "a mailbox", "{why}");
            // (Refused, or the link was replaced in the place that was chosen.)
            if done.is_ok() {
                assert!(fs::symlink_metadata(&new).unwrap().is_file(), "{why}");
            } else {
                assert_eq!(s.path, was, "{why}: it stays where it was");
                touch(&mut s.mailbox);
                if let Some(was) = was {
                    save(&was, &s.mailbox).unwrap();
                }
            }
        }
    }
}

/// A mailbox begun at a name where nothing was is kept at that very name, whatever a second look would find.
#[test]
fn a_mailbox_is_begun_at_the_name_itself() {
    for there in [false, true] {
        let t = Temp::new(&format!("own-begun-{there}"));
        let path = t.file();
        let Some(theirs) = linked(&t, &path, there) else { return };
        begin_at(&path);
        let _ = save(&path, &secret_mailbox(2));
        untouched(&theirs, there, "begun");
    }
}

/// Nothing is saved where a link leads to nothing, by a name its owner gave either.
#[test]
fn nothing_is_saved_where_a_link_leads_to_nothing() {
    for command in ["file.save", "file.saveAs"] {
        let t = Temp::new(&format!("own-nowhere-{command}"));
        let path = t.file();
        save(&path, &secret_mailbox(3)).unwrap();
        let mut s = session_at(&path);
        let (new, nowhere) = (t.0.join("new.mailcraft"), t.0.join("nowhere"));
        if !can_link(&nowhere, &new) {
            return;
        }
        let said = s.run(command, &serde_json::json!({"path": new.to_string_lossy()})).unwrap_err().to_string();
        assert!(said.contains("nowhere") && !nowhere.exists() && s.path.as_deref() == Some(&*path), "{command}: {said}");
        assert!(!beside(&new, PLAIN).exists() && !beside(&nowhere, PLAIN).exists());
    }
}

/// A one-file copy can have the name of an encrypted mailbox that was there in this run and is gone.
#[test]
fn a_copy_takes_the_name_of_an_encrypted_mailbox_that_is_gone() {
    let t = Temp::new("own-gone-sealed");
    let (path, old) = (t.file(), t.0.join("old.mailcraft"));
    save(&path, &secret_mailbox(3)).unwrap();
    save(&old, &secret_mailbox(2)).unwrap();
    Sealed::new().encrypt(&old);
    left(&old);
    let mut s = session_at(&path);
    let to = serde_json::json!({"path": old.to_string_lossy()});
    assert!(s.run("file.saveAs", &to).unwrap_err().to_string().contains("encrypted mailbox is kept there"));
    // (With what says that an encrypted one was there: beside that, a file in the clear is asked about first.)
    fs::remove_file(&old).unwrap();
    fs::remove_file(beside(&old, convert::NOTE)).unwrap();
    fs::remove_dir_all(beside(&old, seal::FOLDER)).unwrap();
    s.run("file.saveAs", &to).unwrap();
    assert_eq!((sealed_id(&old).unwrap(), open(&old).unwrap().mailbox.messages.len()), (None, 3));
}

/// A move that fails leaves nothing at the new place, the documents that went ahead of it included.
#[cfg(unix)]
#[test]
fn a_move_that_fails_leaves_no_documents_behind() {
    for sealed in [false, true] {
        let t = Temp::new(&format!("own-half-{sealed}"));
        let path = t.file();
        save(&path, &secret_mailbox(3)).unwrap();
        let documents = beside(&path, PLAIN_DAV).join("5");
        fs::create_dir_all(&documents).unwrap();
        fs::write(documents.join("a".repeat(64)), "0\ndocument").unwrap();
        if sealed {
            Sealed::new().encrypt(&path);
        }
        let mut s = session_at(&path);
        let before = files(&t.0).len();
        // (So long a name that what is beside the file fits, and what the file is first written as doesn't.)
        let new = t.0.join(format!("{}.mailcraft", "n".repeat(230)));
        assert!(s.run("file.save", &serde_json::json!({"path": new.to_string_lossy()})).is_err());
        assert_eq!(files(&t.0).len(), before);
        for end in [PLAIN, PLAIN_DAV, seal::FOLDER, SEALED_DAV] {
            assert!(!beside(&new, end).exists(), "sealed: {sealed}: {end}");
        }
    }
}

/// The folder above is looked through once for one that was moved, until something in it changes.
#[cfg(unix)]
#[test]
fn a_folder_that_isn_t_found_is_not_looked_for_at_every_question() {
    for t in Temp::either_way("own-sought") {
        let Some((s, _)) = exchanged(&t, Exchanged::Aside, None, None) else { return };
        let (path, moved) = (s.path.clone().unwrap(), t.0.join("mail (old)"));
        let away = t.0.join("theirs/away");
        fs::rename(&moved, &away).unwrap();
        let long_ago = |dir: &Path| fs::File::open(dir).unwrap().set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
        long_ago(&t.0);
        let before = SOUGHT.get();
        for _ in 0..5 {
            assert!(is_elsewhere(&path) && out_of_reach(&path));
        }
        assert_eq!(SOUGHT.get() - before, 1);
        // Back again, beside its old place.
        fs::rename(&away, &moved).unwrap();
        assert!(away_at(&path).is_some_and(|at| at.starts_with(fs::canonicalize(&moved).unwrap())));
    }
}

/// A look through the folder above that didn't work says nothing of what is there.
#[cfg(unix)]
#[test]
fn a_look_that_fails_is_not_remembered() {
    use std::os::unix::fs::PermissionsExt as _;
    for t in Temp::either_way("own-unlisted") {
        let Some((s, _)) = exchanged(&t, Exchanged::Aside, None, None) else { return };
        let (path, moved) = (s.path.clone().unwrap(), t.0.join("mail (old)"));
        // (Nothing is known of where it is yet.)
        let place = take_place(&path).unwrap();
        lock(places()).add(Place { away: None, sought: None, ..place });
        fs::File::open(&t.0).unwrap().set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
        let mode = |mode| fs::set_permissions(&t.0, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o300);
        let listed = fs::read_dir(&t.0).is_ok();
        let found = away_at(&path);
        mode(0o700);
        assert!(listed || found.is_none(), "(who may list any folder shows nothing here)");
        assert!(away_at(&path).is_some_and(|at| at.starts_with(fs::canonicalize(&moved).unwrap())));
    }
}

/// A copy of the mailbox at `from` with its content in folders of its own, as a backup that was opened and saved
/// since has it; how many pieces are missing from it.
pub(super) fn copy_with_folders(from: &Path, to: &Path, mailbox: &Mailbox) -> Result<usize, String> {
    let missing = save_new(Some(from), to, mailbox)?.1;
    chosen_anew(to);
    Ok(missing)
}

/// A plain mailbox with a backup beside it, all of its content outside its file: the mailbox and the backup.
fn backed_up(t: &Temp, mb: &Mailbox) -> (PathBuf, PathBuf) {
    let path = t.file();
    save(&path, mb).unwrap();
    let documents = beside(&path, PLAIN_DAV).join("5");
    fs::create_dir_all(&documents).unwrap();
    fs::write(documents.join("a".repeat(64)), "0\ndocument").unwrap();
    let backup = crate::cmd::graph_switch::backup_path(&path, "2026-10-16").unwrap();
    copy_with_folders(&path, &backup, &open(&path).unwrap().mailbox).unwrap();
    (path, backup)
}

/// The folders of a backup go only with its file: once that was moved or renamed, whenever that was after its
/// owner agreed, they stay with all that is in them, and are told.
#[test]
fn the_folders_of_a_backup_that_was_moved_stay() {
    for when in ["after the page", "before the switch", "after it", "before what was cut short is finished"] {
        for renamed in [false, true] {
            let why = format!("{when}, renamed: {renamed}");
            let t = Temp::new(&format!("own-backup-moved-{}-{renamed}", when.len()));
            let (path, backup) = backed_up(&t, &secret_mailbox(4));
            let folders = [beside(&backup, PLAIN), beside(&backup, PLAIN_DAV)];
            let there = |dir: &PathBuf| files(dir).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
            let before = folders.each_ref().map(there);
            assert!(before.iter().all(|files| !files.is_empty()));
            fs::create_dir(t.0.join("safe")).unwrap();
            let to = if renamed { t.0.join("kept.mailcraft") } else { t.0.join("safe").join(backup.file_name().unwrap()) };
            let (agreed, key) = (shown(&path), Sealed::new());
            let (from, at) = (backup.clone(), to.clone());
            let moves = move || fs::rename(&from, &at).unwrap();
            let turn_on = || convert::encrypt(&path, key.id, &key.key, &agreed, &ConvertProgress::default());
            let left = match when {
                "after the page" => {
                    moves();
                    turn_on().unwrap().left
                }
                "before the switch" => {
                    convert::BEFORE_SWITCH.set(Some(Box::new(moves)));
                    turn_on().unwrap().left
                }
                "after it" => {
                    convert::WHILE_REMOVING.set(Some((0, Box::new(moves))));
                    turn_on().unwrap().left
                }
                _ => {
                    STOP_AT.set(7);
                    assert!(turn_on().is_err());
                    STOP_AT.set(0);
                    moves();
                    key.restart(&path);
                    unlock(&path, &key.key).unwrap();
                    convert::remove_left(&path).unwrap();
                    assert!(!convert::unfinished(&path), "{why}");
                    convert::in_the_clear(&path)
                }
            };
            assert!(folders.each_ref().map(there) == before, "{why}: nothing in them went");
            assert!(to.exists() && folders.iter().all(|dir| left.contains(dir)), "{why}: {left:?}");
        }
    }
}

/// What is in the clear beside a backup that is itself encrypted may be the only copy: it is told, never offered
/// to be removed.
#[test]
fn a_folder_beside_an_encrypted_backup_is_not_taken_with_it() {
    let t = Temp::new("own-backup-itself-sealed");
    let (path, backup) = backed_up(&t, &secret_mailbox(4));
    let (content, aside) = (beside(&backup, PLAIN), t.0.join("aside"));
    fs::rename(&content, &aside).unwrap();
    fs::remove_file(&backup).unwrap();
    chosen_anew(&backup);
    save(&backup, &secret_mailbox(2)).unwrap();
    Sealed::new().encrypt(&backup);
    left(&backup);
    fs::rename(&aside, &content).unwrap();
    let before = snapshot(&content);
    assert!(!convert::plain_copies(&path).iter().any(|p| p.starts_with(&content) || *p == backup));
    let left = Sealed::new().encrypt(&path).left;
    assert!(left.contains(&content) && snapshot(&content) == before && backup.exists(), "{left:?}");
}

/// An encrypted copy kept as "unsaved" needs the mailbox's key as any other does.
#[test]
fn an_encrypted_unsaved_copy_needs_the_key() {
    let t = Temp::new("own-unsaved-key");
    let path = t.file();
    save(&path, &secret_mailbox(3)).unwrap();
    Sealed::new().encrypt(&path);
    save_elsewhere(Some(&path), &t.0.join("mailbox unsaved 17.mailcraft"), &open(&path).unwrap().mailbox).unwrap();
    convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap();
    assert!(convert::sealed_copy_remains(&path) && convert::sealed_remains(&path));
}

/// Turning encryption on takes the backup its owner agreed to lose with all that is beside it; a copy kept as
/// "unsaved" stays, and is told.
#[test]
fn a_backup_goes_whole_when_encryption_is_turned_on() {
    let t = Temp::new("own-backup-sealed");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let documents = beside(&path, PLAIN_DAV).join("5");
    fs::create_dir_all(&documents).unwrap();
    fs::write(documents.join("a".repeat(64)), format!("0\n{}", SECRETS[6])).unwrap();
    let backup = crate::cmd::graph_switch::backup_path(&path, "2026-10-16").unwrap();
    copy_with_folders(&path, &backup, &open(&path).unwrap().mailbox).unwrap();
    let parts = [backup.clone(), beside(&backup, PLAIN), beside(&backup, PLAIN_DAV)];
    let shown = convert::plain_copies(&path);
    assert!(parts.iter().all(|part| part.exists() && shown.contains(part)), "{shown:?}");
    let key = Sealed::new();
    let done = key.encrypt(&path);
    assert_eq!(done.left, Vec::<PathBuf>::new());
    assert_nothing_in_the_clear(&t.0, &mb);
    convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap();
    let mut s = session_at(&path);
    let kept = t.0.join("mailbox unsaved 17.mailcraft");
    save_elsewhere(Some(&path), &kept, &s.mailbox).unwrap();
    touch(&mut s.mailbox);
    assert!(!convert::plain_copies(&path).contains(&kept));
    let left = Sealed::new().encrypt(&path).left;
    assert_eq!(left, [kept.clone(), beside(&kept, PLAIN), beside(&kept, PLAIN_DAV)]);
    assert_eq!(open(&kept).unwrap().unavailable, 0);
}

/// For a name MailCraft picks by itself a link is something that is there, also one that leads nowhere.
#[test]
fn a_link_that_leads_nowhere_is_no_free_name() {
    let t = Temp::new("own-free");
    let path = t.file();
    let name = |n: u32| {
        crate::cmd::graph_switch::backup_path(&path, "2026-10-16").filter(|p| n == 0 || *p != t.0.join("mailbox (backup 2026-10-16).mailcraft"))
    };
    let first = name(0).unwrap();
    if !can_link(&t.0.join("nowhere"), &first) {
        return;
    }
    assert!(!nothing_at(&first));
    assert!(name(0).is_some_and(|p| p != first));
    save(&path, &secret_mailbox(2)).unwrap();
    assert!(save_copy(&path, &first, &open(&path).unwrap().mailbox).is_err());
    assert!(!t.0.join("nowhere").exists());
}

/// A mailbox kept elsewhere never takes the place of another encrypted one, nor its key.
#[test]
fn a_mailbox_kept_elsewhere_takes_no_other_encrypted_ones_place() {
    for sealed in [false, true] {
        let t = Temp::new(&format!("own-other-{sealed}"));
        let path = t.file();
        save(&path, &secret_mailbox(3)).unwrap();
        let (key, other) = (Sealed::new(), Sealed::new());
        if sealed {
            key.encrypt(&path);
        }
        let theirs = t.0.join("theirs.mailcraft");
        save(&theirs, &secret_mailbox(2)).unwrap();
        other.encrypt(&theirs);
        let before = around(&t.0);
        let mut s = session_at(&path);
        let to = serde_json::json!({"path": theirs.to_string_lossy()});
        assert!(s.run("file.save", &to).unwrap_err().to_string().contains("encrypted mailbox is kept there"), "sealed: {sealed}");
        assert!(around(&t.0) == before && s.path.as_deref() == Some(&*path));
        // Gone since, it leaves no key behind for the one that comes to its name.
        fs::remove_file(&theirs).unwrap();
        fs::remove_dir_all(beside(&theirs, seal::FOLDER)).unwrap();
        s.run("file.save", &to).unwrap();
        assert_eq!(sealed_id(&theirs).unwrap(), sealed.then_some(key.id));
    }
}

/// With nothing to save, another mailbox can be opened and a new one begun wherever the open one's name leads.
#[test]
fn a_mailbox_with_nothing_to_save_gives_way() {
    for command in ["file.new", "file.open"] {
        let t = Temp::new(&format!("own-way-{command}"));
        let Some((mut s, theirs)) = exchanged(&t, Exchanged::Aside, None, None) else { return };
        let path = s.path.clone().unwrap();
        let document = theirs.join("m.mailcraft.dav/5").join("a".repeat(64));
        fs::create_dir_all(document.parent().unwrap()).unwrap();
        fs::write(&document, "0\ntheirs").unwrap();
        shared(&path).followed.store(true, Ordering::Relaxed);
        let params = serde_json::json!({"path": path.to_string_lossy()});
        s.dirty = true;
        assert!(s.run(command, &params).unwrap_err().to_string().contains(ELSEWHERE), "{command}: not with changes to lose");
        s.dirty = false;
        let before = snapshot(&theirs);
        s.run(command, &params).unwrap();
        if command == "file.open" {
            assert_eq!(s.mailbox.messages.len(), 2, "the one there now");
            touch(&mut s.mailbox);
            save(&path, &s.mailbox).unwrap();
        } else {
            assert!(snapshot(&theirs) == before);
        }
        crate::dav_raw::settle();
        assert_eq!(fs::read(&document).unwrap(), b"0\ntheirs", "{command}: its documents");
    }
}

/// A folder that was moved and has a link where it was is the same folder: the mailbox in it is saved.
#[cfg(unix)]
#[test]
fn a_folder_that_was_moved_with_a_link_left_behind_is_its_own() {
    for sealed in [false, true] {
        let t = Temp::new(&format!("own-moved-{sealed}"));
        let (dir, disk) = (t.0.join("mail"), t.0.join("disk"));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&disk).unwrap();
        let path = dir.join("m.mailcraft");
        save(&path, &secret_mailbox(4)).unwrap();
        let key = Sealed::new();
        if sealed {
            key.encrypt(&path);
        }
        let mut s = session_at(&path);
        fs::rename(&dir, disk.join("mail")).unwrap();
        assert!(link(&disk.join("mail"), &dir));
        touch(&mut s.mailbox);
        save(&path, &s.mailbox).unwrap();
        is_whole(&disk.join("mail/m.mailcraft"), &s.mailbox, sealed.then_some(&key), 0, "moved");
        // (And its encryption can be changed there.)
        if sealed {
            convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap();
            touch(&mut s.mailbox);
            save(&path, &s.mailbox).unwrap();
            assert_eq!(sealed_id(&path).unwrap(), None);
        }
    }
}

/// Nothing beside a link's own name is moved beside a file that isn't a mailbox.
#[test]
fn what_is_beside_a_link_stays_when_no_mailbox_is_at_its_end() {
    let t = Temp::new("own-not-one");
    let (path, theirs) = (t.file(), t.0.join("theirs"));
    fs::write(&theirs, THEIRS).unwrap();
    if !can_link(&theirs, &path) {
        return;
    }
    fs::create_dir_all(beside(&path, PLAIN_DAV).join("5")).unwrap();
    assert!(open(&path).is_err());
    assert!(beside(&path, PLAIN_DAV).exists() && !beside(&theirs, PLAIN_DAV).exists());
}

/// What is kept aside is a copy of the mailbox file, never of what a link in its place leads to.
#[test]
fn a_copy_kept_aside_is_never_read_through_a_link() {
    let t = Temp::new("own-aside");
    let (path, theirs) = (t.file(), t.0.join("theirs"));
    fs::write(&theirs, THEIRS).unwrap();
    if !can_link(&theirs, &path) {
        return;
    }
    let (part, kept) = (t.0.join("part"), t.0.join("kept"));
    assert!(crate::store_before::copy(&path, &part, &kept).is_err());
    assert!(!kept.exists());
}

/// A way a mailbox is written, by the name `crates/engine/tests/deleting_sites.rs` lists its calls under, and
/// where it goes: to its own place, or to the new one it is given.
type Way = (&'static str, bool, fn(&mut crate::Session, &Path, &Path) -> Result<PathBuf, String>);

fn run(s: &mut crate::Session, command: &str, v: serde_json::Value) -> Result<(), String> {
    s.run(command, &v).map(|_| ()).map_err(|e| e.to_string())
}

const WAYS: &[Way] = &[
    ("save", true, |s, path, _| save(path, &s.mailbox).map(|_| path.into())),
    ("file.save", true, |s, path, _| run(s, "file.save", serde_json::json!({})).map(|()| path.into())),
    ("saver", true, |s, path, _| {
        let saver = Saver::spawn(|| {}).unwrap();
        saver.submit(path, &s.mailbox, 1);
        saver.flush();
        saver.reports().into_iter().last().unwrap().result.map(|_| path.into())
    }),
    ("before another", true, |s, path, _| {
        (s.dirty, s.path) = (true, Some(path.into()));
        shared(path).followed.store(true, Ordering::Relaxed);
        run(s, "file.new", serde_json::json!({})).map(|()| path.into())
    }),
    ("elsewhere", false, |s, _, new| run(s, "file.save", serde_json::json!({"path": new})).map(|()| new.into())),
    ("save as", false, |s, _, new| run(s, "file.saveAs", serde_json::json!({"path": new})).map(|()| new.into())),
    ("unsaved", false, |s, _, new| crate::cmd::file::keep_unsaved(s, new.parent()).map(|(at, ..)| at)),
    ("backup", false, |s, path, new| save_copy(path, new, &s.mailbox).map(|_| new.into())),
];

/// Whatever way a mailbox is written, it lands in its own place or the new one it was given, encrypted as it
/// was and with its own key (but for the one-file copy its owner makes of an encrypted one, `file.saveAs`);
/// with its folder exchanged for another's nothing goes there.
#[test]
fn every_way_a_mailbox_is_written_lands_in_its_place() {
    for (name, own, write) in WAYS {
        for sealed in [false, true] {
            for how in [None, Some(Exchanged::Led), Some(Exchanged::Aside), Some(Exchanged::Gone)] {
                for there in [false, true] {
                    let why = format!("{name}, sealed: {sealed}, {how:?}, another encrypted there: {there}");
                    let t = Temp::new(&format!("own-ways-{}-{sealed}-{how:?}-{there}", name.replace(' ', "-")));
                    let (key, other) = (Sealed::new(), Sealed::new());
                    let mine = sealed.then_some(&key);
                    let (mut s, theirs) = match how {
                        None => {
                            let path = t.file();
                            save(&path, &secret_mailbox(5)).unwrap();
                            if sealed {
                                key.encrypt(&path);
                            }
                            let mut s = session_at(&path);
                            touch(&mut s.mailbox);
                            s.mailbox_changed();
                            fs::create_dir(t.0.join("theirs")).unwrap();
                            (s, t.0.join("theirs"))
                        }
                        Some(how) => match exchanged(&t, how, mine, there.then_some(&other)) {
                            Some(it) => it,
                            None => return,
                        },
                    };
                    let documents = theirs.join("m.mailcraft.dav/5");
                    fs::create_dir_all(&documents).unwrap();
                    fs::write(documents.join("a".repeat(64)), "0\ntheirs").unwrap();
                    let (path, before, mb) = (s.path.clone().unwrap(), snapshot(&theirs), s.mailbox.clone());
                    fs::create_dir(t.0.join("new")).unwrap();
                    let new = t.0.join("new").join("new.mailcraft");
                    let done = write(&mut s, &path, &new);
                    assert!(snapshot(&theirs) == before, "{why}");
                    // (What was in the folder that is gone is missing; nothing else is.)
                    let whole = how != Some(Exchanged::Gone) && (cfg!(unix) || how != Some(Exchanged::Aside));
                    if *name == "backup" && !whole {
                        // A backup that would lack anything isn't made, and leaves nothing.
                        assert!(done.is_err() && nothing_at(&new), "{why}: {done:?}");
                        continue;
                    }
                    if *own && how.is_some() {
                        assert!(done.unwrap_err().contains(ELSEWHERE), "{why}");
                        // (What removes MailCraft's data keeps this key.)
                        assert_eq!(out_of_sight(&path), Some(mine.map(|k| k.id)), "{why}");
                        continue;
                    }
                    let at = done.unwrap_or_else(|e| panic!("{why}: {e}"));
                    let real = fs::canonicalize(at.parent().unwrap()).unwrap();
                    let unsaved_beside =
                        *name == "unsaved" && how != Some(Exchanged::Gone) && how.is_some() && (cfg!(unix) || how == Some(Exchanged::Led));
                    let at_home = *own || unsaved_beside;
                    assert_eq!(real == fs::canonicalize(new.parent().unwrap()).unwrap(), !at_home, "{why}: {}", at.display());
                    chosen_anew(&at);
                    clear_cache();
                    let one_file = *name == "save as" && how.is_none();
                    assert_eq!(sealed_id(&at).unwrap(), mine.filter(|_| !one_file).map(|k| k.id), "{why}: its key");
                    if sealed && !one_file {
                        assert_nothing_in_the_clear(&real, &mb);
                    }
                    let mut opened = open(&at).unwrap();
                    assert_eq!(opened.mailbox.messages.len(), mb.messages.len(), "{why}");
                    if whole {
                        assert_eq!(opened.unavailable, 0, "{why}");
                        load_all(&at, &mut opened.mailbox).unwrap_or_else(|e| panic!("{why}: {e}"));
                    }
                    let content =
                        |m: &Arc<Message>| !m.body.text.is_empty() && m.body.html.is_some() && m.attachments.iter().all(|a| !a.data.is_empty());
                    assert_eq!(opened.mailbox.messages.values().all(content), whole, "{why}: its content");
                    if how.is_some() {
                        // The one there now, opened by the same name, keeps all that is its own.
                        open(&path).unwrap_or_else(|e| panic!("{why}: {e}"));
                        assert!(snapshot(&theirs) == before, "{why}: opened by the same name");
                    } else if *name == "backup" && !sealed {
                        // Encrypted after a backup was made beside it, it leaves nothing in the clear.
                        let _ = fs::remove_dir_all(t.0.join("new"));
                        save_copy(&path, &crate::cmd::graph_switch::backup_path(&path, "2026-10-16").unwrap(), &mb).unwrap();
                        key.encrypt(&path);
                        assert_nothing_in_the_clear(&t.0, &mb);
                    }
                }
            }
        }
    }
}

/// A mailbox has several names, and none is lost when its folder is moved with a link left behind: with that link
/// turned to another folder, none of them leads there, whichever was asked in between.
#[cfg(unix)]
#[test]
fn a_mailbox_keeps_every_name_it_was_opened_by() {
    for sealed in [false, true] {
        for first in [0, 1, 2] {
            for asked in [0, 1, 2] {
                let why = format!("encrypted: {sealed}, asked first by {first}, then by {asked}");
                let name = format!("own-names-kept-{sealed}-{first}-{asked}");
                for t in [Temp::in_memory(&name), Temp::in_memory(&format!("{name}-itself")).below_a_link()] {
                    let (disk, theirs, key) = (t.0.join("disk"), t.0.join("theirs"), Sealed::new());
                    fs::create_dir_all(disk.join("mail")).unwrap();
                    fs::create_dir(&theirs).unwrap();
                    let (real, there) = (disk.join("mail/m.mailcraft"), theirs.join("m.mailcraft"));
                    save(&real, &secret_mailbox(3)).unwrap();
                    save(&there, &secret_mailbox(2)).unwrap();
                    fs::create_dir_all(beside(&there, PLAIN_DAV).join("5")).unwrap();
                    fs::write(beside(&there, PLAIN_DAV).join("5/x"), "theirs").unwrap();
                    if sealed {
                        key.encrypt(&real);
                    }
                    chosen_anew(&real);
                    assert!(link(&disk, &t.0.join("link")));
                    assert!(link(&real, &t.0.join("m.mailcraft")));
                    let path = if first == 2 { t.0.join("m.mailcraft") } else { t.0.join("link/mail/m.mailcraft") };
                    let mut s = session_at(&path);
                    let names = [path.clone(), crate::dav_raw::place(&real), settled_at(&path)];
                    for moved in ["mail2", "mail3"] {
                        let is = if moved == "mail2" { "mail" } else { "mail2" };
                        fs::rename(disk.join(is), disk.join(moved)).unwrap();
                        let _ = fs::remove_file(disk.join("mail"));
                        assert!(link(&disk.join(moved), &disk.join("mail")));
                        assert!(!is_elsewhere(&names[first]), "{why}");
                    }
                    fs::remove_file(disk.join("mail")).unwrap();
                    assert!(link(&theirs, &disk.join("mail")));
                    let before = all_of(&theirs);
                    touch(&mut s.mailbox);
                    assert!(save(&path, &s.mailbox).unwrap_err().contains(ELSEWHERE), "{why}");
                    let mut words = crate::words::Words::open(&names[asked], s.mailbox.messages.values().cloned().collect());
                    words.wait();
                    crate::dav_raw::drop_all(&names[asked], 5);
                    crate::dav_raw::settle();
                    drop(words);
                    assert!(all_of(&theirs) == before && names.iter().all(|name| is_elsewhere(name)), "{why}");
                }
            }
        }
    }
}

/// A mailbox begun while its folder isn't there yet is that very file once the folder is: neither what a link at its
/// name leads to, nor what one at its folder's does.
#[cfg(unix)]
#[test]
fn a_mailbox_begun_before_its_folder_follows_no_link_put_there_since() {
    for at in ["nothing", "the file", "the folder"] {
        let t = Temp::new(&format!("own-begun-{}", at.len()));
        let (theirs, folder) = (t.0.join("theirs"), t.0.join("new/mail"));
        fs::create_dir(&theirs).unwrap();
        save(&theirs.join("m.mailcraft"), &mailbox(2)).unwrap();
        let (path, before) = (folder.join("m.mailcraft"), all_of(&theirs));
        begin_at(&path);
        assert!(!is_elsewhere(&path));
        assert!(save(&path, &mailbox(3)).is_err(), "there is no folder");
        match at {
            "the file" => {
                fs::create_dir_all(&folder).unwrap();
                assert!(link(&theirs.join("m.mailcraft"), &path));
            }
            "the folder" => {
                fs::create_dir(t.0.join("new")).unwrap();
                assert!(link(&theirs, &folder));
            }
            _ => fs::create_dir_all(&folder).unwrap(),
        }
        let saved = save(&path, &mailbox(3));
        assert!(all_of(&theirs) == before, "a link at {at}");
        assert_eq!(saved.is_ok(), at == "nothing", "a link at {at}");
        if saved.is_ok() {
            // From then on it is known as any other is.
            fs::rename(&folder, t.0.join("new/aside")).unwrap();
            assert!(link(&theirs, &folder) && is_elsewhere(&path));
        }
    }
}

/// Another folder with the very name of an open mailbox's: the mailbox's own when it was put back from a backup (its
/// own is nowhere beside it), another's when its own is beside it; and while that can't be told, nothing is written.
#[cfg(unix)]
#[test]
fn a_folder_of_the_same_name_is_the_mailboxs_own_only_when_its_own_is_not_beside_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let t = Temp::new("own-replaced");
    let (dir, aside, far) = (t.0.join("up/mail"), t.0.join("up/old"), t.0.join("far"));
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(&far).unwrap();
    let path = dir.join("m.mailcraft");
    save(&path, &mailbox(3)).unwrap();
    let copy = |from: &Path, to: &Path| {
        for (file, bytes) in all_of(from) {
            let to = to.join(file.strip_prefix(from).unwrap_or(&file));
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::write(to, bytes).unwrap();
        }
    };
    let mut s = session_at(&path);
    // Put back from a backup.
    fs::rename(&dir, far.join("1")).unwrap();
    copy(&far.join("1"), &dir);
    touch(&mut s.mailbox);
    save(&path, &s.mailbox).unwrap();
    assert_eq!(open(&path).unwrap().unavailable, 0);
    // Its own is beside it, but the folder they are in can't be listed.
    let mut s = session_at(&path);
    fs::rename(&dir, &aside).unwrap();
    copy(&aside, &dir);
    let before = all_of(&dir);
    let mode = |mode| fs::set_permissions(t.0.join("up"), fs::Permissions::from_mode(mode)).unwrap();
    mode(0o300);
    let listed = fs::read_dir(t.0.join("up")).is_ok();
    touch(&mut s.mailbox);
    let saved = save(&path, &s.mailbox);
    mode(0o700);
    assert!(saved.unwrap_err().contains(ELSEWHERE), "(listed: {listed})");
    assert!(all_of(&dir) == before);
    // Once it can be, it is found; and stays another's when its own is gone after that.
    assert_eq!(away_at(&path), Some(fs::canonicalize(&aside).unwrap().join("m.mailcraft")));
    fs::rename(&aside, far.join("2")).unwrap();
    assert!(save(&path, &s.mailbox).unwrap_err().contains(ELSEWHERE));
    assert!(all_of(&dir) == before);
    // Its own back in its place: all is well again.
    fs::remove_dir_all(&dir).unwrap();
    fs::rename(far.join("2"), &dir).unwrap();
    save(&path, &s.mailbox).unwrap();
}

/// A copy that isn't made, for something is at its name, takes nothing away of what is known of the mailbox there.
#[cfg(unix)]
#[test]
fn a_copy_that_is_refused_forgets_no_open_mailbox() {
    let t = Temp::new("own-copy-refused");
    let (dir, theirs) = (t.0.join("mail"), t.0.join("theirs"));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&theirs).unwrap();
    let (path, from) = (dir.join("m.mailcraft"), t.0.join("from.mailcraft"));
    save(&path, &mailbox(3)).unwrap();
    save(&from, &mailbox(2)).unwrap();
    let _s = session_at(&path);
    assert!(save_copy(&from, &path, &mailbox(2)).is_err());
    fs::rename(&dir, t.0.join("aside")).unwrap();
    assert!(link(&theirs, &dir));
    assert!(is_elsewhere(&path));
}

/// A mailbox saved whole by a second name of the one that is open is open by that name from then on.
#[cfg(unix)]
#[test]
fn a_mailbox_kept_by_another_of_its_names_is_open_by_that() {
    let t = Temp::new("own-other-name");
    let dir = t.0.join("mail");
    fs::create_dir(&dir).unwrap();
    let (real, by_link) = (dir.join("m.mailcraft"), t.0.join("m.mailcraft"));
    save(&real, &mailbox(3)).unwrap();
    assert!(link(&real, &by_link));
    chosen_anew(&real);
    let _s = session_at(&by_link);
    save_single(&real, &mailbox(2)).unwrap();
    left(&by_link);
    is_kept_at(&real);
    // (So it is found when its folder is moved.)
    fs::rename(&dir, t.0.join("aside")).unwrap();
    fs::create_dir(&dir).unwrap();
    assert_eq!(resolve(&real), fs::canonicalize(t.0.join("aside")).unwrap().join("m.mailcraft"));
}

/// With the folder of a mailbox gone, a document kept for it makes none of its name: that would be taken for it.
#[test]
fn a_document_makes_no_folder_for_a_mailbox_that_is_away() {
    let t = Temp::new("own-no-folder");
    let (dir, far) = (t.0.join("mail"), t.0.join("far"));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&far).unwrap();
    let path = dir.join("m.mailcraft");
    save(&path, &mailbox(3)).unwrap();
    let mut s = session_at(&path);
    fs::rename(&dir, far.join("mail")).unwrap();
    crate::dav_raw::Store::open(&path, 5).keep("/a.ics", "\"1\"", "BEGIN:VCALENDAR", 0, &HashMap::new);
    crate::dav_cards::Cards::open(&path, 5).keep("/a.vcf", "\"1\"", "BEGIN:VCARD");
    crate::dav_raw::settle();
    assert!(!dir.exists());
    touch(&mut s.mailbox);
    assert!(save(&path, &s.mailbox).is_err());
    // (A drive that is back.)
    fs::rename(far.join("mail"), &dir).unwrap();
    save(&path, &s.mailbox).unwrap();
}

/// A folder moved about for ever takes no more than so much memory; past it the mailbox is elsewhere, and no name
/// it had leads to another.
#[cfg(unix)]
#[test]
fn a_mailbox_has_so_many_names_and_no_more() {
    let t = Temp::in_memory("own-many-names");
    let (dir, theirs) = (t.0.join("mail"), t.0.join("theirs"));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&theirs).unwrap();
    let path = dir.join("m.mailcraft");
    save(&path, &mailbox(1)).unwrap();
    let _s = session_at(&path);
    let mut is = dir.clone();
    for n in 0..MAX_NAMES + 50 {
        let to = t.0.join(format!("mail{n}"));
        fs::rename(&is, &to).unwrap();
        let _ = fs::remove_file(&dir);
        assert!(link(&to, &dir));
        is = to;
        let _ = is_elsewhere(&path);
    }
    let names = lock(places()).find(&key_of(&path)).unwrap().1.names.len();
    assert!((MAX_NAMES..MAX_NAMES + 5).contains(&names), "{names}");
    assert!(is_elsewhere(&path) && away_at(&path).is_some_and(|at| at.starts_with(fs::canonicalize(&is).unwrap())));
    fs::remove_file(&dir).unwrap();
    assert!(link(&theirs, &dir) && is_elsewhere(&path));
}

/// Where a mailbox is, is asked before it is read, and again when its folder was moved: a link turned in between is
/// never taken for the place, and what is known stays known.
#[cfg(unix)]
#[test]
fn a_link_turned_in_the_middle_of_a_look_is_not_taken_for_the_place() {
    let relink = |to: &Path, at: &Path| {
        let _ = fs::remove_file(at);
        assert!(link(to, at));
    };
    for to_nothing in [false, true] {
        let t = Temp::new(&format!("own-turned-{to_nothing}"));
        let (dir, moved, theirs, by) = (t.0.join("disk/mail"), t.0.join("disk/mail2"), t.0.join("theirs"), t.0.join("by"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(&theirs).unwrap();
        save(&dir.join("m.mailcraft"), &mailbox(3)).unwrap();
        save(&theirs.join("m.mailcraft"), &mailbox(2)).unwrap();
        chosen_anew(&dir.join("m.mailcraft"));
        chosen_anew(&theirs.join("m.mailcraft"));
        let before = all_of(&theirs);
        relink(&dir, &by);
        let path = by.join("m.mailcraft");
        // As it is opened.
        let (to, at) = (if to_nothing { t.0.join("nothing") } else { theirs.clone() }, by.clone());
        BEFORE_OPENED.set(Some(Box::new(move || relink(&to, &at))));
        let mut mb = open(&path).unwrap().mailbox;
        relink(&theirs, &by);
        assert!(is_elsewhere(&path), "to nothing: {to_nothing}");
        relink(&dir, &by);
        assert!(!is_elsewhere(&path));
        // As its folder is found moved.
        fs::rename(&dir, &moved).unwrap();
        relink(&moved, &by);
        let (to, at) = (if to_nothing { t.0.join("nothing") } else { theirs.clone() }, by.clone());
        BEFORE_MOVED.set(Some(Box::new(move || relink(&to, &at))));
        let _ = is_elsewhere(&path);
        assert!(BEFORE_MOVED.take().is_none());
        relink(&theirs, &by);
        touch(&mut mb);
        assert!(save(&path, &mb).unwrap_err().contains(ELSEWHERE), "to nothing: {to_nothing}");
        assert!(all_of(&theirs) == before);
        relink(&moved, &by);
        save(&path, &mb).unwrap();
    }
}

/// What a change of encryption left when it was cut short before anything was made doesn't stop the next one, also
/// when the mailbox is opened by a link to its file.
#[cfg(unix)]
#[test]
fn a_change_cut_short_at_once_stops_no_later_one_through_a_link() {
    let t = Temp::new("own-cut-short");
    fs::create_dir(t.0.join("mail")).unwrap();
    let (real, path, key) = (t.0.join("mail/m.mailcraft"), t.0.join("m.mailcraft"), Sealed::new());
    save(&real, &secret_mailbox(2)).unwrap();
    assert!(link(&real, &path));
    let _s = session_at(&path);
    fs::write(beside(&real, convert::CONVERTING), b"plain\n").unwrap();
    key.encrypt(&path);
    assert_eq!(sealed_id(&path).unwrap(), Some(key.id));
}

/// In a folder with very many others (a temporary one), one put back from a backup is told from another's all the same.
#[cfg(unix)]
#[test]
fn a_folder_among_very_many_is_told_from_another() {
    let t = Temp::in_memory("own-among-many");
    let (up, far) = (t.0.join("up"), t.0.join("far"));
    let dir = up.join("mail");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(&far).unwrap();
    for n in 0..MAX_BESIDE + 500 {
        fs::create_dir(up.join(format!("d{n}"))).unwrap();
    }
    let path = dir.join("m.mailcraft");
    save(&path, &mailbox(1)).unwrap();
    let mut mb = open(&path).unwrap().mailbox;
    let put_back = |from: &Path| {
        fs::create_dir(&dir).unwrap();
        fs::copy(from.join("m.mailcraft"), &path).unwrap();
    };
    fs::rename(&dir, far.join("1")).unwrap();
    put_back(&far.join("1"));
    touch(&mut mb);
    save(&path, &mb).unwrap();
    // Its own beside it: another's, wherever it comes in the list.
    fs::rename(&dir, up.join("aside")).unwrap();
    put_back(&up.join("aside"));
    touch(&mut mb);
    assert!(save(&path, &mb).unwrap_err().contains(ELSEWHERE));
}

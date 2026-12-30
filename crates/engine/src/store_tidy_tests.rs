// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Beside a mailbox whose encryption changed: nothing that may be the only copy of any mail is
//! removed, whatever file is put in the mailbox's place and whichever computer looks; and nothing
//! that stays in the clear goes unsaid.

use super::*;

fn stopped_at(step: u32, run: impl FnOnce() -> Result<convert::Converted, Refused>) {
    STOP_AT.set(step);
    let done = run();
    STOP_AT.set(0);
    assert_eq!(done.unwrap_err().to_string(), STOPPED);
}

fn turn_on(sealed: &Sealed, path: &Path) -> Result<convert::Converted, Refused> {
    convert::encrypt(path, sealed.id, &sealed.key, &shown(path), &ConvertProgress::default())
}

fn turn_off(path: &Path) -> Result<convert::Converted, Refused> {
    convert::decrypt(path, &Lost::default(), &ConvertProgress::default())
}

fn marker(path: &Path) -> PathBuf {
    beside(path, convert::CONVERTING)
}

/// After the switch, with something of the old form that couldn't be removed: another file put in the
/// mailbox's place, or a new mailbox begun there, must not make the encrypted content the one to go.
#[test]
fn a_file_put_in_an_encrypted_mailboxs_place_costs_it_nothing() {
    for (step, newer) in [(7, false), (7, true), (8, false), (10, false)] {
        let t = Temp::new(&format!("tidy-replaced-{step}-{newer}"));
        let path = t.file();
        let mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        let old = fs::read(&path).unwrap();
        let sealed = Sealed::new();
        stopped_at(step, || turn_on(&sealed, &path));
        sealed.restart(&path);
        let encrypted = fs::read(&path).unwrap();
        if newer {
            let elsewhere = Temp::new("tidy-replaced-new");
            save(&elsewhere.file(), &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
            fs::copy(elsewhere.file(), &path).unwrap();
        } else {
            fs::write(&path, &old).unwrap();
        }
        let content = snapshot(&beside(&path, seal::FOLDER));
        assert!(!content.is_empty());
        for _ in 0..2 {
            // (Before the switch was noted, this computer can't tell the old file put back from one
            // that was never switched, and all that it names is still here: it may open.)
            let opened = open_for_window(&path, &OpenProgress::default());
            if step != 10 || newer {
                assert_eq!(opened.err().as_deref(), Some(convert::PLAIN_HERE), "{step} {newer}");
                assert_eq!(snapshot(&beside(&path, seal::FOLDER)), content, "{step} {newer}");
            }
        }
        if step == 10 {
            continue;
        }
        assert!(convert::unfinished(&path) && convert::in_sealed_place(&path), "{step} {newer}");
        // Used all the same, once its owner says so: the encrypted content still stays.
        convert::accept_plain(&path);
        assert!(open_for_window(&path, &OpenProgress::default()).is_ok() && convert::left_alone(&path));
        assert_eq!(snapshot(&beside(&path, seal::FOLDER)), content, "{step} {newer}");
        assert_eq!(turn_on(&Sealed::new(), &path).unwrap_err().to_string(), convert::LEFT_ALONE);
        // And with its own file back, the encrypted mailbox is whole. (What the file in between had is
        // moved aside, not removed: it may have had mail of its own.)
        fs::write(&path, &encrypted).unwrap();
        sealed.restart(&path);
        unlock_with(&path, &sealed).unwrap();
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert_is(&path, &mb);
        let there = beside(&path, PLAIN).exists();
        assert_eq!(convert::remove_left(&path), if there { Err(convert::UNFIT.into()) } else { Ok(Vec::new()) }, "{step} {newer}");
        assert_eq!(beside(&path, PLAIN).exists(), there);
        convert::set_aside(&path).unwrap();
        assert!(convert::left_behind(&path).is_empty());
        assert_is(&path, &mb);
    }
}

/// A folder kept in step between two computers: the second has what the first is still writing, and
/// the old file. Nothing it does may take the new content away from the first.
#[test]
fn another_computer_leaves_a_conversion_under_way_alone() {
    for on in [true, false] {
        for step in 1..=10 {
            let t = Temp::new(&format!("tidy-synced-{on}-{step}"));
            let path = t.file();
            let mb = secret_mailbox(6);
            save(&path, &mb).unwrap();
            let sealed = Sealed::new();
            if !on {
                sealed.encrypt(&path);
            }
            let old = fs::read(&path).unwrap();
            stopped_at(step, || if on { turn_on(&sealed, &path) } else { turn_off(&path) });
            // What the drive brings to the other: copies of all of it; the mailbox file comes last.
            let there = Temp::new(&format!("tidy-synced-to-{on}-{step}"));
            for (file, bytes) in snapshot(&t.0) {
                let to = there.0.join(file.strip_prefix(&t.0).unwrap());
                fs::create_dir_all(to.parent().unwrap()).unwrap();
                fs::write(to, bytes).unwrap();
            }
            let other = there.file();
            fs::write(&other, &old).unwrap();
            let new_form = if on { seal::FOLDER } else { PLAIN };
            let content = snapshot(&beside(&other, new_form));
            if !on {
                unlock_with(&other, &sealed).unwrap();
            }
            let _ = open_for_window(&other, &OpenProgress::default());
            let _ = if on { turn_on(&Sealed::new(), &other) } else { turn_off(&other) };
            assert_eq!(snapshot(&beside(&other, new_form)), content, "{on} {step}");
            assert!(marker(&other).exists(), "{on} {step}");
        }
    }
}

/// The marker and the file agree, but content of the mailbox isn't in its own folder: the other form's
/// may be the only one there is.
#[test]
fn the_old_form_stays_while_the_new_one_is_not_whole() {
    for on in [true, false] {
        let t = Temp::new(&format!("tidy-incomplete-{on}"));
        let path = t.file();
        let mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        stopped_at(7, || if on { turn_on(&sealed, &path) } else { turn_off(&path) });
        sealed.restart(&path);
        if on {
            unlock_with(&path, &sealed).unwrap();
        }
        let html = Ref::of(mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes());
        let piece = blob_path(&blob_dir(&path), &html.hash).unwrap().1;
        let bytes = fs::read(&piece).unwrap();
        fs::remove_file(&piece).unwrap();
        clear_cache();
        let old_form = beside(&path, if on { PLAIN } else { seal::FOLDER });
        let content = snapshot(&old_form);
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert_eq!(snapshot(&old_form), content, "{on}");
        assert_eq!(convert::remove_left(&path).unwrap_err(), convert::UNFIT, "{on}");
        assert_eq!(snapshot(&old_form), content, "{on}");
        fs::write(&piece, bytes).unwrap();
        clear_cache();
        convert::remove_left(&path).unwrap();
        assert!(!old_form.exists() && !convert::unfinished(&path), "{on}");
        assert_is(&path, &mb);
    }
}

/// Anything may be in the marker of a folder that came from elsewhere.
#[test]
fn a_marker_made_up_by_somebody_removes_nothing() {
    let t = Temp::new("tidy-hostile");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let mine = t.0.join("mine.txt");
    fs::write(&mine, "mine").unwrap();
    for text in [
        "sealed\n",
        "plain\nswitched\nundone\n",
        "sealed\nswitched\nrun 00\n",
        "plain\nfrom sealed 00\nto plain 0 zz\nhere x\nrun 1\n",
        "from \nto \nrun \n\u{fffd}copy \n",
    ] {
        for form in [PLAIN, "none"] {
            fs::create_dir_all(beside(&path, form)).unwrap();
            fs::write(beside(&path, form).join("kept"), "kept").unwrap();
        }
        fs::write(marker(&path), format!("{text}copy {}\ncopy ../mine.txt\ncopy mine.txt\n", mine.display())).unwrap();
        let before: Vec<_> = snapshot(&t.0).into_iter().filter(|(f, _)| *f != marker(&path) && *f != beside(&path, convert::NOTE)).collect();
        open_for_window(&path, &OpenProgress::default()).unwrap();
        let after = snapshot(&t.0);
        assert!(before.iter().all(|(f, bytes)| after.get(f) == Some(bytes)), "{text}");
    }
}

/// A file in the clear where an encrypted mailbox was is a question for its owner, and so is no file.
#[test]
fn a_file_in_the_clear_is_not_opened_in_an_encrypted_mailboxs_place() {
    let t = Temp::new("tidy-plain-here");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let old = fs::read(&path).unwrap();
    assert!(!convert::in_sealed_place(&path));
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    assert!(!convert::in_sealed_place(&path));
    fs::remove_file(&path).unwrap();
    assert!(convert::in_sealed_place(&path), "no first start either");
    fs::write(&path, &old).unwrap();
    sealed.restart(&path);
    let before = snapshot(&t.0);
    assert_eq!(open(&path).unwrap_err(), convert::PLAIN_HERE);
    let mut s = Session::new(Mailbox::with_local_account("Nobody", "nobody@example.org"));
    let why = s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap_err().to_string();
    assert!(why.contains(convert::PLAIN_HERE), "{why}");
    assert_eq!(snapshot(&t.0), before);
    convert::accept_plain(&path);
    assert!(open(&path).is_ok() && !convert::in_sealed_place(&path));
}

/// Turned off by its owner, it opens, whatever encrypted copies are kept beside it; and the id its key
/// is kept under is remembered.
#[test]
fn a_mailbox_whose_encryption_was_turned_off_opens_without_a_question() {
    for step in [0, 7, 8, 9, 10] {
        let t = Temp::new(&format!("tidy-off-{step}"));
        let path = t.file();
        let mb = secret_mailbox(4);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        sealed.encrypt(&path);
        fs::copy(&path, t.0.join("mailbox.mailcraft.damaged-17")).unwrap();
        if step == 0 {
            turn_off(&path).unwrap();
        } else {
            stopped_at(step, || turn_off(&path));
        }
        sealed.restart(&path);
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert_is(&path, &mb);
        assert_eq!(convert::earlier_ids(&path), [sealed.id], "{step}");
        if step != 0 {
            convert::remove_left(&path).unwrap();
        }
        assert!(!convert::unfinished(&path) && beside(&path, seal::FOLDER).exists(), "{step}: the copy's content stays");
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert_is(&path, &mb);
        assert_eq!(convert::earlier_ids(&path), [sealed.id], "{step}");
    }
}

/// What couldn't be removed when it was turned off goes later, though the file was written whole since.
#[test]
fn what_stayed_after_turning_it_off_goes_after_more_saves() {
    let t = Temp::new("tidy-off-later");
    let path = t.file();
    let mut mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    UNREMOVABLE.set(true);
    let done = turn_off(&path).unwrap();
    assert!(!done.left.is_empty() && convert::unfinished(&path));
    UNREMOVABLE.set(false);
    read_one(&mut mb, 0);
    assert!(save(&path, &mb).unwrap().compacted);
    sealed.restart(&path);
    open_for_window(&path, &OpenProgress::default()).unwrap();
    assert_eq!(convert::remove_left(&path).unwrap(), Vec::<PathBuf>::new());
    assert!(!convert::unfinished(&path) && !convert::sealed_remains(&path));
    assert_is(&path, &mb);
}

/// A copy that turns up while the mailbox is being converted is as one that was there before.
#[test]
fn a_copy_that_turns_up_during_a_conversion_stops_it() {
    let t = Temp::new("tidy-late-copy");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let late = t.0.join("mailbox.mailcraft.damaged-18");
    let (from, to) = (path.clone(), late.clone());
    convert::BEFORE_SWITCH.set(Some(Box::new(move || assert!(fs::copy(from, to).is_ok()))));
    assert_eq!(turn_on(&Sealed::new(), &path).unwrap_err().to_string(), convert::UNSHOWN);
    assert!(late.exists() && !convert::unfinished(&path) && !beside(&path, seal::FOLDER).exists());
    assert_is(&path, &mb);
}

#[test]
fn which_copies_lean_on_the_mailboxs_folder_is_known() {
    let t = Temp::new("tidy-leaning");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    for (name, leans) in [
        ("mailbox.mailcraft.format1", false),
        ("mailbox (backup 2026-10-16).mailcraft", false),
        ("mailbox.mailcraft.before-0.9.0", true),
        ("mailbox.mailcraft.damaged-17", true),
        ("mailbox.mailcraft.changed-17", true),
    ] {
        assert_eq!(convert::leans_on_folder(&path, &t.0.join(name)), leans, "{name}");
    }
}

/// A copy that begins as an encrypted one does isn't told as being in the clear, damaged or not.
#[test]
fn a_damaged_encrypted_copy_is_not_said_to_be_in_the_clear() {
    let t = Temp::new("tidy-damaged-copy");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    let mut bytes = seal::MAGIC.to_vec();
    bytes.extend([0xff; 40]);
    fs::write(t.0.join("mailbox.mailcraft.damaged-17"), bytes).unwrap();
    assert!(convert::plain_copies(&path).is_empty());
}

/// Every file MailCraft writes beside a mailbox, by the path it is opened by or by a link to it: once
/// it is encrypted, each is gone, encrypted, or told.
#[test]
fn whatever_is_written_beside_a_mailbox_is_encrypted_removed_or_told() {
    for linked in [false, true] {
        for step in [0, 7] {
            let t = Temp::new(&format!("tidy-everything-{linked}-{step}"));
            let real = t.file();
            let mb = secret_mailbox(6);
            save(&real, &mb).unwrap();
            let path = if linked {
                fs::create_dir_all(t.0.join("links")).unwrap();
                let link = t.0.join("links/post.mailcraft");
                if !super::super::link(&real, &link) {
                    continue;
                }
                link
            } else {
                real.clone()
            };
            // As an earlier version left it: documents, a backup and a report beside the link.
            let old_docs = path.with_file_name(format!("{}.dav", path.file_name().unwrap().to_string_lossy()));
            fs::create_dir_all(old_docs.join("7")).unwrap();
            fs::write(old_docs.join("7/old"), SECRETS[6]).unwrap();
            open_for_window(&path, &OpenProgress::default()).unwrap();
            assert_eq!(old_docs.exists(), !linked, "brought beside the file");
            let mut docs = crate::dav_raw::Store::open(&path, 7);
            assert!(docs.keep("/cal/one.ics", "\"1\"", SECRETS[6], 0, &HashMap::new));
            drop(docs);
            crate::dav_raw::settle();
            let (dir, stem) = (path.parent().unwrap(), path.file_stem().unwrap().to_string_lossy().into_owned());
            save_single(&dir.join(format!("{stem} (backup 2026-10-16).mailcraft")), &mb).unwrap();
            let report = dir.join("a import report 2026-10-16T09-00-00Z.txt");
            fs::write(&report, format!("MailCraft: import of the .pst file a.pst \n{}\n", SECRETS[0])).unwrap();
            for aside in ["format1", "damaged-17", "changed-17", "before-0.9.0"] {
                fs::copy(&real, t.0.join(format!("mailbox.mailcraft.{aside}"))).unwrap();
            }
            fs::write(t.0.join("mailbox.mailcraft.1-ab-2.tmp"), SECRETS[2]).unwrap();
            let sealed = Sealed::new();
            assert_eq!(convert::plain_copies(&path).len(), 6, "{linked}");
            if step == 0 {
                assert_eq!(turn_on(&sealed, &path).unwrap().left, Vec::<PathBuf>::new());
            } else {
                stopped_at(step, || turn_on(&sealed, &path));
                open_for_window(&path, &OpenProgress::default()).unwrap();
                convert::remove_left(&path).unwrap();
            }
            assert_nothing_in_the_clear(&t.0, &mb);
            assert_eq!(convert::in_the_clear(&path), Vec::<PathBuf>::new());
            // What is there all the same is told, each time it is looked for.
            fs::write(&report, format!("MailCraft: import of the .pst file a.pst \n{}\n", SECRETS[0])).unwrap();
            save(&dir.join("other.mailcraft"), &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
            assert_eq!(convert::in_the_clear(&path), [report], "{linked} {step}");
        }
    }
}

/// What couldn't be removed is told after a crash as it is after a conversion that ended.
#[test]
fn what_a_tidying_after_a_crash_could_not_remove_is_told() {
    let t = Temp::new("tidy-told");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    let copy = t.0.join("mailbox.mailcraft.format1");
    fs::copy(&path, &copy).unwrap();
    let sealed = Sealed::new();
    stopped_at(7, || turn_on(&sealed, &path));
    UNREMOVABLE.set(true);
    assert!(!convert::remove_left(&path).unwrap().is_empty());
    UNREMOVABLE.set(false);
    let told = convert::in_the_clear(&path);
    assert!(told.contains(&copy) && told.contains(&beside(&path, PLAIN)), "{told:?}");
    let mut s = Session::new(open(&path).unwrap().mailbox);
    s.path = Some(path.clone());
    let said = s.run("file.encryption", &json!({})).unwrap();
    assert_eq!(said["inTheClear"].as_array().map(Vec::len), Some(told.len()), "{said}");
    assert_eq!(convert::remove_left(&path).unwrap(), Vec::<PathBuf>::new());
    assert!(convert::in_the_clear(&path).is_empty() && !convert::unfinished(&path));
}

/// An encrypted mailbox with a body gone still gets the copy made before a switch to Graph.
#[test]
fn a_missing_body_is_no_reason_to_have_no_copy() {
    let t = Temp::new("tidy-backup");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let html = Ref::of(mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes());
    fs::remove_file(blob_path(&blob_dir(&path), &html.hash).unwrap().1).unwrap();
    clear_cache();
    let opened = open_for_window(&path, &OpenProgress::default()).unwrap();
    let copy = t.0.join("mailbox (backup 2026-10-16).mailcraft");
    save_copy(&path, &copy, &opened.mailbox).unwrap();
    assert!(sealed_id(&copy).unwrap().is_some());
    clear_cache();
    let copied = open(&copy).unwrap();
    assert_eq!((copied.unavailable, copied.mailbox.messages.len()), (1, 4));
}

/// Turned off with something that couldn't be removed; the encrypted file comes back, gets new mail,
/// and then the file in the clear is put back: what only the encrypted folder has stays.
#[test]
fn mail_that_came_to_the_encrypted_file_after_turning_it_off_is_not_removed() {
    let t = Temp::new("tidy-off-back");
    let path = t.file();
    let mut mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let (encrypted, folder) = (fs::read(&path).unwrap(), beside(&path, seal::FOLDER));
    let content = snapshot(&folder);
    UNREMOVABLE.set(true);
    turn_off(&path).unwrap();
    UNREMOVABLE.set(false);
    let plain = fs::read(&path).unwrap();
    // It is back with its content, and gets mail.
    for (file, bytes) in &content {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }
    fs::write(&path, encrypted).unwrap();
    sealed.restart(&path);
    unlock_with(&path, &sealed).unwrap();
    open_for_window(&path, &OpenProgress::default()).unwrap();
    let mut new: Message = (**mb.messages.values().next().unwrap()).clone();
    new.id = 0;
    new.body.html = Some(format!("<p>{}</p>", "only here ".repeat(4_000)));
    mb.add_message(new).unwrap();
    save(&path, &mb).unwrap();
    let there = snapshot(&folder);
    assert!(there.len() > content.len());
    fs::write(&path, plain).unwrap();
    sealed.restart(&path);
    // The marker speaks of the file that is back, and yet the folder has mail of its own: the owner is
    // asked, and isn't offered to remove it.
    assert!(convert::in_sealed_place(&path));
    convert::accept_plain(&path);
    for _ in 0..2 {
        let _ = open_for_window(&path, &OpenProgress::default());
        assert!(turn_on(&Sealed::new(), &path).is_err());
        assert!(convert::left_alone(&path) && !convert::removable(&path));
        assert_eq!(convert::remove_left(&path).unwrap_err(), convert::UNFIT);
        assert_eq!(snapshot(&folder), there);
    }
    // Moved aside, it is all there still.
    let moved = convert::set_aside(&path).unwrap();
    assert_eq!(snapshot(&moved[0]).len(), there.len());
    assert!(!convert::unfinished(&path) && convert::sealed_remains(&path));
    // And is told of for as long as it is there.
    assert_eq!(convert::folders_aside(&path), moved);
    fs::remove_dir_all(&moved[0]).unwrap();
    assert!(convert::folders_aside(&path).is_empty());
}

/// A cloud drive puts the old mailbox file back just after the switch, or while its content is being
/// removed: what is still there of it stays, and nobody offers to remove it.
#[test]
fn the_old_file_put_back_while_its_content_goes_keeps_what_is_left() {
    for on in [true, false] {
        for after in [0u32, 1, 2] {
            let t = Temp::new(&format!("tidy-put-back-{on}-{after}"));
            let path = t.file();
            save(&path, &secret_mailbox(6)).unwrap();
            let sealed = Sealed::new();
            if !on {
                sealed.encrypt(&path);
            }
            let folder = beside(&path, if on { PLAIN } else { seal::FOLDER });
            let there = snapshot(&folder);
            assert!(there.len() > 3, "{}", there.len());
            let (old, to) = (fs::read(&path).unwrap(), path.clone());
            convert::WHILE_REMOVING.set(Some((after, Box::new(move || fs::write(to, old).unwrap()))));
            let done = if on { turn_on(&sealed, &path) } else { turn_off(&path) }.unwrap();
            assert!(done.replaced && convert::WHILE_REMOVING.take().is_none(), "{on} {after}");
            assert_eq!(snapshot(&folder).len(), there.len() - after as usize, "{on} {after}");
            assert!(convert::left_alone(&path) && !convert::removable(&path), "{on} {after}");
            assert!(convert::remove_left(&path).is_err());
            assert_eq!(snapshot(&folder).len(), there.len() - after as usize, "{on} {after}");
        }
    }
}

/// The same while the owner has leftovers removed.
#[test]
fn a_file_put_back_while_leftovers_go_stops_that_too() {
    let t = Temp::new("tidy-put-back-later");
    let path = t.file();
    save(&path, &secret_mailbox(6)).unwrap();
    let old = fs::read(&path).unwrap();
    let sealed = Sealed::new();
    UNREMOVABLE.set(true);
    turn_on(&sealed, &path).unwrap();
    UNREMOVABLE.set(false);
    let folder = beside(&path, PLAIN);
    let there = snapshot(&folder).len();
    assert!(convert::removable(&path));
    let to = path.clone();
    convert::WHILE_REMOVING.set(Some((0, Box::new(move || fs::write(to, old).unwrap()))));
    assert_eq!(convert::remove_left(&path).unwrap_err(), convert::REPLACED);
    assert_eq!(snapshot(&folder).len(), there - 1);
    assert!(!convert::removable(&path));
}

/// With nothing that says what a folder is, removing it is refused, and so isn't offered.
#[test]
fn a_folder_nothing_speaks_of_is_not_offered_to_be_removed() {
    let t = Temp::new("tidy-no-marker");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    fs::create_dir_all(beside(&path, seal::FOLDER).join("ab")).unwrap();
    assert!(!convert::left_behind(&path).is_empty() && !convert::removable(&path));
    assert_eq!(convert::remove_left(&path).unwrap_err(), convert::UNFIT);
}

/// The disk is full, or the note can't be written for another reason: the owner's word counts for as long
/// as the program runs, and the folder can be moved out of the way.
#[test]
fn a_note_that_cannot_be_written_locks_nobody_out() {
    let t = Temp::new("tidy-locked-out");
    let path = t.file();
    let mut mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    // (A folder is in its place.)
    let note = beside(&path, convert::NOTE);
    let _ = fs::remove_file(&note);
    fs::create_dir_all(note.join("x")).unwrap();
    UNREMOVABLE.set(true);
    turn_off(&path).unwrap();
    UNREMOVABLE.set(false);
    mb.messages.clear();
    save(&path, &mb).unwrap();
    sealed.restart(&path);
    assert!(convert::in_sealed_place(&path) && open(&path).is_err());
    convert::accept_plain(&path);
    assert!(!convert::in_sealed_place(&path));
    open_for_window(&path, &OpenProgress::default()).unwrap();
    assert_eq!(convert::remove_left(&path).unwrap_err(), convert::UNFIT);
    assert_eq!(convert::set_aside(&path).unwrap().len(), 1);
    sealed.restart(&path);
    assert!(!convert::in_sealed_place(&path) && !convert::unfinished(&path));
    open_for_window(&path, &OpenProgress::default()).unwrap();
}

/// The content of an encrypted mailbox is found by its file's name: under one that isn't text it would be
/// kept in the clear.
#[cfg(target_os = "linux")]
#[test]
fn a_mailbox_whose_name_is_not_text_is_not_encrypted() {
    use std::os::unix::ffi::OsStrExt;
    let t = Temp::new("tidy-no-text");
    let path = t.0.join(std::ffi::OsStr::from_bytes(b"post\xff.mailcraft"));
    save(&path, &secret_mailbox(2)).unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(turn_on(&Sealed::new(), &path).unwrap_err().to_string(), convert::UNNAMEABLE);
    assert!(fs::read(&path).unwrap() == before && !beside(&path, seal::FOLDER).exists() && !convert::unfinished(&path));
    assert!(seal::of_dir(&beside(&path, seal::FOLDER)).is_err());
    // Nor is an encrypted one kept under such a name from now on.
    let other = t.file();
    save(&other, &secret_mailbox(2)).unwrap();
    Sealed::new().encrypt(&other);
    fs::remove_file(&path).unwrap();
    assert_eq!(keep_sealed(&other, &path).unwrap_err(), convert::UNNAMEABLE);
}

/// One computer stopped before the switch; the other's encrypted content reaches it before the other's
/// mailbox file does. (What it removed would go from both.)
#[test]
fn content_another_computer_wrote_is_not_taken_for_ones_own() {
    let t = Temp::new("tidy-two-computers");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    stopped_at(3, || turn_on(&Sealed::new(), &path));
    let theirs = beside(&path, seal::FOLDER).join("ab").join("ab".repeat(32));
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::write(&theirs, "theirs").unwrap();
    Sealed::new().restart(&path);
    for _ in 0..2 {
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert_eq!(turn_on(&Sealed::new(), &path).unwrap_err().to_string(), convert::LEFT_ALONE);
        assert!(theirs.exists());
    }
}

/// A folder copied after a crash: the marker is no longer this computer's. The owner is told what is in
/// the way, and gets out of it.
#[test]
fn a_marker_that_does_not_fit_is_no_dead_end() {
    for on in [true, false] {
        let t = Temp::new(&format!("tidy-dead-end-{on}"));
        let path = t.file();
        let mb = secret_mailbox(4);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        stopped_at(3, || if on { turn_on(&sealed, &path) } else { turn_off(&path) });
        // (As a copy of it is: another file, of another number.)
        let bytes = fs::read(marker(&path)).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let text: String = text.lines().map(|l| if l.starts_with("here ") { "here 0-0\n".into() } else { format!("{l}\n") }).collect();
        fs::write(marker(&path), text).unwrap();
        sealed.restart(&path);
        if on {
            assert!(convert::in_sealed_place(&path));
            convert::accept_plain(&path);
        } else {
            unlock_with(&path, &sealed).unwrap();
        }
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert!(convert::left_alone(&path) && convert::left_behind(&path).contains(&marker(&path)), "{on}");
        assert_eq!(convert::remove_left(&path).unwrap_err(), convert::UNFIT, "{on}");
        let folder = beside(&path, if on { seal::FOLDER } else { PLAIN });
        let there = snapshot(&folder);
        let moved = convert::set_aside(&path).unwrap();
        assert_eq!(snapshot(&moved[0]).len(), there.len(), "{on}");
        assert!(convert::left_behind(&path).is_empty() && !convert::in_sealed_place(&path), "{on}");
        assert_is(&path, &mb);
        if on { turn_on(&sealed, &path) } else { turn_off(&path) }.unwrap();
        assert_is(&path, &mb);
        assert!(moved[0].exists());
    }
}

/// A marker may be as long as somebody likes, in one line or in many: what is kept of it is not.
#[test]
fn a_huge_marker_is_not_taken_in() {
    let t = Temp::new("tidy-huge");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    let run = "sealed\nrun 1\n";
    for text in [
        format!("{run}copy {}\n", "x".repeat(20 << 10)),
        format!("{run}{}", "copy a\n".repeat(10_000)),
        format!("{run}{}", (0..5_000).map(|n| format!("without {n:064x}\n")).collect::<String>()),
        format!("{run}{}", (0..5_000).map(|n| format!("keep {n:064x}\n")).collect::<String>()),
        format!("{run}{}", "x y\n".repeat(400_000)),
    ] {
        fs::write(marker(&path), text).unwrap();
        assert!(convert::is_marker_broken(&path));
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert_eq!(convert::remove_left(&path).unwrap_err(), convert::UNFIT);
        convert::set_aside(&path).unwrap();
        assert!(!convert::unfinished(&path));
    }
}

/// The switch was made, and what is remembered beside the mailbox can't be written: that is no reason
/// to say that nothing was changed, nor to forget the key.
#[test]
fn a_note_that_cannot_be_written_does_not_undo_what_was_done() {
    for on in [true, false] {
        let t = Temp::new(&format!("tidy-no-note-{on}"));
        let path = t.file();
        let mb = secret_mailbox(4);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        // (A folder is in its place.)
        let note = beside(&path, convert::NOTE);
        let _ = fs::remove_file(&note);
        fs::create_dir_all(note.join("x")).unwrap();
        let done = if on { turn_on(&sealed, &path) } else { turn_off(&path) };
        assert!(done.is_ok(), "{on}: {done:?}");
        assert_eq!(sealed_id(&path).unwrap().is_some(), on);
        if !on {
            assert_eq!(convert::earlier_ids(&path), [sealed.id]);
        }
        assert_is(&path, &mb);
        fs::remove_dir_all(&note).unwrap();
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert!(!convert::unfinished(&path), "{on}");
        if !on {
            assert_eq!(convert::earlier_ids(&path), [sealed.id]);
        }
    }
}

/// An encrypted copy that arrives just before the old folder goes keeps what it names.
#[test]
fn an_encrypted_copy_that_arrives_as_encryption_is_turned_off_keeps_its_content() {
    let t = Temp::new("tidy-off-late-copy");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let late = t.0.join("mailbox.mailcraft.damaged-18");
    let (from, to) = (path.clone(), late.clone());
    convert::BEFORE_SWITCH.set(Some(Box::new(move || assert!(fs::copy(from, to).is_ok()))));
    let done = turn_off(&path).unwrap();
    assert_eq!(done.aside, [late]);
    let html = Ref::of(mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes());
    assert!(!snapshot(&beside(&path, seal::FOLDER)).is_empty() && html.len > 0);
    assert_is(&path, &mb);
}

/// The owner's yes to a file in the clear is for as long as no encrypted one is opened there again.
#[test]
fn a_yes_to_a_file_in_the_clear_ends_with_the_next_encrypted_one() {
    let t = Temp::new("tidy-yes-ends");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    let plain = fs::read(&path).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let encrypted = fs::read(&path).unwrap();
    let put = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        sealed.restart(&path);
    };
    put(&plain);
    assert!(convert::in_sealed_place(&path));
    convert::accept_plain(&path);
    open_for_window(&path, &OpenProgress::default()).unwrap();
    assert!(!convert::in_sealed_place(&path), "for as long as it is that one");
    put(&encrypted);
    unlock_with(&path, &sealed).unwrap();
    open_for_window(&path, &OpenProgress::default()).unwrap();
    put(&plain);
    assert!(convert::in_sealed_place(&path), "and another is asked about");
}

/// A mailbox so small that all of it is in its file has no folder to tell by.
#[test]
fn a_file_in_the_place_of_a_small_encrypted_mailbox_is_asked_about_too() {
    let t = Temp::new("tidy-small");
    let path = t.file();
    save(&path, &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
    let plain = fs::read(&path).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let folder = beside(&path, seal::FOLDER);
    assert!(files(&folder).is_empty() && !convert::in_sealed_place(&path));
    // (One encrypted before this was noted is noted when it is opened.)
    fs::remove_file(beside(&path, convert::NOTE)).unwrap();
    open_for_window(&path, &OpenProgress::default()).unwrap();
    fs::write(&path, &plain).unwrap();
    sealed.restart(&path);
    assert_eq!(open(&path).unwrap_err(), convert::PLAIN_HERE);
    convert::accept_plain(&path);
    assert!(open(&path).is_ok());
}

/// Turned off by its owner, a small one opens without a question as well.
#[test]
fn a_small_mailbox_whose_encryption_was_turned_off_opens() {
    let t = Temp::new("tidy-small-off");
    let path = t.file();
    save(&path, &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    turn_off(&path).unwrap();
    sealed.restart(&path);
    assert!(!convert::in_sealed_place(&path) && open(&path).is_ok());
}

/// Encrypted through a link and stopped past the switch, then opened by its own name: the backup
/// beside the link is still told, and still goes.
#[test]
fn a_backup_beside_a_link_is_not_forgotten_when_the_file_is_opened_itself() {
    let t = Temp::new("tidy-link-direct");
    let real = t.file();
    let mb = secret_mailbox(4);
    save(&real, &mb).unwrap();
    fs::create_dir_all(t.0.join("links")).unwrap();
    let link = t.0.join("links/post.mailcraft");
    if !super::super::link(&real, &link) {
        return;
    }
    let backup = t.0.join("links/post (backup 2026-10-16).mailcraft");
    save_single(&backup, &mb).unwrap();
    let sealed = Sealed::new();
    stopped_at(7, || turn_on(&sealed, &link));
    open_for_window(&real, &OpenProgress::default()).unwrap();
    assert!(convert::in_the_clear(&real).contains(&backup));
    assert!(convert::left_behind(&real).contains(&backup));
    convert::remove_left(&real).unwrap();
    assert!(!backup.exists());
    assert_nothing_in_the_clear(&t.0, &mb);
}

/// The note may come from anywhere: a place it names counts only when it is a link to this mailbox.
#[test]
fn a_note_that_names_another_place_leads_nowhere() {
    let t = Temp::new("tidy-note-places");
    let path = t.file();
    let mb = secret_mailbox(2);
    save(&path, &mb).unwrap();
    Sealed::new().encrypt(&path);
    let dir = t.0.join("elsewhere");
    fs::create_dir_all(&dir).unwrap();
    let other = dir.join("other.mailcraft");
    save(&other, &mb).unwrap();
    save_single(&dir.join("other (backup 2026-10-16).mailcraft"), &mb).unwrap();
    let link = dir.join("away.mailcraft");
    let _ = super::super::link(&other, &link);
    save_single(&dir.join("away (backup 2026-10-16).mailcraft"), &mb).unwrap();
    let lines: String = [other.as_path(), link.as_path(), Path::new("elsewhere/other.mailcraft"), Path::new(r"\\server.example\share\a.mailcraft")]
        .iter()
        .map(|p| format!("link {}\n", p.display()))
        .collect();
    fs::write(beside(&path, convert::NOTE), format!("sealed\n{lines}")).unwrap();
    assert_eq!(convert::in_the_clear(&path), Vec::<PathBuf>::new());
}

/// A report that names a mailbox which isn't there may be this one's, from before it was renamed: it
/// is told, and stays.
#[test]
fn a_report_that_names_a_mailbox_renamed_since_is_told() {
    let t = Temp::new("tidy-renamed");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    save(&t.0.join("other.mailcraft"), &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
    let report = |name: &str, of: &str| {
        let file = t.0.join(format!("{name} import report 2026-10-16T09-00-00Z.txt"));
        fs::write(&file, format!("MailCraft: import of the .pst file {name}.pst \n{}\nMailbox file: {of}\n", SECRETS[0])).unwrap();
        file
    };
    let renamed = report("a", "before.mailcraft");
    let theirs = report("b", "other.mailcraft");
    let made_up = report("c", "../mailbox.mailcraft");
    let told = [renamed.clone(), made_up.clone()];
    assert_eq!(convert::unsure_reports(&path), told);
    let done = Sealed::new().encrypt(&path);
    assert_eq!(done.left, told);
    assert!(renamed.exists() && theirs.exists() && made_up.exists());
    assert_eq!(convert::in_the_clear(&path), told);
}

/// As when the file is read anew, with the program still running: what its owner said since the start
/// counts on.
fn read_anew(path: &Path) {
    *lock(&shared(path).state) = State::default();
    clear_cache();
}

/// The owner's yes to a file in the clear was to that one: with encryption turned on in the same run, the
/// file that comes back is asked about, before or after what was remembered was written.
#[test]
fn a_yes_to_a_file_in_the_clear_ends_when_encryption_is_turned_on() {
    for at_once in [false, true] {
        let t = Temp::new(&format!("tidy-yes-turned-on-{at_once}"));
        let path = t.file();
        // (All of it is in its file: the folder is empty, and goes by hand.)
        save(&path, &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
        let plain = fs::read(&path).unwrap();
        turn_on(&Sealed::new(), &path).unwrap();
        fs::write(&path, &plain).unwrap();
        read_anew(&path);
        assert!(convert::in_sealed_place(&path));
        convert::accept_plain(&path);
        open_for_window(&path, &OpenProgress::default()).unwrap();
        fs::remove_dir(beside(&path, seal::FOLDER)).unwrap();
        if at_once {
            let (to, plain) = (path.clone(), plain.clone());
            convert::WHILE_REMOVING.set(Some((0, Box::new(move || fs::write(to, plain).unwrap()))));
        }
        assert_eq!(turn_on(&Sealed::new(), &path).unwrap().replaced, at_once);
        fs::write(&path, &plain).unwrap();
        assert!(convert::in_sealed_place(&path), "{at_once}");
        assert_eq!(open(&path).unwrap_err(), convert::PLAIN_HERE, "{at_once}");
    }
}

/// The same when it is the encrypted mailbox that comes back, and is opened, in the same run.
#[test]
fn a_yes_to_a_file_in_the_clear_ends_in_the_same_run() {
    let t = Temp::new("tidy-yes-same-run");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    let plain = fs::read(&path).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let encrypted = fs::read(&path).unwrap();
    let put = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        read_anew(&path);
    };
    put(&plain);
    convert::accept_plain(&path);
    put(&encrypted);
    open_for_window(&path, &OpenProgress::default()).unwrap();
    put(&plain);
    assert!(convert::in_sealed_place(&path));
}

/// A marker that didn't fit once, with nothing beside the mailbox any more, says nothing that anybody
/// needs: it goes with the next opening. One that another computer wrote is that one's.
#[test]
fn a_marker_that_does_not_fit_goes_once_nothing_is_beside_the_mailbox() {
    for (on, ours) in [(true, true), (false, true), (true, false)] {
        let t = Temp::new(&format!("tidy-void-{on}-{ours}"));
        let path = t.file();
        save(&path, &secret_mailbox(4)).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        let (old, to) = (fs::read(&path).unwrap(), path.clone());
        convert::WHILE_REMOVING.set(Some((0, Box::new(move || fs::write(to, old).unwrap()))));
        assert!(if on { turn_on(&sealed, &path) } else { turn_off(&path) }.unwrap().replaced);
        if !ours {
            // (As a copy of it is: another file, of another number.)
            let text = fs::read_to_string(marker(&path)).unwrap();
            let text: String = text.lines().map(|l| if l.starts_with("here ") { "here 0-0\n".into() } else { format!("{l}\n") }).collect();
            fs::write(marker(&path), text).unwrap();
        }
        sealed.restart(&path);
        if on {
            convert::accept_plain(&path)
        } else {
            unlock_with(&path, &sealed).unwrap()
        }
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert!(convert::left_alone(&path), "the other form's folder is there");
        // Its owner removes that by hand.
        fs::remove_dir_all(beside(&path, if on { seal::FOLDER } else { PLAIN })).unwrap();
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert_eq!((convert::unfinished(&path), convert::left_alone(&path)), (!ours, !ours), "{on}");
        assert_eq!(convert::earlier_ids(&path), if on { vec![] } else { vec![sealed.id] });
        if ours {
            if on { turn_on(&Sealed::new(), &path) } else { turn_off(&path) }.unwrap();
        }
    }
}

/// The file is replaced once the last piece of content is gone: the documents stay as well.
#[test]
fn the_old_file_put_back_after_its_content_went_keeps_the_documents() {
    let t = Temp::new("tidy-put-back-documents");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    let mut docs = crate::dav_raw::Store::open(&path, 7);
    assert!(docs.keep("/cal/one.ics", "\"1\"", SECRETS[6], 0, &HashMap::new));
    drop(docs);
    crate::dav_raw::settle();
    let content = files(&beside(&path, PLAIN)).into_iter().filter(|(f, _)| f.parent() != Some(&beside(&path, PLAIN))).count();
    let (old, to) = (fs::read(&path).unwrap(), path.clone());
    convert::WHILE_REMOVING.set(Some((u32::try_from(content).unwrap(), Box::new(move || fs::write(to, old).unwrap()))));
    assert!(turn_on(&Sealed::new(), &path).unwrap().replaced);
    assert!(convert::WHILE_REMOVING.take().is_none());
    assert!(!files(&beside(&path, PLAIN_DAV)).is_empty());
}

/// Nothing is left to be removed, and the file is replaced at the very end: it is noticed.
#[test]
fn a_file_put_back_after_the_last_removal_is_told() {
    let t = Temp::new("tidy-put-back-last");
    let path = t.file();
    let mut mb = Mailbox::with_local_account("Nobody", "nobody@example.org");
    let folder = mb.folders[0].id;
    let mut m = Message { folder, subject: "One".into(), ..Default::default() };
    m.body.html = Some(format!("<p>{}</p>", "all there is ".repeat(4_000)));
    mb.add_message(m).unwrap();
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let folder = beside(&path, seal::FOLDER);
    let content = files(&folder).len();
    assert!(content > 0 && pack::on_disk(&folder).is_empty());
    let (old, to) = (fs::read(&path).unwrap(), path.clone());
    convert::WHILE_REMOVING.set(Some((u32::try_from(content).unwrap(), Box::new(move || fs::write(to, old).unwrap()))));
    let done = turn_off(&path).unwrap();
    assert!(convert::WHILE_REMOVING.take().is_none());
    assert!(done.replaced && convert::unfinished(&path));
}

/// A conversion fails, and while what it wrote is taken away again another computer's mailbox of that form
/// arrives: what is still there stays.
#[test]
fn a_file_that_arrives_while_a_failed_conversion_is_undone_keeps_what_is_left() {
    for on in [true, false] {
        let t = Temp::new(&format!("tidy-undone-{on}"));
        let path = t.file();
        let mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        let plain = fs::read(&path).unwrap();
        sealed.encrypt(&path);
        let encrypted = fs::read(&path).unwrap();
        if on {
            turn_off(&path).unwrap();
        }
        let html = Ref::of(mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes());
        fs::remove_file(blob_path(&blob_dir(&path), &html.hash).unwrap().1).unwrap();
        clear_cache();
        let (to, theirs) = (path.clone(), if on { encrypted } else { plain });
        convert::WHILE_REMOVING.set(Some((1, Box::new(move || fs::write(to, theirs).unwrap()))));
        assert!(if on { turn_on(&sealed, &path) } else { turn_off(&path) }.is_err());
        assert!(convert::WHILE_REMOVING.take().is_none());
        assert!(files(&beside(&path, if on { seal::FOLDER } else { PLAIN })).len() > 3, "{on}");
        assert!(convert::unfinished(&path), "{on}");
    }
}

/// What the note can't say, the marker does: the files don't fit, and are only moved aside.
#[test]
fn files_that_do_not_fit_are_said_not_to_without_the_note() {
    let t = Temp::new("tidy-void-no-note");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    // (A folder is in the note's place.)
    fs::create_dir_all(beside(&path, convert::NOTE).join("x")).unwrap();
    let (old, to) = (fs::read(&path).unwrap(), path.clone());
    convert::WHILE_REMOVING.set(Some((0, Box::new(move || fs::write(to, old).unwrap()))));
    assert!(turn_on(&Sealed::new(), &path).unwrap().replaced);
    assert!(convert::left_alone(&path));
}

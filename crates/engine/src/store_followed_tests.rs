// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Nothing of a mailbox is lost when its folder has another name, or can't be read in part: its header lines are
//! found where it is now, what is missing is counted, and "it can't be told" is never taken for "there is none".

use super::*;

/// Every header line of the mailbox at `path`, read back from the disk.
#[cfg(unix)]
fn lines(path: &Path) -> Vec<(Id, Vec<(String, String)>)> {
    chosen_anew(path);
    clear_cache();
    let mut mb = open(path).unwrap().mailbox;
    load_all(path, &mut mb).unwrap();
    mb.messages.iter().map(|(id, m)| (*id, m.all_headers())).collect()
}

#[cfg(unix)]
fn lines_in(mb: &Mailbox) -> Vec<(Id, Vec<(String, String)>)> {
    mb.messages.iter().map(|(id, m)| (*id, m.all_headers())).collect()
}

/// A mailbox with header lines in packs, open in a folder of its own.
fn with_lines(t: &Temp) -> (PathBuf, crate::Session, Mailbox) {
    let dir = t.0.join("mail");
    fs::create_dir(&dir).unwrap();
    let (path, mb) = (dir.join("m.mailcraft"), with_exchange_headers(12));
    save(&path, &mb).unwrap();
    assert!(!pack::on_disk(&blob_dir(&path)).is_empty());
    (path.clone(), session_at(&path), mb)
}

/// Kept elsewhere from a folder that was moved, with another in its place, it has all its header lines.
#[cfg(unix)]
#[test]
fn header_lines_come_along_from_a_folder_found_away() {
    for linked in [true, false] {
        let t = Temp::new(&format!("followed-away-{linked}"));
        let (path, mut s, mb) = with_lines(&t);
        let (dir, theirs) = (t.0.join("mail"), t.0.join("theirs"));
        fs::create_dir(&theirs).unwrap();
        fs::rename(&dir, t.0.join("mail (old)")).unwrap();
        if linked {
            assert!(link(&theirs, &dir));
        } else {
            fs::rename(&theirs, &dir).unwrap();
        }
        assert!(is_elsewhere(&path));
        let new = t.0.join("new.mailcraft");
        let said = s.run("file.saveAs", &serde_json::json!({"path": new.to_string_lossy()})).unwrap();
        assert_eq!(said["unavailable"], 0);
        assert!(lines(&new) == lines_in(&mb), "linked: {linked}");
    }
}

/// Moved, with a link left where it was, or opened through a link that leads to its new place by then, and saved and
/// swept there, it has all its header lines too.
#[cfg(unix)]
#[test]
fn header_lines_stay_with_a_folder_that_moved() {
    for (sealed, by_link) in [(false, false), (true, false), (false, true), (true, true)] {
        let why = format!("encrypted: {sealed}, by a link: {by_link}");
        let t = Temp::new(&format!("followed-moved-{sealed}-{by_link}"));
        let (file, mut s, mb) = with_lines(&t);
        let key = Sealed::new();
        if sealed {
            key.encrypt(&file);
        }
        let (dir, now, by) = (t.0.join("mail"), t.0.join("moved"), t.0.join("by.mailcraft"));
        let path = if by_link {
            assert!(link(&file, &by));
            chosen_anew(&file);
            by.clone()
        } else {
            file
        };
        if sealed || by_link {
            s = session_at(&path);
        }
        fs::rename(&dir, &now).unwrap();
        if by_link {
            fs::remove_file(&by).unwrap();
            assert!(link(&now.join("m.mailcraft"), &by));
        } else {
            assert!(link(&now, &dir));
        }
        // Every message is written again, and none of their header lines is in memory.
        for m in s.mailbox.messages.values_mut() {
            let m = Arc::make_mut(m);
            m.read = !m.read;
        }
        save(&path, &s.mailbox).unwrap_or_else(|e| panic!("{why}: {e}"));
        sweep(&path, Duration::ZERO).unwrap();
        assert!(lines(&path) == lines_in(&mb), "{why}");
    }
}

/// When it isn't known which pack has a block that a message wants, no pack goes.
#[test]
fn no_pack_goes_while_a_wanted_block_is_in_none_that_is_known() {
    let t = Temp::new("followed-unsure");
    let (path, mut s, _) = with_lines(&t);
    let dir = blob_dir(&path);
    let before = pack::on_disk(&dir);
    pack::forget(&dir);
    for m in s.mailbox.messages.values_mut() {
        let m = Arc::make_mut(m);
        m.read = !m.read;
    }
    save(&path, &s.mailbox).unwrap();
    sweep(&path, Duration::ZERO).unwrap();
    {
        let shared = shared(&path);
        let mut st = lock(&shared.state);
        compact(&mut st, &resolve(&path), &s.mailbox, None, 0, &[], &Progress::default()).unwrap();
    }
    sweep(&path, Duration::ZERO).unwrap();
    let after = pack::on_disk(&dir);
    assert!(before.iter().all(|one| after.contains(one)), "{before:?} {after:?}");
}

/// Header lines that are gone are counted with what a copy is without.
#[test]
fn missing_header_lines_are_counted() {
    let t = Temp::new("followed-counted");
    let (path, s, mb) = with_lines(&t);
    for (_, file) in pack::on_disk(&blob_dir(&path)) {
        fs::remove_file(file).unwrap();
    }
    clear_cache();
    let blocks = mb.messages.values().map(|m| Ref::of(&m.header_block.data).hash).collect::<std::collections::HashSet<_>>().len();
    assert_eq!(copy_with_folders(&path, &t.0.join("copy.mailcraft"), &s.mailbox).unwrap(), blocks);
}

/// A piece that can't be read is missing from the copy, which has all the others.
#[cfg(unix)]
#[test]
fn a_piece_that_cant_be_read_is_missing_and_the_rest_is_copied() {
    use std::os::unix::fs::PermissionsExt as _;
    let t = Temp::new("followed-unread");
    let path = t.file();
    save(&path, &secret_mailbox(5)).unwrap();
    let s = session_at(&path);
    let one = files(&blob_dir(&path)).into_iter().map(|(f, _)| f).find(|f| f.file_name().unwrap().len() == 64).unwrap();
    fs::set_permissions(&one, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&one).is_ok() {
        let _ = writeln!(std::io::stderr(), "NOT TESTED: this user reads every file");
        return;
    }
    clear_cache();
    let to = t.0.join("copy.mailcraft");
    let missing = crate::test_support::without_second_names(|| copy_with_folders(&path, &to, &s.mailbox));
    assert_eq!(missing, Ok(1));
    is_whole(&to, &s.mailbox, None, 1, "one can't be read");
}

/// What can't be written stops a copy; what can't be read doesn't.
#[test]
fn an_error_of_writing_is_told_from_one_of_reading() {
    struct Full;
    impl std::io::Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("no room"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let t = Temp::new("followed-write");
    let from = t.0.join("from");
    fs::write(&from, "content").unwrap();
    let open = || fs::File::open(&from).unwrap();
    assert!(copy_whole(open(), 7, &mut Full).is_err());
    assert!(copy_whole(open(), 7, &mut Vec::new()).unwrap().is_ok());
    assert!(copy_whole(open(), 6, &mut Vec::new()).unwrap().is_err() && copy_whole(open(), 8, &mut Vec::new()).unwrap().is_err());
}

/// The header lines of a whole mailbox are flushed at once, not one by one.
#[test]
fn header_lines_are_copied_with_one_flush() {
    let t = Temp::new("followed-flushes");
    let path = t.file();
    save(&path, &with_exchange_headers(60)).unwrap();
    let (s, to) = (session_at(&path), t.0.join("copy.mailcraft"));
    assert!(blocks_on_disk(&s.mailbox).len() >= 60);
    let before = FLUSHED.get();
    copy_content(&path, &to, &s.mailbox).unwrap();
    let flushed = FLUSHED.get() - before;
    // (The pack, and each folder of two digits that got content.)
    let folders = fs::read_dir(blob_dir(&to)).unwrap().count();
    assert!(flushed <= folders + 4, "{flushed} flushes, {folders} folders");
}

/// A mailbox begun where no folder was yet, by a path that the disk spells otherwise once there is one.
#[cfg(unix)]
#[test]
fn a_folder_made_later_may_be_spelled_otherwise() {
    let t = Temp::new("followed-spelled");
    let path = t.0.join("new/../later/m.mailcraft");
    begin_at(&path);
    fs::create_dir(t.0.join("new")).unwrap();
    fs::create_dir(t.0.join("later")).unwrap();
    save(&path, &with_exchange_headers(3)).unwrap();
    assert!(!is_elsewhere(&path) && t.0.join("later/m.mailcraft").is_file());
    // From then on it is known by its folder, as any other is.
    fs::create_dir(t.0.join("theirs")).unwrap();
    fs::rename(t.0.join("later"), t.0.join("aside")).unwrap();
    assert!(link(&t.0.join("theirs"), &t.0.join("later")) && is_elsewhere(&path));
}

#[test]
fn one_file_named_two_ways_is_one_mailbox() {
    let here = std::env::current_dir().unwrap();
    assert!(is_one_name(Path::new("mail/m.mailcraft"), &here.join("mail/m.mailcraft")));
    assert!(!is_one_name(Path::new("mail/m.mailcraft"), &here.join("mail/n.mailcraft")));
}

/// What is noted of the encryption, when it can't be read, is neither taken for nothing nor written over.
#[cfg(unix)]
#[test]
fn a_note_that_cant_be_read_is_not_written_over() {
    use std::os::unix::fs::PermissionsExt as _;
    let t = Temp::new("followed-note");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    let (key, note) = (Sealed::new(), beside(&path, convert::NOTE));
    fs::write(&note, "sealed\n").unwrap();
    let may_read = |mode| fs::set_permissions(&note, fs::Permissions::from_mode(mode)).unwrap();
    may_read(0o000);
    if fs::read(&note).is_ok() {
        let _ = writeln!(std::io::stderr(), "NOT TESTED: this user reads every file");
        return;
    }
    let done = convert::encrypt(&path, key.id, &key.key, &shown(&path), &ConvertProgress::default());
    assert!(matches!(&done, Err(Refused::Why(why)) if why == convert::NOTE_AWAY));
    assert!(convert::in_sealed_place(&path), "it may have been encrypted");
    may_read(0o600);
    assert_eq!(fs::read_to_string(&note).unwrap(), "sealed\n");
    assert_eq!(sealed_id(&path).unwrap(), None);
}

/// A backup by hard links gives the note a second name: it is read all the same, the owner isn't asked at every start,
/// and a change leaves the backup's as it is.
#[cfg(unix)]
#[test]
fn a_note_with_a_second_name_is_read() {
    let t = Temp::new("followed-note-two");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    let (key, note, backup) = (Sealed::new(), beside(&path, convert::NOTE), t.0.join("backup"));
    fs::write(&note, "plain\n").unwrap();
    fs::hard_link(&note, &backup).unwrap();
    fs::create_dir_all(beside(&path, seal::FOLDER).join("aa")).unwrap();
    fs::write(beside(&path, seal::FOLDER).join("headers-1.pack"), "x").unwrap();
    assert!(!convert::in_sealed_place(&path), "it says that it is to be in the clear");
    fs::remove_dir_all(beside(&path, seal::FOLDER)).unwrap();
    key.encrypt(&path);
    assert!(fs::read_to_string(&note).unwrap().contains("sealed"));
    assert_eq!(fs::read_to_string(&backup).unwrap(), "plain\n");
}

/// Header lines that are lost for good keep no pack: the lines of mail removed since would stay readable in it.
#[test]
fn header_lines_lost_for_good_keep_no_pack() {
    let t = Temp::new("followed-lost");
    let (path, mut s, _) = with_lines(&t);
    let dir = blob_dir(&path);
    let old = pack::on_disk(&dir);
    pack::forget(&dir);
    for m in s.mailbox.messages.values_mut() {
        let m = Arc::make_mut(m);
        m.read = !m.read;
    }
    save(&path, &s.mailbox).unwrap();
    sweep(&path, Duration::ZERO).unwrap();
    assert!(old.iter().all(|(_, file)| file.exists()), "in this run it may be known again");
    // The next start: the file says of none of them where it is.
    chosen_anew(&path);
    *lock(&shared(&path).state) = State::default();
    let opened = session_at(&path);
    sweep(&path, Duration::ZERO).unwrap();
    assert!(old.iter().all(|(_, file)| !file.exists()), "{old:?}");
    drop(opened);
    // A copy of a mailbox whose header lines were missing already.
    let copy = t.0.join("copy.mailcraft");
    save_new(Some(&path), &copy, &s.mailbox).unwrap();
    let stray = blob_dir(&copy).join("headers-77.pack");
    fs::write(&stray, "nobody's").unwrap();
    sweep(&copy, Duration::ZERO).unwrap();
    assert!(!stray.exists());
}

/// A file whose form can't be told is an error: no save writes over it as if there were none.
#[test]
fn a_form_that_cant_be_told_is_an_error() {
    let t = Temp::new("followed-form");
    let path = t.file();
    assert_eq!(crate::store_before::format_on_disk(&path).unwrap(), None);
    fs::create_dir(&path).unwrap();
    assert!(crate::store_before::format_on_disk(&path).is_err());
    assert!(crate::store_before::keep_before_newer_format(&path, 9, "9.9.9").is_err());
}

/// A pipe in the place of the mailbox file keeps nobody waiting.
#[cfg(unix)]
#[test]
fn nobody_waits_for_a_pipe_in_the_place_of_a_mailbox() {
    let t = Temp::new("followed-pipe");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    let mb = session_at(&path).mailbox;
    fs::remove_file(&path).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let told = crate::store_before::format_on_disk(&path).is_err();
        let summed = sum_of(&path).is_err();
        let named = named_by(&path).is_err();
        let _ = save(&path, &mb);
        let _ = tx.send((told, summed, named));
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(20)).ok(), Some((true, true, true)));
}

/// The mailboxes that couldn't be saved in their place are all found, the last kept at the end.
#[test]
fn unsaved_mailboxes_are_told_from_others() {
    let t = Temp::new("followed-unsaved");
    for name in ["b unsaved 9.mailcraft", "a unsaved 10.mailcraft", "a.mailcraft", "a unsaved x.mailcraft", "a unsaved 7.mailcraft.lock"] {
        fs::write(t.0.join(name), "x").unwrap();
    }
    let found = convert::unsaved_mailboxes(&t.0);
    assert_eq!(found, [t.0.join("b unsaved 9.mailcraft"), t.0.join("a unsaved 10.mailcraft")]);
}

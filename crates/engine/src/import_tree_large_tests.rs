// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A folder of mbox files of any size (`file.importFolderTree`, #3368): read a message at a time,
//! the content of what is read on disk beside the mailbox file, no cap on the size of a file or of
//! the folder where there is somewhere to put it, and what a cap left out said as such. The caps
//! are made small in tests, so that none writes gigabytes.

use serde_json::{Value, json};

use crate::Session;
use crate::import_mbox_tests::append;
use crate::import_pst_memory_tests::{Temp, noise, now};
use crate::import_tree::MAX_UNSAVED_TREE_BYTES;
use crate::spill::MEANWHILE;

fn plain_session() -> Session {
    Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now(), 0)
}

/// A mailbox kept in a file in `dir`.
fn kept_session(dir: &Temp) -> Session {
    let mut s = plain_session();
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    s
}

/// `n` messages of about 3 KB of attachment each, tagged `tag`.
fn mbox(n: usize, tag: &str) -> Vec<u8> {
    let mut out = String::new();
    for i in 0..n {
        let file = crate::cmd::base64_encode(&noise(i as u64 + 1, 3_000));
        out.push_str(&format!(
            "From a@example.org Mon Oct 12 10:00:00 2026\nFrom: a@example.org\nTo: b@example.org\nSubject: {tag} {i}\nMessage-ID: <{tag}-{i}@example.org>\nDate: Mon, 12 Oct 2026 10:00:00 +0000\nContent-Type: multipart/mixed; boundary=\"b\"\n\n--b\nContent-Type: text/plain\n\nBody {i}\n--b\nContent-Type: application/octet-stream; name=\"f.bin\"\nContent-Transfer-Encoding: base64\nContent-Disposition: attachment; filename=\"f.bin\"\n\n{file}\n--b--\n\n"
        ));
    }
    out.into_bytes()
}

fn tree(dir: &Temp, files: &[(&str, usize)]) -> String {
    let root = dir.0.join("Mail");
    std::fs::create_dir_all(&root).unwrap();
    for (name, n) in files {
        std::fs::write(root.join(name), mbox(*n, name)).unwrap();
    }
    root.display().to_string()
}

#[test]
fn a_folder_larger_than_a_mailbox_in_memory_takes_comes_in_whole_where_the_mailbox_has_a_file() {
    let dir = Temp::new("tree-large");
    // Three files, each past what is held, together far past what an unsaved mailbox takes.
    let root = tree(&dir, &[("A", 40), ("B", 40), ("C", 40)]);
    let size: u64 = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
    assert!(size > MAX_UNSAVED_TREE_BYTES, "{size}");
    let mut s = kept_session(&dir);
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool(), r["skippedCount"].as_u64()), (Some(120), Some(false), Some(0)), "{r}");
    assert!(r["notes"].as_array().unwrap().is_empty(), "{r}");
    let held: usize = s.mailbox.messages.values().map(|m| m.attachments.iter().map(|a| a.data.len()).sum::<usize>()).sum();
    assert_eq!(held, 0, "no content is held in memory");
    // Saved and opened again: all of it.
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    let back = crate::io::open_path(&dir.mailbox()).unwrap();
    assert_eq!(back.messages.len(), 120);
    assert!(back.messages.values().all(|m| m.attachments.first().is_some_and(|a| a.data.len() == 3_000)));
    // One step to undo.
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.messages.is_empty());
}

#[test]
fn where_the_mailbox_has_no_file_what_it_takes_is_capped_and_said_as_not_whole() {
    let dir = Temp::new("tree-unsaved");
    let root = tree(&dir, &[("A", 40), ("B", 40), ("C", 40)]);
    let mut s = plain_session();
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert!(r["messages"].as_u64().unwrap() < 120, "{r}");
    assert_eq!(r["stopped"], true, "{r}");
    let why = r["skipped"][0]["why"].as_str().unwrap();
    assert!(why.contains("save the mailbox to a file first"), "{why}");
    assert!(r["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("not everything came in")), "{r}");
}

#[test]
fn a_dry_run_reads_the_whole_folder_without_putting_anything_anywhere() {
    let dir = Temp::new("tree-dry");
    let root = tree(&dir, &[("A", 40), ("B", 40)]);
    let mut s = kept_session(&dir);
    let r = s.run("file.importFolderTree", &json!({"path": root, "dryRun": true})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(80), Some(false)), "{r}");
    assert_eq!(dir.blobs(), 0);
    assert!(s.mailbox.messages.is_empty());
}

/// A dry run of the folder at `root`, which leaves mailbox and disk as they were, then the import:
/// they say the same.
pub(crate) fn looked_at_then_imported(s: &mut Session, dir: &Temp, root: &str) -> Value {
    let (before, blobs) = (s.mailbox.clone(), dir.blobs());
    let mut look = s.run("file.importFolderTree", &json!({"path": root, "dryRun": true})).unwrap();
    assert!(s.mailbox == before && dir.blobs() == blobs, "a look changes nothing");
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert!(look["dryRun"] == true && look["folder"].is_null());
    (look["dryRun"], look["folder"]) = (r["dryRun"].clone(), r["folder"].clone());
    assert_eq!(look, r);
    r
}

#[test]
fn a_dry_run_says_what_the_headers_share_of_memory_leaves_out() {
    let dir = Temp::new("tree-dry-headers");
    let root = tree(&dir, &[("A", 40), ("B", 40)]);
    let mut s = kept_session(&dir);
    crate::store::TEST_HEADERS.set(5_000);
    let r = looked_at_then_imported(&mut s, &dir, &root);
    crate::store::TEST_HEADERS.set(0);
    assert!(r["stopped"] == true && r["messages"].as_u64().is_some_and(|n| (1..80).contains(&n)), "{r}");
}

/// The same mail in two folders comes into both, in a look too.
#[test]
fn a_dry_run_counts_the_same_mail_in_two_new_folders_twice() {
    let dir = Temp::new("tree-dry-twice");
    let root = tree(&dir, &[("A", 2)]);
    std::fs::copy(format!("{root}/A"), format!("{root}/B")).unwrap();
    let mut s = kept_session(&dir);
    let r = looked_at_then_imported(&mut s, &dir, &root);
    assert_eq!((r["messages"].as_u64(), r["duplicates"].as_u64()), (Some(4), Some(0)), "{r}");
    let r = looked_at_then_imported(&mut s, &dir, &root);
    assert_eq!((r["messages"].as_u64(), r["duplicates"].as_u64()), (Some(0), Some(4)), "{r}");
}

#[test]
fn a_message_count_cap_is_said_as_stopped() {
    let dir = Temp::new("tree-count");
    let root = tree(&dir, &[("A", 5), ("B", 5)]);
    let mut s = kept_session(&dir);
    let room = crate::import_tree::Room { keep_at: s.path.clone(), messages: 7, items: usize::MAX };
    let mut import = || -> Value {
        let parsed = crate::import_tree::load_path(&root, None, false, &room, &crate::import_tree::Progress::default()).unwrap();
        crate::import_tree::finish(&mut s, parsed, false).unwrap()
    };
    let r = import();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(7), Some(true)), "{r}");
    assert!(!r["notes"].as_array().unwrap().is_empty());
    assert_eq!((&r["inPart"][0]["path"], &r["inPart"][0]["stoppedAfter"]), (&json!("B"), &json!(2)), "{r}");
    // Again: what was read is here already, so none of it came in.
    let r = import();
    assert_eq!((r["messages"].as_u64(), &r["inPart"][0]["stoppedAfter"]), (Some(0), &json!(0)), "{r}");
}

#[test]
fn a_tree_read_for_one_mailbox_file_is_not_put_into_another() {
    let dir = Temp::new("tree-moved");
    let root = tree(&dir, &[("A", 40)]);
    let mut s = kept_session(&dir);
    let room = crate::import_tree::Room::of(&s).unwrap();
    let parsed = crate::import_tree::load_path(&root, None, false, &room, &crate::import_tree::Progress::default()).unwrap();
    s.path = Some(dir.0.join("other.mailcraft"));
    let e = crate::import_tree::finish(&mut s, parsed, false).unwrap_err().to_string();
    assert!(e.contains("moved to another file"), "{e}");
    assert!(s.mailbox.messages.is_empty());
}

#[test]
fn a_cancelled_tree_changes_nothing() {
    let dir = Temp::new("tree-cancel");
    let root = tree(&dir, &[("A", 40)]);
    let s = kept_session(&dir);
    let progress = crate::import_tree::Progress::default();
    progress.cancel();
    let room = crate::import_tree::Room::of(&s).unwrap();
    assert!(crate::import_tree::load_path(&root, None, false, &room, &progress).is_err());
    assert!(s.mailbox.messages.is_empty());
}

#[test]
fn a_disk_that_cannot_take_the_content_fails_the_tree_and_changes_nothing() {
    let dir = Temp::new("tree-nodisk");
    let root = tree(&dir, &[("A", 40)]);
    let mut s = kept_session(&dir);
    let blobs = crate::store::blob_dir(&dir.mailbox());
    let _ = std::fs::remove_dir_all(&blobs);
    std::fs::write(&blobs, b"in the way").unwrap();
    assert!(s.run("file.importFolderTree", &json!({"path": root})).is_err());
    assert!(s.mailbox.messages.is_empty());
    assert!(s.mailbox.folders.iter().all(|f| f.name != "Mail"));
}

/// A folder of its own for each file, one more than may be made: the mail of the last has nowhere
/// to go.
#[test]
fn mail_whose_folder_could_not_be_made_is_said_as_left_out() {
    let dir = Temp::new("tree-folders");
    let root = dir.0.join("Mail");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..crate::import_tree::MAX_TREE_FOLDERS {
        std::fs::write(root.join(format!("F{i:04}")), format!("From a@example.org Mon Oct 12 10:00:00 2026\nSubject: {i}\n\nBody\n")).unwrap();
    }
    let mut s = kept_session(&dir);
    let r = looked_at_then_imported(&mut s, &dir, &root.to_string_lossy());
    assert_eq!((r["messages"].as_u64(), r["skippedCount"].as_u64()), (Some(4_999), Some(1)));
    assert_eq!(r["stopped"], true, "{}", r["notes"]);
    assert!(r["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("not everything came in")), "{}", r["notes"]);
}

#[test]
fn a_file_called_a_mailbox_that_does_not_read_as_one_is_said_as_left_out() {
    let dir = Temp::new("tree-odd");
    let root = tree(&dir, &[("A", 2)]);
    let at = std::path::Path::new(&root);
    // Neither a file that says nothing of being mail, nor one with nothing in it, is mail left out.
    std::fs::write(at.join("A.msf"), b"an index").unwrap();
    std::fs::write(at.join("Empty.mbox"), b"").unwrap();
    // (Nor one that is no mail and larger than mail may be here.)
    std::fs::write(at.join("Film.mov"), vec![b'x'; MAX_UNSAVED_TREE_BYTES as usize + 1]).unwrap();
    let mut s = plain_session();
    let r = s.run("file.importFolderTree", &json!({"path": root, "dryRun": true})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(2), Some(false)), "{r}");
    std::fs::write(at.join("Odd.mbox"), b"Subject: no separator\n\nBody\n").unwrap();
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(2), Some(true)), "{r}");
}

/// Blank lines or a byte order mark before the first `From ` line, as the import of one file takes.
#[test]
fn a_file_that_starts_with_blank_lines_or_a_byte_order_mark_comes_in() {
    let dir = Temp::new("tree-bom");
    let root = tree(&dir, &[("A", 2)]);
    let at = std::path::Path::new(&root);
    std::fs::write(at.join("Blank"), [b"\r\n\n".as_slice(), &mbox(2, "blank")].concat()).unwrap();
    std::fs::write(at.join("Mark"), ["\u{feff}".as_bytes(), &mbox(2, "mark")].concat()).unwrap();
    let mut s = plain_session();
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["skippedCount"].as_u64()), (Some(6), Some(0)), "{r}");
    assert!(s.mailbox.messages.values().all(|m| m.from.email == "a@example.org" && m.attachments.len() == 1));
}

/// Reads the folder at `root` for `s` while `then` is done to its files as each is opened.
fn load(s: &Session, root: &str, then: impl FnMut(&std::path::Path) + 'static) -> crate::import_tree::Parsed {
    MEANWHILE.set(Some(Box::new(then)));
    let room = crate::import_tree::Room::of(s).unwrap();
    let parsed = crate::import_tree::load_path(root, None, false, &room, &crate::import_tree::Progress::default());
    MEANWHILE.set(None);
    parsed.unwrap()
}

#[test]
fn a_file_written_to_while_it_is_read_is_left_out_and_said() {
    let dir = Temp::new("tree-grows");
    // (A file before it, whole, with some of the same content.)
    let root = tree(&dir, &[("A", 60), ("1", 40)]);
    let mut s = kept_session(&dir);
    let parsed = load(&s, &root, |path| {
        if path.ends_with("A") {
            append(path, &mbox(1, "late"));
        }
    });
    let r = crate::import_tree::finish(&mut s, parsed, false).unwrap();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(40), Some(true)), "{r}");
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("changed while it was read"), "{r}");
    assert_eq!(dir.blobs(), 40, "nothing stays on disk but what the whole file names");
    let ids: Vec<_> = s.mailbox.messages.keys().copied().collect();
    assert!(ids.into_iter().all(|id| s.loaded_message(id).is_ok_and(|m| m.attachments[0].data.len() == 3_000)));
}

/// What a file that is left out held of the headers' share of memory is there for the next.
#[test]
fn a_file_left_out_takes_no_room_from_the_ones_after_it() {
    let dir = Temp::new("tree-share");
    let root = tree(&dir, &[("A", 40), ("B", 1)]);
    let mut s = kept_session(&dir);
    crate::store::TEST_HEADERS.set(5_000);
    let parsed = load(&s, &root, |path| {
        if path.ends_with("A") {
            append(path, b"more");
        }
    });
    crate::store::TEST_HEADERS.set(0);
    let r = crate::import_tree::finish(&mut s, parsed, false).unwrap();
    assert_eq!((r["messages"].as_u64(), r["skippedCount"].as_u64()), (Some(1), Some(1)), "{r}");
}

/// The disk a file that is left out took is free before the next is read.
#[test]
fn what_a_file_left_out_wrote_is_gone_before_the_next_is_read() {
    let dir = std::rc::Rc::new(Temp::new("tree-disk"));
    let root = tree(&dir, &[("1", 2), ("A", 20), ("B", 1)]);
    let s = kept_session(&dir);
    let there = std::rc::Rc::new(std::cell::Cell::new(usize::MAX));
    let (seen, on) = (there.clone(), dir.clone());
    let parsed = load(&s, &root, move |path| {
        if path.ends_with("A") {
            append(path, b"more");
        } else if path.ends_with("B") {
            seen.set(on.blobs());
        }
    });
    assert_eq!(there.get(), 2, "what the first file names, and nothing of the one left out");
    drop(parsed);
}

/// A mailbox with no file holds it all in memory: a file that grew since the folder was looked
/// through is measured again as it is opened.
#[test]
fn a_file_grown_past_what_memory_takes_since_it_was_found_is_left_out() {
    let dir = Temp::new("tree-grown");
    let root = tree(&dir, &[("A", 2), ("B", 2)]);
    let mut s = plain_session();
    let parsed = load(&s, &root, |path| {
        if path.ends_with("A") {
            append(&path.with_file_name("B"), &mbox(60, "late"));
        }
    });
    let r = crate::import_tree::finish(&mut s, parsed, false).unwrap();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(2), Some(true)), "{r}");
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("save the mailbox to a file first"), "{r}");
}

/// A file that is another one, and no mail, by the time it is opened is no message.
#[test]
fn a_file_that_is_no_mailbox_any_more_when_it_is_opened_is_left_out() {
    let dir = Temp::new("tree-swapped");
    let root = tree(&dir, &[("A", 2), ("B", 2)]);
    let mut s = kept_session(&dir);
    let parsed = load(&s, &root, |path| {
        if path.ends_with("A") {
            std::fs::write(path.with_file_name("B"), b"something else").unwrap();
        }
    });
    let r = crate::import_tree::finish(&mut s, parsed, false).unwrap();
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(2), Some(true)), "{r}");
}

/// The folders made count as well as the messages, and so does everything the mailbox has: what
/// comes in can be opened again.
#[test]
fn no_more_comes_in_than_the_mailbox_can_be_opened_with_again() {
    let dir = Temp::new("tree-items");
    let root = tree(&dir, &[("A", 5), ("B", 5)]);
    let mut s = kept_session(&dir);
    let most = crate::store::items_of(&s.mailbox) + 9;
    crate::store::TEST_ITEMS.set(most);
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    // The top folder, A and B, and six messages.
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(6), Some(true)), "{r}");
    assert_eq!(crate::store::items_of(&s.mailbox), most);
    // Room taken while the folder was read: nothing comes in, and nothing stays on disk.
    s.run("edit.undo", &json!({})).unwrap();
    let folders = s.mailbox.folders.len();
    drop(s);
    let mut s = kept_session(&dir);
    let parsed = load(&s, &root, |_| {});
    s.mailbox.add_contact(mailcraft_model::Contact::default());
    s.staged_tree = Some(parsed);
    let e = s.run("file.importFolderTree", &json!({"staged": true})).unwrap_err().to_string();
    crate::store::TEST_ITEMS.set(0);
    assert!(e.contains("changed while the folder was read"), "{e}");
    assert_eq!((s.mailbox.messages.len(), s.mailbox.folders.len()), (0, folders));
}

/// A folder that several files are in is one folder of what the mailbox can still take.
#[test]
fn a_folder_of_several_files_is_counted_once() {
    let dir = Temp::new("tree-shared");
    let root = tree(&dir, &[("one", 3), ("two", 2)]);
    let below = std::path::Path::new(&root).join("A/B");
    std::fs::create_dir_all(&below).unwrap();
    for name in ["one", "two"] {
        std::fs::rename(std::path::Path::new(&root).join(name), below.join(name)).unwrap();
    }
    let mut s = kept_session(&dir);
    // The top folder, A, B, one and two, and five messages.
    let most = crate::store::items_of(&s.mailbox) + 10;
    crate::store::TEST_ITEMS.set(most);
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    crate::store::TEST_ITEMS.set(0);
    assert_eq!((r["messages"].as_u64(), r["stopped"].as_bool()), (Some(5), Some(false)), "{r}");
    assert_eq!(crate::store::items_of(&s.mailbox), most);
}

/// What was written to disk for mail that is left out at the last (here already) goes again.
#[test]
fn content_of_mail_that_does_not_come_in_does_not_stay_on_disk() {
    let dir = Temp::new("tree-twice");
    let root = tree(&dir, &[("A", 20)]);
    let mut s = kept_session(&dir);
    let held = json!([{"path": "A", "data": crate::cmd::base64_encode(&mbox(20, "A"))}]);
    s.run("file.importFolderTree", &json!({"entries": held, "name": "Mail"})).unwrap();
    assert_eq!(dir.blobs(), 0, "held in memory");
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["duplicates"].as_u64()), (Some(0), Some(20)), "{r}");
    assert_eq!(dir.blobs(), 0);
}

#[test]
fn a_tree_read_and_not_put_in_leaves_nothing_on_disk() {
    let dir = Temp::new("tree-back");
    let root = tree(&dir, &[("A", 40), ("B", 40)]);
    let s = kept_session(&dir);
    let room = crate::import_tree::Room::of(&s).unwrap();
    let parsed = crate::import_tree::load_path(&root, None, false, &room, &crate::import_tree::Progress::default()).unwrap();
    assert!(dir.blobs() > 0);
    drop(parsed);
    assert_eq!(dir.blobs(), 0);
}

#[test]
fn mail_left_out_is_listed_before_files_that_are_no_mail() {
    let dir = Temp::new("tree-order");
    let root = tree(&dir, &[("A", 2)]);
    let at = std::path::Path::new(&root);
    for i in 0..300 {
        std::fs::write(at.join(format!("B{i:03}.msf")), b"an index").unwrap();
    }
    std::fs::write(at.join("Z.mbox"), b"not a mailbox").unwrap();
    let r = plain_session().run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert_eq!((r["skipped"][0]["path"].as_str(), r["skipped"][0]["leftOut"].as_bool()), (Some("Z.mbox"), Some(true)), "{}", r["skipped"][0]);
    assert_eq!((r["leftOut"].as_u64(), r["skippedCount"].as_u64()), (Some(1), Some(301)));
}

/// Whether a file under `dir` holds `bytes`.
fn anywhere_in(dir: &std::path::Path, bytes: &[u8]) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|e| match e.file_type().unwrap().is_dir() {
        true => anywhere_in(&e.path(), bytes),
        false => std::fs::read(e.path()).unwrap().windows(bytes.len()).any(|w| w == bytes),
    })
}

/// Content written while a folder is read outlives a save, a sweep and an undo until a redo wants it,
/// goes along with Save As, and is never in the clear beside an encrypted mailbox.
#[test]
fn what_went_to_disk_is_there_after_undo_a_sweep_and_save_as_and_encrypted_with_the_mailbox() {
    use crate::store::{self, convert, seal};
    let whole = |s: &mut Session| {
        let ids: Vec<_> = s.mailbox.messages.keys().copied().collect();
        ids.len() == 40 && ids.into_iter().all(|id| s.loaded_message(id).is_ok_and(|m| m.attachments[0].data.len() == 3_000))
    };
    let sweep = |path: &std::path::Path| store::sweep(path, std::time::Duration::ZERO).unwrap();
    for encrypted in [false, true] {
        let dir = Temp::new(if encrypted { "tree-sealed" } else { "tree-swept" });
        let root = tree(&dir, &[("A", 40)]);
        let mut s = kept_session(&dir);
        if encrypted {
            let (id, key) = (seal::MailboxId::random().unwrap(), seal::MailboxKey::random().unwrap());
            convert::encrypt(&dir.mailbox(), id, &key, &convert::Agreed::default(), &convert::ConvertProgress::default()).unwrap();
            s = Session::at(store::open(&dir.mailbox()).unwrap().mailbox, now(), 0);
            s.path = Some(dir.mailbox());
        }
        s.run("file.importFolderTree", &json!({"path": root})).unwrap();
        assert!(dir.blobs() > 0, "content is on disk already");
        // (Its beginning as it is in the clear: the first of the messages' attachments.)
        let plain = noise(1, 3_000);
        assert_eq!(anywhere_in(&dir.0, &plain[..64]), !encrypted, "in the clear on disk");
        sweep(&dir.mailbox());
        s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
        s.run("edit.undo", &json!({})).unwrap();
        s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
        sweep(&dir.mailbox());
        s.run("edit.redo", &json!({})).unwrap();
        assert!(whole(&mut s), "encrypted: {encrypted}");
        if !encrypted {
            s.run("file.saveAs", &json!({"path": dir.0.join("copy.mailcraft")})).unwrap();
            assert_eq!(crate::io::open_path(&dir.0.join("copy.mailcraft")).unwrap().messages.len(), 40);
        }
    }
}

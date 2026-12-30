// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An mbox file of any size imported by its path (#3366): read a message at a time, its content on
//! disk before the whole of it is read, put in in one go or not at all, and what didn't come in
//! said. The caps are made small, so that no test writes gigabytes.

use std::io::{BufReader, Read};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::import_mbox::{Caps, Job, Progress, job, read, read_from};
use crate::import_pst_memory_tests::{Temp, noise, now};
use crate::spill::MEANWHILE;
use crate::{Session, store};

const PARTED: &str = "Content-Type: multipart/mixed; boundary=\"b\"\n\n--b\nContent-Type: text/plain; charset=utf-8\n\n";

/// Message `i` as it is in the file: a text of its own over what a mailbox file keeps inline, and
/// an attachment.
fn message(i: usize) -> String {
    let file = crate::cmd::base64_encode(&noise(i as u64, 3_000));
    format!(
        "From: Ada <ada@example.org>\nTo: bo@example.org\nSubject: Letter {i}\nMessage-ID: <letter-{i}@example.org>\nDate: Mon, 12 Oct 2026 10:00:{:02} +0000\n{PARTED}Letter {i}.\n\n>From here on it is quoted.\n{}\n--b\nContent-Type: application/octet-stream; name=\"f{i}.bin\"\nContent-Transfer-Encoding: base64\nContent-Disposition: attachment; filename=\"f{i}.bin\"\n\n{file}\n--b--\n",
        i % 60,
        "A line of the letter.\n".repeat(80),
    )
}

fn mbox(messages: impl IntoIterator<Item = usize>) -> String {
    messages.into_iter().map(|i| format!("From ada@example.org Mon Oct 12 10:00:00 2026\n{}\n", message(i))).collect()
}

/// A mailbox kept in a file in `dir`.
fn kept(dir: &Temp) -> Session {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now(), 0);
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    s
}

fn write(dir: &Temp, text: &str) -> String {
    let path = dir.0.join("old.mbox");
    std::fs::write(&path, text).unwrap();
    path.display().to_string()
}

/// More mail at the end of the file at `path`.
pub(crate) fn append(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(bytes).unwrap();
}

fn small(caps: &mut Caps) {
    caps.held = 10_000;
}

fn staged(s: &mut Session, job: Job) -> Result<Value, String> {
    s.staged_mbox = Some(read(job, &Progress::default()).map_err(|e| e.to_string())?);
    s.run("file.import", &json!({"staged": true})).map_err(|e| e.to_string())
}

fn subjects(s: &Session) -> Vec<String> {
    s.mailbox.messages.values().map(|m| m.subject.clone()).collect()
}

#[test]
fn a_file_larger_than_what_is_held_comes_in_whole_with_its_content_on_disk() {
    let dir = Temp::new("mbox-large");
    let path = write(&dir, &mbox(0..40));
    let mut s = kept(&dir);
    let job = job(&s, &path, &path, None).unwrap().with_caps(small);
    let r = staged(&mut s, job).unwrap();
    assert_eq!((r["messages"].as_u64(), r["notRead"].as_u64(), r["tooLarge"].as_u64()), (Some(40), Some(0), Some(0)));
    assert!(r["stoppedAfter"].is_null());
    let held: usize = s.mailbox.messages.values().map(|m| m.body.text.len() + m.attachments.iter().map(|a| a.data.len()).sum::<usize>()).sum();
    assert_eq!(held, 0, "nothing of the content is held in memory");
    // Saved, swept and opened again, every message is what the file has.
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    store::sweep(&dir.mailbox(), std::time::Duration::ZERO).unwrap();
    let back = crate::io::open_path(&dir.mailbox()).unwrap();
    assert_eq!(back.messages.len(), 40);
    for (i, m) in back.messages.values().enumerate() {
        let want = mailcraft_mime_model::parse_fetched(message(i).replace("\n>From ", "\nFrom ").as_bytes());
        assert_eq!((&m.subject, &m.body, m.all_headers()), (&want.subject, &want.body, want.all_headers()));
        assert!(m.body.text.contains("\nFrom here on it is quoted."), "{:?}", m.body.text);
        assert_eq!(*m.attachments[0].data, noise(i as u64, 3_000));
    }
    // One step to undo.
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.messages.is_empty());
}

#[test]
fn a_file_past_512_mb_is_not_refused_for_its_size() {
    // (A file of nothing but a hole: no gigabyte is written.)
    let dir = Temp::new("mbox-hole");
    let path = dir.0.join("huge.mbox");
    std::fs::File::create(&path).unwrap().set_len(crate::io::MAX_FILE + 1).unwrap();
    let path = path.display().to_string();
    assert!(job(&kept(&dir), &path, &path, None).is_ok());
    // Where there is nowhere to put its content, it is, before it is read, with what to do.
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now(), 0);
    let e = s.run("file.import", &json!({"path": path})).unwrap_err().to_string();
    assert!(e.contains("larger than 512 MB") && e.contains("save the mailbox"), "{e}");
}

#[test]
fn what_is_over_a_cap_is_left_out_and_said_and_the_file_again_brings_the_rest() {
    let dir = Temp::new("mbox-caps");
    let big = format!("From x@example.org Mon Oct 12 10:00:00 2026\nSubject: Big\nMessage-ID: <big@example.org>\n\n{}\n\n", "x".repeat(50_000));
    let path = write(&dir, &format!("{}{big}{}", mbox(0..2), mbox(2..9)));
    let mut s = kept(&dir);
    let capped = |s: &Session| {
        job(s, &path, &path, None).unwrap().with_caps(|c| {
            small(c);
            (c.message, c.messages) = (20_000, 5);
        })
    };
    let first = capped(&s);
    let r = staged(&mut s, first).unwrap();
    assert_eq!(
        (r["messages"].as_u64(), r["tooLarge"].as_u64(), r["notRead"].as_u64(), r["stoppedAfter"].as_u64()),
        (Some(5), Some(1), Some(4), Some(5))
    );
    assert_eq!(subjects(&s), (0..5).map(|i| format!("Letter {i}")).collect::<Vec<_>>(), "the neighbours of the one left out are here");
    let again = capped(&s);
    let r = staged(&mut s, again).unwrap();
    assert_eq!((r["messages"].as_u64(), r["already"].as_u64(), r["notRead"].as_u64()), (Some(4), Some(5), Some(0)));
    assert!(r["stoppedAfter"].is_null());
    assert_eq!(subjects(&s), (0..9).map(|i| format!("Letter {i}")).collect::<Vec<_>>());
}

#[test]
fn headers_past_their_share_of_memory_stop_the_import_and_it_is_said() {
    let dir = Temp::new("mbox-headers");
    let path = write(&dir, &mbox(0..40));
    let mut s = kept(&dir);
    let job = job(&s, &path, &path, None).unwrap().with_caps(|c| {
        small(c);
        c.headers = 5_000;
    });
    let r = staged(&mut s, job).unwrap();
    let (came, left) = (r["messages"].as_u64().unwrap(), r["notRead"].as_u64().unwrap());
    assert!(came > 0 && left > 0 && came + left == 40, "{r}");
}

#[test]
fn a_file_cut_short_brings_what_it_has() {
    let dir = Temp::new("mbox-cut");
    let text = mbox(0..3);
    let path = write(&dir, &text[..text.len() - 2_000]);
    let mut s = kept(&dir);
    let r = s.run("file.import", &json!({"path": path})).unwrap();
    assert_eq!(r["messages"], 3);
    assert_eq!(subjects(&s), ["Letter 0", "Letter 1", "Letter 2"]);
}

/// Does something to the file at `path` once `after` bytes of `text` have been read.
struct Meddled<'a, F: FnMut()> {
    text: &'a [u8],
    after: usize,
    then: Option<F>,
}

impl<F: FnMut()> Read for Meddled<'_, F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.after == 0
            && let Some(mut then) = self.then.take()
        {
            then();
            return Err(std::io::Error::other("the drive went"));
        }
        let n = self.text.len().min(buf.len()).min(self.after.max(1));
        buf[..n].copy_from_slice(&self.text[..n]);
        self.text = &self.text[n..];
        self.after = self.after.saturating_sub(n);
        Ok(n)
    }
}

#[test]
fn an_error_or_a_cancel_part_way_changes_nothing() {
    let dir = Temp::new("mbox-error");
    let text = mbox(0..20);
    let path = write(&dir, &text);
    let s = kept(&dir);
    let new = || job(&s, &path, &path, None).unwrap().with_caps(small);
    let half = text.len() / 2;
    let on_disk = std::cell::Cell::new(0);
    let look = || on_disk.set(dir.blobs());
    let e = read_from(BufReader::new(Meddled { text: text.as_bytes(), after: half, then: Some(look) }), new(), &Progress::default());
    assert!(e.err().unwrap().to_string().contains("the drive went"));
    assert!(on_disk.get() > 0, "content had gone to disk by then");
    assert_eq!(dir.blobs(), 0, "and is taken away again");
    let progress = Progress::default();
    let cancel = Meddled { text: text.as_bytes(), after: half, then: Some(|| progress.cancel()) };
    assert_eq!(read_from(BufReader::new(cancel), new(), &progress).err().unwrap().to_string(), "cancelled");
    assert_eq!(dir.blobs(), 0);
    let cancelled = Progress::default();
    cancelled.cancel();
    assert_eq!(read(new(), &cancelled).err().unwrap().to_string(), "cancelled");
    assert!(s.mailbox.messages.is_empty());
}

#[test]
fn a_file_that_grows_while_it_is_read_is_not_taken_for_whole() {
    let dir = Temp::new("mbox-grows");
    let path = write(&dir, &mbox(0..40));
    let s = kept(&dir);
    MEANWHILE.set(Some(Box::new(|path| append(path, mbox([9_999]).as_bytes()))));
    let e = read(job(&s, &path, &path, None).unwrap().with_caps(small), &Progress::default()).err().unwrap().to_string();
    MEANWHILE.set(None);
    assert!(e.contains("changed while it was read"), "{e}");
    assert_eq!(dir.blobs(), 0);
}

/// `s`, with what was read of 20 messages waiting to be put in, their content on disk.
fn waiting(dir: &Temp, s: &mut Session) {
    let path = write(dir, &mbox(0..20));
    let job = job(s, &path, &path, None).unwrap().with_caps(small);
    s.staged_mbox = Some(read(job, &Progress::default()).unwrap());
}

/// The mail waiting is refused, with `why`, and leaves nothing: no message, no content on disk.
fn refused(dir: &Temp, s: &mut Session, before: usize, why: &str) {
    let e = s.run("file.import", &json!({"staged": true})).unwrap_err().to_string();
    assert!(e.contains(why), "{e}");
    assert_eq!((s.mailbox.messages.len(), dir.blobs()), (before, 0));
}

#[test]
fn a_folder_gone_meanwhile_takes_nothing_in_and_leaves_nothing_on_disk() {
    let dir = Temp::new("mbox-folder");
    let mut s = kept(&dir);
    let account = s.mailbox.accounts[0].id;
    let new = s.mailbox.add_folder(account, None, "Old mail").unwrap();
    s.view.folder = new;
    waiting(&dir, &mut s);
    assert!(dir.blobs() > 0);
    s.mailbox.folders.retain(|f| f.id != new);
    refused(&dir, &mut s, 0, "no folder");
}

#[test]
fn room_taken_meanwhile_takes_nothing_in_and_leaves_nothing_on_disk() {
    let dir = Temp::new("mbox-room");
    let mut s = kept(&dir);
    store::TEST_ITEMS.set(store::items_of(&s.mailbox) + 20);
    waiting(&dir, &mut s);
    s.mailbox.add_contact(mailcraft_model::Contact::default());
    refused(&dir, &mut s, 0, "changed while the file was read");
    // With the room it had when the reading started, it comes in.
    s.mailbox.contacts.clear();
    waiting(&dir, &mut s);
    assert_eq!(s.run("file.import", &json!({"staged": true})).unwrap()["messages"], 20);
    store::TEST_ITEMS.set(0);
}

/// A message left out as it was in the folder already, and that no longer is there when the rest
/// goes in, would be lost and counted as here.
#[test]
fn a_message_here_already_and_removed_meanwhile_is_not_said_to_be_here() {
    let dir = Temp::new("mbox-removed");
    let mut s = kept(&dir);
    let path = write(&dir, &mbox(0..1));
    s.run("file.import", &json!({"path": path})).unwrap();
    let had = *s.mailbox.messages.keys().next().unwrap();
    waiting(&dir, &mut s);
    s.mailbox.messages.remove(&had);
    refused(&dir, &mut s, 0, "changed while the file was read");
    waiting(&dir, &mut s);
    assert_eq!(s.run("file.import", &json!({"staged": true})).unwrap()["messages"], 20);
    // Nothing changed: what is here is left out, a message twice in the file too.
    let path = write(&dir, &mbox([0, 30, 30]));
    let r = s.run("file.import", &json!({"path": path})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["already"].as_u64()), (Some(1), Some(2)));
}

/// The same mail (by its Message-ID, date and people) came in meanwhile with another attachment: the
/// copy read is left out, and what only it names goes from disk.
#[test]
fn content_of_a_message_that_came_in_meanwhile_does_not_stay_on_disk() {
    let dir = Temp::new("mbox-meanwhile");
    let mut s = kept(&dir);
    waiting(&dir, &mut s);
    let mut other = mailcraft_mime_model::parse_fetched(message(3).as_bytes());
    other.attachments.clear();
    other.body.text = "Short.".into();
    other.folder = s.staged_mbox.as_ref().unwrap().folder;
    s.mailbox.add_message(other).unwrap();
    let r = s.run("file.import", &json!({"staged": true})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["already"].as_u64()), (Some(19), Some(1)));
    assert_eq!(dir.blobs(), 38, "a text and an attachment of each that came in");
}

/// Where the mailbox has no file, one that has grown since it was looked at is refused as it is opened.
#[test]
fn a_file_grown_past_what_memory_takes_before_it_is_read_is_refused() {
    let dir = Temp::new("mbox-unsaved");
    let path = write(&dir, &mbox(0..2));
    let s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now(), 0);
    let job = job(&s, &path, &path, None).unwrap();
    // (A hole: no gigabyte is written.)
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(crate::io::MAX_FILE + 1).unwrap();
    let e = read(job, &Progress::default()).err().expect("refused").to_string();
    assert!(e.contains("save the mailbox"), "{e}");
}

/// Content that couldn't be removed when its import was let go of isn't kept from the sweep.
#[cfg(unix)]
#[test]
fn content_that_could_not_be_taken_back_goes_with_a_later_sweep() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Temp::new("mbox-later");
    let mut s = kept(&dir);
    waiting(&dir, &mut s);
    let subs: Vec<_> = std::fs::read_dir(store::blob_dir(&dir.mailbox())).unwrap().flatten().filter(|e| e.path().is_dir()).collect();
    let mode = |m: u32| subs.iter().for_each(|e| std::fs::set_permissions(e.path(), std::fs::Permissions::from_mode(m)).unwrap());
    mode(0o500);
    s.staged_mbox = None;
    mode(0o700);
    // (A user who may remove anything, as root, has them gone already.)
    store::sweep(&dir.mailbox(), std::time::Duration::ZERO).unwrap();
    assert_eq!(dir.blobs(), 0);
}

#[test]
fn a_mailbox_moved_meanwhile_takes_nothing_in() {
    let dir = Temp::new("mbox-moved");
    let path = write(&dir, &mbox(0..5));
    let mut s = kept(&dir);
    let job = job(&s, &path, &path, None).unwrap().with_caps(small);
    let progress = Arc::new(Progress::default());
    s.mbox_reading = Arc::downgrade(&progress);
    let e = s.run("file.save", &json!({"path": dir.0.join("elsewhere.mailcraft")})).unwrap_err().to_string();
    assert!(e.contains("being imported"), "{e}");
    let read = read(job, &progress).unwrap();
    drop(progress);
    s.run("file.save", &json!({"path": dir.0.join("elsewhere.mailcraft")})).unwrap();
    s.staged_mbox = Some(read);
    let e = s.run("file.import", &json!({"staged": true})).unwrap_err().to_string();
    assert!(e.contains("moved to another file"), "{e}");
    assert!(s.mailbox.messages.is_empty());
}

#[test]
fn an_encrypted_mailbox_gets_its_content_encrypted() {
    use store::{convert, seal};
    let dir = Temp::new("mbox-sealed");
    drop(kept(&dir));
    let (id, key) = (seal::MailboxId::random().unwrap(), seal::MailboxKey::random().unwrap());
    convert::encrypt(&dir.mailbox(), id, &key, &convert::Agreed::default(), &convert::ConvertProgress::default()).unwrap();
    let mut s = Session::at(store::open(&dir.mailbox()).unwrap().mailbox, now(), 0);
    s.path = Some(dir.mailbox());
    let path = write(&dir, &mbox(0..10));
    let job = job(&s, &path, &path, None).unwrap().with_caps(small);
    staged(&mut s, job).unwrap();
    std::fs::remove_file(&path).unwrap();
    let ids: Vec<_> = s.mailbox.messages.keys().copied().collect();
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(*s.loaded_message(*id).unwrap().attachments[0].data, noise(i as u64, 3_000));
    }
    let mut dirs = vec![dir.0.clone()];
    let mut files = 0;
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                dirs.push(e.path());
                continue;
            }
            files += 1;
            let bytes = std::fs::read(e.path()).unwrap();
            assert!(!bytes.windows(20).any(|w| w == b"A line of the letter"), "{} is in the clear", e.path().display());
        }
    }
    assert!(files > 20, "each text and each attachment");
}

#[test]
fn an_mbox_without_its_extension_is_told_by_its_bytes_and_a_message_file_is_not_one() {
    let dir = Temp::new("mbox-names");
    let mut s = kept(&dir);
    let bare = dir.0.join("Inbox");
    std::fs::write(&bare, mbox(0..3)).unwrap();
    assert_eq!(s.run("file.import", &json!({"path": bare})).unwrap()["messages"], 3);
    let one = dir.0.join("one.eml");
    std::fs::write(&one, message(7)).unwrap();
    assert_eq!(s.run("file.import", &json!({"path": one})).unwrap()["format"], "eml");
    let empty = dir.0.join("empty.mbox");
    std::fs::write(&empty, "\n\n").unwrap();
    assert!(s.run("file.import", &json!({"path": empty})).unwrap_err().to_string().contains("has no messages"));
}

#[test]
fn a_disk_that_cannot_take_the_content_fails_the_import_and_changes_nothing() {
    let dir = Temp::new("mbox-nodisk");
    let path = write(&dir, &mbox(0..40));
    let mut s = kept(&dir);
    // (Where the content goes there is a file, so that nothing can be written there.)
    let blobs = store::blob_dir(&dir.mailbox());
    let _ = std::fs::remove_dir_all(&blobs);
    std::fs::write(&blobs, b"in the way").unwrap();
    let job = job(&s, &path, &path, None).unwrap().with_caps(small);
    assert!(staged(&mut s, job).is_err());
    assert!(s.mailbox.messages.is_empty());
}

/// A mailbox is told by its first bytes whatever it is called: never read as an mbox file.
#[test]
fn a_mailbox_file_called_mbox_is_not_imported_as_mail() {
    let dir = Temp::new("mbox-mailbox");
    let mut s = kept(&dir);
    let named = dir.0.join("mailbox.mbox");
    std::fs::copy(dir.mailbox(), &named).unwrap();
    let e = s.run("file.import", &json!({"path": named})).unwrap_err().to_string();
    assert!(e.contains("whole mailbox"), "{e}");
    assert!(s.mailbox.messages.is_empty());
}

/// Every message is here whole, its attachment read from disk.
fn whole(s: &mut Session, n: usize) -> bool {
    let ids: Vec<_> = s.mailbox.messages.keys().copied().collect();
    ids.len() == n && ids.into_iter().all(|id| s.loaded_message(id).is_ok_and(|m| m.attachments[0].data.len() == 3_000))
}

/// The invariant of `store::Written`: what a reading that doesn't come in wrote goes, and nothing
/// that was there before, or that the mailbox, an undo step or another reading names.
#[test]
fn a_reading_let_go_of_takes_back_only_what_it_wrote_and_nothing_names() {
    let dir = Temp::new("mbox-back");
    let (some, all) = (dir.0.join("some.mbox"), dir.0.join("all.mbox"));
    std::fs::write(&some, mbox(0..20)).unwrap();
    std::fs::write(&all, mbox(0..40)).unwrap();
    // (Another folder than the one the first import goes to, so that nothing is there already.)
    let reading = |s: &Session, path: &std::path::Path, folder: Option<u64>| {
        let path = path.display().to_string();
        read(job(s, &path, &path, folder).unwrap().with_caps(small), &Progress::default()).unwrap()
    };
    let mut s = kept(&dir);
    let other = s.mailbox.folders.iter().map(|f| f.id).find(|f| *f != s.view.folder && !s.mailbox.is_send_queue(*f));
    // Another reading of the same mail, not put in yet: begun after, and before.
    let first = reading(&s, &all, other);
    let a = reading(&s, &some, None);
    drop(first);
    s.staged_mbox = Some(a);
    s.run("file.import", &json!({"staged": true})).unwrap();
    assert!(whole(&mut s, 20), "what another reading asked for stays");
    let before = dir.blobs();
    // The mailbox, not saved yet.
    drop(reading(&s, &all, other));
    assert!(whole(&mut s, 20));
    // Saved.
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    drop(reading(&s, &all, other));
    assert!(whole(&mut s, 20));
    // Named by nothing but the step to redo.
    s.run("edit.undo", &json!({})).unwrap();
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    drop(reading(&s, &all, other));
    s.run("edit.redo", &json!({})).unwrap();
    assert!(whole(&mut s, 20));
    assert_eq!(dir.blobs(), before, "what was there is there, and nothing more");
}

/// The same content asked for by an import that comes in while a reading of it is let go of.
#[test]
fn what_a_later_import_took_over_from_a_reading_stays() {
    let dir = Temp::new("mbox-over");
    let path = write(&dir, &mbox(0..20));
    let mut s = kept(&dir);
    let new = |s: &Session| read(job(s, &path, &path, None).unwrap().with_caps(small), &Progress::default()).unwrap();
    let (wrote, found) = (new(&s), new(&s));
    s.staged_mbox = Some(found);
    s.run("file.import", &json!({"staged": true})).unwrap();
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    drop(wrote);
    assert!(whole(&mut s, 20));
    let back = crate::io::open_path(&dir.mailbox()).unwrap();
    assert!(back.messages.values().all(|m| m.attachments[0].data.len() == 3_000));
}

/// Content that was there before a reading, though nothing this program knows of names it, is not
/// the reading's to take away.
#[test]
fn content_that_was_there_before_a_reading_stays() {
    let dir = Temp::new("mbox-there");
    let path = write(&dir, &mbox(0..20));
    let s = kept(&dir);
    let new = || read(job(&s, &path, &path, None).unwrap().with_caps(small), &Progress::default()).unwrap();
    let earlier = new();
    let written = earlier.written.as_ref().unwrap();
    earlier.messages.iter().for_each(|m| written.comes_in(m));
    written.keep();
    drop(earlier);
    store::end_session_for_test(&dir.mailbox());
    let there = dir.blobs();
    assert!(there > 0);
    drop(new());
    assert_eq!(dir.blobs(), there);
}

/// Content a .pst import writes ahead too, which no message names yet: the later asker's.
#[test]
fn content_somebody_else_asked_for_since_stays() {
    let dir = Temp::new("mbox-asked");
    let path = write(&dir, &mbox(0..20));
    let s = kept(&dir);
    let reading = read(job(&s, &path, &path, None).unwrap().with_caps(small), &Progress::default()).unwrap();
    let file = noise(3, 3_000);
    store::stash(&dir.mailbox(), &store::Digest::of(&file), &file).unwrap();
    drop(reading);
    assert_eq!(dir.blobs(), 1, "the one asked for, and nothing else");
}

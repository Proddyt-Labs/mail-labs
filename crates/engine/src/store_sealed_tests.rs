// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An encrypted mailbox on disk: nothing of it in the clear, nothing written without its key, what
//! was moved or changed told from what was written, and one whole mailbox left wherever turning
//! encryption on or off is stopped.

use super::super::convert::{self, Agreed, ConvertProgress, FREE, Lost, REMAINS, Refused, STOP_AT, STOPPED, UNREADABLE, UNREMOVABLE};
use super::super::seal::{self, MailboxId, MailboxKey, MailboxKeys};
use super::headers::with_exchange_headers;
use super::*;

#[path = "store_tidy_tests.rs"]
mod tidy;

#[path = "store_linked_tests.rs"]
mod linked;

#[path = "store_linked_files_tests.rs"]
mod linked_files;
#[cfg(unix)]
#[path = "store_names_tests.rs"]
mod names;

/// Words of the mail that must be nowhere on the disk of an encrypted mailbox.
const SECRETS: [&str; 7] = [
    "Zanzibar-subject",
    "quokka.sender@example.org",
    "body-marmalade",
    "html-tangerine",
    "attachment-periwinkle",
    "contact-obsidian",
    "document-saffron",
];

fn secret_mailbox(messages: usize) -> Mailbox {
    let mut mb = with_exchange_headers(messages);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for (n, id) in ids.iter().enumerate() {
        let mut m = Message::clone(mb.message(*id).unwrap());
        m.subject = format!("{} {n}", SECRETS[0]);
        m.from = Address::new("Quokka", SECRETS[1]);
        m.body.text = if n % 2 == 0 { SECRETS[2].into() } else { format!("{} {n}\n", SECRETS[2]).repeat(200) };
        m.body.html = Some(format!("<p>{} {n}</p>", SECRETS[3]).repeat(150));
        m.attachments.push(Attachment::new(format!("{}.txt", SECRETS[4]), "text/plain", format!("{} {n}\n", SECRETS[4]).repeat(300).into_bytes()));
        mb.messages.insert(*id, Arc::new(m));
    }
    mb.add_contact(mailcraft_model::Contact { display_name: SECRETS[5].into(), ..Default::default() });
    mb
}

/// What the owner agrees to who goes on when shown the copies there are.
fn shown(path: &Path) -> Agreed {
    Agreed { copies: convert::plain_copies(path), ..Agreed::default() }
}

struct Sealed {
    id: MailboxId,
    key: MailboxKey,
}

impl Sealed {
    fn new() -> Sealed {
        Sealed { id: MailboxId::random().unwrap(), key: MailboxKey::random().unwrap() }
    }

    fn encrypt(&self, path: &Path) -> convert::Converted {
        convert::encrypt(path, self.id, &self.key, &shown(path), &ConvertProgress::default()).unwrap()
    }

    /// As when the program is started again: nothing is known of the mailbox but what is on disk.
    fn restart(&self, path: &Path) {
        seal::forget(&self.id);
        convert::restart(path);
        *lock(&shared(path).state) = State::default();
        for end in [PLAIN, seal::FOLDER] {
            pack::forget(&beside(path, end));
        }
        clear_cache();
    }
}

impl MailboxKeys for Sealed {
    fn key(&self, id: &MailboxId) -> Result<Option<MailboxKey>, String> {
        Ok((*id == self.id).then(|| self.key.clone()))
    }
}

/// Every file under `dir`, with its bytes; but for the mailbox's lock, which is there or not.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    files(dir).into_iter().filter(|(f, _)| f.extension().is_none_or(|x| x != "lock")).map(|(f, _)| (f.clone(), fs::read(&f).unwrap())).collect()
}

#[track_caller]
fn assert_nothing_in_the_clear(dir: &Path, mb: &Mailbox) {
    let mut names: Vec<String> = Vec::new();
    for m in mb.messages.values() {
        names.extend(content_names(m.id, m).iter().map(|r| Digest(r.sha256).hex()));
    }
    for (file, bytes) in snapshot(dir) {
        for secret in SECRETS {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()), "{secret} is in {}", file.display());
            assert!(!file.to_string_lossy().contains(secret));
        }
        assert!(!names.iter().any(|n| file.to_string_lossy().contains(n.as_str())), "{} is named by what it holds", file.display());
    }
}

/// The mailbox at `path`, read whole, is `mb`.
#[track_caller]
fn assert_is(path: &Path, mb: &Mailbox) {
    clear_cache();
    let mut opened = open(path).unwrap();
    assert_eq!((opened.unavailable, opened.lost_saves, opened.lost_records, opened.unfinished), (0, 0, 0, 0));
    load(path, &mut opened);
    let said = |mb: &Mailbox| -> Vec<String> {
        mb.messages
            .values()
            .map(|m| {
                let parts: Vec<&[u8]> = m.attachments.iter().map(|a| a.data.as_slice()).collect();
                format!(
                    "{} {} {} {:?} {:?} {:?} {:?}",
                    m.id,
                    m.subject,
                    m.read,
                    m.body.text,
                    m.body.html,
                    Digest::of(&parts.concat()),
                    m.all_headers()
                )
            })
            .collect()
    };
    assert_eq!(said(&opened.mailbox), said(mb));
    assert_eq!(opened.mailbox.contacts, mb.contacts);
}

fn read_one(mb: &mut Mailbox, n: usize) {
    let id = *mb.messages.keys().nth(n).unwrap();
    let m = Arc::make_mut(mb.messages.get_mut(&id).unwrap());
    m.read = !m.read;
}

#[test]
fn an_encrypted_mailbox_is_the_same_mailbox_with_nothing_of_it_in_the_clear() {
    let mut mb = secret_mailbox(12);
    let t = Temp::new("sealed-whole");
    let path = t.file();
    save(&path, &mb).unwrap();
    // What else MailCraft keeps beside it: documents of a calendar server, the word index, and
    // copies of earlier files.
    let mut docs = crate::dav_raw::Store::open(&path, 7);
    assert!(docs.keep("/cal/one.ics", "\"1\"", SECRETS[6], 0, &HashMap::new));
    drop(docs);
    let mut words = crate::words::Words::open(&path, mb.messages.values().cloned().collect());
    words.wait();
    assert!(words_file(&path).exists());
    for aside in
        ["mailbox.mailcraft.format1", "mailbox.mailcraft.damaged-17", "mailbox.mailcraft.before-0.9.0", "mailbox (backup 2026-10-16).mailcraft"]
    {
        fs::copy(&path, t.0.join(aside)).unwrap();
    }
    fs::write(t.0.join("mailbox.mailcraft.1-ab-2.tmp"), SECRETS[2]).unwrap();
    assert_eq!(convert::plain_copies(&path).len(), 4);

    let sealed = Sealed::new();
    let done = sealed.encrypt(&path);
    assert_eq!((done.missing, done.left), (0, Vec::new()));
    assert!(done.pieces > 12);
    assert_nothing_in_the_clear(&t.0, &mb);
    assert!(!convert::unfinished(&path) && !beside(&path, PLAIN).exists() && !words_file(&path).exists());
    assert_is(&path, &mb);
    assert_eq!(crate::dav_raw::read(&path, 7, "/cal/one.ics", "\"1\"").as_deref(), Some(SECRETS[6]));
    assert!(crate::dav_raw::has(&path, 7, "/cal/one.ics", "\"1\"") && !crate::dav_raw::has(&path, 7, "/cal/one.ics", "\"2\""));

    // Saves appended, the whole rewrite, a sweep, more documents, the words again.
    for n in 0..8 {
        read_one(&mut mb, n);
        let saved = save(&path, &mb).unwrap();
        assert!(!saved.compacted || n == 0, "{n}: {saved:?}");
    }
    let mut m = Message::clone(mb.messages.values().next().unwrap());
    (m.id, m.body.text) = (0, format!("{} late", SECRETS[2]).repeat(500));
    mb.add_message(m).unwrap();
    save(&path, &mb).unwrap();
    let mut docs = crate::dav_raw::Store::open(&path, 7);
    assert!(docs.has_one("/cal/one.ics"));
    assert!(docs.keep("/cal/two.ics", "\"2\"", SECRETS[6], 0, &HashMap::new));
    drop(docs);
    crate::dav_raw::settle();
    drop(words);
    let mut words = crate::words::Words::open(&path, mb.messages.values().cloned().collect());
    words.wait();
    assert!(words.complete() || words.lock().is_some());
    sweep(&path, Duration::ZERO).unwrap();
    assert_nothing_in_the_clear(&t.0, &mb);
    assert!(!words_file(&path).exists());
    assert_is(&path, &mb);

    // A new start: nothing without the key, everything with it.
    drop(words);
    sealed.restart(&path);
    assert!(is_locked(&path) && sealed_id(&path).unwrap() == Some(sealed.id));
    unlock_with(&path, &sealed).unwrap();
    assert_is(&path, &mb);

    // And in the clear again.
    let done = convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap();
    assert_eq!((done.missing, done.left), (0, Vec::new()));
    assert!(!beside(&path, seal::FOLDER).exists() && !beside(&path, SEALED_DAV).exists());
    assert!(fs::read(&path).unwrap().starts_with(crate::io::INDEX_MAGIC));
    assert_is(&path, &mb);
    assert_eq!(crate::dav_raw::read(&path, 7, "/cal/two.ics", "\"2\"").as_deref(), Some(SECRETS[6]));
    read_one(&mut mb, 1);
    save(&path, &mb).unwrap();
    assert_is(&path, &mb);
}

#[test]
fn a_mailbox_open_while_it_is_encrypted_goes_on_as_it_was() {
    let t = Temp::new("sealed-live");
    let path = t.file();
    save(&path, &secret_mailbox(10)).unwrap();
    // Opened as a window does: most of its content stays on disk, named on the messages.
    let mut mb = with_budget(1, || open(&path).unwrap().mailbox);
    let whole_one = whole(&path);
    let reader = Reader::new(&path);
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    clear_cache();
    let m = mb.messages.values().find(|m| m.kept.as_deref().is_some_and(|k| k.html.is_some())).unwrap().clone();
    let html = m.kept.as_deref().unwrap().html.unwrap();
    assert!(fetch(&path, &html).is_ok(), "read from where it is now");
    assert!(reader.read(&html).is_some(), "by a reader from before, too");
    assert!(save(&path, &mb).unwrap().compacted || !is_locked(&path));
    read_one(&mut mb, 2);
    save(&path, &mb).unwrap();
    // Content written ahead of its message goes into the sealed folder.
    let ahead = format!("{} ahead", SECRETS[4]).repeat(100).into_bytes();
    let r = stash(&path, &Digest::of(&ahead), &ahead).unwrap();
    assert_eq!(fetch(&path, &r).unwrap().as_slice(), ahead);
    assert_nothing_in_the_clear(&t.0, &whole_one);
    let mut now = whole_one.clone();
    read_one(&mut now, 2);
    assert_is(&path, &now);
}

/// Everything that writes, asked to write a mailbox it has no key for.
#[test]
fn without_the_key_nothing_is_opened_written_swept_or_begun_anew() {
    let mb = secret_mailbox(8);
    let t = Temp::new("sealed-locked");
    let path = t.file();
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    // Something for a sweep, and an interrupted change, to be tempted by.
    fs::create_dir_all(beside(&path, seal::FOLDER).join("ab")).unwrap();
    fs::write(beside(&path, seal::FOLDER).join("ab").join("ab".repeat(32)), b"orphan").unwrap();
    fs::write(beside(&path, convert::CONVERTING), b"plain\n").unwrap();
    sealed.restart(&path);
    let before = snapshot(&t.0);
    let fresh = Mailbox::with_local_account("Nobody", "nobody@example.org");
    let locked = |e: String| assert!(e.contains("encrypted"), "{e}");
    let all = |fresh: &Mailbox| {
        locked(open(&path).unwrap_err());
        locked(open_for_window(&path, &OpenProgress::default()).unwrap_err());
        locked(open_ahead(&path, &OpenProgress::default()).unwrap_err());
        locked(save(&path, fresh).unwrap_err());
        locked(save_within(&path, fresh, Duration::from_millis(50)).unwrap_err());
        locked(save_single(&path, fresh).unwrap_err());
        locked(stash(&path, &Digest::of(b"x"), b"x").unwrap_err());
        locked(copy_content(&path, &t.0.join("other.mailcraft"), &mb).unwrap_err());
        locked(save_copy(&path, &t.0.join("other.mailcraft"), fresh).unwrap_err());
        locked(keep_sealed(&path, &t.0.join("other.mailcraft")).unwrap_err());
        locked(sweep(&path, Duration::ZERO).unwrap_err());
        locked(convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap_err().to_string());
        locked(
            convert::encrypt(&path, MailboxId::random().unwrap(), &MailboxKey::random().unwrap(), &Agreed::default(), &ConvertProgress::default())
                .unwrap_err()
                .to_string(),
        );
        forget_when_saved(&path, 1, content_names(1, mb.messages.values().next().unwrap()));
        assert_eq!(forget_due(&path, 1), Swept::default());
        assert_eq!(remove_unwritten(&path), 0);
        convert::look_beside(&path);
        assert!(convert::remove_left(&path).is_err() && convert::set_aside(&path).is_err());
        let mut docs = crate::dav_raw::Store::open(&path, 7);
        docs.keep("/cal/one.ics", "\"1\"", "x", 0, &HashMap::new);
        drop(docs);
        crate::dav_raw::sweep(&path, 7, &HashSet::new());
        crate::dav_raw::settle();
        let mut words = crate::words::Words::open(&path, mb.messages.values().cloned().collect());
        words.wait();
        drop(words);
        let saver = Saver::spawn(|| {}).unwrap();
        saver.submit(&path, fresh, 9);
        saver.sweep_later(&path);
        saver.flush();
        assert!(saver.reports().iter().all(|r| r.result.is_err()));
        drop(saver);
        assert_eq!(snapshot(&t.0), before);
    };
    all(&fresh);
    // A wrong key opens nothing and changes nothing either.
    assert_eq!(unlock(&path, &MailboxKey::random().unwrap()).unwrap_err(), seal::WRONG_KEY);
    all(&fresh);
    struct Refusing;
    impl MailboxKeys for Refusing {
        fn key(&self, _: &MailboxId) -> Result<Option<MailboxKey>, String> {
            Err("the credential store is locked".into())
        }
    }
    locked(unlock_with(&path, &Refusing).unwrap_err());
    // Through a session, as File › Open, File › Save As over it, and a new mailbox saved there.
    let mut s = Session::new(fresh.clone());
    let file = json!({"path": path.to_string_lossy()});
    assert!(s.run("file.open", &file).is_err());
    assert!(s.path.is_none(), "a mailbox that didn't open is no place to save to");
    assert!(s.run("file.save", &file).is_err() && s.run("file.saveAs", &file).is_err());
    assert_eq!(snapshot(&t.0), before);
    // And with the key it is all there still.
    unlock_with(&path, &sealed).unwrap();
    assert_is(&path, &mb);
}

#[test]
fn a_file_that_changed_form_under_a_program_is_not_written_over() {
    let mb = secret_mailbox(4);
    let t = Temp::new("sealed-swapped");
    let path = t.file();
    save(&path, &mb).unwrap();
    let plain = fs::read(&path).unwrap();
    Sealed::new().encrypt(&path);
    // The plain file is put back by something else, while the encrypted one is open here.
    fs::write(&path, &plain).unwrap();
    let mut changed = mb.clone();
    read_one(&mut changed, 0);
    assert_eq!(save(&path, &changed).unwrap_err(), format!("{}: {NOT_SEALED_NOW}", path.display()));
    assert_eq!(fs::read(&path).unwrap(), plain);
}

#[test]
fn an_older_mailcraft_takes_it_for_a_newer_ones() {
    let t = Temp::new("sealed-older");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    Sealed::new().encrypt(&path);
    let bytes = fs::read(&path).unwrap();
    // What every MailCraft before this looks at: not its own form, but the family's name.
    assert!(!bytes.starts_with(crate::io::INDEX_MAGIC) && bytes.starts_with(crate::io::FAMILY) && index::is_ours(&bytes[..16]));
    // The browser and a phone, which have no key, say what it is.
    let e = crate::io::read_mailbox(&bytes).unwrap_err();
    assert!(e.contains("encrypted"), "{e}");
    assert_eq!(crate::io::Format::detect("mail.bin", &bytes), Some(crate::io::Format::Mailbox));
    assert_eq!(crate::store_before::format_on_disk(&path).unwrap(), Some(INDEX_VERSION));
}

/// The frames of a sealed file after its header: where each begins, its kind.
fn frames(bytes: &[u8]) -> Vec<(usize, usize, u8)> {
    let mut at = seal::HEADER_LEN as usize;
    let mut out = Vec::new();
    while at < bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize + index::FRAME as usize;
        out.push((at, at + len, bytes[at + 4]));
        at += len;
    }
    out
}

/// An encrypted mailbox of `mb` with `saves` changes appended; its bytes after each save.
fn appended(path: &Path, sealed: &Sealed, mb: &mut Mailbox, saves: usize) -> Vec<Vec<u8>> {
    save(path, mb).unwrap();
    sealed.encrypt(path);
    let mut out = vec![];
    for n in 0..=saves {
        read_one(mb, n);
        save(path, mb).unwrap();
        out.push(fs::read(path).unwrap());
    }
    out
}

fn put_back(sealed: &Sealed, path: &Path, bytes: &[u8]) -> Result<Opened, String> {
    fs::write(path, bytes).unwrap();
    sealed.restart(path);
    unlock_with(path, sealed)?;
    open(path)
}

#[test]
fn records_and_saves_moved_left_out_or_brought_from_elsewhere_are_not_read() {
    let t = Temp::new("sealed-moved");
    let path = t.file();
    let sealed = Sealed::new();
    let mut mb = secret_mailbox(6);
    let states = appended(&path, &sealed, &mut mb, 3);
    let last = states.last().unwrap().clone();
    let read = |mb: &Mailbox| mb.messages.values().map(|m| m.read).collect::<Vec<_>>();
    assert_eq!(read(&put_back(&sealed, &path, &last).unwrap().mailbox), read(&mb));
    // Each save begins with a salt nothing else has.
    let begins: Vec<Vec<u8>> = frames(&last).iter().filter(|f| f.2 == 5).map(|f| last[f.0 + 5..f.0 + 37].to_vec()).collect();
    assert_eq!(begins.iter().collect::<HashSet<_>>().len(), 3);
    // A file cut back to the end of an earlier save is that save (no file can say it isn't the newest).
    let one = states[1].len();
    assert_eq!(put_back(&sealed, &path, &last[..one]).unwrap().unfinished, 0);
    let (first, second, third) = (&last[states[0].len()..one], &last[one..states[2].len()], &last[states[2].len()..]);
    let base = &last[..states[0].len()];
    for (what, bytes, kept) in [
        ("two saves swapped", [base, second, first, third].concat(), 0),
        ("one left out", [base, first, third].concat(), 1),
        ("one twice", [base, first, first, second].concat(), 1),
    ] {
        let opened = put_back(&sealed, &path, &bytes).unwrap();
        assert!(opened.unfinished > 0 && opened.lost_saves > 0, "{what}: {opened:?}");
        let mut expected = open_state(&sealed, &path, &states[kept]);
        assert_eq!(read(&opened.mailbox), read(&expected), "{what}");
        expected.messages = Default::default();
    }
    // Two messages' records swapped in the whole mailbox: both are lost, nothing is mixed up.
    let puts: Vec<_> = frames(base).into_iter().filter(|f| f.2 == 2).collect();
    let swapped = [&base[..puts[0].0], &base[puts[1].0..puts[1].1], &base[puts[0].0..puts[0].1], &base[puts[1].1..]].concat();
    assert_eq!(put_back(&sealed, &path, &swapped).unwrap().lost_records, 2);
    // A save of the same mailbox's file from before it was written whole again.
    put_back(&sealed, &path, &last).unwrap();
    let other = {
        let shared = shared(&path);
        let mut st = lock(&shared.state);
        compact(&mut st, &path, &mb, None, 0, &[], &Progress::default()).unwrap();
        fs::read(&path).unwrap()
    };
    assert_ne!(other[..120], base[..120]);
    let opened = put_back(&sealed, &path, &[other.as_slice(), first].concat()).unwrap();
    assert!(opened.lost_saves > 0 && read(&opened.mailbox) == read(&mb), "{opened:?}");
    // The kind of a record changed.
    let mut kind = last.clone();
    let at = frames(&last).iter().rfind(|f| f.2 == 2).unwrap().0;
    kind[at + 4] = 1;
    assert!(put_back(&sealed, &path, &kind).unwrap().lost_saves > 0);
}

fn open_state(sealed: &Sealed, path: &Path, bytes: &[u8]) -> Mailbox {
    put_back(sealed, path, bytes).unwrap().mailbox
}

#[test]
fn a_save_cut_short_at_any_byte_leaves_the_one_before_it_and_the_next_is_whole() {
    let t = Temp::new("sealed-torn");
    let path = t.file();
    let sealed = Sealed::new();
    let mut mb = secret_mailbox(3);
    let states = appended(&path, &sealed, &mut mb, 1);
    let read = |mb: &Mailbox| mb.messages.values().map(|m| m.read).collect::<Vec<_>>();
    let before = read(&open_state(&sealed, &path, &states[0]));
    let mut salts = HashSet::new();
    for len in states[0].len()..states[1].len() {
        let mut opened = put_back(&sealed, &path, &states[1][..len]).unwrap();
        assert_eq!(read(&opened.mailbox), before, "cut to {len}");
        assert_eq!(opened.unfinished, (len - states[0].len()) as u64);
        // (Every so often, for the time it takes.)
        if len % 97 == 0 {
            read_one(&mut opened.mailbox, 1);
            save(&path, &opened.mailbox).unwrap();
            let bytes = fs::read(&path).unwrap();
            assert!(salts.insert(bytes[40..88].to_vec()), "a file's id and salt come twice");
            assert_eq!(read(&open_state(&sealed, &path, &bytes)), read(&opened.mailbox));
        }
    }
    // Zeros where a save was to go.
    let opened = put_back(&sealed, &path, &[states[0].as_slice(), &[0; 5_000]].concat()).unwrap();
    assert_eq!((read(&opened.mailbox), opened.unfinished), (before, 0));
}

#[test]
fn a_damaged_file_is_kept_aside_encrypted_and_what_it_may_name_is_not_swept() {
    let t = Temp::new("sealed-damaged");
    let path = t.file();
    let sealed = Sealed::new();
    let mut mb = secret_mailbox(6);
    let states = appended(&path, &sealed, &mut mb, 2);
    let mut spoilt = states[2].clone();
    let at = states[1].len() + 60;
    spoilt[at] ^= 1;
    let mut opened = put_back(&sealed, &path, &spoilt).unwrap();
    assert!(opened.lost_saves > 0);
    let id = *opened.mailbox.messages.keys().next().unwrap();
    opened.mailbox.messages.remove(&id);
    save(&path, &opened.mailbox).unwrap();
    let aside: Vec<PathBuf> = kept_aside(&path, &[DAMAGED]);
    assert_eq!(aside.len(), 1);
    assert_eq!(fs::read(&aside[0]).unwrap(), spoilt);
    let count = files(&beside(&path, seal::FOLDER)).len();
    drop(opened);
    assert_eq!(sweep(&path, Duration::ZERO).unwrap().removed, 0);
    assert_eq!(files(&beside(&path, seal::FOLDER)).len(), count);
    fs::remove_file(&aside[0]).unwrap();
    assert!(sweep(&path, Duration::ZERO).unwrap().removed > 0, "and goes when the damaged file does");
    assert_nothing_in_the_clear(&t.0, &mb);
}

#[test]
fn a_content_file_or_block_put_in_anothers_place_is_unavailable() {
    let t = Temp::new("sealed-content");
    let path = t.file();
    let mb = secret_mailbox(6);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let dir = blob_dir(&path);
    let bodies: Vec<Ref> = mb.messages.values().filter_map(|m| m.body.html.as_ref()).map(|h| Ref::of(h.as_bytes())).collect();
    let (one, two) = (bodies[0], *bodies.iter().find(|r| r.len == bodies[0].len && r.hash != bodies[0].hash).unwrap());
    let file = |r: &Ref| blob_path(&dir, &r.hash).unwrap().1;
    let was = fs::read(file(&one)).unwrap();
    assert_eq!(was.len() as u64, one.len + seal::EXTRA);
    fs::copy(file(&two), file(&one)).unwrap();
    assert!(get(&dir, &one, &Folders::new()).is_none() && get(&dir, &two, &Folders::new()).is_some());
    let mut spoilt = was.clone();
    spoilt[40] ^= 1;
    fs::write(file(&one), &spoilt).unwrap();
    assert!(get(&dir, &one, &Folders::new()).is_none());
    fs::write(file(&one), &was).unwrap();
    assert!(get(&dir, &one, &Folders::new()).is_some());
    // A block moved within its pack doesn't open where it isn't.
    let r = mb.messages.values().map(|m| Ref::of(&m.header_block.data)).find(|r| r.len > INLINE_MAX as u64).unwrap();
    let loc = pack::find(&dir, &r.hash).unwrap();
    let file = dir.join(pack::name(loc.pack).unwrap());
    let bytes = fs::read(&file).unwrap();
    let at = loc.at as usize;
    let sealed_block = bytes[at..at + (r.len + seal::EXTRA) as usize].to_vec();
    fs::write(&file, [bytes.as_slice(), &sealed_block].concat()).unwrap();
    assert!(pack::read_at(&dir, loc, &r).is_some());
    assert!(pack::read_at(&dir, pack::Loc { pack: loc.pack, at: bytes.len() as u64 }, &r).is_none());
}

/// Turning encryption on, and off, stopped after each step as the power going would.
#[test]
fn stopped_anywhere_a_change_of_form_leaves_one_whole_mailbox() {
    for on in [true, false] {
        for step in 1..=10 {
            let t = Temp::new(&format!("sealed-stop-{on}-{step}"));
            let path = t.file();
            let mb = secret_mailbox(6);
            save(&path, &mb).unwrap();
            let mut docs = crate::dav_raw::Store::open(&path, 7);
            assert!(docs.keep("/cal/one.ics", "\"1\"", SECRETS[6], 0, &HashMap::new));
            drop(docs);
            crate::dav_raw::settle();
            let sealed = Sealed::new();
            if on {
                fs::copy(&path, t.0.join("mailbox.mailcraft.format1")).unwrap();
            } else {
                sealed.encrypt(&path);
            }
            let before = fs::read(&path).unwrap();
            STOP_AT.set(step);
            let done = if on {
                convert::encrypt(&path, sealed.id, &sealed.key, &shown(&path), &ConvertProgress::default())
            } else {
                convert::decrypt(&path, &Lost::default(), &ConvertProgress::default())
            };
            STOP_AT.set(0);
            assert_eq!(done.unwrap_err().to_string(), STOPPED, "{on} {step}");
            assert!(convert::unfinished(&path));
            if step <= 6 {
                assert_eq!(fs::read(&path).unwrap(), before, "{on} {step}: the mailbox file is as it was");
            }
            // Started again: whichever form it is in, it is all there, and what is left of the
            // other goes.
            sealed.restart(&path);
            let is_sealed = sealed_id(&path).unwrap().is_some();
            assert_eq!(is_sealed, on == (step > 6), "{on} {step}");
            if is_sealed {
                // Without the key nothing is tidied up.
                let there = snapshot(&t.0);
                assert!(open_for_window(&path, &OpenProgress::default()).is_err());
                assert_eq!(snapshot(&t.0), there);
                unlock_with(&path, &sealed).unwrap();
            }
            // Opening it takes nothing away; its owner does.
            let there = snapshot(&t.0);
            open_for_window(&path, &OpenProgress::default()).unwrap();
            let after = snapshot(&t.0);
            let marker = beside(&path, convert::CONVERTING);
            assert!(there.keys().all(|f| *f == marker || after.contains_key(f)), "{on} {step}");
            assert_is(&path, &mb);
            assert_eq!(convert::remove_left(&path).unwrap(), Vec::<PathBuf>::new(), "{on} {step}");
            assert!(!convert::unfinished(&path), "{on} {step}");
            assert_is(&path, &mb);
            assert_eq!(beside(&path, PLAIN).exists(), !is_sealed);
            assert_eq!(beside(&path, seal::FOLDER).exists(), is_sealed);
            assert_eq!(crate::dav_raw::read(&path, 7, "/cal/one.ics", "\"1\"").as_deref(), Some(SECRETS[6]));
            assert_eq!(t.0.join("mailbox.mailcraft.format1").exists(), on && !is_sealed, "removed only once it is encrypted");
            if is_sealed {
                assert_nothing_in_the_clear(&t.0, &mb);
            }
            // And it can be done again.
            if is_sealed == on {
                continue;
            }
            if on {
                sealed.encrypt(&path);
                assert_nothing_in_the_clear(&t.0, &mb);
            } else {
                convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap();
            }
            assert_is(&path, &mb);
        }
    }
}

/// A virus scanner that has the file at the moment it was renamed must not cost the content: neither
/// form's folder goes until the file says which it is.
#[test]
fn a_file_that_cannot_be_read_right_after_the_switch_loses_nothing() {
    for (on, how) in [(true, 1), (true, 2), (false, 1), (false, 2)] {
        let t = Temp::new(&format!("sealed-unreadable-{on}-{how}"));
        let path = t.file();
        let mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        UNREADABLE.set(how);
        let done = if on {
            convert::encrypt(&path, sealed.id, &sealed.key, &Agreed::default(), &ConvertProgress::default())
        } else {
            convert::decrypt(&path, &Lost::default(), &ConvertProgress::default())
        };
        UNREADABLE.set(0);
        assert_eq!(done.is_ok(), how == 1, "{on} {how}: {done:?}");
        assert!(convert::unfinished(&path), "{on} {how}");
        sealed.restart(&path);
        assert_eq!(sealed_id(&path).unwrap().is_some(), on, "{on} {how}: it was switched");
        if on {
            unlock_with(&path, &sealed).unwrap();
        }
        open_for_window(&path, &OpenProgress::default()).unwrap();
        convert::remove_left(&path).unwrap();
        assert!(!convert::unfinished(&path), "{on} {how}");
        assert_is(&path, &mb);
        assert_eq!((beside(&path, PLAIN).exists(), beside(&path, seal::FOLDER).exists()), (!on, on), "{on} {how}");
    }
}

#[test]
fn encryption_that_cannot_be_turned_on_changes_nothing() {
    let t = Temp::new("sealed-refused");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    let encrypt = || convert::encrypt(&path, sealed.id, &sealed.key, &Agreed::default(), &ConvertProgress::default());
    let before = snapshot(&t.0);
    FREE.set(Some(10_000));
    let e = encrypt().unwrap_err().to_string();
    FREE.set(None);
    assert!(e.contains("room"), "{e}");
    assert_eq!(snapshot(&t.0), before);
    // Something of its folder's name that isn't ours is neither written into nor removed.
    fs::create_dir(beside(&path, seal::FOLDER)).unwrap();
    fs::write(beside(&path, seal::FOLDER).join("note.txt"), b"mine").unwrap();
    assert!(encrypt().unwrap_err().to_string() == convert::LEFT_ALONE);
    assert_eq!(fs::read(beside(&path, seal::FOLDER).join("note.txt")).unwrap(), b"mine");
    fs::remove_dir_all(beside(&path, seal::FOLDER)).unwrap();
    assert!(convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).is_err(), "it isn't encrypted");
    assert_eq!(snapshot(&t.0), before);
    // A file of another program's making since.
    open(&path).unwrap();
    let mut other = fs::read(&path).unwrap();
    other.extend_from_slice(b"more");
    fs::write(&path, &other).unwrap();
    assert!(encrypt().unwrap_err().to_string().contains("another program"));
    assert_eq!(fs::read(&path).unwrap(), other);
}

#[test]
fn content_that_is_really_missing_or_damaged_is_lost_only_on_the_owners_word() {
    for on in [true, false] {
        let t = Temp::new(&format!("sealed-missing-{on}"));
        let path = t.file();
        let mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        let dir = blob_dir(&path);
        let html: Vec<Ref> = mb.messages.values().map(|m| Ref::of(m.body.html.as_ref().unwrap().as_bytes())).collect();
        fs::remove_file(blob_path(&dir, &html[0].hash).unwrap().1).unwrap();
        let damaged = blob_path(&dir, &html[1].hash).unwrap().1;
        let mut bytes = fs::read(&damaged).unwrap();
        bytes[40] ^= 1;
        fs::write(&damaged, &bytes).unwrap();
        // And a header block, by a byte of its pack.
        let block = mb.messages.values().map(|m| Ref::of(&m.header_block.data)).find(|r| r.len > INLINE_MAX as u64).unwrap();
        let loc = pack::find(&dir, &block.hash).unwrap();
        let pack = dir.join(pack::name(loc.pack).unwrap());
        let mut bytes = fs::read(&pack).unwrap();
        bytes[loc.at as usize + 30] ^= 1;
        fs::write(&pack, &bytes).unwrap();
        clear_cache();

        let convert = |without: &Lost| {
            if on {
                convert::encrypt(
                    &path,
                    sealed.id,
                    &sealed.key,
                    &Agreed { without: without.clone(), ..Agreed::default() },
                    &ConvertProgress::default(),
                )
            } else {
                convert::decrypt(&path, without, &ConvertProgress::default())
            }
        };
        let before = snapshot(&t.0);
        let Err(Refused::Missing(lost)) = convert(&Lost::default()) else { panic!("{on}: not asked") };
        assert_eq!((lost.count(), lost.looks_away()), (3, false), "{on}");
        assert_eq!(snapshot(&t.0), before, "{on}: nothing was changed");
        // As many, but not the same ones: asked about again.
        let third = blob_path(&dir, &html[2].hash).unwrap().1;
        let (kept, was_damaged) = (fs::read(&third).unwrap(), fs::read(&damaged).unwrap());
        fs::remove_file(&third).unwrap();
        let mut whole = was_damaged.clone();
        whole[40] ^= 1;
        fs::write(&damaged, whole).unwrap();
        clear_cache();
        assert!(matches!(convert(&lost), Err(Refused::Missing(other)) if other.count() == 3 && other != lost), "{on}");
        fs::write(&third, kept).unwrap();
        fs::write(&damaged, was_damaged).unwrap();
        clear_cache();
        // Told, the owner goes on: what couldn't be read is the only one there is, and stays.
        let done = convert(&lost).unwrap();
        assert_eq!((done.missing, done.left), (3, vec![dir.clone()]), "{on}");
        assert_eq!(files(&dir).into_iter().map(|(f, _)| f).collect::<HashSet<_>>(), HashSet::from([damaged, pack]), "{on}");
        assert!(!convert::unfinished(&path), "{on}: there is nothing to try again");
        clear_cache();
        let opened = open(&path).unwrap();
        assert_eq!((opened.unavailable, opened.mailbox.messages.len()), (2, 6), "{on}");
    }
}

/// Content that isn't here just now is not content that is gone.
#[test]
fn content_that_is_away_stops_a_conversion_before_it_begins_and_is_whole_once_it_is_back() {
    for on in [true, false] {
        for how in ["evicted", "no folder", "an empty folder", "no pack", "the pack evicted"] {
            let t = Temp::new(&format!("sealed-away-{on}-{}", how.replace(' ', "-")));
            let path = t.file();
            let mb = secret_mailbox(6);
            save(&path, &mb).unwrap();
            let sealed = Sealed::new();
            if !on {
                sealed.encrypt(&path);
            }
            let dir = blob_dir(&path);
            let one = Ref::of(mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes());
            let file = blob_path(&dir, &one.hash).unwrap().1;
            let pack = pack::on_disk(&dir).remove(0).1;
            let elsewhere = t.0.join("elsewhere");
            let stand_in = |f: &Path| f.with_file_name(format!(".{}.icloud", f.file_name().unwrap().to_str().unwrap()));
            let gone = if how.contains("folder") {
                dir.clone()
            } else if how == "evicted" {
                file
            } else {
                pack
            };
            fs::rename(&gone, &elsewhere).unwrap();
            if how == "an empty folder" {
                fs::create_dir(&dir).unwrap();
            }
            if how.contains("evicted") {
                fs::write(stand_in(&gone), b"stand-in").unwrap();
            }
            clear_cache();
            let before = snapshot(&t.0);
            let convert = |without: &Lost| {
                if on {
                    let agreed = Agreed { without: without.clone(), ..Agreed::default() };
                    convert::encrypt(&path, sealed.id, &sealed.key, &agreed, &ConvertProgress::default())
                } else {
                    convert::decrypt(&path, without, &ConvertProgress::default())
                }
            };
            match convert(&Lost::default()).unwrap_err() {
                Refused::Why(why) => assert!(how.contains("evicted") && why == convert::AWAY, "{on} {how}: {why}"),
                Refused::Missing(lost) => assert!(!how.contains("evicted") && lost.looks_away() && lost.count() > 0, "{on} {how}: {lost:?}"),
            }
            assert_eq!(snapshot(&t.0), before, "{on} {how}");
            assert!(!convert::unfinished(&path));
            // Back again.
            if how == "an empty folder" {
                fs::remove_dir(&dir).unwrap();
            }
            if how.contains("evicted") {
                fs::remove_file(stand_in(&gone)).unwrap();
            }
            fs::rename(&elsewhere, &gone).unwrap();
            let done = convert(&Lost::default()).unwrap();
            assert_eq!((done.missing, done.left), (0, vec![]), "{on} {how}");
            assert_is(&path, &mb);
        }
    }
}

/// What nothing names may be away too: its stand-in is not ours to remove, and neither is another
/// program's file; and neither keeps the change from being done with.
#[test]
fn a_stand_in_and_a_strangers_file_stay_and_a_file_managers_litter_goes() {
    let t = Temp::new("sealed-strays");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let dir = beside(&path, PLAIN);
    let sub = blob_file(&path, mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes()).parent().unwrap().to_path_buf();
    fs::write(dir.join(".DS_Store"), b"finder").unwrap();
    fs::write(sub.join(".DS_Store"), b"finder").unwrap();
    let sealed = Sealed::new();
    assert_eq!(sealed.encrypt(&path).left, Vec::<PathBuf>::new());
    assert!(!dir.exists() && !convert::unfinished(&path));
    // Off again, though the encrypted folder has some as well.
    fs::write(beside(&path, seal::FOLDER).join(".DS_Store"), b"finder").unwrap();
    assert_eq!(convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap().left, Vec::<PathBuf>::new());
    assert_is(&path, &mb);

    let stand_in = sub.join(format!(".{}.icloud", "ab".repeat(32)));
    for stray in [dir.join("note.txt"), stand_in] {
        fs::create_dir_all(&sub).unwrap();
        fs::write(&stray, b"mine").unwrap();
        assert_eq!(sealed.encrypt(&path).left, std::slice::from_ref(&dir));
        assert_eq!(files(&dir).into_iter().map(|(f, _)| f).collect::<Vec<_>>(), [stray]);
        assert!(!convert::unfinished(&path), "nothing of ours is left to remove");
        // It is in the way of turning it off, which says so, and goes once it isn't.
        let why = convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap_err().to_string();
        assert_eq!(why, convert::LEFT_ALONE);
        assert_eq!(convert::left_behind(&path), std::slice::from_ref(&dir));
        let moved = convert::set_aside(&path).unwrap();
        assert!(matches!(moved.as_slice(), [to] if files(to).len() == 1) && !dir.exists());
        assert!(convert::in_the_clear(&path).contains(&moved[0]), "it is still told");
        fs::remove_dir_all(&moved[0]).unwrap();
        convert::decrypt(&path, &Lost::default(), &ConvertProgress::default()).unwrap();
        assert_is(&path, &mb);
    }
}

/// An encrypted file kept aside after damage names content the mailbox no longer has: it outlives
/// turning encryption off, whether that is stopped on the way or not.
#[test]
fn what_an_encrypted_file_kept_aside_names_outlives_turning_encryption_off() {
    for step in [0, 7, 8, 9] {
        for spoil in ["a record", "a length"] {
            let t = Temp::new(&format!("sealed-aside-off-{step}-{}", spoil.replace(' ', "-")));
            let path = t.file();
            let sealed = Sealed::new();
            let mut mb = secret_mailbox(6);
            appended(&path, &sealed, &mut mb, 1);
            let id = *mb.messages.keys().next().unwrap();
            let html = Ref::of(mb.message(id).unwrap().body.html.as_ref().unwrap().as_bytes());
            // As if kept aside with its last save not to be read.
            let mut bytes = fs::read(&path).unwrap();
            let last = frames(&bytes).pop().unwrap();
            if spoil == "a length" {
                bytes[last.0 + 2] = 0x7f;
            }
            let aside = t.0.join(format!("mailbox.mailcraft.{DAMAGED}17"));
            fs::write(&aside, &bytes).unwrap();
            mb.messages.remove(&id);
            save(&path, &mb).unwrap();
            let folder = beside(&path, seal::FOLDER);
            let named = blob_path(&folder, &html.hash).unwrap().1;
            STOP_AT.set(step);
            let done = convert::decrypt(&path, &Lost::default(), &ConvertProgress::default());
            STOP_AT.set(0);
            if step == 0 {
                let done = done.unwrap();
                assert_eq!((done.aside, done.left), (vec![aside.clone()], vec![folder.clone()]), "{spoil}");
            } else {
                assert_eq!(done.unwrap_err().to_string(), STOPPED);
                sealed.restart(&path);
                open_for_window(&path, &OpenProgress::default()).unwrap();
                convert::remove_left(&path).unwrap();
            }
            assert!(!convert::unfinished(&path), "{step} {spoil}");
            assert!(aside.exists() && named.exists(), "{step} {spoil}");
            assert_is(&path, &mb);
            sweep(&path, Duration::ZERO).unwrap();
            assert!(named.exists(), "{step} {spoil}");
        }
    }
}

#[test]
fn a_damaged_length_in_a_file_kept_aside_keeps_all_that_it_may_name() {
    let t = Temp::new("sealed-aside-length");
    let path = t.file();
    let sealed = Sealed::new();
    let mut mb = secret_mailbox(6);
    appended(&path, &sealed, &mut mb, 2);
    let id = *mb.messages.keys().next().unwrap();
    let html = Ref::of(mb.message(id).unwrap().body.html.as_ref().unwrap().as_bytes());
    let mut bytes = fs::read(&path).unwrap();
    // Early in the file: everything after it, the message among it, can't be read.
    let second = frames(&bytes)[1];
    bytes[second.0 + 2] = 0x7f;
    let aside = t.0.join(format!("mailbox.mailcraft.{DAMAGED}17"));
    fs::write(&aside, &bytes).unwrap();
    mb.messages.remove(&id);
    save(&path, &mb).unwrap();
    let named = blob_path(&beside(&path, seal::FOLDER), &html.hash).unwrap().1;
    assert_eq!(sweep(&path, Duration::ZERO).unwrap().removed, 0);
    assert!(named.exists());
    fs::remove_file(&aside).unwrap();
    assert!(sweep(&path, Duration::ZERO).unwrap().removed > 0 && !named.exists());
}

#[test]
fn a_change_cut_short_is_told_when_the_mailbox_is_opened_from_the_file_menu() {
    let t = Temp::new("sealed-file-open");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    STOP_AT.set(7);
    assert!(convert::encrypt(&path, sealed.id, &sealed.key, &Agreed::default(), &ConvertProgress::default()).is_err());
    STOP_AT.set(0);
    assert!(convert::unfinished(&path) && beside(&path, PLAIN).exists());
    let mut s = Session::new(Mailbox::with_local_account("Nobody", "nobody@example.org"));
    s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let said = s.run("file.encryption", &json!({})).unwrap();
    let left = said["left"].as_array().unwrap();
    assert!(left.contains(&json!(beside(&path, PLAIN).to_string_lossy())), "{said}");
    // (What is noted is on a thread of its own, which has the mailbox's state meanwhile.)
    assert_eq!(convert::remove_left(&path).unwrap(), Vec::<PathBuf>::new());
    assert!(!convert::unfinished(&path) && !beside(&path, PLAIN).exists());
    assert_nothing_in_the_clear(&t.0, &mb);
}

#[test]
fn an_encrypted_mailbox_is_not_saved_over_a_file_in_the_clear() {
    let t = Temp::new("sealed-over-plain");
    let path = t.file();
    let mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    Sealed::new().encrypt(&path);
    let other = t.0.join("other.mailcraft");
    save(&other, &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
    let before = snapshot(&t.0);
    let mut s = Session::new(open(&path).unwrap().mailbox);
    s.path = Some(path.clone());
    assert!(s.run("file.save", &json!({"path": other.to_string_lossy()})).is_err());
    assert_eq!(s.path.as_deref(), Some(path.as_path()), "it is kept where it was");
    assert!(save_copy(&path, &other, &mb).is_err());
    assert_eq!(snapshot(&t.0), before);
    assert_nothing_in_the_clear(&t.0, &mb);
}

#[test]
fn the_reports_of_imports_go_with_the_other_copies_in_the_clear() {
    let t = Temp::new("sealed-reports");
    let path = t.file();
    let mb = secret_mailbox(2);
    save(&path, &mb).unwrap();
    let report = t.0.join("archive import report 2026-10-16T09-00-00Z (2).txt");
    fs::write(&report, format!("MailCraft: import of the .pst file archive.pst \n{}", SECRETS[0])).unwrap();
    // Called as one, but not ours; and ours, called otherwise by its owner.
    let others = [t.0.join("wine import report 2026.txt"), t.0.join("kept.txt")];
    fs::write(&others[0], b"Barolo").unwrap();
    fs::write(&others[1], b"MailCraft: import of the .pst file archive.pst \n").unwrap();
    assert_eq!(convert::plain_copies(&path), std::slice::from_ref(&report));
    Sealed::new().encrypt(&path);
    assert!(!report.exists() && others.iter().all(|f| f.exists()));
}

/// What is beside a mailbox and the link beside it that it is opened by is told once, however their folder is spelled.
#[test]
fn what_is_beside_a_mailbox_and_its_link_is_told_once() {
    for t in Temp::either_way("sealed-told-once") {
        let (file, path) = (t.file(), t.0.join("mine.mailcraft"));
        save(&file, &secret_mailbox(2)).unwrap();
        chosen_anew(&file);
        if !link(&file, &path) {
            return;
        }
        // (It doesn't say whose it is; beside the link alone it could be the other's in the folder.)
        let report = t.0.join("archive import report 2026-10-16T09-00-00Z.txt");
        fs::write(&report, "MailCraft: import of the .pst file archive.pst \n").unwrap();
        open(&path).unwrap();
        let report = fs::canonicalize(&report).unwrap();
        assert_eq!(convert::plain_copies(&path), std::slice::from_ref(&report));
        assert_eq!(convert::unsure_reports(&path), Vec::<PathBuf>::new(), "and not as another mailbox's too, which stays");
        assert_eq!(Sealed::new().encrypt(&path).left, Vec::<PathBuf>::new());
        assert!(!report.exists());
    }
}

/// A folder may hold more than one mailbox: a report goes with the one it says it is of.
#[test]
fn the_reports_of_another_mailbox_in_the_folder_stay() {
    let t = Temp::new("sealed-reports-two");
    let path = t.file();
    save(&path, &secret_mailbox(2)).unwrap();
    let report = |name: &str, end: &str| {
        let file = t.0.join(format!("{name} import report 2026-10-16T09-00-00Z.txt"));
        fs::write(&file, format!("MailCraft: import of the .pst file {name}.pst \n{}\n{end}", SECRETS[0])).unwrap();
        file
    };
    let ours = report("a", "Mailbox file: mailbox.mailcraft\n");
    let theirs = report("b", "Mailbox file: other.mailcraft\n");
    let unsaid = report("c", "");
    assert_eq!(convert::plain_copies(&path).len(), 3, "there is no other mailbox");
    save(&t.0.join("other.mailcraft"), &Mailbox::with_local_account("Nobody", "nobody@example.org")).unwrap();
    assert_eq!(convert::plain_copies(&path), std::slice::from_ref(&ours));
    assert_eq!(convert::unsure_reports(&path), std::slice::from_ref(&unsaid));
    let done = Sealed::new().encrypt(&path);
    assert!(!ours.exists() && theirs.exists() && unsaid.exists());
    assert_eq!(done.left, [unsaid], "and it is told");
}

#[test]
fn the_pieces_a_conversion_holds_at_once_are_bounded() {
    let room = convert::Room::of(1_000);
    let (held, most) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|scope| {
        for n in 0..8u64 {
            let (room, held, most) = (&room, &held, &most);
            scope.spawn(move || {
                for i in 0..50 {
                    // (One larger than all of it goes too, alone.)
                    let len = if (n + i) % 10 == 0 { 9_000 } else { 100 + n * 40 };
                    let _taken = room.take(len);
                    let now = held.fetch_add((len * 2).min(1_000), Ordering::SeqCst) + (len * 2).min(1_000);
                    most.fetch_max(now, Ordering::SeqCst);
                    std::thread::yield_now();
                    held.fetch_sub((len * 2).min(1_000), Ordering::SeqCst);
                }
            });
        }
    });
    assert!(most.load(Ordering::SeqCst) <= 1_000);
}

#[test]
fn a_mailbox_kept_elsewhere_or_copied_stays_encrypted() {
    let t = Temp::new("sealed-elsewhere");
    let path = t.file();
    let mb = secret_mailbox(5);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    let copy = t.0.join("copy.mailcraft");
    save_copy(&path, &copy, &mb).unwrap();
    assert_eq!(sealed_id(&copy).unwrap(), Some(sealed.id));
    let mut s = Session::new(open(&path).unwrap().mailbox);
    s.path = Some(path.clone());
    let moved = t.0.join("moved.mailcraft");
    s.run("file.save", &json!({"path": moved.to_string_lossy()})).unwrap();
    assert_eq!(sealed_id(&moved).unwrap(), Some(sealed.id));
    assert_nothing_in_the_clear(&t.0, &mb);
    assert_is(&copy, &mb);
    assert_is(&moved, &mb);
    // One file to carry somewhere is in the clear: its owner asked for just that.
    let one = t.0.join("one.mailcraft");
    s.run("file.saveAs", &json!({"path": one.to_string_lossy()})).unwrap();
    assert_eq!(sealed_id(&one).unwrap(), None);
    assert_is(&one, &mb);
}

/// What the mailbox keeps only on disk is in the copy made before a switch to Graph too.
#[test]
fn a_copy_of_an_encrypted_mailbox_holds_what_is_only_on_disk() {
    let t = Temp::new("sealed-copy-unloaded");
    let path = t.file();
    let mb = secret_mailbox(5);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    sealed.encrypt(&path);
    clear_cache();
    let unloaded = with_budget(1, || open(&path).unwrap()).mailbox;
    assert!(unloaded.messages.values().any(|m| !m.is_loaded()));
    let copy = t.0.join("mailbox (backup 2026-12-25).mailcraft");
    save_copy(&path, &copy, &unloaded).unwrap();
    fs::remove_dir_all(blob_dir(&path)).unwrap();
    clear_cache();
    assert_is(&copy, &mb);
}

/// As of one in the clear: a copy that would lack a part of a message isn't made, and nothing switches.
#[test]
fn an_encrypted_mailbox_does_not_switch_to_graph_when_its_backup_would_miss_something() {
    let mut mb = secret_mailbox(5);
    let account = mb.accounts[0].id;
    let a = mb.account_mut(account).unwrap();
    (a.kind, a.oauth) = (mailcraft_model::AccountKind::Imap, Some(mailcraft_model::OAuth::default()));
    let m = mb.messages.values().find(|m| m.body.text.len() > INLINE_MAX).unwrap().clone();
    let file = &m.attachments.last().unwrap().data;
    for (n, bytes) in [m.body.text.as_bytes(), file.as_slice()].into_iter().enumerate() {
        let t = Temp::new(&format!("sealed-backup-missing-{n}"));
        let path = t.file();
        save(&path, &mb).unwrap();
        Sealed::new().encrypt(&path);
        clear_cache();
        let mut s = Session::new(with_budget(1, || open(&path).unwrap()).mailbox);
        s.path = Some(path.clone());
        let before = s.mailbox.clone();
        // (Shown a moment ago, it is still in memory: the copy is made of the files.)
        fetch(&path, &Ref::of(bytes).to_model()).unwrap();
        let (blob, aside) = (blob_file(&path, bytes), t.0.join("aside"));
        fs::rename(&blob, &aside).unwrap();
        let backups = || fs::read_dir(&t.0).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("(backup ")).count();
        let e = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap_err().to_string();
        assert!(e.contains("so nothing was changed") && e.contains(&format!("\"{}\"", m.subject)), "{e}");
        assert!(s.mailbox == before);
        assert_eq!(backups(), 0);
        // One that waits to be downloaded again is no reason not to switch.
        let (target, mut copy) = crate::cmd::graph_switch::prepare_backup(&s, account).unwrap();
        copy.message_mut(m.id).unwrap().unfetched = true;
        save_copy(&path, &target, &copy).unwrap();
        // There again, the switch goes on; a copy written over the earlier one is whole too.
        fs::rename(&aside, &blob).unwrap();
        let (_, copy) = crate::cmd::graph_switch::prepare_backup(&s, account).unwrap();
        save_copy(&path, &target, &copy).unwrap();
        assert_is(&target, &mb);
        let r = s.run("account.graphSwitch", &json!({"answer": "switchWithout"})).unwrap();
        assert_is(Path::new(r["backup"].as_str().unwrap()), &mb);
    }
}

/// (Each try in a place of its own: a file known to be encrypted stays so when it is gone.)
static TRIES: AtomicU64 = AtomicU64::new(0);

proptest! {
    #![proptest_config(ProptestConfig { cases: 40, ..ProptestConfig::default() })]

    /// Any byte of the file changed, or cut anywhere: what opens is what was written.
    #[test]
    fn a_sealed_file_changed_anywhere_never_says_what_was_not_written(at in any::<proptest::sample::Index>(), bit in 0u8..8, cut in any::<bool>()) {
        let t = Temp::new(&format!("sealed-any-byte-{}", TRIES.fetch_add(1, Ordering::Relaxed)));
        let path = t.file();
        let sealed = Sealed::new();
        let mut mb = secret_mailbox(4);
        let mut bytes = appended(&path, &sealed, &mut mb, 1).pop().unwrap();
        let at = at.index(bytes.len());
        if cut { bytes.truncate(at) } else { bytes[at] ^= 1 << bit }
        if let Ok(opened) = put_back(&sealed, &path, &bytes) {
            for m in opened.mailbox.messages.values() {
                prop_assert!(mb.message(m.id).is_some_and(|was| was.subject == m.subject && was.from == m.from));
            }
        }
    }

    /// Arbitrary bytes after a header of ours: read to nothing, without a panic.
    #[test]
    fn arbitrary_records_after_a_sealed_header_are_no_mailbox(tail in proptest::collection::vec(any::<u8>(), 0..600)) {
        let vault = Arc::new(seal::Vault::new(MailboxId::random().unwrap(), &MailboxKey::random().unwrap()).unwrap());
        let (mut bytes, ..) = vault.new_file(INDEX_VERSION).unwrap();
        bytes.extend_from_slice(&tail);
        let read = index::replay_within(&bytes[..], bytes.len() as u64, 100, None, &|_| Ok(vault.clone()));
        prop_assert!(read.is_err());
    }
}

/// The mailbox's lock as another program has it.
fn held_elsewhere(path: &Path) -> fs::File {
    let file = fs::OpenOptions::new().create(true).truncate(false).write(true).open(crate::mailbox_lock::lock_path(path)).unwrap();
    file.try_lock().unwrap();
    file
}

/// A second program that opens the mailbox while it is converted must not take what is being
/// written for what an earlier conversion left.
#[test]
fn nothing_is_tidied_up_or_converted_while_another_program_holds_the_mailbox() {
    for (on, step) in [(true, 5), (false, 5), (true, 7), (false, 7)] {
        let t = Temp::new(&format!("sealed-held-{on}-{step}"));
        let path = t.file();
        let mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        // As far as the other program has got.
        STOP_AT.set(step);
        let progress = ConvertProgress::default();
        let stopped = if on {
            convert::encrypt(&path, sealed.id, &sealed.key, &Agreed::default(), &progress)
        } else {
            convert::decrypt(&path, &Lost::default(), &progress)
        };
        STOP_AT.set(0);
        assert_eq!(stopped.unwrap_err().to_string(), STOPPED);
        let other = held_elsewhere(&path);
        let before = snapshot(&t.0);
        let mut s = Session::new(Mailbox::with_local_account("Nobody", "nobody@example.org"));
        s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
        open_for_window(&path, &OpenProgress::default()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(snapshot(&t.0), before, "{on} {step}");
        let is_sealed = sealed_id(&path).unwrap().is_some();
        let again = if is_sealed {
            convert::decrypt(&path, &Lost::default(), &progress)
        } else {
            convert::encrypt(&path, sealed.id, &sealed.key, &Agreed::default(), &progress)
        };
        assert_eq!(again.unwrap_err().to_string(), convert::ELSEWHERE, "{on} {step}");
        assert_eq!(snapshot(&t.0), before, "{on} {step}");
        // Let go of, its owner can see to it.
        assert_eq!(convert::remove_left(&path).unwrap_err(), convert::ELSEWHERE);
        assert_eq!(convert::set_aside(&path).unwrap_err(), convert::ELSEWHERE);
        drop(other);
        open_for_window(&path, &OpenProgress::default()).unwrap();
        convert::remove_left(&path).unwrap();
        assert!(!convert::unfinished(&path), "{on} {step}");
        assert_is(&path, &mb);
    }
}

/// What the owner agreed to go on without is the only one there is, should it come back.
#[test]
fn a_missing_piece_that_comes_back_after_the_switch_is_not_removed() {
    for on in [true, false] {
        for step in [7, 8] {
            let t = Temp::new(&format!("sealed-back-{on}-{step}"));
            let path = t.file();
            let mb = secret_mailbox(6);
            save(&path, &mb).unwrap();
            let sealed = Sealed::new();
            if !on {
                sealed.encrypt(&path);
            }
            let html = Ref::of(mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes());
            let piece = blob_path(&blob_dir(&path), &html.hash).unwrap().1;
            let bytes = fs::read(&piece).unwrap();
            fs::remove_file(&piece).unwrap();
            clear_cache();
            let convert = |without: &Lost| {
                if on {
                    let agreed = Agreed { without: without.clone(), ..Agreed::default() };
                    convert::encrypt(&path, sealed.id, &sealed.key, &agreed, &ConvertProgress::default())
                } else {
                    convert::decrypt(&path, without, &ConvertProgress::default())
                }
            };
            let Err(Refused::Missing(lost)) = convert(&Lost::default()) else { panic!("not asked") };
            STOP_AT.set(step);
            assert_eq!(convert(&lost).unwrap_err().to_string(), STOPPED);
            STOP_AT.set(0);
            fs::create_dir_all(piece.parent().unwrap()).unwrap();
            fs::write(&piece, &bytes).unwrap();
            sealed.restart(&path);
            if on {
                unlock_with(&path, &sealed).unwrap();
            }
            open_for_window(&path, &OpenProgress::default()).unwrap();
            convert::remove_left(&path).unwrap();
            assert_eq!(fs::read(&piece).unwrap(), bytes, "{on} {step}");
            assert!(!convert::unfinished(&path), "{on} {step}");
        }
    }
}

/// A conversion that fails, and whose files can't be removed again: said, and tried again.
#[test]
fn what_a_failed_conversion_could_not_remove_is_told_and_goes_later() {
    for on in [true, false] {
        let t = Temp::new(&format!("sealed-remains-{on}"));
        let path = t.file();
        let mb = secret_mailbox(6);
        save(&path, &mb).unwrap();
        let sealed = Sealed::new();
        if !on {
            sealed.encrypt(&path);
        }
        let html = Ref::of(mb.messages.values().next().unwrap().body.html.as_ref().unwrap().as_bytes());
        let piece = blob_path(&blob_dir(&path), &html.hash).unwrap().1;
        let elsewhere = t.0.join("elsewhere");
        fs::rename(&piece, &elsewhere).unwrap();
        clear_cache();
        let convert = || {
            if on {
                convert::encrypt(&path, sealed.id, &sealed.key, &Agreed::default(), &ConvertProgress::default())
            } else {
                convert::decrypt(&path, &Lost::default(), &ConvertProgress::default())
            }
        };
        let other = beside(&path, if on { seal::FOLDER } else { PLAIN });
        UNREMOVABLE.set(true);
        let why = convert().unwrap_err().to_string();
        assert!(why.lines().any(|line| line == REMAINS), "{on}: {why}");
        assert!(convert::unfinished(&path) && !files(&other).is_empty(), "{on}");
        // Opened again while they still can't be: it is still said.
        open_for_window(&path, &OpenProgress::default()).unwrap();
        assert!(convert::unfinished(&path), "{on}");
        UNREMOVABLE.set(false);
        assert_eq!(convert::remove_left(&path).unwrap(), Vec::<PathBuf>::new());
        assert!(!convert::unfinished(&path) && !other.exists(), "{on}");
        fs::rename(&elsewhere, &piece).unwrap();
        clear_cache();
        convert().unwrap();
        assert_is(&path, &mb);
    }
}

/// A copy kept aside that a cloud drive put away may be encrypted or not, and name anything.
#[test]
fn a_copy_that_a_cloud_drive_put_away_stops_a_conversion_and_every_sweep() {
    let t = Temp::new("sealed-copy-away");
    let path = t.file();
    let mut mb = secret_mailbox(6);
    save(&path, &mb).unwrap();
    let sealed = Sealed::new();
    let progress = ConvertProgress::default();
    let backup = t.0.join(".mailbox (backup 2026-10-16).mailcraft.icloud");
    let damaged = t.0.join(format!(".mailbox.mailcraft.{DAMAGED}17.icloud"));
    for stand_in in [&backup, &damaged] {
        fs::write(stand_in, b"stand-in").unwrap();
        let before = snapshot(&t.0);
        assert_eq!(convert::copies_here(&path).unwrap_err(), convert::COPY_AWAY);
        assert!(convert::plain_copies(&path).is_empty());
        let why = convert::encrypt(&path, sealed.id, &sealed.key, &Agreed::default(), &progress).unwrap_err();
        assert_eq!(why, Refused::Why(convert::COPY_AWAY.into()));
        assert_eq!(snapshot(&t.0), before);
        fs::remove_file(stand_in).unwrap();
    }
    sealed.encrypt(&path);
    fs::write(&damaged, b"stand-in").unwrap();
    let id = *mb.messages.keys().next().unwrap();
    let html = Ref::of(mb.message(id).unwrap().body.html.as_ref().unwrap().as_bytes());
    let named = blob_path(&beside(&path, seal::FOLDER), &html.hash).unwrap().1;
    mb.messages.remove(&id);
    save(&path, &mb).unwrap();
    assert_eq!(sweep(&path, Duration::ZERO).unwrap().removed, 0);
    assert_eq!(convert::decrypt(&path, &Lost::default(), &progress).unwrap_err(), Refused::Why(convert::COPY_AWAY.into()));
    assert!(named.exists() && damaged.exists());
    fs::remove_file(&damaged).unwrap();
    convert::decrypt(&path, &Lost::default(), &progress).unwrap();
    assert_is(&path, &mb);
}

/// Content that is gone for good doesn't keep a mailbox in its form for ever.
#[test]
fn a_folder_or_pack_that_is_gone_for_good_is_gone_on_without_once_its_owner_says_so() {
    for on in [true, false] {
        for how in ["no folder", "no pack"] {
            let t = Temp::new(&format!("sealed-gone-{on}-{}", how.replace(' ', "-")));
            let path = t.file();
            let mb = secret_mailbox(6);
            save(&path, &mb).unwrap();
            let sealed = Sealed::new();
            if !on {
                sealed.encrypt(&path);
            }
            let dir = blob_dir(&path);
            if how == "no folder" {
                fs::remove_dir_all(&dir).unwrap();
            } else {
                fs::remove_file(pack::on_disk(&dir).remove(0).1).unwrap();
            }
            clear_cache();
            let convert = |without: &Lost| {
                if on {
                    let agreed = Agreed { without: without.clone(), ..Agreed::default() };
                    convert::encrypt(&path, sealed.id, &sealed.key, &agreed, &ConvertProgress::default())
                } else {
                    convert::decrypt(&path, without, &ConvertProgress::default())
                }
            };
            let Err(Refused::Missing(lost)) = convert(&Lost::default()) else { panic!("{on} {how}: not asked") };
            assert!(lost.looks_away(), "{on} {how}");
            let done = convert(&lost).unwrap();
            assert_eq!(done.missing, lost.count(), "{on} {how}");
            assert_eq!(sealed_id(&path).unwrap().is_some(), on);
            clear_cache();
            assert_eq!(open(&path).unwrap().mailbox.messages.len(), 6, "{on} {how}");
        }
    }
}

/// With a copy there that the owner wasn't shown, nothing is changed: it would lose its content.
#[test]
fn a_copy_nobody_was_shown_stops_a_conversion() {
    let t = Temp::new("sealed-unshown");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    fs::copy(&path, t.0.join("mailbox (backup 2026-10-16).mailcraft")).unwrap();
    let agreed = shown(&path);
    fs::copy(&path, t.0.join("mailbox.mailcraft.damaged-17")).unwrap();
    let before = snapshot(&t.0);
    let sealed = Sealed::new();
    let refused = convert::encrypt(&path, sealed.id, &sealed.key, &agreed, &ConvertProgress::default());
    assert_eq!(refused.unwrap_err().to_string(), convert::UNSHOWN);
    assert_eq!(snapshot(&t.0), before);
}

/// The header lines of a message that only Undo holds, where they can't be read: their pack stays.
#[test]
fn the_pack_of_a_block_only_undo_holds_stays_when_it_cannot_be_read() {
    let t = Temp::new("sealed-held-block");
    let path = t.file();
    save(&path, &secret_mailbox(4)).unwrap();
    let mut mb = open(&path).unwrap().mailbox;
    let id = *mb.messages.keys().next().unwrap();
    let undo = mb.messages.remove(&id).unwrap();
    let kept = Ref::from_model(&undo.header_block.kept.unwrap());
    let dir = beside(&path, PLAIN);
    let loc = pack::find(&dir, &kept.hash).unwrap();
    save(&path, &mb).unwrap();
    let pack = dir.join(pack::name(loc.pack).unwrap());
    let mut bytes = fs::read(&pack).unwrap();
    bytes[loc.at as usize + 30] ^= 1;
    fs::write(&pack, &bytes).unwrap();
    clear_cache();
    let done = Sealed::new().encrypt(&path);
    assert_eq!((done.missing, done.left), (0, vec![dir]));
    assert_eq!(fs::read(&pack).unwrap(), bytes);
    drop(undo);
}

/// The file kept aside after a save that was only cut short is known for all it can say: it doesn't
/// stop the sweeps.
#[test]
fn a_file_kept_aside_after_a_torn_save_does_not_stop_sweeps() {
    let t = Temp::new("sealed-torn-sweep");
    let path = t.file();
    let sealed = Sealed::new();
    let mut mb = secret_mailbox(6);
    appended(&path, &sealed, &mut mb, 2);
    let named_aside = *mb.messages.keys().next().unwrap();
    let html = |mb: &Mailbox, id: Id| Ref::of(mb.message(id).unwrap().body.html.as_ref().unwrap().as_bytes());
    let folder = beside(&path, seal::FOLDER);
    let kept = blob_path(&folder, &html(&mb, named_aside).hash).unwrap().1;
    // Cut inside the last save, in the middle of a record.
    let bytes = fs::read(&path).unwrap();
    let last = frames(&bytes).pop().unwrap();
    let aside = t.0.join(format!("mailbox.mailcraft.{DAMAGED}17"));
    fs::write(&aside, &bytes[..last.0 - 7]).unwrap();
    mb.messages.remove(&named_aside);
    save(&path, &mb).unwrap();
    // And content that neither names.
    let stray = b"stray content ".repeat(400);
    put(&folder, &Ref::of(&stray), &stray).unwrap();
    let stray = blob_path(&folder, &Digest::of(&stray)).unwrap().1;
    assert!(stray.exists());
    lock(&shared(&path).state).ahead = None;
    assert!(sweep(&path, Duration::ZERO).unwrap().removed > 0);
    assert!(!stray.exists() && kept.exists());
}

/// When a content folder counts as gone with all it held (#3255), plain and encrypted: with nothing
/// in its place beside a mailbox file that reads, and no other way.
#[test]
fn a_content_folder_is_gone_only_when_nothing_is_left_in_its_place() {
    use crate::io::ContentSource as _;
    for sealed in [false, true] {
        let tmp = Temp::new("folder-gone");
        let path = tmp.file();
        let mb = secret_mailbox(8);
        save(&path, &mb).unwrap();
        if sealed {
            Sealed::new().encrypt(&path);
        }
        let dir = blob_dir(&path);
        let file_of = |r: &ContentRef| blob_path(&dir, &Digest(r.sha256)).unwrap();
        let r = mb.messages.values().flat_map(|m| content_names(m.id, m)).find(|r| file_of(r).1.exists()).unwrap();
        let gone = || Content.gone_with_folder(&path, &r);
        assert!(!gone(), "sealed: {sealed}, there");
        let away = tmp.0.join("away");
        fs::rename(&dir, &away).unwrap();
        assert!(gone(), "sealed: {sealed}, taken away");
        assert!(!Content.gone(&path, &r), "sealed: {sealed}, not by the look over the whole mailbox");
        // An empty folder where a drive is reached through; one of the other form; one moved aside.
        let other = beside(&path, if sealed { PLAIN } else { seal::FOLDER });
        for left in [&dir, &other] {
            fs::create_dir(left).unwrap();
            assert!(!gone(), "sealed: {sealed}, {} is left", left.display());
            fs::remove_dir(left).unwrap();
        }
        assert!(gone(), "sealed: {sealed}");
        // The mailbox file is out of reach too.
        let file = tmp.0.join("file-away");
        fs::rename(&path, &file).unwrap();
        assert!(!gone(), "sealed: {sealed}, the mailbox file is away");
        fs::rename(&file, &path).unwrap();
        fs::rename(&away, &dir).unwrap();
        assert!(!gone(), "sealed: {sealed}, back");
        // Its folder of two digits alone, in a content folder that reads otherwise.
        let sub = file_of(&r).0;
        fs::rename(&sub, &away).unwrap();
        assert!(gone(), "sealed: {sealed}, its own folder");
        // Not while the encryption is half changed, while a folder moved aside may hold it, or while
        // the mailbox file can't be read.
        let marker = beside(&path, convert::CONVERTING);
        fs::write(&marker, b"half way").unwrap();
        assert!(!gone(), "sealed: {sealed}, its own folder, half way");
        fs::remove_file(&marker).unwrap();
        let aside = beside(&path, &format!("{}.aside-1", if sealed { seal::FOLDER } else { PLAIN }));
        fs::create_dir(&aside).unwrap();
        assert!(!gone(), "sealed: {sealed}, its own folder, one moved aside");
        fs::remove_dir(&aside).unwrap();
        fs::rename(&path, &file).unwrap();
        assert!(!gone(), "sealed: {sealed}, its own folder, the mailbox file is away");
        fs::rename(&file, &path).unwrap();
        assert!(gone(), "sealed: {sealed}, its own folder again");
    }
}

/// A content folder made anew by a save that put only header lines in it (a short message that came)
/// is there and whole: what went with the old one is still gone. Not when nothing in the pack reads.
#[test]
fn a_content_folder_made_anew_with_header_lines_alone_is_whole() {
    use crate::io::ContentSource as _;
    for (sealed, reopened) in [(false, false), (false, true), (true, false), (true, true)] {
        let why = format!("sealed: {sealed}, reopened: {reopened}");
        let tmp = Temp::new(&format!("folder-anew-{sealed}-{reopened}"));
        let path = tmp.file();
        let mut mb = secret_mailbox(8);
        for (n, m) in mb.messages.values_mut().enumerate() {
            std::sync::Arc::make_mut(m).header_block.data = format!("X-Old: {n} {}\r\n", "old ".repeat(700 + 40 * n)).into_bytes().into();
        }
        save(&path, &mb).unwrap();
        if sealed {
            Sealed::new().encrypt(&path);
        }
        let dir = blob_dir(&path);
        let r = mb.messages.values().flat_map(|m| content_names(m.id, m)).find(|r| blob_path(&dir, &Digest(r.sha256)).unwrap().1.exists()).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        clear_cache();
        let mut now = open(&path).unwrap().mailbox;
        assert!(Content.gone_with_folder(&path, &r), "{why}, the folder is gone");
        let id = now.alloc_id();
        let mut m = Message::clone(now.messages.values().next().unwrap());
        (m.id, m.body, m.kept) = (id, Default::default(), None);
        m.body.text = "Short.".into();
        (m.attachments, m.original, m.hidden_text) = (Vec::new(), None, String::new());
        m.header_block = Default::default();
        m.header_block.data = format!("X-New: {}\r\n", "new ".repeat(1_500)).into_bytes().into();
        now.messages.insert(id, std::sync::Arc::new(m));
        save(&path, &now).unwrap();
        let packs = pack::on_disk(&dir);
        assert!(packs.len() == 1 && fs::read_dir(&dir).unwrap().flatten().all(|e| !e.path().is_dir()), "{why}, a pack alone");
        if reopened {
            clear_cache();
            open(&path).unwrap();
        }
        assert!(Content.gone_with_folder(&path, &r), "{why}, header lines alone are there");
        // Nothing in it is what it says.
        let len = fs::metadata(&packs[0].1).unwrap().len() as usize;
        fs::write(&packs[0].1, vec![0u8; len]).unwrap();
        assert!(!Content.gone_with_folder(&path, &r), "{why}, a pack that doesn't read");
    }
}

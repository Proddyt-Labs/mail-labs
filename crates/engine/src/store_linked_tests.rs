// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Only folders of a mailbox's own are listed, swept, read and written: with something else in the
//! place of any of them, every way a file is removed, written or read leaves what is there as it is.

use std::collections::HashSet;

use super::*;
use crate::dav_raw::{self, Store};

const ACCOUNT: Id = 5;
const HREF: &str = "https://dav.example.org/cal/ada/work/a.ics";
/// The folders of documents: the calendars' and the address books'.
const PLACES: [&str; 2] = ["5", "5/cards"];

type LinkTo = fn(&Path, &Path) -> bool;

/// A junction. (The standard library has no stable call that makes one.)
#[cfg(windows)]
fn junction(target: &Path, at: &Path) -> bool {
    // (`mklink` takes a `/` in a path for the start of a switch.)
    let native = |path: &Path| path.components().collect::<PathBuf>();
    std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(native(at)).arg(native(target)).output().is_ok_and(|o| o.status.success())
}

/// What may stand in a folder's place here: on Windows always a junction, and a link where this user may
/// make one.
fn links() -> Vec<(&'static str, LinkTo)> {
    #[cfg(windows)]
    {
        fn linked(target: &Path, at: &Path) -> bool {
            std::os::windows::fs::symlink_dir(target, at).is_ok()
        }
        let t = Temp::new(&format!("linked-probe-{:?}", std::thread::current().id()).replace(['(', ')'], "-"));
        let target = t.0.join("target");
        fs::create_dir(&target).unwrap();
        let mut out: Vec<(&'static str, LinkTo)> = vec![("junction", junction)];
        if linked(&target, &t.0.join("link")) {
            out.push(("link", linked));
        }
        out
    }
    #[cfg(not(windows))]
    vec![("link", link)]
}

fn hex(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

/// Names of somebody else's, and some that are as ours.
fn names() -> Vec<String> {
    let ours = dav_raw::name_of(HREF);
    let mut out = vec!["letter.txt".into(), ".hidden".into(), format!("{}.txt", hex('b')), format!("{}.tmp", hex('b')), hex('a'), ours.clone()];
    out.push(format!("{ours}.tmp"));
    out
}

/// A folder of somebody else's, laid out as any folder of a mailbox may be, with a document that
/// would be read as `HREF`'s.
fn somebody_elses(t: &Temp) -> PathBuf {
    let dir = t.0.join("elsewhere");
    for sub in ["", "5", "5/cards", "cards", "aa", "5.gone-1-2-3"] {
        let sub = dir.join(sub);
        fs::create_dir_all(&sub).unwrap();
        for name in names() {
            fs::write(sub.join(name), [dav_raw::name_of("\"1\"").as_bytes(), b"\ntheirs"].concat()).unwrap();
        }
        fs::write(sub.join("headers-7.pack"), "theirs").unwrap();
    }
    dir
}

/// The files under `dir`, by their bytes; a large one by its length.
fn there(dir: &Path) -> Vec<(PathBuf, u64, Vec<u8>)> {
    let mut out: Vec<_> = files(dir)
        .into_iter()
        .map(|(f, _)| {
            let len = fs::symlink_metadata(&f).unwrap().len();
            let bytes = if len < 1 << 20 { fs::read(&f).unwrap() } else { Vec::new() };
            (f, len, bytes)
        })
        .collect();
    out.sort();
    out
}

fn no_ends() -> std::collections::HashMap<String, i64> {
    Default::default()
}

fn folder(file: &Path, place: &str) -> dav_raw::Folder {
    if place == "5" { dav_raw::Folder::of(file, ACCOUNT) } else { dav_raw::cards_folder(file, ACCOUNT) }
}

/// Each way documents are listed, removed, written or read.
fn documents_ways() -> Vec<(&'static str, fn(&Path, &str))> {
    vec![
        ("sweep", |file, place| dav_raw::sweep_in(folder(file, place), &HashSet::new())),
        ("keep", |file, place| {
            Store::open_in(folder(file, place)).put(HREF, b"mine".to_vec(), 0, &no_ends);
        }),
        ("keep, where there is no room", |file, place| {
            let mut store = Store::open_in(folder(file, place));
            for n in 0..3 {
                store.put(&format!("{HREF}{n}"), b"mine".to_vec(), i64::MAX, &no_ends);
            }
        }),
        ("drop one", |file, place| Store::open_in(folder(file, place)).drop_one(HREF)),
        ("drop one, unlisted", |file, _| dav_raw::drop_one(file, ACCOUNT, HREF)),
        ("drop all", |file, _| dav_raw::drop_all(file, ACCOUNT)),
        ("try removals again", |file, _| dav_raw::retry_removals(file)),
    ]
}

#[test]
fn documents_are_only_removed_and_written_in_folders_of_their_own() {
    let mut n = 0;
    for (kind, make) in links() {
        for at in ["", "5", "5/cards"] {
            for place in PLACES {
                for (way, go) in documents_ways() {
                    n += 1;
                    let t = Temp::new(&format!("linked-documents-{n}"));
                    let theirs = somebody_elses(&t);
                    // (More than an account's documents may take, without taking the room.)
                    for sub in ["", "5", "5/cards", "cards"] {
                        let big = fs::File::create(theirs.join(sub).join(hex('c'))).unwrap();
                        big.set_len(dav_raw::MAX_ACCOUNT_RAW + 1).unwrap();
                    }
                    let before = there(&theirs);
                    let link = if at.is_empty() { dav_dir(&t.file()) } else { dav_dir(&t.file()).join(at) };
                    fs::create_dir_all(link.parent().unwrap()).unwrap();
                    assert!(make(&theirs, &link), "{kind}");
                    dav_raw::settle();
                    go(&t.file(), place);
                    dav_raw::settle();
                    assert!(there(&theirs) == before, "{way} of {place}, with a {kind} at .dav/{at}");
                }
            }
        }
    }
}

#[test]
fn a_document_is_only_read_from_a_folder_of_its_own_and_is_not_taken_for_gone() {
    for (kind, make) in links() {
        for at in ["", "5"] {
            let t = Temp::new(&format!("linked-read-{kind}-{}", at.len()));
            let theirs = somebody_elses(&t);
            let file = t.file();
            let link = if at.is_empty() { dav_dir(&file) } else { dav_dir(&file).join(at) };
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            assert!(make(&theirs, &link), "{kind}");
            assert_eq!(dav_raw::read(&file, ACCOUNT, HREF, "\"1\""), None, "{kind} at .dav/{at}");
            assert!(dav_raw::read_in(&folder(&file, "5/cards"), HREF).is_none(), "{kind} at .dav/{at}");
            assert!(dav_raw::has(&file, ACCOUNT, HREF, "\"1\""), "it can't be told that it is gone");
            assert!(!Store::open(&file, ACCOUNT).keep(HREF, "\"1\"", "mine", 0, &no_ends), "nor is it said to be kept");
            assert!(!Store::open(&file, ACCOUNT).has_one(HREF));
            // With a folder of its own there again, all goes on.
            fs::remove_file(&link).or_else(|_| fs::remove_dir(&link)).unwrap();
            assert!(!dav_raw::has(&file, ACCOUNT, HREF, "\"1\""));
            assert!(Store::open(&file, ACCOUNT).keep(HREF, "\"1\"", "mine", 0, &no_ends));
            assert_eq!(dav_raw::read(&file, ACCOUNT, HREF, "\"1\"").as_deref(), Some("mine"));
        }
    }
}

/// In a folder of its own, too, only names of ours go; and all of those that nothing names.
#[test]
fn only_documents_go_from_a_folder_of_documents() {
    let t = Temp::new("linked-names");
    let dir = dav_dir(&t.file()).join("5");
    fs::create_dir_all(&dir).unwrap();
    for name in names() {
        fs::write(dir.join(name), "x").unwrap();
    }
    fs::File::create(dir.join("film.mkv")).unwrap().set_len(dav_raw::MAX_ACCOUNT_RAW + 1).unwrap();
    let left = || {
        let mut left: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        left
    };
    let all = left();
    let mut store = Store::open(&t.file(), ACCOUNT);
    assert!(store.bytes() < 1_000, "what isn't a document takes none of their room");
    assert!(store.keep(HREF, "\"1\"", "mine", 0, &no_ends));
    drop(store);
    dav_raw::settle();
    let mut kept = all.clone();
    kept.retain(|n| *n != format!("{}.tmp", dav_raw::name_of(HREF)));
    assert_eq!(left(), kept, "nothing made room");
    dav_raw::sweep(&t.file(), ACCOUNT, &HashSet::from([HREF.to_string()]));
    dav_raw::settle();
    let mut kept = vec![".hidden".to_string(), format!("{}.txt", hex('b')), "film.mkv".into(), "letter.txt".into(), dav_raw::name_of(HREF)];
    kept.sort();
    assert_eq!(left(), kept);
}

#[test]
fn a_document_that_is_no_plain_file_or_too_large_is_not_read() {
    let t = Temp::new("linked-large");
    let file = t.file();
    assert!(Store::open(&file, ACCOUNT).keep(HREF, "\"1\"", &"m".repeat(dav_raw::MAX_RAW), 0, &no_ends));
    assert_eq!(dav_raw::read(&file, ACCOUNT, HREF, "\"1\"").map(|raw| raw.len()), Some(dav_raw::MAX_RAW), "as large as may be");
    let at = dav_dir(&file).join("5").join(dav_raw::name_of(HREF));
    fs::OpenOptions::new().write(true).open(&at).unwrap().set_len(dav_raw::MAX_ACCOUNT_RAW + 1).unwrap();
    assert_eq!(dav_raw::read(&file, ACCOUNT, HREF, "\"1\""), None);
    dav_raw::copy_all(&dav_dir(&file), &t.0.join("to"), None, None).unwrap();
    assert!(!t.0.join("to").exists());
    #[cfg(unix)]
    {
        fs::remove_file(&at).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&at).status().unwrap().success());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send((dav_raw::read(&file, ACCOUNT, HREF, "\"1\""), dav_raw::has(&file, ACCOUNT, HREF, "\"1\"")));
        });
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(20)).ok(), Some((None, true)), "nobody waits for one");
    }
}

/// A change of encryption doesn't leave out what it can't look at, nor take it from elsewhere.
#[test]
fn documents_are_copied_from_folders_of_their_own_or_not_at_all() {
    for (kind, make) in links() {
        for at in PLACES {
            let t = Temp::new(&format!("linked-copy-{kind}-{}", at.len()));
            let theirs = somebody_elses(&t);
            let from = dav_dir(&t.file());
            fs::create_dir_all(from.join(at).parent().unwrap()).unwrap();
            assert!(make(&theirs, &from.join(at)), "{kind}");
            let to = t.0.join("to");
            assert!(dav_raw::copy_all(&from, &to, None, None).is_err(), "{kind} at {at}");
            assert!(files(&to).is_empty());
        }
    }
}

/// Each way content is removed, for the mailbox at the path given, whose content `gone` nothing names
/// any more.
fn content_ways() -> Vec<(&'static str, fn(&Path, &[ContentRef]))> {
    vec![
        ("sweep", |path, _| drop(sweep(path, Duration::ZERO))),
        ("forget", |path, gone| {
            forget_when_saved(path, 1, gone.iter().copied());
            forget_due(path, 1);
        }),
        ("save and give space back", |path, _| {
            let mut mb = open(path).unwrap().mailbox;
            for n in 0..40 {
                mb.add_contact(mailcraft_model::Contact { display_name: format!("Contact {n}"), ..Default::default() });
                save(path, &mb).unwrap();
            }
        }),
        ("take away what no mailbox names", |path, _| {
            fs::remove_file(path).unwrap();
            remove_unwritten(path);
        }),
        ("remove a pack", |path, _| {
            let dir = blob_dir(path);
            for (n, _) in pack::on_disk(&dir) {
                pack::remove(&Ground::of(path, path, &dir), &dir, n);
            }
        }),
    ]
}

/// (Saves go on through a content folder that is a link; nothing is removed through one.)
#[test]
fn content_is_only_removed_from_folders_of_its_own() {
    let mut n = 0;
    for (kind, make) in links() {
        for encrypted in [false, true] {
            for within in [false, true] {
                for (way, go) in content_ways() {
                    n += 1;
                    let t = Temp::new(&format!("linked-content-{n}"));
                    let path = t.file();
                    let mut mb = secret_mailbox(4);
                    save(&path, &mb).unwrap();
                    let sealed = Sealed::new();
                    if encrypted {
                        sealed.encrypt(&path);
                    }
                    let id = *mb.messages.keys().next().unwrap();
                    let gone = content_names(id, mb.messages.get(&id).unwrap());
                    assert!(!gone.is_empty());
                    mb.messages.remove(&id);
                    save(&path, &mb).unwrap();
                    // The content folder, or a folder in it, elsewhere from now on.
                    let dir = blob_dir(&path);
                    assert_eq!(dir.extension().unwrap() == "sealed", encrypted);
                    let elsewhere = t.0.join("elsewhere");
                    if within {
                        fs::create_dir(&elsewhere).unwrap();
                        let subs: Vec<fs::DirEntry> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap()).collect();
                        for sub in subs.iter().filter(|e| e.file_type().unwrap().is_dir()) {
                            fs::rename(sub.path(), elsewhere.join(sub.file_name())).unwrap();
                            assert!(make(&elsewhere.join(sub.file_name()), &sub.path()), "{kind}");
                        }
                    } else {
                        fs::rename(&dir, &elsewhere).unwrap();
                        assert!(make(&elsewhere, &dir), "{kind}");
                    }
                    fs::create_dir_all(elsewhere.join("aa")).unwrap();
                    fs::write(elsewhere.join("aa").join(hex('a')), "theirs").unwrap();
                    let before = there(&elsewhere);
                    go(&path, &gone);
                    let after = there(&elsewhere);
                    let lost: Vec<_> =
                        before.iter().filter(|(f, _, bytes)| !after.iter().any(|(g, _, now)| f == g && now.starts_with(bytes))).collect();
                    assert!(
                        lost.is_empty(),
                        "{way}, encrypted: {encrypted}, {kind} within: {within}: {:?}",
                        lost.iter().map(|l| &l.0).collect::<Vec<_>>()
                    );
                }
            }
        }
    }
}

/// A folder of its own is swept as before.
#[test]
fn content_nothing_names_goes_from_a_folder_of_its_own() {
    let t = Temp::new("linked-own");
    let path = t.file();
    let mut mb = secret_mailbox(4);
    save(&path, &mb).unwrap();
    let id = *mb.messages.keys().next().unwrap();
    mb.messages.remove(&id);
    save(&path, &mb).unwrap();
    end_session_for_test(&path);
    fs::write(blob_dir(&path).join("headers-9.pack"), "x").unwrap();
    let temp = temp_beside(&path);
    fs::write(&temp, "x").unwrap();
    assert!(sweep(&path, Duration::ZERO).unwrap().removed > 2);
    assert!(!temp.exists() && !blob_dir(&path).join("headers-9.pack").exists());
}

/// Of the files kept beside a mailbox before its format changed, only those named after a version go.
#[test]
fn a_copy_the_owner_named_alike_stays_when_the_format_changes() {
    let t = Temp::new("linked-before");
    let path = t.file();
    fs::write(&path, [crate::io::INDEX_MAGIC.as_slice(), &3u32.to_le_bytes(), &[0; 4]].concat()).unwrap();
    let beside = |end: &str| t.0.join(format!("mailbox.mailcraft.before-{end}"));
    let (theirs, ours) = (["the-move", "2026.backup", "2026.12.x"], ["0.6.0", "0.20.0-rc.1", "0.7.0.part"]);
    theirs.iter().chain(&ours).for_each(|end| fs::write(beside(end), "x").unwrap());
    assert_eq!(crate::store_before::keep_before_newer_format(&path, 4, "0.21.0").unwrap(), Some(beside("0.21.0")));
    assert!(theirs.iter().all(|end| beside(end).exists()));
    assert!(ours.iter().all(|end| !beside(end).exists()));
}

/// What a reading wrote and nobody wants is taken back from the content folder itself, or stays.
#[test]
fn what_was_written_ahead_is_only_taken_back_from_a_folder_of_its_own() {
    for (kind, make) in links() {
        for own in [true, false] {
            let t = Temp::new(&format!("linked-ahead-{kind}-{own}"));
            let path = t.file();
            save(&path, &secret_mailbox(2)).unwrap();
            let written = Written::beside(&path);
            let r = Ref::of(b"written ahead");
            written.put(&blob_dir(&path), &r, b"written ahead").unwrap();
            let (dir, elsewhere) = (blob_dir(&path), t.0.join("elsewhere"));
            if !own {
                fs::rename(&dir, &elsewhere).unwrap();
                assert!(make(&elsewhere, &dir), "{kind}");
            }
            assert_eq!(written.take_back(), usize::from(own));
            assert_eq!(blob_path(&dir, &r.hash).unwrap().1.exists(), !own);
        }
    }
}

/// Documents kept beside the link a mailbox is opened through are brought whole or stay where they are.
#[test]
fn documents_are_brought_whole_or_not_at_all() {
    for (kind, make) in links() {
        let t = Temp::new(&format!("linked-bring-{kind}"));
        let (path, by) = (t.file(), t.0.join("by.mailcraft"));
        save(&path, &secret_mailbox(2)).unwrap();
        Sealed::new().encrypt(&path);
        let vault = vault_of(&path).unwrap();
        assert!(vault.is_some());
        let from = beside(&by, PLAIN_DAV);
        let documents = [from.join("5").join(hex('a')), from.join("5/cards").join(hex('b')), from.join("7").join(hex('c'))];
        for file in &documents {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "a document").unwrap();
        }
        // One of the folders elsewhere for now.
        let elsewhere = t.0.join("elsewhere");
        fs::rename(from.join("5/cards"), &elsewhere).unwrap();
        assert!(make(&elsewhere, &from.join("5/cards")), "{kind}");
        dav_raw::bring(&by, &path, vault.as_deref());
        assert!(!dav_dir(&path).exists(), "no half of them");
        assert!(documents.iter().all(|file| file.exists()));
        // What a run that stopped half way left is no part of them.
        let left = beside(&dav_dir(&path), ".bringing").join("9");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join(hex('d')), "half").unwrap();
        fs::remove_file(from.join("5/cards")).or_else(|_| fs::remove_dir(from.join("5/cards"))).unwrap();
        fs::rename(&elsewhere, from.join("5/cards")).unwrap();
        dav_raw::bring(&by, &path, vault.as_deref());
        assert_eq!(files(&dav_dir(&path)).len(), documents.len());
        assert!(!from.exists() && !beside(&dav_dir(&path), ".bringing").exists());
    }
}

/// A folder of documents that is elsewhere stops a change of encryption before anything is written.
#[test]
fn a_change_of_encryption_looks_at_the_folders_of_documents_first() {
    for (kind, make) in links() {
        for at in PLACES {
            let t = Temp::new(&format!("linked-encrypt-{kind}-{}", at.len()));
            let path = t.file();
            save(&path, &secret_mailbox(2)).unwrap();
            let link = at.split('/').fold(dav_dir(&path), |dir, part| dir.join(part));
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            fs::create_dir(t.0.join("elsewhere")).unwrap();
            assert!(make(&t.0.join("elsewhere"), &link), "{kind}");
            let (sealed, progress) = (Sealed::new(), ConvertProgress::default());
            let said = convert::encrypt(&path, sealed.id, &sealed.key, &shown(&path), &progress).unwrap_err().to_string();
            assert!(said.starts_with(&format!("{} is a link", link.display())), "{said}");
            assert_eq!(progress.get(), (0, 0), "before the content is counted");
            assert!(!beside(&path, convert::CONVERTING).exists() && !beside(&path, seal::FOLDER).exists());
        }
    }
}

/// A file somebody has in a content folder that is elsewhere isn't taken away to make room for a folder.
#[test]
fn a_file_in_the_place_of_a_folder_of_content_only_goes_from_a_folder_of_its_own() {
    for (kind, make) in links() {
        for own in [true, false] {
            let t = Temp::new(&format!("linked-place-{kind}-{own}"));
            let r = Ref::of(b"content");
            let dir = blob_dir(&t.file());
            let kept = if own { dir.clone() } else { t.0.join("elsewhere") };
            fs::create_dir(&kept).unwrap();
            assert!(own || make(&kept, &dir), "{kind}");
            let sub = kept.join(blob_path(&dir, &r.hash).unwrap().0.file_name().unwrap());
            fs::write(&sub, "theirs").unwrap();
            assert_eq!(put(&dir, &r, b"content").is_ok(), own);
            assert_eq!(sub.is_file(), !own);
        }
    }
}

/// Letting go of an account whose folder is a link takes the link, and nothing it leads to.
#[test]
fn a_link_in_an_accounts_place_goes_with_the_account() {
    for (kind, make) in links() {
        let t = Temp::new(&format!("linked-account-{kind}"));
        let theirs = somebody_elses(&t);
        let before = there(&theirs);
        let root = dav_dir(&t.file());
        fs::create_dir(&root).unwrap();
        assert!(make(&theirs, &root.join("5")), "{kind}");
        dav_raw::drop_all(&t.file(), ACCOUNT);
        dav_raw::settle();
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0, "{kind}");
        assert!(there(&theirs) == before, "{kind}");
    }
}

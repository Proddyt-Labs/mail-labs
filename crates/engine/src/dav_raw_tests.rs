// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The documents' folders are this mailbox's own or nothing is done in them: `<file>.dav`, the
//! account's folder in it and its `cards` folder are real folders, never a link (nor, on Windows, a
//! junction) to somewhere else. A mailbox file comes from anyone, and so does what lies beside it.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use super::*;

const ACCOUNT: Id = 2;
const KEPT: &str = "https://dav.example.org/cal/ada/work/a.ics";
const NEW: &str = "https://dav.example.org/cal/ada/work/b.ics";
const OTHER: &str = "https://dav.example.org/cal/ada/work/c.ics";
const ETAG: &str = "\"1\"";

/// A document as it is kept: what it came with, and its text.
fn document(raw: &str) -> String {
    format!("{}\n{raw}", name_of(ETAG))
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("mc-davraw-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("mailbox.mailcraft")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every file below `dir`, with what is in it: links are not followed.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for entry in std::fs::read_dir(&at).unwrap().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                todo.push(entry.path());
            }
            let body = if kind.is_file() { std::fs::read(entry.path()).unwrap() } else { Vec::new() };
            out.insert(entry.path().strip_prefix(dir).unwrap().to_path_buf(), body);
        }
    }
    out
}

/// What a `.dav` folder would hold: a kept document and a file of the owner's in the account's
/// folder and in its `cards`, by their place below `.dav`.
fn tree() -> Vec<(PathBuf, String)> {
    let account = PathBuf::from(ACCOUNT.to_string());
    let cards = account.join("cards");
    vec![
        (account.join(name_of(KEPT)), document("a document")),
        (account.join("precious"), "the owner's".into()),
        (cards.join(name_of(KEPT)), format!("{ETAG}\na card")),
        (cards.join("precious"), "the owner's".into()),
    ]
}

/// The places below `.dav` a link can stand at: `.dav` itself, the account's folder, `cards`.
fn levels() -> [PathBuf; 3] {
    let account = PathBuf::from(ACCOUNT.to_string());
    [PathBuf::new(), account.clone(), account.join("cards")]
}

/// Lays out `.dav` beside the mailbox with the folder at `level` a link to `outside`, which holds
/// what would be below it.
fn linked_at(file: &Path, level: &Path, outside: &Path) {
    let root = crate::store::dav_dir(file);
    for (place, body) in tree() {
        let target = match place.strip_prefix(level) {
            Ok(below) => outside.join(below),
            Err(_) => root.join(&place),
        };
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, body).unwrap();
    }
    let at = if level.as_os_str().is_empty() { root } else { root.join(level) };
    if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    link(outside, &at);
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::os::unix::fs::symlink(target, at).unwrap();
}

/// A junction, which needs no privilege to make: one that can't be made fails the test, so that a
/// test of links never passes without one.
#[cfg(windows)]
fn link(target: &Path, at: &Path) {
    let out = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(at).arg(target).output().unwrap();
    assert!(out.status.success(), "mklink /J {}: {}", at.display(), String::from_utf8_lossy(&out.stderr));
}

/// Each way documents are removed, written or read, by what it does.
fn every_path(file: &Path) -> Vec<(&'static str, Box<dyn Fn() + '_>)> {
    vec![
        ("sweep", Box::new(move || sweep(file, ACCOUNT, &HashSet::new()))),
        ("cards sweep", Box::new(move || crate::dav_cards::sweep(file, ACCOUNT, &HashSet::new()))),
        ("drop_one", Box::new(move || drop_one(file, ACCOUNT, KEPT))),
        ("Store::drop_one", Box::new(move || Store::open(file, ACCOUNT).drop_one(KEPT))),
        (
            "Store::keep",
            Box::new(move || {
                let _ = Store::open(file, ACCOUNT).keep(NEW, ETAG, "new", 0, &HashMap::new);
            }),
        ),
        (
            "Store::keep over",
            Box::new(move || {
                let _ = Store::open(file, ACCOUNT).keep(KEPT, ETAG, "over", 0, &HashMap::new);
            }),
        ),
        ("Cards::drop_one", Box::new(move || crate::dav_cards::Cards::open(file, ACCOUNT).drop_one(KEPT))),
        (
            "Cards::keep",
            Box::new(move || {
                let _ = crate::dav_cards::Cards::open(file, ACCOUNT).keep(NEW, ETAG, "card");
            }),
        ),
        (
            "Cards::keep over",
            Box::new(move || {
                let _ = crate::dav_cards::Cards::open(file, ACCOUNT).keep(KEPT, ETAG, "card");
            }),
        ),
        ("drop_all", Box::new(move || drop_all(file, ACCOUNT))),
        ("retry_removals", Box::new(move || retry_removals(file))),
    ]
}

#[test]
fn nothing_is_removed_or_written_through_a_link_at_any_level() {
    let mut followed = Vec::new();
    for level in levels() {
        let count = every_path(Path::new("")).len();
        for n in 0..count {
            let scratch = Scratch::new(&format!("link-{}-{n}", level.components().count()));
            let file = scratch.file();
            let outside = scratch.0.join("outside");
            linked_at(&file, &level, &outside);
            let before = files(&outside);
            let paths = every_path(&file);
            let (what, run) = &paths[n];
            run();
            settle();
            if files(&outside) != before {
                followed.push(format!("{what} through `.dav/{}`", level.display()));
            }
        }
    }
    assert!(followed.is_empty(), "outside the mailbox: {followed:#?}");
}

#[test]
fn nothing_is_read_through_a_link_at_any_level() {
    for level in levels() {
        let scratch = Scratch::new(&format!("read-{}", level.components().count()));
        let file = scratch.file();
        let outside = scratch.0.join("outside");
        linked_at(&file, &level, &outside);
        if level.components().count() < 2 {
            assert_eq!(read(&file, ACCOUNT, KEPT, ETAG), None, "a link at `.dav/{}`", level.display());
            // (It can't be told: a change that waits for it isn't given up.)
            assert!(has(&file, ACCOUNT, KEPT, ETAG), "a link at `.dav/{}`", level.display());
        }
        assert_eq!(crate::dav_cards::read_any(&file, ACCOUNT, KEPT), None, "a link at `.dav/{}`", level.display());
        // The very same, in folders of its own, is read.
        let root = crate::store::dav_dir(&file);
        std::fs::remove_file(root.join(&level)).or_else(|_| std::fs::remove_dir(root.join(&level))).or_else(|_| std::fs::remove_file(&root)).unwrap();
        std::fs::rename(&outside, if level.as_os_str().is_empty() { root } else { root.join(&level) }).unwrap();
        assert_eq!(read(&file, ACCOUNT, KEPT, ETAG).as_deref(), Some("a document"));
        assert!(crate::dav_cards::read_any(&file, ACCOUNT, KEPT).is_some());
    }
}

/// A document's own name may be a link too: to the owner's file, which would go to the server as
/// the event's document. It is not read.
#[cfg(unix)]
#[test]
fn a_document_that_is_a_link_is_not_read() {
    let scratch = Scratch::new("doc-link");
    let file = scratch.file();
    let secret = scratch.0.join("secret");
    std::fs::write(&secret, document("the owner's")).unwrap();
    let account = crate::store::dav_dir(&file).join(ACCOUNT.to_string());
    std::fs::create_dir_all(account.join("cards")).unwrap();
    std::os::unix::fs::symlink(&secret, account.join(name_of(KEPT))).unwrap();
    std::os::unix::fs::symlink(&secret, account.join("cards").join(name_of(KEPT))).unwrap();
    assert_eq!(read(&file, ACCOUNT, KEPT, ETAG), None);
    assert_eq!(crate::dav_cards::read_any(&file, ACCOUNT, KEPT), None);
    // Kept again, the link is replaced by a document of our own; the file it led to is untouched.
    assert!(Store::open(&file, ACCOUNT).keep(KEPT, ETAG, "doc", 0, &HashMap::new));
    settle();
    assert_eq!(read(&file, ACCOUNT, KEPT, ETAG).as_deref(), Some("doc"));
    assert_eq!(std::fs::read_to_string(&secret).unwrap(), document("the owner's"));
}

/// In the mailbox's own folders the documents are kept, read and let go of as before.
#[test]
fn own_folders_work_as_before() {
    let scratch = Scratch::new("own");
    let file = scratch.file();
    assert!(Store::open(&file, ACCOUNT).keep(KEPT, ETAG, "doc", 0, &HashMap::new));
    assert!(crate::dav_cards::Cards::open(&file, ACCOUNT).keep(KEPT, ETAG, "card"));
    settle();
    assert_eq!(read(&file, ACCOUNT, KEPT, ETAG).as_deref(), Some("doc"));
    assert!(has(&file, ACCOUNT, KEPT, ETAG));
    assert_eq!(crate::dav_cards::read_any(&file, ACCOUNT, KEPT), Some((ETAG.into(), "card".into())));
    drop_one(&file, ACCOUNT, KEPT);
    crate::dav_cards::Cards::open(&file, ACCOUNT).drop_one(KEPT);
    settle();
    assert!(!has(&file, ACCOUNT, KEPT, ETAG));
    assert_eq!(crate::dav_cards::read_any(&file, ACCOUNT, KEPT), None);
}

/// A sweep removes only what MailCraft writes there (a document, a half-written one), never a
/// file of another name, nor a folder.
#[test]
fn a_sweep_removes_only_names_of_its_own() {
    let scratch = Scratch::new("names");
    let file = scratch.file();
    let dir = crate::store::dav_dir(&file).join(ACCOUNT.to_string());
    std::fs::create_dir_all(dir.join("cards")).unwrap();
    let (kept, gone) = (name_of(KEPT), name_of(NEW));
    // (Of another document: on a disk that ignores case, `gone` in capitals is `gone` itself.)
    let upper = name_of(OTHER).to_uppercase();
    let short = gone.get(..63).unwrap().to_string();
    let theirs = ["precious", "notes.txt", upper.as_str(), short.as_str(), "x.tmp"];
    for name in [kept.as_str(), gone.as_str(), &format!("{gone}.tmp")].into_iter().chain(theirs) {
        std::fs::write(dir.join(name), "x").unwrap();
    }
    sweep(&file, ACCOUNT, &HashSet::from([KEPT.to_string()]));
    settle();
    let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    let mut expected: Vec<String> = theirs.iter().map(|s| s.to_string()).chain([kept, "cards".into()]).collect();
    expected.sort();
    assert_eq!(left, expected);
}

#[test]
fn only_folders_of_its_own_lead_to_a_document() {
    let scratch = Scratch::new("own-folders");
    let root = scratch.0.join("m.dav");
    let account = root.join("2");
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(account.join("doc"), "x").unwrap();
    std::fs::write(scratch.0.join("doc"), "x").unwrap();
    std::fs::write(root.join("doc"), "x").unwrap();
    let in_own_folders = |root: &Path, file: &Path| matches!(crate::store::kind_within(root, file), Ok(Some(kind)) if kind.is_file());
    assert!(in_own_folders(&root, &account.join("doc")));
    assert!(!in_own_folders(&root, &scratch.0.join("doc")), "not below it");
    assert!(!in_own_folders(&root, &root), "nothing below it");
    assert!(!in_own_folders(&root, &account.join("..").join("doc")), "a step back up");
    assert!(!in_own_folders(&root, &account.join("..")), "a step back up at the end");
    assert!(!in_own_folders(&root, &root.join("3").join("doc")), "a folder that isn't there");
    let elsewhere = scratch.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("doc"), "x").unwrap();
    link(&elsewhere, &root.join("4"));
    assert!(!in_own_folders(&root, &root.join("4").join("doc")));
    let linked = scratch.0.join("linked.dav");
    link(&root, &linked);
    assert!(!in_own_folders(&linked, &linked.join("2").join("doc")));
}

/// A folder made meanwhile by another is as good as one made here; a file or a link by that name
/// is not.
#[test]
fn a_folder_is_made_or_found_but_never_taken_for_a_link() {
    let scratch = Scratch::new("make");
    let made = scratch.0.join("made");
    let make_dir = |dir: &Path| make_within(dir, dir).is_ok();
    assert!(make_dir(&made) && made.is_dir());
    assert!(make_dir(&made), "already there, a real folder");
    std::fs::write(scratch.0.join("file"), "x").unwrap();
    assert!(!make_dir(&scratch.0.join("file")));
    link(&made, &scratch.0.join("linked"));
    assert!(!make_dir(&scratch.0.join("linked")));
}

/// A store over a folder that isn't the mailbox's own lists nothing of what is there, and keeps
/// nothing: what it was asked to keep is not counted as kept.
#[test]
fn a_store_through_a_link_holds_nothing_and_keeps_nothing() {
    for level in levels() {
        let scratch = Scratch::new(&format!("store-{}", level.components().count()));
        let file = scratch.file();
        linked_at(&file, &level, &scratch.0.join("outside"));
        if level.components().count() < 2 {
            let mut store = Store::open(&file, ACCOUNT);
            assert_eq!((store.bytes(), store.has_one(KEPT)), (0, false), "nothing listed through `.dav/{}`", level.display());
            assert!(!store.keep(NEW, ETAG, "new", 0, &HashMap::new), "nothing kept through `.dav/{}`", level.display());
            assert_eq!(store.bytes(), 0);
        }
        let mut cards = crate::dav_cards::Cards::open(&file, ACCOUNT);
        assert!(!cards.has(KEPT), "no card listed through `.dav/{}`", level.display());
        assert!(!cards.keep(NEW, ETAG, "card"), "no card kept through `.dav/{}`", level.display());
        settle();
    }
}

/// A document is never read past the cap, however big its file says it is (a sparse one costs
/// nothing to make).
#[test]
fn a_huge_document_is_not_read() {
    let scratch = Scratch::new("huge");
    let file = scratch.file();
    let account = crate::store::dav_dir(&file).join(ACCOUNT.to_string());
    std::fs::create_dir_all(account.join("cards")).unwrap();
    for path in [account.join(name_of(KEPT)), account.join("cards").join(name_of(KEPT))] {
        // (NTFS reserves what it is told: a smaller one there.)
        std::fs::File::create(&path).unwrap().set_len(if cfg!(windows) { 16 << 20 } else { 64 << 30 }).unwrap();
    }
    assert_eq!(read(&file, ACCOUNT, KEPT, ETAG), None);
    assert_eq!(crate::dav_cards::read_any(&file, ACCOUNT, KEPT), None);
    let at_cap = "a".repeat(MAX_RAW);
    std::fs::write(account.join(name_of(KEPT)), document(&at_cap)).unwrap();
    assert_eq!(read(&file, ACCOUNT, KEPT, ETAG).as_deref(), Some(at_cap.as_str()), "the cap itself is read");
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every place where MailCraft removes a file or a folder is listed here, with why it can only be one of
//! its own: a new one fails this test until it says so. Beside a mailbox, and in its folders, a file goes
//! through `store::Ground`, which looks at every step on the way to it, and asks where the mailbox is right
//! before (`crates/engine/src/store_linked_tests.rs` runs each of those ways, `store_ground_tests.rs` with the
//! folder exchanged between two removals); what goes there by its name asks `Ground::holds` first.
//!
//! So is every place that opens or writes a file by its name itself: a file beside a mailbox, or in its
//! folders, that is written into where it is goes through `store::open_own`, which opens a plain file and
//! never a link (`crates/engine/src/store_linked_files_tests.rs`); a new one is made by
//! `store::create_private` or `store::write_atomic`.
//!
//! And so is every place that asks where a mailbox or a part of it is (`store::resolve`, `canonicalize`, the names
//! of its folders), and every one that renames, makes or opens something: whoever writes, renames or removes beside
//! a mailbox gets its place from `store::place_of` (the mailbox file's own from `store::standing`), which look and
//! say no by themselves, at that moment. `store::resolve` is for reading. A new way that comes in with a merge fails
//! here until somebody looked at which of them it needs, and it has a row in
//! `whatever_comes_first_after_an_exchange_leaves_the_other_folder_alone`
//! (`crates/engine/src/store_linked_files_tests.rs`).
//!
//! It counts calls written out (`fs::remove_file(…)`, `OpenOptions::new(…)`) and no more: it doesn't see a
//! function handed on by its name, nor one call exchanged for another of the same list.

use std::path::{Path, PathBuf};

/// The file, how many calls that remove something it has outside its tests, and what they are.
const REMOVING: &[(&str, usize, &str)] = &[
    (
        "crates/engine/src/store.rs",
        10,
        "Ground::remove itself; and by name: temporaries just made, what stands where a folder is made, folders emptied, documents just copied",
    ),
    (
        "crates/engine/src/dav_raw.rs",
        7,
        "the temporary just written; what was brought half way, by name; the whole folder of an account let go of or brought, itself looked at",
    ),
    ("crates/engine/src/store_convert.rs", 7, "Watch's own methods, which ask first (6); what says a change began, asked first"),
    ("crates/engine/src/store_before.rs", 3, "the temporary just written; what isn't a file in the place of one, itself"),
    ("crates/engine/src/store_stream.rs", 2, "the temporary just written"),
    (
        "crates/engine/src/store_own.rs",
        3,
        "a note of how a mailbox was last saved, in MailCraft's own settings, by the name made of that mailbox's path",
    ),
    ("crates/engine/src/words.rs", 3, "the word index, by name"),
    (
        "crates/engine/src/mailbox_lock.rs",
        3,
        "a link in the lock file's place, itself; the address of a window that is gone, by whoever has just got the lock",
    ),
    ("crates/engine/src/mark.rs", 1, "the file it just made"),
    ("crates/mobile/src/keep.rs", 2, "the app's own folder, given by the phone's system"),
    ("crates/net/src/update_download.rs", 8, "the download, by name; older ones by name in the folder itself"),
    ("crates/ui-egui/src/drag_out.rs", 2, "the folder just made for a drag out, in the temporary folder"),
    ("crates/ui-egui/src/own_temp.rs", 2, "what an earlier run left in the temporary folder: by exact name, this user's, old, itself looked at"),
    ("crates/engine/src/within.rs", 1, "the file it just made in the folder an agent may use"),
    ("apps/mailcraft/src/control_server.rs", 2, "the key file, by name"),
    ("apps/mailcraft/src/desktop_icons.rs", 2, "the temporary just written"),
    ("apps/mailcraft/src/install.rs", 1, "the probe it just made"),
    ("apps/mailcraft/src/opened_files.rs", 2, "the folder of opened attachments, looked at first"),
    ("apps/mailcraft/src/picture_cache.rs", 8, "the cache's own folder, looked at first"),
    ("apps/mailcraft/src/self_update.rs", 19, "the update's folders and files, by name"),
    ("apps/mailcraft/src/single_instance.rs", 1, "the file that tells of this window, as far as it says so"),
    ("apps/mailcraft/src/wipe.rs", 7, "all of MailCraft's data, each root looked at first"),
    // Tests, in files of their own that aren't called so.
    ("apps/mailcraft/src/ews_mail_flow.rs", 1, "a test"),
    ("apps/mailcraft/src/favorites_organisation_flow.rs", 1, "a test"),
    ("apps/mailcraft/src/graph_mail_flow.rs", 1, "a test"),
    ("apps/mailcraft/src/unconfirmed_flow.rs", 1, "a test"),
    ("apps/mailcraft/src/update_flow.rs", 3, "a test"),
];

/// What opens or writes a file by its name, following a link.
const OPENS: &[&str] =
    &["OpenOptions::new(", "OpenOptions::default(", "File::options(", "File::create(", "File::create_new(", "fs::write(", "fs::copy("];

/// The file, how many calls of [`OPENS`] it has outside its tests, and why each needs no `store::open_own`.
const OPENING: &[(&str, usize, &str)] = &[
    ("crates/engine/src/store.rs", 2, "open_own itself, and create_private (a new file, never through a link)"),
    ("crates/engine/src/import_pst.rs", 1, "the import's report beside the mailbox, a new file only"),
    ("crates/engine/src/io.rs", 1, "reads a file named from outside"),
    ("crates/engine/src/mark.rs", 3, "a file saved where the owner said, or a new one; the mark on it"),
    (
        "crates/engine/src/within.rs",
        5,
        "in the folder an agent may use, which is held: read, or a new file only, never through a link; the mark on it",
    ),
    ("crates/ui-egui/src/control.rs", 1, "a screenshot in a folder just made for it in the temporary folder, a new file only"),
    ("crates/net/src/update_download.rs", 1, "the download, in the folder of updates in MailCraft's own data"),
    ("apps/mailcraft/src/control_server.rs", 1, "the key file, a new file only"),
    ("apps/mailcraft/src/desktop_icons.rs", 1, "the desktop's icons, a new file only"),
    ("apps/mailcraft/src/install.rs", 1, "a probe where the program is, a new file only"),
    ("apps/mailcraft/src/opened_files.rs", 1, "an opened attachment in the temporary folder, a new file only"),
    ("apps/mailcraft/src/recent_attachments.rs", 1, "reads a shortcut of Windows'"),
    ("apps/mailcraft/src/self_update.rs", 7, "the program itself and its updates, where it is installed or in folders made for them"),
    // A test, in a file of its own that isn't called so.
    ("apps/mailcraft/src/favorites_organisation_flow.rs", 1, "a test"),
];

/// What puts a file in a name's place, gives a file another name, or changes who may read it. None of them
/// follows a link at that name (but `set_permissions`); what counts is where the name itself comes from: the
/// mailbox file's is `store::standing`'s, never one resolved anew.
const PLACES: &[&str] = &["AtomicFile::create(", "write_atomic(", "fs::hard_link(", "fs::set_permissions("];

/// The file, how many calls of [`PLACES`] it has outside its tests, and where each gets its name.
const PLACING: &[(&str, usize, &str)] = &[
    ("crates/engine/src/store.rs", 7, "the mailbox file, by store::standing; a copy where the owner said; content by its hash; a name nothing has"),
    ("crates/engine/src/store_convert.rs", 2, "the mailbox file, by store::standing; what is noted beside it"),
    ("crates/engine/src/store_own.rs", 1, "the same note, in MailCraft's own settings"),
    ("crates/engine/src/words.rs", 1, "the word index beside the mailbox file"),
    ("crates/mobile/src/keep.rs", 1, "the number ids go on from, in the app's own folder, given by the phone's system"),
    ("crates/ui-egui/src/report_problem.rs", 1, "a report where the owner said"),
    ("apps/mailcraft/src/main.rs", 1, "the settings, in MailCraft's own data"),
    ("apps/mailcraft/src/opened_files.rs", 3, "opened attachments in the temporary folder, looked at first"),
    ("apps/mailcraft/src/self_update.rs", 3, "the program's new version, just written"),
    ("apps/mailcraft/src/wipe.rs", 1, "what is to be removed and was refused"),
];

/// What writes a whole mailbox. Each is one of the ways that `every_way_a_mailbox_is_written_lands_in_its_place`
/// (`crates/engine/src/store_linked_files_tests.rs`) walks, over a plain mailbox, an encrypted one and one
/// whose folder was exchanged.
const WRITES: &[&str] = &[
    "store::save(",
    "store::save_within(",
    "store::save_elsewhere(",
    "store::save_new(",
    "store::save_copy(",
    "store::save_copy_said(",
    "store::save_single(",
    "store::save_single_with(",
    "file::keep_unsaved(",
    ".submit(path",
    "save_locked(",
];

/// The file, how many calls of [`WRITES`] it has outside its tests, and which way each is, as the table names it.
const WRITING: &[(&str, usize, &str)] = &[
    ("crates/engine/src/store.rs", 2, "save; save_within"),
    ("crates/engine/src/cmd/file.rs", 6, "before another; elsewhere (2); unsaved; file.save; save as"),
    ("crates/engine/src/cmd/graph_switch.rs", 1, "backup"),
    ("crates/mobile/src/keep.rs", 1, "save"),
    ("crates/ui-egui/src/sending.rs", 1, "saver"),
    ("crates/ui-egui/src/lib.rs", 7, "saver (6); unsaved"),
    ("apps/mailcraft/src/main.rs", 1, "backup"),
    ("apps/mailcraft/src/graph_mail_flow.rs", 1, "save, in a test"),
];

/// What says where a mailbox file is.
const WHERE: &[&str] = &["store::resolve(", "resolved(", "convert::file_of(", "canonicalize("];

/// The file, how many calls of [`WHERE`] it has outside its tests, and what each is for.
const LOOKING: &[(&str, usize, &str)] = &[
    ("apps/mailcraft-cli/src/main.rs", 2, "whose lock it is, compared"),
    ("apps/mailcraft/src/attachment_render.rs", 1, "a picture to be read"),
    ("apps/mailcraft/src/key_holders/pkcs11.rs", 1, "a module's name, compared"),
    (
        "apps/mailcraft/src/single_instance.rs",
        6,
        "the mailbox a start names, before it is open; where the file that tells of this window goes; a lock's name, compared; on Windows, whose folder that file is in (2), read from there",
    ),
    ("apps/mailcraft/src/wipe.rs", 2, "two names compared"),
    ("crates/engine/src/dav_raw.rs", 3, "where a mailbox is as it is opened; two folders compared"),
    ("crates/engine/src/io.rs", 2, "two names compared"),
    ("crates/engine/src/mailbox_lock.rs", 3, "the name of the lock file, beside the mailbox as it is found at that moment"),
    ("crates/engine/src/store.rs", 5, "where a name leads as it is opened; a folder's own place, compared"),
    ("crates/engine/src/store_convert.rs", 4, "two names compared; two folders compared, to list what is in them once; a disk"),
    ("crates/engine/src/store_seal.rs", 2, "by which name a vault is known"),
    ("crates/engine/src/store_own.rs", 2, "which mailbox a note is about: the name of the note, in MailCraft's own settings"),
    ("crates/engine/src/test_support.rs", 1, "a test's"),
    ("crates/engine/src/within.rs", 2, "the folder an agent may use"),
    ("crates/mcp/src/files.rs", 2, "the folder an agent may use"),
    ("crates/ui-egui/src/data_removal.rs", 2, "two names compared; what the owner is shown before all of it goes"),
];

/// The same in the store's own files (`crates/engine/src/store*.rs`), which call them by their bare names; each look
/// that may write, and how often it is read only.
const IN_STORE: &[&str] = &["resolve(", "resolve_now(", "canonicalize("];
const LOOKING_IN_STORE: &[(&str, usize, &str)] = &[
    ("crates/engine/src/store.rs", 30, "itself; resolve_now as a file is opened or a new place noted; the rest to read, or to say where a part is"),
    ("crates/engine/src/store_convert.rs", 18, "what is beside it, to read and to say; accept_plain, about a file that isn't open"),
    ("crates/engine/src/store_seal.rs", 2, "by which name a vault is known"),
    ("crates/engine/src/store_own.rs", 2, "which mailbox a note is about: nothing beside that mailbox"),
];

/// What names a part of a mailbox beside its file.
const PARTS: &[&str] = &["blob_dir(", "dav_dir(", "dav_dir_at(", "words_file(", "words_file_at(", "half_brought("];

/// The file, how many calls of [`PARTS`] it has outside its tests, and where the mailbox file comes from.
const NAMING: &[(&str, usize, &str)] = &[
    ("crates/engine/src/dav_raw.rs", 8, "by place_of or kept_at; bring, of the file being opened; and to say which folder is in the way"),
    ("crates/engine/src/store.rs", 38, "of the file standing gives, or place_of; to read, of the one resolve gives"),
    ("crates/engine/src/store_convert.rs", 1, "of the file standing gives"),
    ("crates/engine/src/store_stream.rs", 2, "by kept_at; of the file being opened"),
    ("crates/engine/src/test_support.rs", 1, "a test's"),
    ("crates/engine/src/words.rs", 3, "the index's own (settled_at), which keeps_words asks about; by place_of"),
];

/// What renames something, makes a file or a folder, or opens a plain file.
const MAKES: &[&str] = &[
    "fs::rename(",
    "create_private(",
    "create_private_replacing(",
    "create_private_dir_all(",
    "open_own(",
    "open_single(",
    "make_dir(",
    "make_blob_dir(",
    "own_dir(",
    "own_sub(",
    "create_dir(",
    "create_dir_all(",
    "DirBuilder::new(",
];

/// The file, how many calls of [`MAKES`] it has outside its tests, and where each gets its name.
const MAKING: &[(&str, usize, &str)] = &[
    ("apps/mailcraft/src/control_server.rs", 1, "the folder of the key file"),
    ("apps/mailcraft/src/desktop_icons.rs", 1, "the desktop's icons"),
    ("apps/mailcraft/src/ews_mail_flow.rs", 1, "a test"),
    ("apps/mailcraft/src/favorites_organisation_flow.rs", 1, "a test"),
    ("apps/mailcraft/src/graph_mail_flow.rs", 1, "a test"),
    ("apps/mailcraft/src/launch.rs", 1, "MailCraft's own data"),
    ("apps/mailcraft/src/logging.rs", 3, "the logs, in MailCraft's own data"),
    ("apps/mailcraft/src/main.rs", 3, "the settings and what couldn't be read there, in MailCraft's own data"),
    ("apps/mailcraft/src/opened_files.rs", 2, "opened attachments, in the temporary folder"),
    ("apps/mailcraft/src/picture_cache.rs", 7, "the pictures, in MailCraft's own data"),
    ("apps/mailcraft/src/self_update.rs", 24, "the program and its updates"),
    ("apps/mailcraft/src/single_instance.rs", 2, "the folder of a mailbox about to be opened; the file that tells of a window, read"),
    ("apps/mailcraft/src/unconfirmed_flow.rs", 1, "a test"),
    ("crates/engine/src/dav_raw.rs", 7, "in the folder kept_at or place_of gives; bring, of the file being opened"),
    ("crates/engine/src/io.rs", 1, "a file named by its caller, itself and no link, read"),
    ("crates/engine/src/mailbox_lock.rs", 1, "the lock file"),
    ("crates/engine/src/store.rs", 22, "these functions themselves; content, in the folder of standing or kept_at; a copy of the file, after a look"),
    ("crates/engine/src/store_before.rs", 6, "copies beside the file standing gives"),
    ("crates/engine/src/store_convert.rs", 7, "beside the file standing gives; content and the note, read"),
    ("crates/engine/src/store_pack.rs", 6, "in the folder it is given by a save"),
    ("crates/engine/src/store_stream.rs", 5, "in the folder of kept_at, or of the file being opened"),
    ("crates/engine/src/store_own.rs", 2, "the folder of those notes, and the mark of the first start, in MailCraft's own settings"),
    ("crates/engine/src/words.rs", 3, "the word index, where keeps_words says yes"),
    ("crates/mobile/src/keep.rs", 2, "the app's own folder, given by the phone's system"),
    ("crates/net/src/update_download.rs", 2, "the download"),
    ("crates/ui-egui/src/drag_out.rs", 2, "in the temporary folder"),
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().to_string());
        if path.is_dir() {
            if name != "tests" {
                sources(&path, out);
            }
        } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "tests.rs" {
            out.push(path);
        }
    }
}

/// The calls in `text` that remove something.
const REMOVES: &[&str] = &["fs::remove_file(", "fs::remove_dir(", "fs::remove_dir_all("];

/// How many of `calls` are in `text`, up to its inline tests (which are its last part).
fn count(text: &str, calls: &[&str]) -> usize {
    let inline = |lines: &[&str]| {
        lines.first() == Some(&"#[cfg(test)]")
            && lines.iter().skip(1).find(|l| !l.starts_with("#[")).is_some_and(|l| l.starts_with("mod ") && l.ends_with('{'))
    };
    let lines: Vec<&str> = text.lines().collect();
    let end = (0..lines.len()).find(|n| inline(&lines[*n..])).unwrap_or(lines.len());
    // (`AtomicFile::create` makes a new file; a function's own name where it is made is no call, nor is a name that
    // ends in another's, nor a method `resolve` of something else.)
    let is_call = |before: &str, call: &str| {
        (call.starts_with('.') || !before.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
            && !before.ends_with("fn ")
            && !(call == "File::create(" && before.ends_with("Atomic"))
            && !(call == "resolve(" && before.ends_with('.'))
    };
    let in_line = |l: &&str| calls.iter().map(|call| l.match_indices(call).filter(|(at, _)| is_call(&l[..*at], call)).count()).sum::<usize>();
    lines[..end].iter().filter(|l| !l.trim_start().starts_with("//")).map(in_line).sum()
}

#[test]
fn every_place_that_removes_something_is_listed() {
    all_listed(REMOVES, REMOVING, "Beside a mailbox and in its folders use store::Ground");
}

#[test]
fn every_place_that_opens_a_file_to_write_is_listed() {
    all_listed(OPENS, OPENING, "Beside a mailbox and in its folders use store::open_own, or store::create_private for a new file");
}

#[test]
fn every_place_that_puts_a_file_in_a_names_place_is_listed() {
    all_listed(PLACES, PLACING, "The mailbox file's own name is store::standing's");
}

#[test]
fn every_way_a_mailbox_is_written_is_in_the_table() {
    all_listed(WRITES, WRITING, "Add the way to the table");
}

const PLACE: &str = "Whoever writes, renames or removes beside a mailbox asks store::place_of (the mailbox file itself: \
    store::standing) right before, and has a row in whatever_comes_first_after_an_exchange_leaves_the_other_folder_alone";

#[test]
fn every_place_that_asks_where_a_mailbox_is_is_listed() {
    all_listed(WHERE, LOOKING, PLACE);
    listed_in(|file| file.starts_with("crates/engine/src/store"), IN_STORE, LOOKING_IN_STORE, PLACE);
}

#[test]
fn every_place_that_names_a_part_of_a_mailbox_is_listed() {
    all_listed(PARTS, NAMING, PLACE);
}

#[test]
fn every_place_that_renames_or_makes_something_is_listed() {
    all_listed(MAKES, MAKING, PLACE);
}

fn all_listed(calls: &[&str], list: &[(&str, usize, &str)], instead: &str) {
    listed_in(|_| true, calls, list, instead);
}

fn listed_in(which: impl Fn(&str) -> bool, calls: &[&str], list: &[(&str, usize, &str)], instead: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let mut files = Vec::new();
    for top in ["crates", "apps"] {
        for e in std::fs::read_dir(root.join(top)).unwrap().flatten() {
            sources(&e.path().join("src"), &mut files);
        }
    }
    assert!(files.len() > 100, "the sources were found");
    let mut found: Vec<(String, usize)> = files
        .iter()
        .map(|f| (f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"), count(&std::fs::read_to_string(f).unwrap(), calls)))
        .filter(|(f, n)| *n > 0 && which(f))
        .collect();
    let mut listed: Vec<(String, usize)> = list.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    found.sort();
    listed.sort();
    let new: Vec<_> = found.iter().filter(|f| !listed.contains(f)).collect();
    let old: Vec<_> = listed.iter().filter(|f| !found.contains(f)).collect();
    assert!(new.is_empty() && old.is_empty(), "by file now: {new:?}; listed: {old:?}. {instead}; else say here why it can only be MailCraft's own");
}

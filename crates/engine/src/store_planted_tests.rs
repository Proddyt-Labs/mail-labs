// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox opened from a folder somebody else can write: whatever link is
//! left there at a name MailCraft gives a file or a folder beside the mailbox, what is at its end is
//! never written, emptied, removed from or made. (A content folder is the one that may be a link by its owner's
//! choice, on another disk: files are added there, and what was there stays.)
//!
//! The names are listed in [`BESIDE`], a mailbox goes through everything that puts something beside
//! it ([`life`]), once with nothing planted and once with a link at each name. A name that isn't
//! listed fails [`every_name_a_mailbox_gets_beside_it_is_listed`]. (The places that open a file to write
//! to are listed in `tests/deleting_sites.rs`.)

use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

use super::super::convert::{self, Agreed, ConvertProgress, STOP_AT};
use super::super::seal::{self, MailboxId, MailboxKey};
use super::headers::with_exchange_headers;
use super::*;
use crate::dav_raw;
use crate::test_support::without_second_names;

/// When a name is there to be seen after a step of [`life`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seen {
    Yes,
    /// Only while it is being written: gone, or renamed, by the end of the step.
    Meanwhile,
    /// Made by the window (`apps/mailcraft/src/single_instance.rs`), whose own test plants it.
    ByTheWindow,
}

/// Everything MailCraft makes beside a mailbox file or in a folder of its own there, by how its
/// name goes on from the mailbox file's: `#` is a number, `@` the program's version, `%` 64 hex
/// digits, `~` two of them. (Temporary files, `.<process>-<nanoseconds>-<n>.tmp`, are left out: they
/// are made only where nothing is, and their names can't be guessed.)
const BESIDE: &[(&str, Seen)] = &[
    (".lock", Seen::Yes),
    (".instance", Seen::ByTheWindow),
    (".words", Seen::Yes),
    // The file as it was, kept aside.
    (".before-@", Seen::Yes),
    (".before-@.part", Seen::Meanwhile),
    (".after-@", Seen::Yes),
    (".format1", Seen::Yes),
    (".format2", Seen::Yes),
    (".changed-#", Seen::Yes),
    (".damaged-#", Seen::Yes),
    // The content, and the documents of calendar servers.
    (".blobs", Seen::Yes),
    (".blobs/~", Seen::Yes),
    (".blobs/~/%", Seen::Yes),
    (".blobs/headers-#.pack", Seen::Yes),
    (".dav", Seen::Yes),
    (".dav/#", Seen::Yes),
    (".dav/#/%", Seen::Yes),
    (".dav/#/%.tmp", Seen::Meanwhile),
    (".dav/#/cards", Seen::Yes),
    (".dav/#/cards/%", Seen::Yes),
    (".dav/#/cards/%.tmp", Seen::Meanwhile),
    // The same of an encrypted mailbox, and what is noted of its encryption.
    (".sealed", Seen::Yes),
    (".sealed/~", Seen::Yes),
    (".sealed/~/%", Seen::Yes),
    (".sealed/headers-#.pack", Seen::Yes),
    (".sealed-dav", Seen::Yes),
    (".sealed-dav/#", Seen::Yes),
    (".sealed-dav/#/%", Seen::Yes),
    (".sealed-dav/#/cards", Seen::Yes),
    (".sealed-dav/#/cards/%", Seen::Yes),
    (".converting", Seen::Yes),
    (".encryption", Seen::Yes),
    (".sealed.aside-#", Seen::Yes),
    (".sealed-dav.aside-#", Seen::Yes),
    // Before a Microsoft account is switched (`cmd::graph_switch`): not after the whole name.
    (" (backup #-#-#)", Seen::Yes),
];

const VERSION: &str = env!("CARGO_PKG_VERSION");
const STEM: &str = "mailbox.mailcraft";
const DAY: &str = "2026-12-23";
const HREF: &str = "/cal/one.ics";
const CARD: &str = "/cards/one.vcf";

/// The pattern in [`BESIDE`] that the entry `rel` of the mailbox's folder has the form of.
fn form_of(rel: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in rel.split('/') {
        let part = part.replace(VERSION, "@");
        if is_temp_of(&part, STEM) || is_temp_of(&part, &format!("{STEM}{WORDS}")) {
            out.push("temporary".into());
            continue;
        }
        if part.get(..64).is_some_and(is_hex) {
            out.push(format!("%{}", part.get(64..).unwrap_or("")));
            continue;
        }
        if part.len() == 2 && is_hex(&part) {
            out.push("~".into());
            continue;
        }
        // (`.format1` and `.format2` are two names, not a number.)
        let mut form = String::new();
        for c in part.chars() {
            match c {
                '0'..='9' if !part.contains(".format") => {
                    if !form.ends_with('#') {
                        form.push('#');
                    }
                }
                c => form.push(c),
            }
        }
        out.push(form);
    }
    let form = out.join("/");
    if let Some(rest) = form.strip_prefix(STEM) {
        return rest.to_string();
    }
    form.replace("mailbox (", " (").replace(").mailcraft", ")").replace(", #)", ")")
}

/// Every entry under `dir`, by its name from there, but for the mailbox file itself.
fn entries(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            }
            let rel = e.path().strip_prefix(dir).unwrap().to_string_lossy().into_owned();
            if rel != STEM {
                out.push(rel);
            }
        }
    }
    out
}

/// What is under `dir`, to the byte, the mode and the time it was changed; no link is followed.
fn state_of(dir: &Path) -> BTreeMap<PathBuf, (u32, i64, i64, Vec<u8>)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let meta = fs::symlink_metadata(&at).unwrap();
        let mut bytes = Vec::new();
        if meta.is_dir() {
            stack.extend(fs::read_dir(&at).unwrap().map(|e| e.unwrap().path()));
        } else if meta.is_file() {
            bytes = fs::read(&at).unwrap();
        }
        out.insert(at, (meta.permissions().mode(), meta.mtime(), meta.mtime_nsec(), bytes));
    }
    out
}

/// As when the program is started again: nothing is known of the mailbox at `path` but what is on
/// disk.
fn start_again(path: &Path) {
    convert::restart(path);
    *lock(&shared(path).state) = State::default();
    lock(&shared(path).ahead).clear();
    for end in [PLAIN, seal::FOLDER] {
        pack::forget(&beside(&resolve(path), end));
    }
    clear_cache();
}

/// Whether nothing of the owner's went at `at`, under `home`, but something was added: a folder that has more in
/// it, a new file or folder named as MailCraft names content, a pack that goes on after what it had, the time of a
/// content file.
fn only_added_to(home: &Path, at: &Path, was: Option<&(u32, i64, i64, Vec<u8>)>, now: Option<&(u32, i64, i64, Vec<u8>)>) -> bool {
    let rel = at.strip_prefix(home).unwrap().to_string_lossy().into_owned();
    let name = rel.rsplit('/').next().unwrap();
    let pack = name.strip_prefix("headers-").is_some_and(|rest| rest.ends_with(".pack"));
    let content = pack || Digest::parse(name).is_some() || (name.len() == 2 && is_hex(name));
    match (was, now) {
        (None, Some(_)) => content,
        (Some(was), Some(now)) => was.0 == now.0 && (was.3 == now.3 || (pack && now.3.starts_with(&was.3))),
        _ => false,
    }
}

/// A content folder that is a link by its owner's choice: a file there that has the name of a piece of content and
/// isn't it by its length is that content after a save, and whatever has another name stays.
#[test]
fn a_file_of_other_bytes_under_a_contents_name_is_written_right() {
    let t = Temp::new("planted-other-bytes");
    let (path, far, mb) = (t.0.join(STEM), t.0.join("far"), mailbox(3));
    let first = t.0.join("first.mailcraft");
    save(&first, &mb).unwrap();
    let whole = files(&blob_dir(&first));
    let (one, _) = whole.iter().find(|(f, _)| Digest::parse(&f.file_name().unwrap().to_string_lossy()).is_some()).unwrap();
    let there = far.join(one.strip_prefix(blob_dir(&first)).unwrap());
    fs::create_dir_all(there.parent().unwrap()).unwrap();
    fs::write(&there, "other bytes").unwrap();
    fs::write(far.join("notes.txt"), "notes").unwrap();
    symlink(&far, blob_dir(&path)).unwrap();
    let before = state_of(&far);
    save(&path, &mb).unwrap();
    let now = state_of(&far);
    assert_eq!(fs::read(&there).unwrap(), fs::read(one).unwrap());
    let other: Vec<_> =
        now.keys().filter(|f| **f != there && !only_added_to(&far, f, before.get(*f), now.get(*f)) && before.get(*f) != now.get(*f)).collect();
    assert!(other.is_empty() && before.keys().all(|f| now.contains_key(f)), "{other:?}");
    assert!(!only_added_to(&far, &there, before.get(&there), now.get(&there)), "a file replaced isn't one added");
}

/// The mailbox file at `path` as a MailCraft of the format before this one left it.
fn make_older(path: &Path) {
    let mut bytes = fs::read(path).unwrap();
    let at = crate::io::INDEX_MAGIC.len();
    bytes[at..at + 4].copy_from_slice(&(INDEX_VERSION - 1).to_le_bytes());
    fs::write(path, bytes).unwrap();
}

/// A mailbox of the author's at `path`, in a format before this one, and nothing beside it but its
/// content.
fn prepare(path: &Path) {
    save(path, &with_exchange_headers(9)).unwrap();
    make_older(path);
    start_again(path);
}

/// The first messages of `mb` taken out of it and of the mailbox at `path`, and their content at once.
fn fewer(path: &Path, mb: &mut Mailbox, rev: u64) {
    let gone: Vec<ContentRef> = mb.messages.values().take(3).flat_map(|m| content_names(m.id, m)).collect();
    for id in mb.messages.keys().copied().take(3).collect::<Vec<_>>() {
        mb.messages.remove(&id);
    }
    let _ = save(path, mb);
    forget_when_saved(path, rev, gone);
    forget_due(path, rev);
}

fn read_one(mb: &mut Mailbox, n: usize) {
    if let Some(m) = mb.messages.values_mut().nth(n) {
        let m = Arc::make_mut(m);
        m.read = !m.read;
    }
}

/// Everything that puts, changes or removes something beside the mailbox at `path`, one after the
/// other, however each goes: opened by the window, saved, searched, its calendars and contacts
/// kept, tidied up, damaged, changed by another program, encrypted and decrypted, copied, and gone
/// back to the version before. `each` is told of every step. Why steps failed, by their names.
fn life(path: &Path, mut each: impl FnMut(&str)) -> Vec<String> {
    let mut failed: Vec<String> = Vec::new();
    let file = resolve(path);
    let words = |path: &Path, mb: &Mailbox| {
        let mut words = crate::words::Words::open(path, mb.messages.values().cloned().collect());
        words.wait();
        let mut changed = mb.clone();
        read_one(&mut changed, 0);
        if let Some(m) = changed.messages.values_mut().next() {
            Arc::make_mut(m).subject = "the author's words".into();
        }
        words.in_step(&changed, &|_, _| None);
        words.wait();
    };
    let documents = |path: &Path| {
        let mut docs = dav_raw::Store::open(path, 7);
        docs.keep(HREF, "\"1\"", "BEGIN:VCALENDAR", 0, &HashMap::new);
        docs.keep("/cal/two.ics", "\"1\"", "BEGIN:VCALENDAR", 0, &HashMap::new);
        docs.drop_one("/cal/two.ics");
        drop(docs);
        let mut cards = crate::dav_cards::Cards::open(path, 7);
        cards.keep(CARD, "\"1\"", "BEGIN:VCARD");
        drop(cards);
        dav_raw::settle();
        let kept = dav_raw::has(path, 7, HREF, "\"1\"");
        dav_raw::sweep(path, 7, &HashSet::from([HREF.to_string()]));
        crate::dav_cards::sweep(path, 7, &HashSet::from([CARD.to_string()]));
        dav_raw::retry_removals(&dav_raw::place(path));
        dav_raw::settle();
        if kept { Ok(()) } else { Err("not kept".to_string()) }
    };
    macro_rules! step {
        ($name:literal, $done:expr) => {{
            let done = $done;
            if let Err(e) = &done {
                failed.push(format!("{}: {e}", $name));
            }
            each($name);
            done
        }};
    }

    let _held = step!("lock", crate::mailbox_lock::lock(path).map_err(|_| "taken").and_then(|held| held.ok_or("no lock")));
    let Ok(opened) = step!("open", open_for_window(path, &OpenProgress::default())) else { return failed };
    let mut mb = opened.mailbox;
    read_one(&mut mb, 0);
    let _ = step!("save", save(path, &mb));
    // A message with content and header lines of its own, appended.
    let more = with_exchange_headers(10);
    if let Some(m) = more.messages.values().next_back() {
        let mut m = Message::clone(m);
        m.id = 0;
        m.subject = "one more".into();
        m.body.text = long_text(99_999);
        let _ = mb.add_message(m);
    }
    let _ = step!("append", save(path, &mb));
    words(path, &mb);
    // (Again, from the file it has now.)
    words(path, &mb);
    each("words");
    let _ = step!("documents", documents(path));
    let bytes = noise(4_242, 4_000);
    let _ = step!("stash", stash(path, &Digest::of(&bytes), &bytes));
    fewer(path, &mut mb, 1);
    each("fewer");
    lock(&shared(path).ahead).clear();
    let _ = step!("sweep", sweep(path, Duration::ZERO));

    // Damaged at its end, and written by another program meanwhile.
    let mut bytes = fs::read(&file).unwrap();
    bytes.extend_from_slice(&[7; 90]);
    fs::write(&file, &bytes).unwrap();
    start_again(path);
    if let Ok(opened) = open(path) {
        mb = opened.mailbox;
        read_one(&mut mb, 1);
    }
    let _ = step!("damaged", save(path, &mb));
    let mut bytes = fs::read(&file).unwrap();
    bytes.extend_from_slice(&[7; 9]);
    fs::write(&file, &bytes).unwrap();
    read_one(&mut mb, 1);
    let _ = step!("changed", save(path, &mb));

    // Encrypted: stopped halfway and its leavings moved aside, then done.
    let (id, key) = (MailboxId::random().unwrap(), MailboxKey::random().unwrap());
    let encrypt = || {
        let agreed = Agreed { copies: convert::plain_copies(path), ..Agreed::default() };
        convert::encrypt(path, id, &key, &agreed, &ConvertProgress::default()).map(|_| ()).map_err(|e| e.to_string())
    };
    STOP_AT.set(6);
    let stopped = encrypt();
    STOP_AT.set(0);
    if stopped != Err(convert::STOPPED.to_string()) {
        failed.push(format!("stopped: {stopped:?}"));
    }
    each("stopped");
    start_again(path);
    convert::look_beside(path);
    let _ = step!("aside", convert::set_aside(path));
    start_again(path);
    if let Ok(opened) = open_for_window(path, &OpenProgress::default()) {
        mb = opened.mailbox;
    }
    let _ = step!("encrypt", encrypt());
    read_one(&mut mb, 2);
    let _ = step!("sealed save", save(path, &mb));
    let _ = step!("sealed documents", documents(path));
    words(path, &mb);
    let _ = step!("sealed sweep", sweep(path, Duration::ZERO));
    let backup = |path: &Path| crate::cmd::graph_switch::backup_path(&resolve(path), DAY).ok_or("no name".to_string());
    let _ = step!("sealed backup", backup(path).and_then(|to| save_copy(path, &to, &mb)));
    let _ = step!("decrypt", convert::decrypt(path, &Default::default(), &ConvertProgress::default()));
    // (No file kept aside names what goes now.)
    fewer(path, &mut mb, 2);
    each("fewer again");
    let _ = step!("backup", backup(path).and_then(|to| save_copy(path, &to, &mb)));

    // Files of the forms before, the second with its content beside it.
    for version in [1u32, 2] {
        let mut json: Value = serde_json::from_slice(&crate::io::write_mailbox(&mailbox(2)).unwrap()).unwrap();
        if version == 2 {
            json["version"] = json!(2);
            json["blobs"] = json!({});
        }
        fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
        start_again(path);
        if let Ok(opened) = open(path) {
            mb = opened.mailbox;
            read_one(&mut mb, 0);
        }
        let _ = step!("earlier", save(path, &mb));
    }
    // Going back to the version before, from a file it wrote.
    let _ = save(path, &mb);
    if crate::store_before::format_on_disk(&file).unwrap() == Some(INDEX_VERSION) {
        make_older(&file);
    }
    start_again(path);
    let _ = step!("older", open_for_window(path, &OpenProgress::default()));
    let _ = step!("back", crate::store_before::put_back(&file, VERSION));
    dav_raw::drop_all(&dav_raw::place(path), 7);
    dav_raw::settle();
    each("dropped");
    let _ = dav_raw::take_refused(&dav_raw::place(path));
    failed
}

/// A mailbox that has every part beside it somewhere else, whose parts the links lead to: the
/// owner's own.
fn owners(root: &Path) -> PathBuf {
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("notes.txt"), b"the owner's own notes").unwrap();
    fs::set_permissions(home.join("notes.txt"), fs::Permissions::from_mode(0o600)).unwrap();
    let path = home.join(STEM);
    let mb = with_exchange_headers(12);
    save(&path, &mb).unwrap();
    crate::words::Words::open(&path, mb.messages.values().cloned().collect()).wait();
    let mut docs = dav_raw::Store::open(&path, 7);
    assert!(docs.keep("/cal/mine.ics", "\"1\"", "BEGIN:VCALENDAR", 0, &HashMap::new));
    drop(docs);
    let mut cards = crate::dav_cards::Cards::open(&path, 7);
    assert!(cards.keep("/cards/mine.vcf", "\"1\"", "BEGIN:VCARD"));
    drop(cards);
    dav_raw::settle();
    start_again(&path);
    assert!(words_file(&path).is_file() && beside(&path, ".blobs/headers-1.pack").is_file());
    home
}

/// The names a pattern of [`BESIDE`] stands for that somebody could leave links at, knowing the
/// mailbox and the program (hundreds of them where a name has the time in it), and those of that
/// form that are there now.
fn names_of(form: &str, mailbox: &Path) -> Vec<String> {
    let mut out = guesses(form, mailbox);
    out.extend(entries(mailbox.parent().unwrap()).into_iter().filter(|rel| form_of(rel) == form));
    out.sort();
    out.dedup();
    out
}

fn guesses(form: &str, mailbox: &Path) -> Vec<String> {
    if form.starts_with(' ') {
        return vec![format!("mailbox (backup {DAY}).mailcraft"), format!("mailbox (backup {DAY}, 2).mailcraft")];
    }
    let mut out = vec![form.replace('@', VERSION)];
    let each = |out: Vec<String>, what: char, with: &[String]| -> Vec<String> {
        out.into_iter()
            .flat_map(|name| if name.contains(what) { with.iter().map(|w| name.replacen(what, w, 1)).collect() } else { vec![name] })
            .collect()
    };
    if form.contains("dav") {
        let name = if form.contains("cards/") { CARD } else { HREF };
        out = each(out, '#', &["7".into()]);
        out = each(out, '%', &[dav_raw::name_of(name)]);
    } else if form.contains("headers-") {
        out = each(out, '#', &(1..9).map(|n| n.to_string()).collect::<Vec<_>>());
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    out = each(out, '#', &(now..now + 300).map(|s| s.to_string()).collect::<Vec<_>>());
    if form.contains('%') && form.contains('~') {
        // The author knows what is in the mailbox.
        let names: Vec<String> = files(&blob_dir(mailbox)).iter().filter_map(|(f, _)| f.file_name()?.to_str().map(str::to_string)).collect();
        let folder = form.split('/').next().unwrap();
        return names.iter().filter(|n| Digest::parse(n).is_some()).map(|n| format!("{STEM}{folder}/{}/{n}", &n[..2])).collect();
    }
    out = each(out, '~', &(0..256).map(|n| format!("{n:02x}")).collect::<Vec<_>>());
    out.into_iter().map(|name| format!("{STEM}{name}")).collect()
}

/// Leave a link to `target` at `at`, in the place of whatever is there.
fn plant(at: &Path, target: &Path) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    if fs::symlink_metadata(at).is_ok_and(|m| m.is_dir()) {
        fs::remove_dir_all(at).unwrap();
    } else {
        let _ = fs::remove_file(at);
    }
    symlink(target, at).unwrap();
}

/// With a link at every name in turn that `form` stands for, to a file or folder of the owner's of
/// the same kind, to another file, to a folder, and to nothing, left there before the mailbox is
/// opened or in the middle of it: a whole [`life`] leaves the owner's as they were, and makes
/// nothing at the end of the last.
fn nothing_through(form: &str) {
    // (Where a second name can't be given, copies are made: of what is kept aside, and of content for a backup.)
    let copied = [
        ".before-@",
        ".before-@.part",
        ".after-@",
        ".format1",
        ".format2",
        ".changed-#",
        ".damaged-#",
        ".blobs/~/%",
        ".sealed/~/%",
        " (backup #-#-#)",
    ];
    let mut cases = Vec::new();
    for to in ["the same", "notes", "folder", "nothing"] {
        for when in ["", "save", "words", "documents", "changed", "aside", "encrypt", "decrypt"] {
            cases.push((to, when, true));
            if copied.contains(&form) {
                cases.push((to, when, false));
            }
        }
    }
    in_turns(&cases, |&(to, when, second_names)| nothing_through_to(form, to, when, second_names));
}

fn nothing_through_to(form: &str, to: &str, when: &str, second_names: bool) {
    let label: String = form.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let t = Temp::in_memory(&format!("planted{label}-{}-{when}-{second_names}", to.replace(' ', "-")));
    let home = owners(&t.0);
    let shared = t.0.join("shared");
    fs::create_dir(&shared).unwrap();
    let path = shared.join(STEM);
    prepare(&path);
    let links = || {
        for name in names_of(form, &path) {
            let target = match to {
                "the same" if fs::symlink_metadata(home.join(&name)).is_ok() => home.join(&name),
                "the same" => home.join(STEM),
                "notes" => home.join("notes.txt"),
                "folder" => home.clone(),
                _ => home.join("nothing-here"),
            };
            plant(&shared.join(&name), &target);
        }
    };
    let before = state_of(&home);
    if when.is_empty() {
        links();
    }
    let look = |step: &str| {
        let now = state_of(&home);
        let content = form == ".blobs" || form == ".sealed";
        let differs: BTreeSet<&PathBuf> = before
            .keys()
            .chain(now.keys())
            .filter(|f| before.get(*f) != now.get(*f) && !(content && only_added_to(&home, f, before.get(*f), now.get(*f))))
            .collect();
        assert!(differs.is_empty(), "a link at {form} to {to}, left after `{when}`: after `{step}` these of the owner's differ: {differs:?}");
        if step == when {
            links();
        }
    };
    if second_names {
        life(&path, look)
    } else {
        without_second_names(|| life(&path, look))
    };
}

macro_rules! planted {
    ($($name:ident: $forms:expr;)*) => {
        $(#[test]
        fn $name() {
            for form in $forms {
                nothing_through(form);
            }
        })*

        /// The names the tests above plant links at are all of [`BESIDE`].
        #[test]
        fn a_link_is_planted_at_every_name_listed() {
            let mut planted: Vec<&str> = Vec::new();
            $(planted.extend($forms);)*
            planted.sort_unstable();
            let mut listed: Vec<&str> = BESIDE.iter().filter(|(_, seen)| *seen != Seen::ByTheWindow).map(|(form, _)| *form).collect();
            listed.sort_unstable();
            assert_eq!(planted, listed);
        }
    };
}

// (Several tests, so that they run at the same time.)
planted! {
    no_link_at_the_locks_name_is_followed: [".lock"];
    no_link_at_the_word_indexs_name_is_followed: [".words"];
    no_link_at_the_name_of_the_file_from_before_is_followed: [".before-@", ".before-@.part", ".after-@"];
    no_link_at_the_name_of_a_file_kept_aside_is_followed: [".format1", ".format2", ".changed-#", ".damaged-#"];
    no_link_at_the_content_folders_name_is_followed: [".blobs", ".blobs/~"];
    no_link_in_the_content_folder_is_followed: [".blobs/~/%", ".blobs/headers-#.pack"];
    no_link_at_the_documents_folders_name_is_followed: [".dav", ".dav/#", ".dav/#/cards"];
    no_link_in_the_documents_folder_is_followed: [".dav/#/%", ".dav/#/%.tmp", ".dav/#/cards/%", ".dav/#/cards/%.tmp"];
    no_link_at_the_encrypted_content_folders_name_is_followed: [".sealed", ".sealed/~", ".sealed/~/%", ".sealed/headers-#.pack"];
    no_link_among_the_encrypted_documents_is_followed:
        [".sealed-dav", ".sealed-dav/#", ".sealed-dav/#/%", ".sealed-dav/#/cards", ".sealed-dav/#/cards/%"];
    no_link_at_the_names_of_a_conversion_is_followed: [".converting", ".encryption", ".sealed.aside-#", ".sealed-dav.aside-#"];
    no_link_at_a_backups_name_is_followed: [" (backup #-#-#)"];
}

/// The mailbox file itself may be a link, by its owner's choice (kept in a folder of a cloud drive,
/// or on another disk): all of it works, and what is beside it is beside the file the link leads to.
#[test]
fn a_mailbox_its_owner_keeps_behind_a_link_goes_on_working() {
    for t in Temp::either_way("planted-owners-link") {
        let (settings, drive) = (t.0.join("settings"), t.0.join("drive"));
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&drive).unwrap();
        let (link, file) = (settings.join(STEM), drive.join(STEM));
        prepare(&file);
        symlink("../drive/mailbox.mailcraft", &link).unwrap();
        let mut steps = 0;
        let failed = life(&link, |step| {
            steps += 1;
            assert_eq!(fs::read_link(&link).unwrap(), Path::new("../drive/mailbox.mailcraft"), "after `{step}`");
            assert_eq!(entries(&settings), Vec::<String>::new(), "after `{step}` nothing is beside the link");
            match step {
                "lock" => assert!(beside(&file, ".lock").is_file()),
                "append" => assert!(beside(&file, ".blobs/headers-1.pack").is_file()),
                "words" => assert!(words_file(&link) == beside(&fs::canonicalize(&file).unwrap(), WORDS) && beside(&file, WORDS).is_file()),
                _ => {}
            }
        });
        assert_eq!(failed, Vec::<String>::new());
        assert!(steps > 20);
        // And so does one whose whole folder is a link.
        let whole = t.0.join("linked");
        symlink(&drive, &whole).unwrap();
        prepare(&file);
        assert_eq!(life(&whole.join(STEM), |_| {}), Vec::<String>::new());
    }
}

/// A mailbox whose content folder is a link goes on being saved, into the folder the link leads to: its owner
/// may keep it on another disk. What is there already stays as it is, but for a pack of header blocks, which
/// may be added to at its end.
#[test]
fn new_content_only_adds_to_a_content_folder_that_is_a_link() {
    let t = Temp::new("planted-content");
    let path = t.file();
    let mut mb = with_exchange_headers(9);
    save(&path, &mb).unwrap();
    let (dir, moved) = (blob_dir(&path), t.0.join("another-disk"));
    fs::rename(&dir, &moved).unwrap();
    symlink(&moved, &dir).unwrap();
    fs::write(moved.join("notes.txt"), "the owner's own words").unwrap();
    let theirs = state_of(&moved);
    read_one(&mut mb, 0);
    save(&path, &mb).unwrap();
    assert_eq!(state_of(&moved), theirs);
    let folder = mb.messages.values().next().unwrap().folder;
    let mut new = Message { folder, subject: "new".into(), ..Message::default() };
    new.body.text = long_text(77);
    mb.add_message(new).unwrap();
    save(&path, &mb).unwrap();
    assert_eq!(sweep(&path, Duration::ZERO).unwrap().removed, 0);
    let now = state_of(&moved);
    let changed: Vec<_> = theirs.keys().filter(|f| !only_added_to(&moved, f, theirs.get(*f), now.get(*f))).collect();
    assert!(changed.is_empty() && now.len() > theirs.len(), "{changed:?}");
    // What a save let go of stays there too.
    let id = *mb.messages.keys().next_back().unwrap();
    let gone = content_names(id, mb.messages.get(&id).unwrap());
    let kept = mb.clone();
    mb.messages.remove(&id);
    save(&path, &mb).unwrap();
    forget_when_saved(&path, 1, gone);
    assert_eq!(forget_due(&path, 1).removed, 0);
    assert_eq!(files(&moved).len(), now.values().filter(|(_, _, _, bytes)| !bytes.is_empty()).count());
    save(&path, &kept).unwrap();
    // Opened, it is all there to read.
    start_again(&path);
    let mut opened = open(&path).unwrap();
    assert_eq!(opened.unavailable, 0);
    load(&path, &mut opened);
    assert!(opened.mailbox.messages.values().any(|m| m.body.text == long_text(77)));
}

/// The content folder turned into a link to the owner's own, which has the very same content, between
/// a save and the removal of what the save let go of: nothing of the owner's goes.
#[test]
fn what_a_save_let_go_of_is_not_removed_through_a_link() {
    let t = Temp::new("planted-due");
    let (home, shared_dir) = (t.0.join("home"), t.0.join("shared"));
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&shared_dir).unwrap();
    let mut mb = with_exchange_headers(9);
    let (theirs, path) = (home.join(STEM), shared_dir.join(STEM));
    save(&theirs, &mb).unwrap();
    save(&path, &mb).unwrap();
    let gone: Vec<ContentRef> = mb.messages.values().flat_map(|m| content_names(m.id, m)).collect();
    assert!(!gone.is_empty());
    mb.messages.clear();
    save(&path, &mb).unwrap();
    forget_when_saved(&path, 1, gone);
    plant(&blob_dir(&path), &blob_dir(&theirs));
    let was = state_of(&home);
    assert_eq!(forget_due(&path, 1).removed, 0);
    assert!(!pack::remove(&Ground::of(&path, &resolve(&path), &blob_dir(&path)), &blob_dir(&path), 1), "nor a pack a rewrite gave up");
    assert_eq!(state_of(&home), was);
}

/// A mailbox being encrypted takes no document from a folder that is a link, nor from a file that
/// is one: they would be of another mailbox.
#[test]
fn documents_behind_a_link_are_not_taken_into_an_encrypted_mailbox() {
    let t = Temp::new("planted-copied");
    let home = owners(&t.0);
    let theirs = beside(&home.join(STEM), ".dav/7");
    for (linked, target) in [("7", theirs.clone()), ("7/cards", theirs.join("cards"))] {
        let (from, to) = (t.0.join("from"), t.0.join("to"));
        plant(&from.join(linked), &target);
        assert!(dav_raw::copy_all(&from, &to, None, None).is_err(), "the encryption is refused, and says so: {linked}");
        assert_eq!(files(&to), Vec::new(), "{linked}");
        fs::remove_dir_all(&from).unwrap();
    }
    // The same without links is taken.
    let to = t.0.join("to");
    dav_raw::copy_all(theirs.parent().unwrap(), &to, None, None).unwrap();
    assert_eq!(files(&to).len(), 2);
}

/// A second name (a hard link) of the owner's own index at the word index's name: neither read nor
/// written as this mailbox's, before it is opened or once it is.
#[test]
fn a_word_index_that_is_another_file_by_a_second_name_is_not_written_into() {
    use crate::words::{Doc, Index};
    let t = Temp::new("planted-second-name");
    let home = owners(&t.0);
    let theirs = home.join(format!("{STEM}{WORDS}"));
    let was = fs::read(&theirs).unwrap();
    let path = t.file();
    let mb = with_exchange_headers(9);
    save(&path, &mb).unwrap();
    let words = words_file(&path);
    fs::hard_link(&theirs, &words).unwrap();
    assert!(Index::open(&words).is_err());
    crate::words::Words::open(&path, mb.messages.values().cloned().collect()).wait();
    assert_eq!(fs::read(&theirs).unwrap(), was);
    assert_eq!(Index::open(&words).unwrap().len(), 9, "the mailbox has an index of its own");
    // Put there while the index is in use, a link or a second name.
    for by_link in [true, false] {
        let mut index = Index::open(&words).unwrap();
        fs::remove_file(&words).unwrap();
        if by_link {
            symlink(&theirs, &words).unwrap()
        } else {
            fs::hard_link(&theirs, &words).unwrap()
        }
        let mut m = Message::clone(mb.messages.values().next().unwrap());
        m.id = 900;
        index.insert(Doc::of(&m, "something else"), None);
        index.flush();
        assert_eq!(fs::read(&theirs).unwrap(), was, "by_link: {by_link}");
        assert!(index.current(900, crate::words::fingerprint(&m)), "it goes on in memory");
        fs::remove_file(&words).unwrap();
        crate::words::Words::open(&path, mb.messages.values().cloned().collect()).wait();
    }
}

/// A pipe left at a name is no file either: nothing waits for somebody to write to it.
#[test]
fn a_pipe_left_at_a_name_is_not_waited_on() {
    let t = Temp::new("planted-pipe");
    let path = t.file();
    save(&path, &with_exchange_headers(3)).unwrap();
    for end in [".lock", WORDS] {
        let at = beside(&path, end);
        assert!(std::process::Command::new("mkfifo").arg(&at).status().unwrap().success());
        assert!(open_own(&at, |o| o.write(true)).is_err() && open_own(&at, |o| o.read(true)).is_err());
    }
    assert!(crate::mailbox_lock::lock(&path).unwrap().is_none(), "not guarded, as where there are no locks");
    assert!(crate::words::Index::open(&words_file(&path)).is_err());
}

#[test]
fn every_name_a_mailbox_gets_beside_it_is_listed() {
    let t = Temp::new("planted-names");
    let path = t.file();
    prepare(&path);
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let failed = life(&path, |step| {
        for rel in entries(&t.0) {
            let form = form_of(&rel);
            // (What a backup that was opened has beside it is named as the mailbox's own is.)
            let form = form.strip_prefix(" (backup #-#-#)").filter(|rest| !rest.is_empty()).map(str::to_string).unwrap_or(form);
            seen.entry(form).or_insert_with(|| format!("{rel}, after `{step}`"));
        }
    });
    assert_eq!(failed, Vec::<String>::new(), "with nothing planted every step works");
    // (Folders moved aside have in them what they had.)
    seen.retain(|form, _| !form.contains(".aside-#/") && form != "temporary");
    let listed: Vec<&str> = BESIDE.iter().map(|(form, _)| *form).collect();
    let unlisted: Vec<_> = seen.iter().filter(|(form, _)| !listed.contains(&form.as_str())).collect();
    assert!(unlisted.is_empty(), "MailCraft makes these beside a mailbox: add them to BESIDE, and to a test that plants a link there: {unlisted:#?}");
    let unseen: Vec<&str> = BESIDE.iter().filter(|(form, when)| *when == Seen::Yes && !seen.contains_key(*form)).map(|(form, _)| *form).collect();
    assert!(unseen.is_empty(), "nothing in `life` makes these any more: {unseen:?}");
}

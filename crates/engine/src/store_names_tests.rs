// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whatever order things happen in, a mailbox that is open touches no other mailbox, and an encrypted one is
//! nowhere in the clear. A mailbox is opened by one of its names; then a few steps, drawn by lot, of what MailCraft
//! does with it (asked by any of its names) and of what becomes of its folder meanwhile: moved, a link left or
//! turned, another mailbox put there, put back. After each step the other mailbox and all beside it is what it was.
//!
//! The sequences are the same ones each time. For more of them: `MAILCRAFT_NAMES_SECONDS=1800 cargo test
//! --release -p mailcraft-engine names::`.

use super::*;

/// What is in the text of the mailbox that is open, and in no other.
const OURS: [&str; 2] = [SECRETS[2], SECRETS[3]];

/// Numbers that are the same for the same seed.
struct Lot(u64);

impl Lot {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33).unwrap() % n
    }
}

/// How a mailbox is opened.
#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    /// Its own path.
    Real,
    /// A folder further up is a link.
    UpperLink,
    /// The folder it is in is a link.
    FolderLink,
    /// It is a link itself.
    FileLink,
    /// The file has two names, and this is the second.
    SecondName,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Look,
    Save,
    Stash,
    StashMessages,
    Index,
    IndexGone,
    Documents,
    DropAll,
    RetryRemovals,
    Sweep,
    LookBeside,
    SaveAs,
    Backup,
    Report,
    GoBack,
    ChangeEncryption,
    OpenAgain,
    Move,
    MoveLeavingLink,
    LeaveLink,
    TurnLink,
    PutOther,
    ExchangeFile,
    PutBack,
}

const STEPS: [Step; 24] = [
    Step::Look,
    Step::Save,
    Step::Stash,
    Step::StashMessages,
    Step::Index,
    Step::IndexGone,
    Step::Documents,
    Step::DropAll,
    Step::RetryRemovals,
    Step::Sweep,
    Step::LookBeside,
    Step::SaveAs,
    Step::Backup,
    Step::Report,
    Step::GoBack,
    Step::ChangeEncryption,
    Step::OpenAgain,
    Step::Move,
    Step::MoveLeavingLink,
    Step::LeaveLink,
    Step::TurnLink,
    Step::PutOther,
    Step::ExchangeFile,
    Step::PutBack,
];

#[derive(Clone, Debug)]
struct Case {
    by: By,
    sealed: bool,
    other_sealed: bool,
    steps: Vec<(Step, usize)>,
}

impl Case {
    fn drawn(seed: u64) -> Case {
        let mut lot = Lot(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..4 {
            lot.below(2);
        }
        let by = [By::Real, By::UpperLink, By::FolderLink, By::FileLink, By::SecondName][lot.below(5)];
        let (sealed, other_sealed, n) = (lot.below(2) == 1, lot.below(3) == 1, 3 + lot.below(6));
        // (What becomes of the folder is as likely as what MailCraft does.)
        let world = STEPS.iter().position(|s| matches!(s, Step::Move)).unwrap();
        let step = |lot: &mut Lot| if lot.below(2) == 0 { lot.below(world) } else { world + lot.below(STEPS.len() - world) };
        Case { by, sealed, other_sealed, steps: (0..n).map(|_| (STEPS[step(&mut lot)], lot.below(12))).collect() }
    }
}

struct World {
    root: PathBuf,
    /// The folder the mailbox is in, wherever that is by now, and the name it had.
    mine: PathBuf,
    was: PathBuf,
    base: &'static str,
    /// The other mailbox's folder, and what is in it.
    other: PathBuf,
    held: BTreeMap<PathBuf, Vec<u8>>,
    s: crate::Session,
    /// The names of the mailbox, as when it was opened.
    names: Vec<PathBuf>,
    words: Option<crate::words::Words>,
    key: Sealed,
    /// While it is encrypted: what was in the clear when it became so.
    clear: Option<BTreeMap<Vec<u8>, PathBuf>>,
    count: usize,
    said: String,
}

fn relink(to: &Path, at: &Path) {
    let _ = fs::remove_file(at);
    std::os::unix::fs::symlink(to, at).unwrap();
}

fn is_link(at: &Path) -> bool {
    fs::symlink_metadata(at).is_ok_and(|m| m.is_symlink())
}

fn is_free(at: &Path) -> bool {
    fs::symlink_metadata(at).is_err()
}

/// What is under `dir`, by the names from there. (A lock beside a mailbox says nothing, and is left out.)
fn held_in(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let all = files(dir).into_iter().filter(|(f, _)| f.extension().is_none_or(|x| x != "lock"));
    all.map(|(f, _)| (f.strip_prefix(dir).unwrap().to_path_buf(), fs::read(&f).unwrap_or_else(|e| format!("{e}").into_bytes()))).collect()
}

fn documents_of(path: &Path) {
    for dir in ["5", "5.gone-1-2-3"] {
        let dir = dav_dir(path).join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a".repeat(64)), "a document").unwrap();
    }
}

impl World {
    fn new(root: &Path, case: &Case) -> World {
        let (disk, other) = (root.join("disk"), root.join("theirs"));
        let (mine, base) = (disk.join("mail"), if case.by == By::SecondName { "n.mailcraft" } else { "m.mailcraft" });
        for dir in [&mine, &other, &root.join("desk")] {
            fs::create_dir_all(dir).unwrap();
        }
        let there = other.join(base);
        save(&there, &mailbox(3)).unwrap();
        crate::words::Words::open(&there, open(&there).unwrap().mailbox.messages.values().cloned().collect()).wait();
        if case.other_sealed {
            Sealed::new().encrypt(&there);
        }
        documents_of(&there);
        fs::copy(&there, beside(&there, ".before-9.9.9")).unwrap();
        fs::write(beside(&there, ".before-0.1.0"), "an older copy").unwrap();
        chosen_anew(&there);

        let (file, key) = (mine.join("m.mailcraft"), Sealed::new());
        save(&file, &secret_mailbox(3)).unwrap();
        if case.sealed {
            key.encrypt(&file);
        }
        documents_of(&file);
        chosen_anew(&file);
        relink(&disk, &root.join("link"));
        relink(&mine, &root.join("shortcut"));
        relink(&file, &root.join("desk/m.mailcraft"));
        let path = match case.by {
            By::Real => file.clone(),
            By::UpperLink => root.join("link/mail/m.mailcraft"),
            By::FolderLink => root.join("shortcut/m.mailcraft"),
            By::FileLink => root.join("desk/m.mailcraft"),
            By::SecondName => {
                fs::hard_link(&file, mine.join(base)).unwrap();
                mine.join(base)
            }
        };
        let mut w = World {
            root: root.to_path_buf(),
            was: mine.clone(),
            mine,
            base,
            held: held_in(&other),
            other,
            s: crate::Session::new(Mailbox::default()),
            names: Vec::new(),
            words: None,
            key,
            clear: None,
            count: 0,
            said: String::new(),
        };
        if case.sealed {
            w.clear = Some(w.in_the_clear());
        }
        w.open(&path);
        assert_eq!(w.s.path.as_deref(), Some(&*path), "it opens");
        w
    }

    fn file(&self) -> PathBuf {
        self.mine.join(self.base)
    }

    fn open(&mut self, path: &Path) {
        self.words = None;
        if self.s.run("file.open", &serde_json::json!({"path": path.to_string_lossy()})).is_ok() {
            self.named();
        }
        // (What it does on a thread of its own looks, and then writes. What is exchanged in between isn't covered:
        // `docs/threat-model.md`.)
        while convert::LOOKS.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn named(&mut self) {
        let path = self.s.path.clone().unwrap();
        self.names = vec![path.clone(), crate::dav_raw::place(&path), fs::canonicalize(&path).unwrap()];
    }

    /// The files that hold text of the mailbox that is open, but for the other's.
    fn in_the_clear(&self) -> BTreeMap<Vec<u8>, PathBuf> {
        let has = |bytes: &[u8]| OURS.iter().any(|text| bytes.windows(text.len()).any(|at| at == text.as_bytes()));
        let is_index = |f: &Path| f.to_string_lossy().ends_with(WORDS);
        let ours = files(&self.root).into_iter().filter(|(f, _)| !f.starts_with(&self.other));
        ours.map(|(f, _)| (fs::read(&f).unwrap_or_default(), f)).filter(|(bytes, f)| has(bytes) || (is_index(f) && !bytes.is_empty())).collect()
    }

    /// The links on the way to the mailbox, with where each leads when nothing is changed, and to the other.
    fn links(&self) -> Vec<(PathBuf, PathBuf, PathBuf)> {
        let all = [
            (self.was.clone(), self.mine.clone(), self.other.clone()),
            (self.root.join("shortcut"), self.mine.clone(), self.other.clone()),
            (self.root.join("desk/m.mailcraft"), self.file(), self.other.join(self.base)),
        ];
        all.into_iter().filter(|(at, ..)| is_link(at)).collect()
    }

    fn step(&mut self, step: Step, n: usize) {
        self.count += 1;
        let name = self.names[n % self.names.len()].clone();
        let path = self.s.path.clone().unwrap();
        match step {
            Step::Look => {
                let _ = (is_elsewhere(&name), resolve(&name), words_file(&name));
            }
            Step::Save => {
                let id = *self.s.mailbox.messages.keys().next().unwrap();
                let m = Arc::make_mut(self.s.mailbox.messages.get_mut(&id).unwrap());
                m.read = !m.read;
                let _ = save(&path, &self.s.mailbox);
            }
            Step::Stash => {
                let bytes = format!("{} ahead {}", OURS[0], self.count).repeat(300).into_bytes();
                let _ = stash(&name, &Digest::of(&bytes), &bytes);
            }
            Step::StashMessages => {
                let mut new: Vec<Arc<Message>> = secret_mailbox(4 + self.count).messages.values().skip(3).cloned().collect();
                let _ = stash_messages(&Written::beside(&name), &mut new);
            }
            Step::Index => {
                let open = || crate::words::Words::open(&name, self.s.mailbox.messages.values().cloned().collect());
                let words = self.words.get_or_insert_with(open);
                words.wait();
                let mut changed = self.s.mailbox.clone();
                let id = *changed.messages.keys().next().unwrap();
                Arc::make_mut(changed.messages.get_mut(&id).unwrap()).subject = format!("changed {}", self.count);
                words.in_step(&changed, &|_, _| None);
                words.wait();
            }
            Step::IndexGone => {
                self.words = None;
                let _ = crate::words::remove(&name);
            }
            Step::Documents => {
                let mut docs = crate::dav_raw::Store::open(&name, 5);
                docs.keep(&format!("/{n}.ics"), "\"1\"", "BEGIN:VCALENDAR", 0, &HashMap::new);
                docs.drop_one(&format!("/{}.ics", n + 1));
                drop(docs);
                crate::dav_cards::Cards::open(&name, 5).keep("/a.vcf", "\"1\"", "BEGIN:VCARD");
                crate::dav_raw::sweep(&name, 5, &HashSet::new());
            }
            Step::DropAll => crate::dav_raw::drop_all(&name, 5),
            Step::RetryRemovals => crate::dav_raw::retry_removals(&name),
            Step::Sweep => {
                let _ = sweep(&name, Duration::ZERO);
            }
            Step::LookBeside => {
                convert::look_beside(&name);
                let _ = convert::remove_left(&name);
            }
            Step::SaveAs => {
                let dir = self.root.join(format!("new{}", self.count));
                fs::create_dir(&dir).unwrap();
                self.words = None;
                let to = dir.join(self.base);
                // (As the window does: it is kept there from then on.)
                if self.s.run("file.save", &serde_json::json!({"path": to.to_string_lossy()})).is_ok() {
                    (self.mine, self.was) = (dir.clone(), dir);
                    self.named();
                }
            }
            Step::Backup => {
                if let Ok((to, copy)) = crate::cmd::graph_switch::prepare_backup(&self.s, 1) {
                    let _ = save_copy(&path, &to, &copy);
                }
            }
            Step::Report => {
                let report = crate::import_pst::report::Report { file: "old.pst".into(), ..Default::default() };
                crate::import_pst::write_report(&self.s, &report);
            }
            Step::GoBack => {
                let _ = crate::store_before::put_back(&path, "9.9.9");
            }
            // (By the path it was opened by, as the window does: a save, or a look, by that one waits for it.)
            Step::ChangeEncryption => {
                let progress = ConvertProgress::default();
                if self.clear.is_some() {
                    match convert::decrypt(&path, &Default::default(), &progress) {
                        Ok(_) => self.clear = None,
                        Err(e) => self.said = format!(" ({e})"),
                    }
                } else if convert::encrypt(&path, self.key.id, &self.key.key, &shown(&path), &progress).is_ok() {
                    self.clear = Some(self.in_the_clear());
                }
            }
            Step::OpenAgain => {
                let ways = [
                    self.names[0].clone(),
                    self.file(),
                    self.was.join(self.base),
                    self.root.join("link/mail").join(self.base),
                    self.root.join("shortcut").join(self.base),
                    self.root.join("desk/m.mailcraft"),
                ];
                let way = &ways[n % ways.len()];
                // (Its owner opens what is there: only the mailbox itself is opened here.)
                if !is_link(&self.file()) && fs::canonicalize(way).is_ok_and(|to| Some(to) == fs::canonicalize(self.file()).ok()) {
                    self.open(way);
                }
            }
            Step::Move | Step::MoveLeavingLink => {
                // (The same: once it is known that the folder with its name is another's, it is known for good.)
                if self.other == self.was {
                    let _ = is_elsewhere(&path);
                }
                let to = if n.is_multiple_of(3) {
                    fs::create_dir_all(self.root.join("far")).unwrap();
                    self.root.join(format!("far/mail{}", self.count))
                } else {
                    self.mine.with_file_name(format!("mail{}", self.count))
                };
                fs::rename(&self.mine, &to).unwrap();
                let from = std::mem::replace(&mut self.mine, to);
                if matches!(step, Step::MoveLeavingLink) {
                    relink(&self.mine, &from);
                    if n.is_multiple_of(2) && (is_free(&self.was) || is_link(&self.was)) {
                        relink(&self.mine, &self.was);
                    }
                }
            }
            Step::LeaveLink => {
                if is_free(&self.was) {
                    relink(&self.mine, &self.was);
                }
            }
            Step::TurnLink => {
                let links = self.links();
                if let Some((at, mine, other)) = links.get(n % links.len().max(1)) {
                    relink(if n % 4 == 3 { mine } else { other }, at);
                }
            }
            Step::PutOther => {
                // (Another folder by its very name, with its own nowhere beside it, can't be told from one that was
                // put back from a backup, and is taken for it: `docs/threat-model.md`.)
                if self.mine.parent() != self.was.parent() {
                    return;
                }
                if is_link(&self.was) {
                    fs::remove_file(&self.was).unwrap();
                }
                if is_free(&self.was) && self.other != self.was {
                    fs::rename(&self.other, &self.was).unwrap();
                    self.other = self.was.clone();
                }
            }
            Step::ExchangeFile => {
                let (file, aside) = (self.file(), self.mine.join("aside"));
                if is_free(&aside) && !is_link(&file) {
                    fs::rename(&file, &aside).unwrap();
                    relink(&self.other.join(self.base), &file);
                }
            }
            Step::PutBack => {
                let (file, aside) = (self.file(), self.mine.join("aside"));
                if !is_free(&aside) {
                    fs::remove_file(&file).unwrap();
                    fs::rename(&aside, &file).unwrap();
                }
                if self.other == self.was {
                    self.other = self.root.join(format!("theirs{}", self.count));
                    fs::rename(&self.was, &self.other).unwrap();
                }
                if is_link(&self.was) {
                    fs::remove_file(&self.was).unwrap();
                }
                if is_free(&self.was) {
                    fs::rename(&self.mine, &self.was).unwrap();
                    self.mine = self.was.clone();
                }
                for (at, mine, _) in self.links() {
                    relink(&mine, &at);
                }
            }
        }
        crate::dav_raw::settle();
    }

    /// What isn't as it should be.
    fn wrong(&self) -> Option<String> {
        let now = held_in(&self.other);
        let differs: Vec<_> = self.held.keys().chain(now.keys()).filter(|f| self.held.get(*f) != now.get(*f)).collect();
        if !differs.is_empty() {
            let is = |f: &&PathBuf| now.get(*f).map(|bytes| String::from_utf8_lossy(bytes).chars().take(40).collect::<String>());
            let is: Vec<_> = differs.iter().map(is).collect();
            let (again, at) = (held_in(&self.other) == now, self.names.iter().map(|name| seen_at(name)).collect::<Vec<_>>());
            return Some(format!("of the other mailbox {differs:?}: now {is:?} (the same again: {again}); ours at {at:?} by {:?}", self.names));
        }
        let before = self.clear.as_ref()?;
        let new: Vec<_> = self.in_the_clear().into_iter().filter(|(bytes, _)| !before.contains_key(bytes)).map(|(_, f)| f).collect();
        (!new.is_empty()).then(|| format!("in the clear{} {new:?}", self.said))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.words = None;
        if let Some(path) = &self.s.path {
            chosen_anew(path);
        }
    }
}

/// What went wrong in `case`, and after how many steps.
fn goes_wrong(case: &Case) -> Option<(usize, String)> {
    // (A place of its own each time: what is known of a path outlives what was there.)
    static PLACES_USED: AtomicU64 = AtomicU64::new(0);
    let t = Temp::in_memory(&format!("own-names-{}", PLACES_USED.fetch_add(1, Ordering::Relaxed)));
    // (As the system spells it: what is asked for here is what is there.)
    let mut world = World::new(&fs::canonicalize(&t.0).unwrap(), case);
    for (at, (step, n)) in case.steps.iter().enumerate() {
        world.step(*step, *n);
        if let Some(wrong) = world.wrong() {
            return Some((at + 1, wrong));
        }
    }
    None
}

/// `case` with every step taken out that it goes wrong without.
fn shortest(mut case: Case, (len, mut wrong): (usize, String)) -> (Case, String) {
    case.steps.truncate(len);
    let mut at = 0;
    while at < case.steps.len() {
        let mut less = case.clone();
        less.steps.remove(at);
        match goes_wrong(&less) {
            Some((len, why)) => {
                less.steps.truncate(len);
                (case, wrong) = (less, why);
            }
            None => at += 1,
        }
    }
    (case, wrong)
}

/// What went wrong once.
#[test]
fn the_orders_that_once_did_are_as_they_should_be() {
    use Step::*;
    let once: &[(By, bool, bool, &[(Step, usize)])] = &[
        // The index of the words, opened again.
        (By::Real, true, false, &[(ExchangeFile, 9), (Index, 0)]),
        // A name lost with a move that is allowed.
        (By::UpperLink, true, false, &[(Look, 0), (MoveLeavingLink, 9), (Look, 0), (TurnLink, 0), (DropAll, 1)]),
        (By::UpperLink, false, false, &[(Look, 0), (MoveLeavingLink, 1), (Look, 1), (TurnLink, 0), (Save, 0)]),
        // Another folder at the very path, not a link; and the mailbox's own moved again, out of reach.
        (By::Real, false, false, &[(Move, 8), (PutOther, 11), (Documents, 10)]),
        (By::FileLink, false, false, &[(Move, 2), (PutOther, 2), (MoveLeavingLink, 9), (Save, 8)]),
        // An encrypted one kept elsewhere while its name leads nowhere at all.
        (By::FileLink, true, false, &[(MoveLeavingLink, 2), (TurnLink, 8), (PutOther, 11), (SaveAs, 3)]),
        // Encryption turned off between a move and another folder at the old path (once, by a look at another moment).
        (By::FileLink, true, true, &[(MoveLeavingLink, 2), (ChangeEncryption, 2), (PutOther, 11), (DropAll, 11)]),
    ];
    for (by, sealed, other_sealed, steps) in once {
        let case = Case { by: *by, sealed: *sealed, other_sealed: *other_sealed, steps: steps.to_vec() };
        assert_eq!(goes_wrong(&case), None, "{case:?}");
    }
}

#[test]
fn no_order_of_things_touches_another_mailbox() {
    let seconds = std::env::var("MAILCRAFT_NAMES_SECONDS").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs);
    let (started, drawn, wrong) = (Instant::now(), AtomicU64::new(0), Mutex::new(Vec::new()));
    let threads: Vec<usize> = (0..8).collect();
    in_turns(&threads, |_| {
        loop {
            let seed = drawn.fetch_add(1, Ordering::Relaxed);
            let enough = seconds.map_or(seed >= 1_000, |most| started.elapsed() > most) || lock(&wrong).len() >= 5;
            if enough {
                break;
            }
            let case = Case::drawn(seed);
            if let Some(first) = goes_wrong(&case) {
                let (case, why) = shortest(case, first);
                lock(&wrong).push(format!("{seed}: {why}\n    {case:?}"));
            }
        }
    });
    let wrong = lock(&wrong);
    let _ = writeln!(std::io::stderr(), "{} sequences in {:?}", drawn.load(Ordering::Relaxed) - 8, started.elapsed());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

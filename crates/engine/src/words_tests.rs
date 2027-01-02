// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The word index on its own: what it finds, and its file read back, cut short, damaged, of
//! another version, or junk (R6.2).

use std::path::PathBuf;
use std::sync::Arc;

use mailcraft_model::{Address, Attachment, Body, Message, words};

use super::*;

/// A folder of its own under the system's temporary folder, removed afterwards.
pub(crate) struct Temp(PathBuf);

impl Temp {
    pub(crate) fn new(name: &str) -> Temp {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mailcraft-words-{}-{n}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    pub(crate) fn file(&self) -> PathBuf {
        self.0.join("mailbox.mailcraft.words")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn message(id: u64, subject: &str, from: &str, text: &str) -> Message {
    Message {
        id,
        subject: subject.into(),
        from: Address::new(from, format!("{}@example.org", from.to_lowercase())),
        to: vec![Address::new("Avery Quinn", "avery@mail.example")],
        body: Body { text: text.into(), html: None },
        ..Default::default()
    }
}

fn messages() -> Vec<Message> {
    let mut with_file = message(3, "Figures", "Kit", "See the attached sheet.");
    with_file.attachments = vec![Attachment::new("estimate-Q4.xlsx", "application/octet-stream", vec![1, 2, 3])];
    vec![
        message(1, "Meeting on Tuesday", "Ada", "The budget review meets at noon in the Gvožđar room."),
        message(2, "Re: Budget", "Bram", "Numbers attached. Café at three?"),
        with_file,
    ]
}

fn filled(file: Option<PathBuf>) -> Index {
    let mut index = Index::new(file);
    for m in messages() {
        index.insert(Doc::of(&m, &m.body.text), None);
    }
    index
}

/// The message ids `index` finds for `query` (its words) in `fields`.
pub(super) fn found(index: &Index, query: &str, fields: u8) -> Vec<Id> {
    let bits = index.matching(&words::words(query), fields);
    let mut ids: Vec<Id> = index.ids().filter(|id| index.slot_of(*id).is_some_and(|s| bits.has(s))).collect();
    ids.sort_unstable();
    ids
}

#[test]
fn it_finds_word_starts_in_the_parts_asked_for() {
    let index = filled(None);
    assert_eq!(index.len(), 3);
    assert_eq!(found(&index, "meet", words::ALL), [1]);
    assert_eq!(found(&index, "budget", words::ALL), [1, 2]);
    assert_eq!(found(&index, "budget", words::SUBJECT), [2]);
    assert_eq!(found(&index, "budget", words::BODY), [1]);
    assert_eq!(found(&index, "gvozdar", words::ALL), [1]);
    assert_eq!(found(&index, "cafe", words::BODY), [2]);
    assert_eq!(found(&index, "ada", words::FROM), [1]);
    assert_eq!(found(&index, "avery", words::TO), [1, 2, 3]);
    assert_eq!(found(&index, "avery", words::FROM), Vec::<Id>::new());
    assert_eq!(found(&index, "estimate q4", words::ATTACHMENT), [3]);
    assert_eq!(found(&index, "udget", words::ALL), Vec::<Id>::new());
    assert_eq!(found(&index, "zyxwvut", words::ALL), Vec::<Id>::new());
    assert_eq!(found(&index, "", words::ALL), [1, 2, 3]);
}

#[test]
fn a_message_put_in_again_replaces_what_it_held_and_one_taken_out_goes() {
    let mut index = filled(None);
    let mut m = message(2, "Re: Invoice", "Bram", "Paid.");
    let doc = Doc::of(&m, &m.body.text);
    assert!(!index.current(2, fingerprint(&m)));
    index.insert(doc, None);
    assert!(index.current(2, fingerprint(&m)));
    assert_eq!(found(&index, "budget", words::ALL), [1]);
    assert_eq!(found(&index, "invoice", words::ALL), [2]);
    index.remove(1);
    assert_eq!(found(&index, "budget", words::ALL), Vec::<Id>::new());
    assert_eq!(index.len(), 2);
    // A flag or a folder isn't read: the same fingerprint.
    let before = fingerprint(&m);
    (m.read, m.folder, m.flag) = (true, 9, mailcraft_model::FlagStatus::Flagged);
    assert_eq!(fingerprint(&m), before);
    m.to.push(Address::new("Kit", "kit@example.org"));
    assert_ne!(fingerprint(&m), before);
}

#[test]
fn a_body_kept_on_disk_has_the_fingerprint_it_has_in_memory() {
    let m = message(4, "Long", "Ada", "A long text that lives in the content folder.");
    let r = mailcraft_model::ContentRef { sha256: sha256(m.body.text.as_bytes()), len: m.body.text.len() as u64 };
    let mut lean = m.clone();
    lean.body.text.clear();
    lean.kept = Some(Box::new(mailcraft_model::KeptBody { text: Some(r), ..Default::default() }));
    assert_eq!(fingerprint(&lean), fingerprint(&m));
    assert!(body_on_disk(&lean) && !body_on_disk(&m));
    // Its reading failed and its text says so: still the file it is kept in.
    lean.kept.as_mut().unwrap().failed = true;
    lean.body.text = crate::store_placeholder().into();
    assert_eq!(fingerprint(&lean), fingerprint(&m));
}

#[test]
fn the_file_reads_back_as_it_was_written() {
    let tmp = Temp::new("round-trip");
    let file = tmp.file();
    let mut index = filled(Some(file.clone()));
    index.flush();
    index.remove(3);
    index.flush();
    let again = Index::open(&file).unwrap();
    assert_eq!((again.len(), again.word_count()), (2, index.word_count()));
    for (query, fields) in [("budget", words::ALL), ("meet", words::ALL), ("ada", words::FROM), ("estimate", words::ALL), ("cafe", words::BODY)] {
        assert_eq!(found(&again, query, fields), found(&index, query, fields), "{query}");
    }
    let m = &messages()[0];
    assert!(again.current(1, fingerprint(m)));
    // Written whole again: what was taken out is gone from the file too.
    let mut again = again;
    again.remove(2);
    again.compact();
    let bytes = std::fs::read(&file).unwrap();
    assert!(!bytes.windows(4).any(|w| w == b"cafe"), "a word only the removed message had");
    let third = Index::open(&file).unwrap();
    assert_eq!((third.len(), found(&third, "budget", words::ALL)), (1, vec![1]));
    // And goes on from there.
    let mut third = third;
    let m = message(7, "Picnic", "Oona", "Bring sandwiches.");
    third.insert(Doc::of(&m, &m.body.text), None);
    third.flush();
    let fourth = Index::open(&file).unwrap();
    assert_eq!((fourth.len(), found(&fourth, "sandwich", words::ALL)), (2, vec![7]));
    assert_eq!(found(&fourth, "meet", words::ALL), [1]);
}

#[test]
fn a_file_cut_short_keeps_what_was_whole_and_goes_on_after_it() {
    let tmp = Temp::new("cut-short");
    let file = tmp.file();
    let mut index = Index::new(Some(file.clone()));
    let ms = messages();
    index.insert(Doc::of(&ms[0], &ms[0].body.text), None);
    index.flush();
    let whole = std::fs::metadata(&file).unwrap().len();
    index.insert(Doc::of(&ms[1], &ms[1].body.text), None);
    index.flush();
    let len = std::fs::metadata(&file).unwrap().len();
    // The program stopped while the second message was being written.
    let f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
    f.set_len(len - 3).unwrap();
    drop(f);
    let mut again = Index::open(&file).unwrap();
    assert_eq!((again.len(), found(&again, "meet", words::ALL)), (1, vec![1]));
    assert!(again.file_len >= whole && again.file_len < len - 3, "{} {whole} {len}", again.file_len);
    again.insert(Doc::of(&ms[2], &ms[2].body.text), None);
    again.flush();
    let third = Index::open(&file).unwrap();
    assert_eq!(found(&third, "figures", words::ALL), [3]);
    assert_eq!(third.len(), 2);
}

#[test]
fn a_damaged_file_or_one_of_another_version_is_not_believed() {
    let tmp = Temp::new("damaged");
    let file = tmp.file();
    let mut index = filled(Some(file.clone()));
    index.flush();
    let bytes = std::fs::read(&file).unwrap();
    // A byte changed in the middle of a record.
    let mut damaged = bytes.clone();
    let at = damaged.len() / 2;
    damaged[at] ^= 0x55;
    std::fs::write(&file, &damaged).unwrap();
    assert!(Index::open(&file).is_err());
    // Another version.
    let mut other = bytes.clone();
    other[8] = 9;
    std::fs::write(&file, &other).unwrap();
    assert!(Index::open(&file).unwrap_err().contains("version"));
    // Not an index at all.
    std::fs::write(&file, b"{\"messages\": []}                   ").unwrap();
    assert!(Index::open(&file).is_err());
    // Nothing there: an empty index.
    std::fs::remove_file(&file).unwrap();
    assert!(Index::open(&file).unwrap().is_empty());
}

/// Records whose checksums are right but whose contents lie: never believed, never a panic.
#[test]
fn records_that_lie_are_not_believed() {
    let tmp = Temp::new("lying");
    let file = tmp.file();
    let with = |records: &[(u8, Vec<u8>)]| {
        let mut out = header().to_vec();
        for (kind, p) in records {
            record(&mut out, *kind, p);
        }
        std::fs::write(&file, out).unwrap();
        Index::open(&file)
    };
    let words_rec = |ws: &[&str]| {
        let mut p = Vec::new();
        put_varint(&mut p, ws.len() as u64);
        for w in ws {
            put_varint(&mut p, w.len() as u64);
            p.extend_from_slice(w.as_bytes());
        }
        (WORDS, p)
    };
    let doc = |id: u64, entries: &[(u64, u8)]| {
        let mut p = Vec::new();
        p.extend_from_slice(&id.to_le_bytes());
        p.extend_from_slice(&0u64.to_le_bytes());
        put_varint(&mut p, entries.len() as u64);
        for (w, mask) in entries {
            put_varint(&mut p, *w);
            p.push(*mask);
        }
        (DOC, p)
    };
    assert!(with(&[words_rec(&["one", "two"]), doc(1, &[(0, 1), (1, 16)])]).is_ok());
    // A word number past the words.
    assert!(with(&[words_rec(&["one"]), doc(1, &[(5, 1)])]).is_err());
    // The same word twice in one message, a mask of no part, a part that doesn't exist.
    assert!(with(&[words_rec(&["one"]), doc(1, &[(0, 1), (0, 2)])]).is_err());
    assert!(with(&[words_rec(&["one"]), doc(1, &[(0, 0)])]).is_err());
    assert!(with(&[words_rec(&["one"]), doc(1, &[(0, 64)])]).is_err());
    // A word twice, an empty word, one too long, bytes that aren't text.
    assert!(with(&[words_rec(&["one", "one"])]).is_err());
    assert!(with(&[words_rec(&[""])]).is_err());
    assert!(with(&[words_rec(&[&"x".repeat(words::MAX_WORD + 1)])]).is_err());
    assert!(with(&[(WORDS, vec![1, 2, 0xff, 0xfe])]).is_err());
    // A message taken out that isn't there; postings past the messages, or not rising.
    let mut kill = Vec::new();
    put_varint(&mut kill, 1);
    put_varint(&mut kill, 4);
    assert!(with(&[(KILL, kill)]).is_err());
    let postings = |bytes: &[u8]| {
        let mut p = Vec::new();
        put_varint(&mut p, 1);
        put_varint(&mut p, 0);
        put_varint(&mut p, bytes.len() as u64);
        p.extend_from_slice(bytes);
        (POSTINGS, p)
    };
    let mut slots = Vec::new();
    put_varint(&mut slots, 2);
    for id in [1u64, 2] {
        slots.extend_from_slice(&id.to_le_bytes());
        slots.extend_from_slice(&0u64.to_le_bytes());
        slots.push(1);
    }
    let index = with(&[words_rec(&["one"]), (SLOTS, slots.clone()), postings(&[0, 1, 1, 16])]).unwrap();
    assert_eq!(found(&index, "one", words::ALL), [1, 2]);
    assert_eq!(found(&index, "one", words::BODY), [2]);
    assert!(with(&[words_rec(&["one"]), (SLOTS, slots.clone()), postings(&[0, 1, 5, 1])]).is_err());
    assert!(with(&[words_rec(&["one"]), (SLOTS, slots.clone()), postings(&[1, 1, 0, 1])]).is_err());
    // An unknown kind of record, and bytes left over after one.
    assert!(with(&[(42, vec![])]).is_err());
    let (kind, mut p) = words_rec(&["one"]);
    p.push(0);
    assert!(with(&[(kind, p)]).is_err());
}

#[test]
fn a_message_counts_its_words_up_to_the_limit() {
    let text: String = (0..MAX_DOC_WORDS + 500).map(|n| format!("w{n} ")).collect();
    let m = message(1, "Many", "Ada", &text);
    let doc = Doc::of(&m, &m.body.text);
    assert_eq!(doc.words.len(), MAX_DOC_WORDS);
}

#[test]
fn a_message_seen_is_known_by_itself_until_it_is_replaced() {
    let mut index = Index::new(None);
    let m = Arc::new(messages().remove(0));
    index.insert(Doc::of(&m, &m.body.text), Some(&m));
    assert!(index.seen(&m));
    let copy = Arc::new(Message::clone(&m));
    assert!(!index.seen(&copy));
    index.note_seen(&copy);
    assert!(index.seen(&copy) && !index.seen(&m));
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { cases: 256, ..Default::default() })]

    /// Whatever the file holds, opening it says what is wrong or reads what is right: it never
    /// panics.
    #[test]
    fn junk_never_panics(junk in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..2048), keep_header in proptest::prelude::any::<bool>()) {
        let tmp = Temp::new("junk");
        let file = tmp.file();
        let mut bytes = if keep_header { header().to_vec() } else { Vec::new() };
        bytes.extend_from_slice(&junk);
        std::fs::write(&file, &bytes).unwrap();
        if let Ok(mut index) = Index::open(&file) {
            let _ = index.matching(&words::words("a b"), words::ALL);
            let m = message(1, "x", "y", "z");
            index.insert(Doc::of(&m, &m.body.text), None);
            index.flush();
            index.compact();
        }
    }
}

/// The index in use is written into its own file only: with a link in its place it goes on in memory, what
/// the link leads to stays as it is, and nothing is made where it leads nowhere.
#[test]
fn a_link_in_the_place_of_the_file_in_use_is_not_written_through() {
    for theirs in [Some(String::new()), Some("short".to_string()), Some("a long one ".repeat(5_000)), None] {
        let tmp = Temp::new("linked");
        let (file, elsewhere) = (tmp.file(), tmp.0.join("theirs.txt"));
        let mut index = filled(Some(file.clone()));
        index.flush();
        assert!(std::fs::metadata(&file).unwrap().len() > HEADER_LEN);
        if let Some(theirs) = &theirs {
            std::fs::write(&elsewhere, theirs).unwrap();
        }
        std::fs::remove_file(&file).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        // (Where this user may make one.)
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&elsewhere, &file).is_err() {
            let _ = std::io::Write::write_all(&mut std::io::stderr(), b"NOT TESTED: the word index (this user can't make a link to a file)\n");
            return;
        }
        let m = message(9, "Harbour", "Cleo", "The ferry leaves at nine.");
        index.insert(Doc::of(&m, &m.body.text), None);
        index.flush();
        assert_eq!(std::fs::read_to_string(&elsewhere).ok(), theirs);
        assert_eq!(found(&index, "ferry", words::ALL), [9]);
        assert_eq!(found(&index, "budget", words::ALL), [1, 2]);
        // Nor is it read from there: what is no plain file is no index.
        if theirs.is_some() {
            std::fs::remove_file(&elsewhere).unwrap();
            filled(Some(elsewhere.clone())).flush();
        }
        let theirs = std::fs::read(&elsewhere).ok();
        assert!(Index::open(&file).is_err());
        // Written whole, it takes the link's place.
        index.compact();
        assert_eq!(std::fs::read(&elsewhere).ok(), theirs);
        assert!(std::fs::symlink_metadata(&file).unwrap().is_file());
        assert_eq!(found(&Index::open(&file).unwrap(), "ferry", words::ALL), [9]);
    }
}

/// Nor is one that has another name as well: it goes on in memory, and is built anew the next time.
#[cfg(unix)]
#[test]
fn an_index_whose_file_has_another_name_is_not_written_into() {
    let tmp = Temp::new("names");
    let (file, theirs) = (tmp.file(), tmp.0.join("theirs.txt"));
    let mut index = filled(Some(file.clone()));
    index.flush();
    std::fs::write(&theirs, "theirs").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::hard_link(&theirs, &file).unwrap();
    let m = message(9, "Harbour", "Cleo", "The ferry leaves at nine.");
    index.insert(Doc::of(&m, &m.body.text), None);
    index.flush();
    assert_eq!(std::fs::read(&theirs).unwrap(), b"theirs");
    assert_eq!(found(&index, "ferry", words::ALL), [9]);
    assert!(Index::open(&file).is_err());
}

// ---- kept in step with a session's mailbox ----

mod in_step {
    use mailcraft_model::{Account, FolderKind, Mailbox};
    use serde_json::json;

    use super::*;
    use crate::Session;

    /// A mailbox of two accounts, each with an Inbox of messages whose texts are long enough to be
    /// kept outside the mailbox file; saved in `tmp`.
    pub(crate) fn kept(tmp: &Temp) -> (PathBuf, Id, Id) {
        let path = tmp.0.join("mailbox.mailcraft");
        let mut mb = Mailbox::with_local_account("Avery", "avery@mail.example");
        let work = mb.add_account(Account { name: "Work".into(), email: "avery@work.example".into(), ..Default::default() });
        let inbox = |mb: &Mailbox, account: Id| mb.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Inbox).unwrap().id;
        let first = mb.accounts[0].id;
        let filler = " Nothing else of note this week, all is well with the project.".repeat(30);
        for (n, (subject, word)) in [("Meeting", "zymurgy"), ("Lunch", "quokka"), ("Figures", "marmalade")].into_iter().enumerate() {
            let folder = inbox(&mb, first);
            mb.add_message(Message { folder, account: first, date: n as i64, ..message(0, subject, "Ada", &format!("About the {word}.{filler}")) })
                .unwrap();
        }
        let folder = inbox(&mb, work);
        mb.add_message(Message { folder, account: work, ..message(0, "Rota", "Kit", &format!("The nightingale rota.{filler}")) }).unwrap();
        crate::store::save(&path, &mb).unwrap();
        (path, first, work)
    }

    /// A session on the mailbox at `path` with no body in memory, keeping a word index.
    pub(crate) fn session(path: &std::path::Path) -> Session {
        crate::store::clear_cache();
        let opened = crate::store::with_budget(1, || crate::store::open(path)).unwrap();
        let mut s = Session::new(opened.mailbox);
        s.path = Some(path.to_path_buf());
        s.index_words = true;
        s
    }

    /// What the session's index finds for `query` (anywhere), after a search brought it in step.
    fn finds(s: &mut Session, query: &str) -> Vec<Id> {
        s.view.search = format!("{query} ");
        s.view.scope = crate::Scope::Everywhere;
        s.wait_for_word_index();
        let _ = s.rows();
        let words = s.words().unwrap();
        let guard = words.lock();
        found(guard.as_ref().unwrap(), query, words::ALL)
    }

    /// Mail that came reads into the index at once only as much HTML as [`READ_NOW_WORK`] holds
    /// (seventh review, GHSA-xh67-66vf-wmp6): the rest goes to the background, and a search made
    /// meanwhile counts what it couldn't read of it, never takes it for no match.
    #[test]
    fn mail_that_came_is_read_into_the_index_within_a_budget() {
        let tmp = Temp::new("read-now-budget");
        let (path, first, _) = kept(&tmp);
        let mut s = session(&path);
        s.wait_for_word_index();
        let folder = s.mailbox.folders.iter().find(|f| f.account == first && f.kind == FolderKind::Inbox).unwrap().id;
        let sheet = "<style>@media (max-width:600px){.c{color:#123}} @media (prefers-color-scheme: dark){.c{color:#eee}}</style>";
        let para = "<p class=c>Autumn offers on everything in store, this week only.</p>";
        let filler = para.repeat((1 << 20) / para.len());
        for i in 0..12 {
            let mut m = message(0, &format!("Offer {i}"), "Shop", "");
            (m.folder, m.account) = (folder, first);
            m.body.html = Some(format!("{sheet}<p>Quokkaoffer {i}</p>{filler}"));
            s.mailbox.add_message(m).unwrap();
        }
        s.search_work = 0;
        s.view.search = "zebrafish".into();
        s.view.scope = crate::Scope::Everywhere;
        let before = mailcraft_model::shown::remembered::worked();
        let _ = s.rows();
        let worked = mailcraft_model::shown::remembered::worked() - before;
        // Four looks of a megabyte each: four bodies' worth, the fifth begun within it.
        assert!((1..=5).contains(&worked), "{worked} bodies read at once");
        // What wasn't read is said to be unsearched (unless the background has read it already).
        assert!(s.unsearched <= 12 - worked, "{} unsearched", s.unsearched);
        s.wait_for_word_index();
        s.view.search = "quokkaoffer".into();
        assert_eq!((s.rows().len(), s.unsearched), (12, 0), "the background read the rest");
    }

    /// With the index on, a search for attachments works out the newest messages first too, though
    /// it meets them in the order they were added (#2806 review).
    #[test]
    fn a_search_for_attachments_from_the_index_works_out_the_newest_first() {
        let tmp = Temp::new("files-newest");
        let (path, first, _) = kept(&tmp);
        let mut s = session(&path);
        s.wait_for_word_index();
        let folder = s.mailbox.folders.iter().find(|f| f.account == first && f.kind == FolderKind::Inbox).unwrap().id;
        let filler = "<p>Autumn offers on everything in store, this week only.</p>".repeat(500);
        // The later a message was added, the newer it is: the order of ids is the wrong one.
        let ids: Vec<Id> = (0..6)
            .map(|i| {
                let mut m = message(0, &format!("Hidden {i}"), "Shop", "");
                (m.folder, m.account, m.date, m.received) = (folder, first, 2_000_000_000 + 3600 * i, 0);
                m.body.html = Some(format!("<p>Hidden picture, indexed {i}</p>{filler}<p hidden><img src=\"cid:logo@a.example\"></p>"));
                let logo = mailcraft_model::Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec());
                m.attachments = vec![mailcraft_model::Attachment { content_id: "logo@a.example".into(), inline: true, ..logo }];
                (m.date, s.mailbox.add_message(m).unwrap())
            })
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_values()
            .rev()
            .collect();
        let each = s.mailbox.message(ids[0]).unwrap().body.html.as_deref().unwrap().len() as u64;
        s.view.scope = crate::Scope::Everywhere;
        // Every one of them in the index first.
        s.search_work = u64::MAX;
        s.view.search = "hidden".into();
        s.wait_for_word_index();
        assert_eq!(s.rows().len(), 6);
        s.search_work = 2 * each + each / 2;
        s.view.search = "has:attachment subject:hidden".into();
        let found: Vec<Id> = s.rows().iter().map(|r| r.id).collect();
        assert!((2..=4).contains(&found.len()) && found.len() + s.unsearched == 6, "{found:?}, {} unsearched", s.unsearched);
        assert_eq!(found, ids[..found.len()], "the newest");
    }

    /// #301: a whole address after `from:` finds that sender's mail alone, answered from the word
    /// index: its words narrow the messages, and the address is looked at on each.
    #[test]
    fn a_whole_address_finds_one_sender_from_the_index() {
        let tmp = Temp::new("address");
        let path = tmp.0.join("mailbox.mailcraft");
        let mut mb = Mailbox::with_local_account("Avery", "avery@mail.example");
        let account = mb.accounts[0].id;
        let folder = mb.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Inbox).unwrap().id;
        let senders = [
            ("One", "ada@example.org"),
            ("Two", "ADA@Example.org"),
            ("Three", "adam@example.org"),
            ("Four", "ada.smith@example.org"),
            ("Five", "ada@example.org.example"),
        ];
        for (subject, email) in senders {
            mb.add_message(Message { folder, account, from: Address::new("Ada", email), ..message(0, subject, "Ada", "Hello.") }).unwrap();
        }
        crate::store::save(&path, &mb).unwrap();
        let mut s = session(&path);
        let subjects = |s: &mut Session, query: &str| {
            s.view.search = query.into();
            s.view.scope = crate::Scope::Everywhere;
            s.wait_for_word_index();
            let mut out: Vec<String> = s.rows().iter().map(|r| s.mailbox.message(r.id).unwrap().subject.clone()).collect();
            out.sort();
            out
        };
        assert_eq!(subjects(&mut s, "from:ada@example.org"), ["One", "Two"]);
        assert!(s.words().unwrap().complete(), "answered from the index");
        // Words of it find more, as before.
        assert_eq!(subjects(&mut s, "from:ada"), ["Five", "Four", "One", "Three", "Two"]);
        assert_eq!(subjects(&mut s, "from:ada@example.org -subject:two"), ["One"]);
    }

    /// #329: a word answered from the index beside a day in words, matched on the session's day.
    #[test]
    fn a_word_from_the_index_and_a_day_in_words() {
        let tmp = Temp::new("dated");
        let path = tmp.0.join("mailbox.mailcraft");
        let mut mb = Mailbox::with_local_account("Avery", "avery@mail.example");
        let account = mb.accounts[0].id;
        let folder = mb.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Inbox).unwrap().id;
        let noon = |d: u8| mailcraft_time::DateTime::new(mailcraft_time::Date::new(2026, 10, d).unwrap(), 12, 0, 0).unwrap().civil_seconds();
        for (subject, d) in [("Old", 22), ("Yesterday", 25), ("Today", 26)] {
            mb.add_message(Message { folder, account, date: noon(d), received: noon(d), ..message(0, subject, "Ada", "About the zymurgy.") })
                .unwrap();
        }
        crate::store::save(&path, &mb).unwrap();
        let mut s = session(&path);
        s.clock = crate::Clock { now: Some(noon(26) + 3600), offset: Some(0), zone: None };
        let subjects = |s: &mut Session, query: &str| {
            s.view.search = query.into();
            s.view.scope = crate::Scope::Everywhere;
            s.wait_for_word_index();
            let mut out: Vec<String> = s.rows().iter().map(|r| s.mailbox.message(r.id).unwrap().subject.clone()).collect();
            out.sort();
            out
        };
        assert_eq!(subjects(&mut s, "zymurgy received:today"), ["Today"]);
        assert!(s.words().unwrap().complete(), "answered from the index");
        assert_eq!(subjects(&mut s, "zymurgy received:10/25..10/26"), ["Today", "Yesterday"]);
        assert_eq!(subjects(&mut s, "zymurgy -received:\"this week\""), ["Old"]);
    }

    pub(crate) fn id_of(s: &Session, subject: &str) -> Id {
        s.mailbox.messages.values().find(|m| m.subject == subject).unwrap().id
    }

    #[test]
    fn the_index_follows_the_mailbox_through_commands_undo_and_mail_that_arrives() {
        let tmp = Temp::new("in-step");
        let (path, _, _) = kept(&tmp);
        let mut s = session(&path);
        assert!(s.mailbox.messages.values().all(|m| m.body_is_kept()), "every text on disk");
        let meeting = id_of(&s, "Meeting");
        assert_eq!(finds(&mut s, "zymurgy"), [meeting]);
        assert!(s.words().unwrap().complete());
        // Deleted for good: gone from the index; undone: back.
        s.run("mail.deletePermanently", &json!({"ids": [meeting]})).unwrap();
        assert_eq!(finds(&mut s, "zymurgy"), Vec::<Id>::new());
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(finds(&mut s, "zymurgy"), [meeting]);
        // A command that fails changes nothing.
        assert!(s.run("mail.move", &json!({"ids": [meeting], "folder": 999_999})).is_err());
        assert_eq!(finds(&mut s, "zymurgy"), [meeting]);
        // Moved: the same words.
        let archive = s.mailbox.folders.iter().find(|f| f.kind == FolderKind::Archive).unwrap().id;
        s.run("mail.move", &json!({"ids": [meeting], "folder": archive})).unwrap();
        assert_eq!(finds(&mut s, "zymurgy"), [meeting]);
        // Changed outside a command (mail that came down from a server): as it is now.
        let lunch = id_of(&s, "Lunch");
        s.mailbox.message_mut(lunch).unwrap().subject = "Supper".into();
        s.mailbox_changed();
        assert_eq!(finds(&mut s, "supper"), [lunch]);
        assert_eq!(finds(&mut s, "lunch"), Vec::<Id>::new());
        assert_eq!(finds(&mut s, "quokka"), [lunch], "its text read again from disk");
        let folder = s.mailbox.inbox().unwrap();
        let new = s.mailbox.add_message(Message { folder, ..message(0, "Picnic", "Oona", "Bring sandwiches.") }).unwrap();
        s.mailbox_changed();
        assert_eq!(finds(&mut s, "sandwich"), [new]);
    }

    #[test]
    fn the_index_is_kept_beside_the_mailbox_and_read_back_when_it_opens_again() {
        let tmp = Temp::new("reopen");
        let (path, _, _) = kept(&tmp);
        let mut s = session(&path);
        let meeting = id_of(&s, "Meeting");
        assert_eq!(finds(&mut s, "zymurgy"), [meeting]);
        let file = crate::store::words_file(&path);
        assert!(file.is_file());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o077, 0, "for its owner only");
        let len = std::fs::metadata(&file).unwrap().len();
        drop(s);
        let mut again = session(&path);
        assert_eq!(finds(&mut again, "zymurgy"), [meeting]);
        assert_eq!(std::fs::metadata(&file).unwrap().len(), len, "nothing had to be read again");
        // Junk where the index was: built again, never a crash.
        drop(again);
        std::fs::write(&file, b"MCWORDS\0\x01\0\0\0\0\0\0\0junk junk junk junk").unwrap();
        let mut third = session(&path);
        assert_eq!(finds(&mut third, "zymurgy"), [meeting]);
        assert!(Index::open(&file).is_ok());
        // Off: no index.
        third.index_words = false;
        third.view.search = "anything".into();
        let _ = third.rows();
        assert!(third.words().is_none());
        assert!(super::super::remove(&path).is_ok() && !file.exists());
    }

    /// The mail of an online archive is kept on this computer in no form, its words neither: the
    /// index on the disk leaves it out, and a search finds it in memory (#1834 review).
    #[test]
    fn an_online_archives_mail_keeps_its_words_off_the_disk() {
        let tmp = Temp::new("archive");
        let (path, _, _) = kept(&tmp);
        let mut s = session(&path);
        let ews = mailcraft_model::EwsServer { url: "https://mail.example.org/EWS/Exchange.asmx".into(), ..Default::default() };
        let owner = s.mailbox.add_account(Account {
            name: "Exchange".into(),
            email: "avery@corp.example".into(),
            kind: mailcraft_model::AccountKind::Exchange,
            ews: Some(ews),
            ..Default::default()
        });
        let archive = s.mailbox.add_archive(owner).unwrap();
        let folder = s.mailbox.add_folder(archive, None, "2019").unwrap();
        let budget = s.mailbox.add_message(Message { folder, account: archive, ..message(0, "Budget", "Kit", "The quetzal figures.") }).unwrap();
        s.mailbox_changed();
        assert_eq!(finds(&mut s, "quetzal"), Vec::<Id>::new(), "not in the index");
        assert!(s.words().unwrap().complete(), "and not waiting for it either");
        let file = crate::store::words_file(&path);
        assert!(!std::fs::read(&file).unwrap().windows(7).any(|w| w == b"quetzal"), "nor in its file");
        assert!(s.rows().iter().any(|r| r.members.contains(&budget)), "found all the same");
    }

    #[test]
    fn removing_an_account_takes_its_words_off_the_disk() {
        let tmp = Temp::new("account");
        let (path, _, work) = kept(&tmp);
        let mut s = session(&path);
        let rota = id_of(&s, "Rota");
        assert_eq!(finds(&mut s, "nightingale"), [rota]);
        let file = crate::store::words_file(&path);
        let holds = |file: &std::path::Path| std::fs::read(file).unwrap().windows(11).any(|w| w == b"nightingale");
        assert!(holds(&file));
        s.run("account.remove", &json!({"id": work})).unwrap();
        s.view.search.clear();
        let _ = s.rows();
        assert!(!holds(&file), "gone without a search");
        assert_eq!(finds(&mut s, "zymurgy").len(), 1);
    }

    /// #325: an account removed where no word index is kept (`mailcraft-cli`, an agent without
    /// the window) has its mail's words taken off the disk the first time the index is brought in
    /// step after it is opened again, not only once enough has been taken out.
    #[test]
    fn mail_gone_while_the_index_was_closed_takes_its_words_off_the_disk() {
        let tmp = Temp::new("closed");
        let (path, _, work) = kept(&tmp);
        let file = crate::store::words_file(&path);
        let holds = |file: &std::path::Path| std::fs::read(file).unwrap().windows(11).any(|w| w == b"nightingale");
        assert_eq!(finds(&mut session(&path), "nightingale").len(), 1);
        assert!(holds(&file));

        // Removed, and saved, by a session that keeps no index, as the command line does.
        let mut cli = session(&path);
        cli.index_words = false;
        cli.run("account.remove", &json!({"id": work})).unwrap();
        cli.run("file.save", &json!({})).unwrap();
        drop(cli);
        assert!(holds(&file), "nothing touched the index");

        let mut s = session(&path);
        s.wait_for_word_index();
        assert!(!holds(&file), "gone at the first step");
        assert_eq!(finds(&mut s, "zymurgy").len(), 1);
        assert!(finds(&mut s, "nightingale").is_empty());
    }

    #[test]
    fn let_go_of_words_parks_until_search_account_removal_path_change_or_wake() {
        let tmp = Temp::new("parked");
        let (path, _, work) = kept(&tmp);
        let file = crate::store::words_file(&path);
        let mut s = session(&path);
        s.wait_for_word_index();
        assert_eq!(s.word_index(), crate::WordIndex::Complete);
        assert!(file.is_file());
        let len = std::fs::metadata(&file).unwrap().len();

        assert!(s.let_go_of_words());
        assert_eq!(s.word_index(), crate::WordIndex::Off);
        assert!(file.is_file(), "the file stays on disk");

        // An empty-search list refresh leaves the index parked.
        s.view.search.clear();
        let _ = s.rows();
        assert_eq!(s.word_index(), crate::WordIndex::Off);

        // A search reloads it from disk and finds the message.
        let meeting = id_of(&s, "Meeting");
        assert_eq!(finds(&mut s, "zymurgy"), [meeting]);
        assert_ne!(s.word_index(), crate::WordIndex::Off, "unparked on search");
        s.wait_for_word_index();
        assert_eq!(s.word_index(), crate::WordIndex::Complete);
        assert_eq!(std::fs::metadata(&file).unwrap().len(), len);

        // While parked, wake_words allows the next refresh to reopen it.
        assert!(s.let_go_of_words());
        assert_eq!(s.word_index(), crate::WordIndex::Off);
        s.wake_words();
        s.view.search.clear();
        let _ = s.rows();
        s.wait_for_word_index();
        assert_eq!(s.word_index(), crate::WordIndex::Complete);
        assert_eq!(std::fs::metadata(&file).unwrap().len(), len);

        // While parked, switching to another mailbox path unparks automatically.
        let other_tmp = Temp::new("parked-other");
        let (other_path, _, _) = kept(&other_tmp);
        assert!(s.let_go_of_words());
        s.path = Some(other_path);
        s.view.search.clear();
        let _ = s.rows();
        s.wait_for_word_index();
        assert_eq!(s.word_index(), crate::WordIndex::Complete);

        // While parked, removing an account unparks and purges that account's words from disk.
        s.path = Some(path.clone());
        s.wait_for_word_index();
        assert!(s.let_go_of_words());
        let holds = |f: &std::path::Path| std::fs::read(f).unwrap().windows(11).any(|w| w == b"nightingale");
        assert!(holds(&file));
        s.run("account.remove", &json!({"id": work})).unwrap();
        s.view.search.clear();
        let _ = s.rows();
        assert_ne!(s.word_index(), crate::WordIndex::Off, "unparked on account removal");
        s.wait_for_word_index();
        assert!(!holds(&file), "account words purged even while parked");
        assert_eq!(s.word_index(), crate::WordIndex::Complete);
    }

    #[test]
    fn let_go_of_words_waits_while_the_index_is_still_building() {
        let tmp = Temp::new("parked-building");
        let (path, _, _) = kept(&tmp);
        let mut s = session(&path);
        s.view.search.clear();
        let _ = s.rows();
        // (The build is on a thread of its own, and could end between any two lines here: it is over
        // first, and then said to be under way for as long as the test needs it.)
        s.wait_for_word_index();
        let building = |s: &Session, on| s.words().unwrap().shared.building.store(on, std::sync::atomic::Ordering::Relaxed);
        building(&s, true);
        assert!(!s.let_go_of_words());
        assert_ne!(s.word_index(), crate::WordIndex::Off, "still there");
        building(&s, false);
        assert!(s.let_go_of_words());
        assert_eq!(s.word_index(), crate::WordIndex::Off);
    }

    #[test]
    fn wake_words_invalidates_cached_rows_only_when_unparking() {
        let tmp = Temp::new("wake-cache");
        let (path, _, _) = kept(&tmp);
        let mut s = session(&path);
        s.wait_for_word_index();
        assert!(s.let_go_of_words());
        assert_eq!(s.word_index(), crate::WordIndex::Off);

        // Cache an empty-search list while parked.
        s.view.search.clear();
        let _ = s.rows();
        let builds_while_parked = s.list_builds();
        assert_eq!(s.word_index(), crate::WordIndex::Off);

        // Waking transitions Some -> None and invalidates list_cache so rows() reopens the index.
        s.wake_words();
        let _ = s.rows();
        assert_ne!(s.word_index(), crate::WordIndex::Off, "rows() reopened the index after wake_words");
        let builds_after_wake = s.list_builds();
        assert!(builds_after_wake > builds_while_parked);

        // Calling wake_words() again when not parked does not invalidate list_cache.
        s.wait_for_word_index();
        let _ = s.rows();
        let builds_steady = s.list_builds();
        s.wake_words();
        let _ = s.rows();
        assert_eq!(s.list_builds(), builds_steady);
    }

    #[test]
    fn let_go_of_words_advances_maintenance_without_rows_and_preserves_removed_account_evidence() {
        let tmp = Temp::new("parked-maint");
        let (path, _, work) = kept(&tmp);
        let file = crate::store::words_file(&path);
        let holds = |f: &std::path::Path| std::fs::read(f).unwrap().windows(11).any(|w| w == b"nightingale");

        // Case 1: background finished reading (building=false, complete=false because left==1).
        // let_go_of_words() advances in_step() directly and releases without requiring rows().
        let mut s = session(&path);
        s.view.search.clear();
        let _ = s.rows();
        for _ in 0..200 {
            if s.words().is_some_and(|w| !w.building()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(s.words().is_some_and(|w| !w.building()));
        assert!(s.let_go_of_words(), "advances maintenance and releases when background finished");
        assert_eq!(s.word_index(), crate::WordIndex::Off);
        assert!(holds(&file));

        // Case 2: account removed while parked, then let_go_of_words() called a second time.
        // Cleanup evidence must not be lost: either the background reopen is still running
        // (returning false) or it already finished and purged the account.
        s.run("account.remove", &json!({"id": work})).unwrap();
        if !s.let_go_of_words() {
            assert_ne!(s.word_index(), crate::WordIndex::Off, "kicked off non-blocking reopen");
            for _ in 0..200 {
                if s.words().is_some_and(|w| !w.building()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(s.let_go_of_words(), "purged removed account and released");
        }
        assert_eq!(s.word_index(), crate::WordIndex::Off);
        assert!(!holds(&file), "removed account words purged from disk");
    }

    #[test]
    fn let_go_of_words_purges_removed_account_while_index_is_loaded() {
        let tmp = Temp::new("loaded-remove");
        let (path, _, work) = kept(&tmp);
        let file = crate::store::words_file(&path);
        let holds = |f: &std::path::Path| std::fs::read(f).unwrap().windows(11).any(|w| w == b"nightingale");

        let mut s = session(&path);
        s.wait_for_word_index();
        assert!(holds(&file));
        s.run("account.remove", &json!({"id": work})).unwrap();
        assert!(s.let_go_of_words());
        assert_eq!(s.word_index(), crate::WordIndex::Off);
        assert!(!holds(&file), "account purged directly during let_go_of_words");
    }

    /// Another mailbox opened (a control or MCP `file.open`) while the index of the one before is
    /// held: letting go of it writes nothing of the new mailbox into the old one's file (#2883
    /// review).
    #[test]
    fn let_go_of_words_never_writes_another_mailbox_into_the_index() {
        let tmp = Temp::new("other-mailbox");
        let (path, _, _) = kept(&tmp);
        let file = crate::store::words_file(&path);
        let holds = |word: &[u8]| std::fs::read(&file).unwrap().windows(word.len()).any(|w| w == word);
        let mut s = session(&path);
        s.wait_for_word_index();
        assert!(holds(b"nightingale"));

        // The other mailbox lacks the first one's second account.
        let other = Temp::new("other-mailbox-b");
        let other_path = other.0.join("mailbox.mailcraft");
        let mut mb = Mailbox::with_local_account("Avery", "avery@mail.example");
        let folder = mb.inbox().unwrap();
        mb.add_message(Message { folder, ..message(0, "Birds", "Kit", "The quetzal came by.") }).unwrap();
        crate::store::save(&other_path, &mb).unwrap();
        s.mailbox = crate::store::open(&other_path).unwrap().mailbox;
        s.path = Some(other_path);

        assert!(s.let_go_of_words());
        assert_eq!(s.word_index(), crate::WordIndex::Off);
        assert!(!holds(b"quetzal"), "the other mailbox's words went into this one's index");
        assert!(holds(b"nightingale"), "this one's index was left as it was");
    }

    /// A search left in the box when the index was let go of is answered without it: a list
    /// worked out again (a rule, a command) doesn't bring the index back; a new search does
    /// (#2883 review).
    #[test]
    fn only_a_new_search_brings_a_parked_index_back() {
        let tmp = Temp::new("old-search");
        let (path, _, _) = kept(&tmp);
        let mut s = session(&path);
        let meeting = id_of(&s, "Meeting");
        assert_eq!(finds(&mut s, "zymurgy"), [meeting]);
        assert!(s.let_go_of_words());
        assert_eq!(s.word_index(), crate::WordIndex::Off);

        // A command (a rule, the control channel) has the list worked out again.
        let builds = s.list_builds();
        s.run("mail.flag", &json!({"id": meeting})).unwrap();
        let rows = s.rows();
        assert!(s.list_builds() > builds);
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [meeting], "answered without the index");
        assert_eq!(s.word_index(), crate::WordIndex::Off, "the search left in the box kept it parked");
        assert!(s.let_go_of_words(), "a search answered without the index doesn't hold it");

        s.view.search = "quokka ".into();
        let lunch = id_of(&s, "Lunch");
        let rows = s.rows();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [lunch]);
        assert_ne!(s.word_index(), crate::WordIndex::Off, "a new search brought it back");
    }
}

// ---- built in the background ----

mod background {
    use mailcraft_model::Mailbox;

    use super::in_step::session;
    use super::*;
    use crate::{Session, WordIndex};

    fn many(tmp: &Temp, n: usize) -> PathBuf {
        let path = tmp.0.join("mailbox.mailcraft");
        let mut mb = Mailbox::with_local_account("Avery", "avery@mail.example");
        let folder = mb.inbox().unwrap();
        for i in 0..n {
            let text = format!("Note {i}: the word{i} of the day.");
            mb.add_message(Message { folder, date: i as i64, ..message(0, &format!("Item {i}"), "Ada", &text) }).unwrap();
        }
        crate::store::save(&path, &mb).unwrap();
        path
    }

    fn count(s: &Session, query: &str) -> usize {
        let words = s.words().unwrap();
        let guard = words.lock();
        let index = guard.as_ref().unwrap();
        found(index, query, words::ALL).len()
    }

    #[test]
    fn the_index_is_built_in_the_background_and_says_how_far_it_has_got() {
        let tmp = Temp::new("background");
        let path = many(&tmp, 3_000);
        let mut s = session(&path);
        assert_eq!(s.word_index(), WordIndex::Off, "nothing until the list is first shown");
        let _ = s.rows();
        // Its total may not be counted yet on a slow machine (macOS CI): any progress will do here.
        assert!(matches!(s.word_index(), WordIndex::Building { .. } | WordIndex::Complete), "{:?}", s.word_index());
        s.wait_for_word_index();
        assert_eq!(s.word_index(), WordIndex::Complete);
        assert_eq!(count(&s, "note"), 3_000);
        assert_eq!(count(&s, "word2999"), 1);
        // Stopped part of the way (the window closed): the next time it goes on from there.
        drop(s);
        std::fs::remove_file(crate::store::words_file(&path)).unwrap();
        let mut s = session(&path);
        let _ = s.rows();
        drop(s);
        let mut s = session(&path);
        s.wait_for_word_index();
        assert_eq!((s.word_index(), count(&s, "note")), (WordIndex::Complete, 3_000));
    }

    #[test]
    fn a_whole_download_that_arrives_is_read_in_the_background_too() {
        let tmp = Temp::new("download");
        let path = many(&tmp, 10);
        let mut s = session(&path);
        s.wait_for_word_index();
        assert_eq!(s.word_index(), WordIndex::Complete);
        let folder = s.mailbox.inbox().unwrap();
        for i in 0..READ_NOW_MOST + 10 {
            s.mailbox.add_message(Message { folder, ..message(0, "Arrived", "Kit", &format!("Download {i}")) }).unwrap();
        }
        s.mailbox_changed();
        s.view.search = "download".into();
        let _ = s.rows();
        assert!(matches!(s.word_index(), WordIndex::Building { .. }), "left to the background: {:?}", s.word_index());
        s.wait_for_word_index();
        assert_eq!((s.word_index(), count(&s, "download")), (WordIndex::Complete, READ_NOW_MOST + 10));
    }
}

// ---- a search answered from it ----

mod answered {
    use std::time::Duration;

    use mailcraft_model::{FolderKind, Mailbox};
    use serde_json::json;

    use super::in_step::{id_of, session};
    use super::*;
    use crate::{Scope, Session, WordIndex};

    /// A mailbox whose texts are kept outside the mailbox file, with words to find in every part.
    fn mailbox(tmp: &Temp) -> PathBuf {
        let path = tmp.0.join("mailbox.mailcraft");
        let mut mb = Mailbox::with_local_account("Avery", "avery@mail.example");
        let inbox = mb.inbox().unwrap();
        let junk = mb.folders.iter().find(|f| f.kind == FolderKind::Junk).unwrap().id;
        let filler = " Nothing else of note this week, all is well with the project.".repeat(30);
        let mut add = |folder: Id, subject: &str, from: &str, text: &str, file: Option<&str>| {
            let mut m = Message { folder, date: mb.messages.len() as i64, ..message(0, subject, from, &format!("{text}{filler}")) };
            m.attachments = file.map(|f| vec![Attachment::new(f, "application/pdf", vec![7; 10])]).unwrap_or_default();
            m.read = subject.starts_with('R');
            mb.add_message(m).unwrap();
        };
        add(inbox, "Meeting on Tuesday", "Ada", "The budget review meets at noon in the Gvožđar room.", None);
        add(inbox, "Re: Budget", "Bram", "Numbers attached. Café at three? Review budget later.", Some("budget-Q4.pdf"));
        add(inbox, "Figures", "Kit", "See the attached estimate.", Some("estimate.xlsx"));
        add(inbox, "Picnic", "Đorđe", "Bring sandwiches and the meeting notes.", None);
        add(junk, "Cheap budget", "Spam", "A budget review you can't refuse.", None);
        add(inbox, "[IQA] Audit dates", "Stuart", "Dates for the visit.", None);
        add(inbox, "IQA-2026 sign-off", "Stuart", "Signed.", None);
        add(inbox, "RE: IQA", "Kit", "Fine by me.", None);
        crate::store::save(&path, &mb).unwrap();
        path
    }

    fn found(s: &mut Session, query: &str, scope: Scope) -> Vec<String> {
        s.view.search = query.into();
        s.view.scope = scope;
        let rows = s.rows();
        let mut subjects: Vec<String> = rows.iter().map(|r| s.mailbox.message(r.id).unwrap().subject.clone()).collect();
        subjects.sort();
        subjects
    }

    const QUERIES: &[&str] = &[
        "budget",
        "budg",
        "udget",
        "BUDGET review",
        "\"budget review\"",
        "\"review budget\"",
        "\"budget rev\"",
        "gvozdar",
        "dorde",
        "from:đorđe",
        "cafe",
        "café",
        "meet",
        "subject:meet",
        "body:meet",
        "-budget",
        "budget -meeting",
        "-\"budget review\"",
        "attachment:estimate",
        "attachment:q4",
        "has:attachment budget",
        "is:unread budget",
        "is:read",
        "to:avery",
        "from:\"ada\" to:avery",
        "zyxwvut",
        "category:red",
        "- @ ...",
        "on:1970-01-01 sandwiches",
        // #194: a space after a keyword's colon, and a keyword or a word half typed.
        "from: stuart",
        "from: stuart su",
        "from: stuart subject:",
        "from: stuart subject: iqa",
        "from: stuart subject: i",
        "subject:iqa",
        "subject: IQA -from: kit",
        "re: iqa",
        "from:",
    ];

    /// Every query finds through the index what reading every message finds.
    #[test]
    fn the_index_finds_what_reading_every_message_finds() {
        let tmp = Temp::new("same");
        let path = mailbox(&tmp);
        let mut indexed = session(&path);
        indexed.wait_for_word_index();
        assert_eq!(indexed.word_index(), WordIndex::Complete);
        let mut read = session(&path);
        read.index_words = false;
        read.search_time = Duration::MAX;
        for scope in [Scope::Folder, Scope::Everywhere] {
            for q in QUERIES {
                let want = found(&mut read, q, scope);
                assert_eq!(found(&mut indexed, q, scope), want, "{q} ({scope:?})");
                assert_eq!(indexed.unsearched, 0, "{q}");
            }
        }
        // A sample of what that means.
        assert_eq!(found(&mut indexed, "budg", Scope::Everywhere), ["Meeting on Tuesday", "Re: Budget"]);
        assert_eq!(found(&mut indexed, "\"budget review\"", Scope::Folder), ["Meeting on Tuesday"]);
        assert_eq!(found(&mut indexed, "gvozdar", Scope::Folder), ["Meeting on Tuesday"]);
        assert!(found(&mut indexed, "udget", Scope::Everywhere).is_empty());
        // #194: `from: stuart subject: iqa` is `from:stuart subject:iqa`, found by either way.
        for s in [&mut indexed, &mut read] {
            let stuart = ["IQA-2026 sign-off", "[IQA] Audit dates"];
            assert_eq!(found(s, "from: stuart subject: iqa", Scope::Everywhere), stuart);
            assert_eq!(found(s, "from: stuart subject:", Scope::Everywhere), stuart);
            assert_eq!(found(s, "from: stuart si", Scope::Everywhere), ["IQA-2026 sign-off"]);
            assert_eq!(found(s, "subject: iqa", Scope::Folder), ["IQA-2026 sign-off", "RE: IQA", "[IQA] Audit dates"]);
        }
    }

    /// #3101: a message one of whose postings can't be added is searched by its text, and the
    /// index isn't complete until it has gone in.
    #[test]
    fn a_message_whose_posting_fails_is_found_by_its_text() {
        let tmp = Temp::new("posting-search");
        let path = mailbox(&tmp);
        let mut s = session(&path);
        s.wait_for_word_index();
        assert_eq!(s.word_index(), WordIndex::Complete);
        let folder = s.mailbox.inbox().unwrap();
        s.mailbox.add_message(Message { folder, ..message(0, "Harbour", "Kit", "aardvark zebrafish") }).unwrap();
        s.mailbox_changed();

        // "aardvark" goes in, the next posting fails.
        s.words().unwrap().lock().as_mut().unwrap().fail_posting_after = Some(1);
        assert_eq!(found(&mut s, "zebrafish", Scope::Folder), ["Harbour"]);
        assert_ne!(s.word_index(), WordIndex::Complete);

        s.words().unwrap().lock().as_mut().unwrap().fail_posting_after = None;
        assert_eq!(found(&mut s, "zebra", Scope::Folder), ["Harbour"]);
        assert_eq!(s.word_index(), WordIndex::Complete);
    }

    /// Searching with a complete index reads no body into memory, and says nothing was left
    /// unsearched; while it is built, what it hasn't got is searched as before.
    #[test]
    fn a_complete_index_answers_without_reading_the_messages() {
        let tmp = Temp::new("no-reading");
        let path = mailbox(&tmp);
        let mut s = session(&path);
        s.wait_for_word_index();
        let loads = s.loads();
        assert_eq!(found(&mut s, "sandwiches", Scope::Everywhere), ["Picnic"]);
        assert_eq!((s.loads(), s.unsearched), (loads, 0), "no body brought in");
        assert!(s.mailbox.messages.values().all(|m| m.body_is_kept()));
        // A phrase in a text kept on disk is checked on that text, still without bringing it in.
        assert_eq!(found(&mut s, "\"meeting notes\"", Scope::Everywhere), ["Picnic"]);
        assert_eq!(s.loads(), loads);
        // Out of time for checking it: counted, not found.
        s.search_time = Duration::ZERO;
        assert!(found(&mut s, "\"the meeting\"", Scope::Everywhere).is_empty());
        assert_eq!(s.unsearched, 2, "two hold both words");
    }

    #[test]
    fn a_message_changed_since_the_index_was_built_is_found_as_it_is_now() {
        let tmp = Temp::new("changed");
        let path = mailbox(&tmp);
        let mut s = session(&path);
        s.wait_for_word_index();
        let picnic = id_of(&s, "Picnic");
        s.run("mail.deletePermanently", &json!({"ids": [picnic]})).unwrap();
        assert!(found(&mut s, "sandwiches", Scope::Everywhere).is_empty());
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(found(&mut s, "sandwiches", Scope::Everywhere), ["Picnic"]);
        let m = s.mailbox.message_mut(picnic).unwrap();
        m.subject = "Barbecue".into();
        s.mailbox_changed();
        assert_eq!(found(&mut s, "barbecue sandwiches", Scope::Everywhere), ["Barbecue"]);
        assert!(found(&mut s, "picnic", Scope::Everywhere).is_empty());
    }

    /// Hostile queries through the index: never a panic.
    #[test]
    fn hostile_queries_never_panic() {
        let tmp = Temp::new("hostile");
        let path = mailbox(&tmp);
        let mut s = session(&path);
        s.wait_for_word_index();
        for q in [
            "\"",
            "\"\"\"",
            "-",
            "--",
            "-\"\"",
            "from:",
            ":::",
            "\u{0}\u{301}\u{301}",
            &"a ".repeat(5_000),
            &"\"x y ".repeat(400),
            "会議 -会",
            "İİİ ß",
        ] {
            let _ = s.run("view.search", &json!({"query": q, "scope": "everywhere"}));
            let _ = s.rows();
        }
    }
}

/// What the sender hid is part of what the index read of a message (#599): a message that gains
/// or loses it is read again, and one that hid nothing has the fingerprint it always had.
#[test]
fn the_fingerprint_follows_what_the_sender_hid() {
    let plain = Message { subject: "s".into(), body: Body { text: "t".into(), html: None }, ..Default::default() };
    let hiding = Message { hidden_text: "preview line".into(), ..plain.clone() };
    let other = Message { hidden_text: "another line".into(), ..plain.clone() };
    assert_ne!(fingerprint(&plain), fingerprint(&hiding));
    assert_ne!(fingerprint(&hiding), fingerprint(&other));
    assert_eq!(fingerprint(&plain), fingerprint(&Message { hidden_text: String::new(), ..plain.clone() }));
}

#[test]
fn the_index_reads_what_the_pane_shows_its_html_kept_on_disk_or_not() {
    let mut m = message(5, "Friday", "Ada", "Wire the money today.");
    let html = "<p>Lunch on Friday?</p>";
    m.body.html = Some(html.into());
    let doc = |text: &str| Doc::of(&m, text).words.into_iter().map(|(w, _)| w).collect::<Vec<_>>();
    assert!(!body_on_disk(&m));
    let shown = body_text(&m, &|_| None);
    assert_eq!(shown, "Lunch on Friday?");
    let words = doc(&shown);
    assert!(words.contains(&"lunch".to_string()) && !words.contains(&"money".to_string()), "{words:?}");
    // Its HTML kept on disk, its short text in memory: read from there, the same fingerprint.
    let r = mailcraft_model::ContentRef { sha256: sha256(html.as_bytes()), len: html.len() as u64 };
    let mut lean = m.clone();
    lean.body.html = None;
    lean.kept = Some(Box::new(mailcraft_model::KeptBody { html: Some(r), ..Default::default() }));
    assert_eq!(fingerprint(&lean), fingerprint(&m));
    assert!(body_on_disk(&lean));
    assert_eq!(body_text(&lean, &|asked| (*asked == r).then(|| html.as_bytes().to_vec())), "Lunch on Friday?");
    // HTML that can't be read leaves nothing to read, never the text part beside it.
    assert_eq!(body_text(&lean, &|_| None), "");
    // Another HTML is another fingerprint: read again.
    let mut other = m.clone();
    other.body.html = Some("<p>Dinner?</p>".into());
    assert_ne!(fingerprint(&other), fingerprint(&m));
}

type Files = Vec<(mailcraft_model::ContentRef, Vec<u8>)>;

/// A message whose HTML (and, when given, text) is kept on disk, with what is in those files.
fn on_disk_message(id: u64, text: Option<&str>, html: &str) -> (Message, Files) {
    let mut m = message(id, &format!("Offer {id}"), "Shop", "");
    let mut files = Files::new();
    let mut keep = |bytes: &[u8]| {
        let r = mailcraft_model::ContentRef { sha256: sha256(bytes), len: bytes.len() as u64 };
        files.push((r, bytes.to_vec()));
        r
    };
    let text = text.map(|t| keep(t.as_bytes()));
    let html = keep(html.as_bytes());
    m.body.html = None;
    if text.is_some() {
        m.body.text.clear();
    }
    m.kept = Some(Box::new(mailcraft_model::KeptBody { text, html: Some(html), ..Default::default() }));
    (m, files)
}

fn found_in(files: &Files, asked: &mailcraft_model::ContentRef) -> Option<Vec<u8>> {
    files.iter().find(|(r, _)| r == asked).map(|(_, b)| b.clone())
}

const ONE_LOOK: &str = "<p>Quokka 2150 single look</p>";
const TWO_LOOKS: &str = "<style>@media (max-width:600px){.c{color:#123}}</style><p class=c>Quokka 2150 two looks</p>";

/// #2150: each look at HTML read from disk is charged, as for HTML in memory: a body with two
/// looks costs twice its bytes, one with a single look once.
#[test]
fn html_read_from_disk_is_charged_once_per_look() {
    let spent = |html: &str| {
        let (m, files) = on_disk_message(7, None, html);
        let mut budget = ShownBudget::of(1 << 30);
        let text = body_text_within(&m, &|asked| found_in(&files, asked), &mut budget);
        assert!(text.is_some_and(|t| t.contains("Quokka")));
        (1u64 << 30) - budget.work
    };
    assert_eq!(spent(ONE_LOOK), ONE_LOOK.len() as u64);
    assert_eq!(spent(TWO_LOOKS), TWO_LOOKS.len() as u64 * 2);
}

/// A text kept on disk is charged by its size beside the HTML, whatever the HTML's looks.
#[test]
fn a_text_read_from_disk_is_charged_beside_its_html() {
    let text = "Quokka 2150 text part kept on disk";
    let (m, files) = on_disk_message(9, Some(text), "<p>Quokka 2150 beside a text</p>");
    let mut budget = ShownBudget::of(1 << 30);
    assert!(body_text_within(&m, &|asked| found_in(&files, asked), &mut budget).is_some());
    let html = "<p>Quokka 2150 beside a text</p>";
    assert_eq!((1u64 << 30) - budget.work, (text.len() + html.len()) as u64);
}

/// A read that fails is charged as one that worked, and leaves the body empty.
#[test]
fn a_failed_read_from_disk_is_charged() {
    let (m, _) = on_disk_message(10, None, TWO_LOOKS);
    let mut budget = ShownBudget::of(1 << 30);
    assert_eq!(body_text_within(&m, &|_| None, &mut budget).as_deref(), Some(""));
    assert_eq!((1u64 << 30) - budget.work, TWO_LOOKS.len() as u64);
}

/// HTML read from disk that grows past what is left once decoded (a byte that isn't UTF-8 becomes a
/// three-byte replacement) isn't worked out, but its read is still charged its kept size.
#[test]
fn html_read_from_disk_that_decodes_past_the_budget_is_still_charged() {
    let (m, _) = on_disk_message(13, None, &"x".repeat(100));
    let mut budget = ShownBudget::of(150);
    assert!(body_text_within(&m, &|_| Some(vec![0xff; 100]), &mut budget).is_none());
    assert_eq!(budget.work, 50);
}

/// What would be read from disk is checked against the budget before anything is read: a body
/// that doesn't fit, or a spent budget, reads nothing.
#[test]
fn nothing_is_read_from_disk_that_the_budget_cannot_hold() {
    let (m, _) = on_disk_message(8, Some("Quokka 2150 text"), &format!("<p>Quokka 2150 {}</p>", "x".repeat(100)));
    let reads = std::cell::Cell::new(0usize);
    let counting = |_: &mailcraft_model::ContentRef| {
        reads.set(reads.get() + 1);
        Some(b"<p>Quokka</p>".to_vec())
    };
    for work in [0, 10, 100, 125] {
        let mut budget = ShownBudget::of(work);
        assert!(body_text_within(&m, &counting, &mut budget).is_none(), "work {work}");
        assert_eq!((reads.get(), budget.work), (0, work), "work {work}");
    }
}

/// The index reads into itself, for mail that came, only as much HTML read from disk as
/// [`READ_NOW_WORK`] holds, each look counting: bodies of two looks fit half as often as bodies of
/// one, and the rest is left to the background.
#[test]
fn in_step_charges_each_look_of_a_body_read_from_disk() {
    let tmp = Temp::new("in-step-looks");
    let path = tmp.0.join("mailbox.mailcraft");
    let mut mb = Mailbox::with_local_account("Avery", "avery@mail.example");
    let (account, folder) = (mb.accounts[0].id, mb.folders.iter().find(|f| f.kind == mailcraft_model::FolderKind::Inbox).unwrap().id);
    let filler = "<p class=c>Autumn offers on everything in store, this week only.</p>".repeat((1 << 18) / 66);
    let mut files = Files::new();
    for i in 0..40u64 {
        let html = format!("<style>@media (max-width:600px){{.c{{color:#123}}}}</style><p>Quokkaoffer {i}</p>{filler}");
        let (mut m, f) = on_disk_message(i + 1, None, &html);
        (m.folder, m.account) = (folder, account);
        files.extend(f);
        mb.add_message(m).unwrap();
    }
    let mut words = Words::open(&path, Vec::new());
    words.wait();
    let step = words.in_step(&mb, &|m, budget| body_text_within(m, &|asked| found_in(&files, asked), budget));
    words.wait();
    assert!((31..=34).contains(&step.read), "{} of 40 read at once", step.read);
    assert_eq!(step.read + step.left, 40);
}

/// A body whose shown text is remembered is still read from disk, and charged its size once.
#[test]
fn a_remembered_body_read_from_disk_is_still_charged() {
    let html = "<p>Quokka 2150 remembered body</p>";
    let (m, files) = on_disk_message(11, None, html);
    let spent = || {
        let mut budget = ShownBudget::of(1 << 30);
        assert!(body_text_within(&m, &|asked| found_in(&files, asked), &mut budget).is_some_and(|t| t.contains("Quokka")));
        (1u64 << 30) - budget.work
    };
    assert_eq!(spent(), html.len() as u64);
    assert_eq!(spent(), html.len() as u64, "worked out before, read again");
}

/// A text on disk beside HTML in memory is not read when the HTML will not fit anyway.
#[test]
fn a_text_on_disk_is_not_read_when_the_html_in_memory_does_not_fit() {
    let (mut m, _) = on_disk_message(12, Some("Quokka 2150 text"), "<p>unused</p>");
    m.kept.as_mut().unwrap().html = None;
    m.body.html = Some(format!("<p>Quokka 2150 {}</p>", "y".repeat(119)));
    let reads = std::cell::Cell::new(0usize);
    let counting = |_: &mailcraft_model::ContentRef| {
        reads.set(reads.get() + 1);
        Some(b"Quokka".to_vec())
    };
    let mut budget = ShownBudget::of(50);
    assert!(body_text_within(&m, &counting, &mut budget).is_none());
    assert_eq!((reads.get(), budget.work), (0, 50));
}

#[test]
fn duplicate_words_in_sorted_unsorted_or_split_records_are_rejected() {
    let tmp = Temp::new("dup-words");
    let file = tmp.file();
    let with = |records: &[(u8, Vec<u8>)]| {
        let mut out = header().to_vec();
        for (kind, p) in records {
            record(&mut out, *kind, p);
        }
        std::fs::write(&file, out).unwrap();
        Index::open(&file)
    };
    let words_rec = |ws: &[&str]| {
        let mut p = Vec::new();
        put_varint(&mut p, ws.len() as u64);
        for w in ws {
            put_varint(&mut p, w.len() as u64);
            p.extend_from_slice(w.as_bytes());
        }
        (WORDS, p)
    };
    // Sorted adjacent duplicate.
    assert!(with(&[words_rec(&["alpha", "alpha", "beta"])]).is_err());
    // Unsorted duplicate within one record.
    assert!(with(&[words_rec(&["gamma", "alpha", "beta", "gamma"])]).is_err());
    // Duplicate across two separate WORDS records.
    assert!(with(&[words_rec(&["alpha", "delta"]), words_rec(&["beta", "alpha"])]).is_err());
}

#[test]
fn unsorted_incremental_words_support_prefix_lookup_after_open() {
    let tmp = Temp::new("unsorted-words");
    let file = tmp.file();
    let words_rec = |ws: &[&str]| {
        let mut p = Vec::new();
        put_varint(&mut p, ws.len() as u64);
        for w in ws {
            put_varint(&mut p, w.len() as u64);
            p.extend_from_slice(w.as_bytes());
        }
        (WORDS, p)
    };
    let doc = |id: u64, entries: &[(u64, u8)]| {
        let mut p = Vec::new();
        p.extend_from_slice(&id.to_le_bytes());
        p.extend_from_slice(&0u64.to_le_bytes());
        put_varint(&mut p, entries.len() as u64);
        for (w, mask) in entries {
            put_varint(&mut p, *w);
            p.push(*mask);
        }
        (DOC, p)
    };
    let mut out = header().to_vec();
    let (k, p) = words_rec(&["zebra", "apple"]);
    record(&mut out, k, &p);
    let (k, p) = words_rec(&["apricot", "mango", "application"]);
    record(&mut out, k, &p);
    let (k, p) = doc(10, &[(0, words::BODY), (1, words::SUBJECT)]);
    record(&mut out, k, &p);
    let (k, p) = doc(20, &[(2, words::BODY), (4, words::SUBJECT)]);
    record(&mut out, k, &p);
    let (k, p) = doc(30, &[(3, words::BODY)]);
    record(&mut out, k, &p);
    std::fs::write(&file, out).unwrap();

    let index = Index::open(&file).unwrap();
    assert_eq!(index.word_count(), 5);
    assert_eq!(found(&index, "ap", words::ALL), [10, 20]);
    assert_eq!(found(&index, "app", words::SUBJECT), [10, 20]);
    assert_eq!(found(&index, "apr", words::BODY), [20]);
    assert_eq!(found(&index, "zeb", words::BODY), [10]);
    assert_eq!(found(&index, "man", words::ALL), [30]);
}

#[test]
fn postings_slab_and_overflow_doc_appends_round_trip() {
    let tmp = Temp::new("slab-overflow");
    let file = tmp.file();
    let mut words_p = Vec::new();
    put_varint(&mut words_p, 2);
    for w in ["alpha", "beta"] {
        put_varint(&mut words_p, w.len() as u64);
        words_p.extend_from_slice(w.as_bytes());
    }
    let mut slots_p = Vec::new();
    put_varint(&mut slots_p, 2);
    for id in [1u64, 2] {
        slots_p.extend_from_slice(&id.to_le_bytes());
        slots_p.extend_from_slice(&0u64.to_le_bytes());
        slots_p.push(1);
    }
    let mut postings_p = Vec::new();
    put_varint(&mut postings_p, 1);
    put_varint(&mut postings_p, 0);
    let raw_post = [0u8, words::SUBJECT, 1, words::BODY];
    put_varint(&mut postings_p, raw_post.len() as u64);
    postings_p.extend_from_slice(&raw_post);

    // Append a DOC record after POSTINGS that hits word 0 ("alpha") and word 1 ("beta").
    let mut doc_p = Vec::new();
    doc_p.extend_from_slice(&3u64.to_le_bytes());
    doc_p.extend_from_slice(&0u64.to_le_bytes());
    put_varint(&mut doc_p, 2);
    put_varint(&mut doc_p, 0);
    doc_p.push(words::BODY);
    put_varint(&mut doc_p, 1);
    doc_p.push(words::SUBJECT);

    let mut out = header().to_vec();
    record(&mut out, WORDS, &words_p);
    record(&mut out, SLOTS, &slots_p);
    record(&mut out, POSTINGS, &postings_p);
    record(&mut out, DOC, &doc_p);
    std::fs::write(&file, out).unwrap();

    let mut index = Index::open(&file).unwrap();
    assert_eq!(found(&index, "alpha", words::ALL), [1, 2, 3]);
    assert_eq!(found(&index, "alpha", words::SUBJECT), [1]);
    assert_eq!(found(&index, "alpha", words::BODY), [2, 3]);
    assert_eq!(found(&index, "beta", words::SUBJECT), [3]);

    // Insert another message into overflow, compact, and reopen.
    let m4 = message(4, "alpha", "Ada", "beta");
    index.insert(Doc::of(&m4, &m4.body.text), None);
    assert_eq!(found(&index, "alpha", words::SUBJECT), [1, 4]);
    assert_eq!(found(&index, "beta", words::BODY), [4]);
    index.compact();
    let reopened = Index::open(&file).unwrap();
    assert_eq!(found(&reopened, "alpha", words::ALL), [1, 2, 3, 4]);
    assert_eq!(found(&reopened, "alpha", words::SUBJECT), [1, 4]);
    assert_eq!(found(&reopened, "alpha", words::BODY), [2, 3]);
    assert_eq!(found(&reopened, "beta", words::ALL), [3, 4]);
}

#[test]
fn doc_followed_by_postings_for_same_word_is_rejected() {
    let tmp = Temp::new("doc-then-postings");
    let file = tmp.file();
    let mut words_p = Vec::new();
    put_varint(&mut words_p, 1);
    put_varint(&mut words_p, 5);
    words_p.extend_from_slice(b"alpha");

    let mut doc_p = Vec::new();
    doc_p.extend_from_slice(&1u64.to_le_bytes());
    doc_p.extend_from_slice(&0u64.to_le_bytes());
    put_varint(&mut doc_p, 1);
    put_varint(&mut doc_p, 0);
    doc_p.push(words::BODY);

    let mut postings_p = Vec::new();
    put_varint(&mut postings_p, 1);
    put_varint(&mut postings_p, 0);
    let raw_post = [0u8, words::SUBJECT];
    put_varint(&mut postings_p, raw_post.len() as u64);
    postings_p.extend_from_slice(&raw_post);

    let mut out = header().to_vec();
    record(&mut out, WORDS, &words_p);
    record(&mut out, DOC, &doc_p);
    record(&mut out, POSTINGS, &postings_p);
    std::fs::write(&file, out).unwrap();

    assert!(Index::open(&file).is_err());
}

#[test]
fn large_incremental_insert_merges_flushes_reopens_and_compacts() {
    let tmp = Temp::new("merge-extra");
    let file = tmp.file();
    let mut index = Index::new(Some(file.clone()));
    let total = MERGE_EXTRA + 2_000;
    let mut id = 1u64;
    let mut start = 0usize;
    while start < total {
        let end = (start + 2_000).min(total);
        let body: String = (start..end).map(|i| format!("tok{i:06} ")).collect();
        let m = message(id, "bulk", "Ada", &body);
        index.insert(Doc::of(&m, &m.body.text), None);
        id += 1;
        start = end;
    }
    assert!(index.word_count() >= total);
    assert_eq!(found(&index, "tok000000", words::BODY), [1]);
    let last_word = format!("tok{:06}", total - 1);
    assert_eq!(found(&index, &last_word, words::BODY), [id - 1]);
    assert!(!found(&index, "tok0000", words::BODY).is_empty());

    index.flush();
    let reopened = Index::open(&file).unwrap();
    assert_eq!(reopened.word_count(), index.word_count());
    assert_eq!(found(&reopened, "tok000000", words::BODY), [1]);
    assert_eq!(found(&reopened, &last_word, words::BODY), [id - 1]);

    let mut compacted = reopened;
    compacted.remove(1);
    compacted.compact();
    let final_open = Index::open(&file).unwrap();
    assert!(found(&final_open, "tok000000", words::BODY).is_empty());
    assert_eq!(found(&final_open, &last_word, words::BODY), [id - 1]);
}

#[test]
fn initial_build_packs_into_flat_slab() {
    let mut index = Index::new(None);
    for i in 0..5u64 {
        let m = message(i + 1, "Initial", "Ada", &format!("alpha beta word{i}"));
        index.insert(Doc::of(&m, &m.body.text), None);
    }
    assert!(index.slab.is_empty());
    assert!(!index.overflow.is_empty());
    index.finish_build();
    assert!(index.extra.is_empty());
    assert!(index.overflow.is_empty());
    assert_eq!(index.overflow_bytes, 0);
    assert!(!index.slab.is_empty());
    assert_eq!(found(&index, "alpha", words::BODY), [1, 2, 3, 4, 5]);
    assert_eq!(found(&index, "word4", words::BODY), [5]);
}

#[test]
fn small_background_catchup_does_not_repack_existing_slab() {
    let tmp = Temp::new("small-catchup");
    let file = tmp.file();
    let mut index = Index::new(Some(file.clone()));
    for i in 0..20u64 {
        let m = message(i + 1, "Base", "Ada", &format!("common baseword{i}"));
        index.insert(Doc::of(&m, &m.body.text), None);
    }
    index.flush();
    // Reopen so existing postings reside in `slab` and `order`.
    let mut reopened = Index::open(&file).unwrap();
    let base_slab_len = reopened.slab.len();
    assert!(base_slab_len > 0 && reopened.overflow.is_empty() && reopened.overflow_bytes == 0);

    // Append a small delta touching an existing word ("common") and adding one new word.
    let extra_msg = message(100, "Delta", "Ada", "common newcomer");
    reopened.insert(Doc::of(&extra_msg, &extra_msg.body.text), None);
    let expected_overflow_bytes: usize = reopened.overflow.values().map(|p| p.bytes.len()).sum();
    assert_eq!(reopened.overflow_bytes, expected_overflow_bytes);
    assert!(!reopened.should_pack_postings());

    // `finish_build` leaves the small delta searchable in place without copying `slab`.
    reopened.finish_build();
    assert_eq!(reopened.slab.len(), base_slab_len);
    assert!(!reopened.overflow.is_empty());
    assert!(!reopened.extra.is_empty());
    assert_eq!(found(&reopened, "common", words::BODY).len(), 21);
    assert_eq!(found(&reopened, "newcomer", words::BODY), [100]);
    assert_eq!(found(&reopened, "baseword0", words::BODY), [1]);
}

#[test]
fn allocation_failure_during_replace_invalidates_old_slot_and_retries() {
    let mut index = Index::new(None);
    let old = message(1, "Old subject", "Ada", "alpha");
    assert!(index.try_insert(Doc::of(&old, &old.body.text), None));
    assert_eq!(found(&index, "old", words::ALL), [1]);

    // Simulate OOM while replacing an already-indexed message: old slot must be invalidated
    // so searches fall back to text, and the new message must not be recorded as indexed.
    index.fail_word_alloc = true;
    let updated = message(1, "New subject", "Ada", "brandnewtoken");
    assert!(!index.try_insert(Doc::of(&updated, &updated.body.text), None));
    assert!(index.slot_of(1).is_none());
    assert!(found(&index, "old", words::ALL).is_empty());
    assert!(found(&index, "brandnewtoken", words::ALL).is_empty());

    // Once memory recovers, retrying indexes the replacement cleanly.
    index.fail_word_alloc = false;
    assert!(index.try_insert(Doc::of(&updated, &updated.body.text), None));
    assert!(index.slot_of(1).is_some());
    assert_eq!(found(&index, "brandnewtoken", words::ALL), [1]);
}

#[test]
fn parking_a_different_mailbox_does_not_wait_for_an_old_index_open() {
    let tmp = Temp::new("switch-while-opening");
    let (path, _, _) = in_step::kept(&tmp);
    let go_on = crate::test_support::hold_word_index(&path);
    let mut session = in_step::session(&path);
    let _ = session.rows();
    let words = session.words().unwrap();
    assert!(words.building());
    let shared = words.shared.clone();
    let (returned, gate) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let parking_returned = gate.recv_timeout(std::time::Duration::from_secs(2)).is_ok();
        go_on.send(()).unwrap();
        parking_returned
    });
    session.path = Some(tmp.0.join("other.mailcraft"));
    let parked = session.let_go_of_words();
    let cancelled = shared.cancel.load(Ordering::Relaxed);
    let _ = returned.send(());
    assert!(writer.join().unwrap(), "parking waited for the old index open");
    assert!(!parked, "the old mailbox's worker was still running");
    assert!(cancelled, "switching while parked should cancel the old worker");
}

#[test]
fn switching_visible_mailbox_returns_rows_before_the_old_worker_can_finish() {
    use std::sync::mpsc;
    use std::time::Duration;

    let tmp = Temp::new("visible-switch-while-opening");
    let (path, _, _) = in_step::kept(&tmp);
    let go_on = crate::test_support::hold_word_index(&path);

    let mut session = in_step::session(&path);
    let before = session.rows();
    let shared = session.words().unwrap().shared.clone();
    let (returned, gate) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        // If rows joins the worker, release the read so the test can report the failure.
        let rows_returned = gate.recv_timeout(Duration::from_secs(2)).is_ok();
        go_on.send(()).unwrap();
        rows_returned
    });
    session.path = Some(tmp.0.join("other.mailcraft"));
    session.view.search = "Meeting".into();
    let after = session.rows();
    let _ = returned.send(());
    assert!(writer.join().unwrap(), "visible rows waited for the old index open");
    assert!(!Arc::ptr_eq(&before, &after), "the new mailbox gets its own rows");
    assert!(shared.cancel.load(Ordering::Relaxed), "the old visible worker should be cancelled");
    session.wait_for_word_index();
    assert_eq!(session.words().unwrap().mailbox(), session.path.as_deref().unwrap());
}

#[test]
fn cancelling_an_index_read_leaves_the_file_for_the_next_open() {
    let tmp = Temp::new("cancelled-index-read");
    let file = tmp.0.join("words");
    let mut index = Index::new(Some(file.clone()));
    let original = message(1, "First message", "Ada", "original words");
    index.insert(Doc::of(&original, &original.body.text), None);
    index.flush();

    let bytes = std::fs::read(&file).unwrap();
    let mut input = std::io::Cursor::new(&bytes);
    let mut partial = Index::new(None);
    let checks = std::cell::Cell::new(0);
    let active = || {
        checks.set(checks.get() + 1);
        checks.get() <= 2
    };
    assert!(!partial.read_from(&mut input, bytes.len() as u64, &active).unwrap());
    assert!(input.position() < bytes.len() as u64, "the rest of the records were skipped");

    let cancelled = AtomicBool::new(true);
    assert!(open_or_new(&file, &cancelled).is_none());
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    assert_eq!(found(&Index::open(&file).unwrap(), "original", words::BODY), [1]);
}

#[cfg(unix)]
#[test]
fn the_index_worker_keeps_the_original_target_when_the_mailbox_alias_changes() {
    let tmp = Temp::new("worker-mailbox-target");
    let previous = tmp.0.join("previous.mailcraft");
    let current = tmp.0.join("current.mailcraft");
    let alias = tmp.0.join("alias.mailcraft");
    let mailbox = Mailbox::with_local_account("Avery", "avery@example.org");
    crate::store::save(&previous, &mailbox).unwrap();
    crate::store::save(&current, &mailbox).unwrap();
    std::os::unix::fs::symlink(&previous, &alias).unwrap();
    let mut index = Words::open(&alias, Vec::new());
    index.wait();

    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&current, &alias).unwrap();
    assert_eq!(index.worker_mailbox(), std::fs::canonicalize(&previous).unwrap(), "the lock follows the worker's original target");
}

/// #3101: a posting that can't be added leaves the message out, and uses its slot up, so that
/// the postings which did go in are no later message's, here or in the file read back.
#[test]
fn a_posting_that_fails_leaves_the_message_out_and_its_slot_used() {
    let temp = Temp::new("posting-fails");
    let mut index = Index::new(Some(temp.file()));
    let first = message(1, "Old subject", "Ada", "alpha");
    assert!(index.try_insert(Doc::of(&first, &first.body.text), None));

    // Its first word in order, "aardvark", goes in; the next one fails.
    let updated = message(1, "New subject", "Ada", "aardvark");
    index.fail_posting_after = Some(1);
    assert!(!index.try_insert(Doc::of(&updated, &updated.body.text), None));
    index.fail_posting_after = None;
    assert!(index.slot_of(1).is_none());
    assert!(!index.current(1, fingerprint(&updated)));
    assert!(found(&index, "old", words::ALL).is_empty());
    assert!(found(&index, "aardvark", words::ALL).is_empty());

    let next = message(2, "Lunch", "Bram", "noodles");
    assert!(index.try_insert(Doc::of(&next, &next.body.text), None));
    assert!(found(&index, "aardvark", words::ALL).is_empty());
    assert_eq!(found(&index, "noodles", words::ALL), [2]);

    index.flush();
    let mut reopened = Index::open(&temp.file()).unwrap();
    assert_eq!(reopened.slot_of(2), index.slot_of(2));
    assert!(reopened.slot_of(1).is_none());
    assert!(found(&reopened, "aardvark", words::ALL).is_empty());
    assert_eq!(found(&reopened, "noodles", words::ALL), [2]);

    // Tried again, it goes in; the file, written whole and read back, holds both.
    assert!(reopened.try_insert(Doc::of(&updated, &updated.body.text), None));
    reopened.compact();
    let compacted = Index::open(&temp.file()).unwrap();
    assert_eq!(found(&compacted, "aardvark", words::ALL), [1]);
    assert_eq!(found(&compacted, "noodles", words::ALL), [2]);

    // So does the index that still holds what went in, packed and compacted.
    index.pack_postings();
    assert!(index.try_insert(Doc::of(&updated, &updated.body.text), None));
    assert_eq!(found(&index, "aardvark", words::ALL), [1]);
    index.compact();
    assert_eq!(found(&index, "aardvark", words::ALL), [1]);
    assert_eq!(found(&index, "noodles", words::ALL), [2]);
}

/// Whether `a` and `b` answer alike, and hold the same messages in the same slots.
fn assert_same_answers(a: &Index, b: &Index, step: &str) {
    for query in ["", "a", "budget", "meet", "invoice", "harbour", "estimate", "avery", "b"] {
        for fields in [words::ALL, words::SUBJECT, words::BODY, words::FROM] {
            assert_eq!(found(a, query, fields), found(b, query, fields), "{step}: {query:?} in {fields}");
        }
    }
    for id in 1..=4 {
        assert_eq!(a.slot_of(id), b.slot_of(id), "{step}: message {id}");
    }
}

/// #3102: an index in memory only records nothing for a file it hasn't got, and answers as one
/// that has a file.
#[test]
fn an_index_without_a_file_records_nothing_and_answers_the_same() {
    let tmp = Temp::new("memory-only");
    let (mut memory, mut kept) = (filled(None), filled(Some(tmp.file())));
    let same = |memory: &Index, kept: &mut Index, step: &str| {
        assert!(memory.pending.is_empty(), "{step}: nothing recorded");
        assert!(!kept.pending.is_empty(), "{step}: recorded for the file");
        assert_same_answers(memory, kept, step);
        kept.flush();
        assert_same_answers(memory, &Index::open(&tmp.file()).unwrap(), step);
    };
    same(&memory, &mut kept, "inserted");

    let replaced = message(2, "Re: Invoice", "Bram", "Paid.");
    for index in [&mut memory, &mut kept] {
        assert!(index.try_insert(Doc::of(&replaced, &replaced.body.text), None));
    }
    same(&memory, &mut kept, "replaced");

    for index in [&mut memory, &mut kept] {
        index.remove(1);
    }
    same(&memory, &mut kept, "removed");

    // Its first posting goes in, the next one fails.
    let failing = message(3, "Harbour", "Kit", "aardvark");
    for index in [&mut memory, &mut kept] {
        index.fail_posting_after = Some(1);
        assert!(!index.try_insert(Doc::of(&failing, &failing.body.text), None));
        index.fail_posting_after = None;
    }
    same(&memory, &mut kept, "a posting failed");

    let next = message(4, "Budget", "Ada", "Harbour dues");
    for index in [&mut memory, &mut kept] {
        assert!(index.try_insert(Doc::of(&next, &next.body.text), None));
    }
    same(&memory, &mut kept, "inserted after that");
}

/// #3102: an index whose file couldn't be written records nothing either; written whole once it
/// can be, its file holds all that changed meanwhile, and goes on from there.
#[test]
fn an_index_whose_file_failed_is_whole_again_once_compacted() {
    let tmp = Temp::new("broken");
    let dir = tmp.0.join("not there yet");
    let file = dir.join("mailbox.mailcraft.words");
    let mut index = filled(Some(file.clone()));
    index.flush();
    assert!(index.broken);

    let replaced = message(2, "Re: Invoice", "Bram", "Paid.");
    assert!(index.try_insert(Doc::of(&replaced, &replaced.body.text), None));
    index.remove(1);
    let failing = message(3, "Harbour", "Kit", "aardvark");
    index.fail_posting_after = Some(1);
    assert!(!index.try_insert(Doc::of(&failing, &failing.body.text), None));
    index.fail_posting_after = None;
    assert!(index.pending.is_empty());

    std::fs::create_dir(&dir).unwrap();
    index.compact();
    assert!(!index.broken);
    let again = Index::open(&file).unwrap();
    assert_eq!(found(&again, "", words::ALL), [2]);
    assert_eq!(found(&again, "invoice", words::SUBJECT), [2]);
    assert_same_answers(&index, &again, "compacted");

    let next = message(4, "Budget", "Ada", "Harbour dues");
    assert!(index.try_insert(Doc::of(&next, &next.body.text), None));
    index.remove(2);
    index.flush();
    let again = Index::open(&file).unwrap();
    assert_eq!(found(&again, "harbour", words::BODY), [4]);
    assert_same_answers(&index, &again, "gone on");
}

/// How long putting 100,000 made-up messages into an index in memory only takes (#3102), in
/// batches as the background does. Build it on this commit and on the one before, then run the
/// test program cargo names under `/usr/bin/time -l` (macOS) or `-v` (GNU) for its peak memory:
///
/// ```text
/// cargo test --release -p mailcraft-engine --lib words_memory_bench -- --ignored --nocapture
/// ```
#[test]
#[ignore]
fn words_memory_bench() {
    let mut index = Index::new(None);
    let mut took = std::time::Duration::ZERO;
    let ids: Vec<u64> = (1..=100_000).collect();
    for batch in ids.chunks(BATCH) {
        let docs: Vec<Doc> = batch
            .iter()
            .map(|&id| {
                let text: String = (0..150).map(|j| format!("w{} ", (id * 31 + j * j * 7) % 50_000)).collect();
                let m = message(id, "Report", "Ada", &text);
                Doc::of(&m, &m.body.text)
            })
            .collect();
        let start = std::time::Instant::now();
        for doc in docs {
            index.insert(doc, None);
        }
        index.flush();
        took += start.elapsed();
    }
    assert_eq!(index.len(), ids.len());
    println!("{} messages, {} words: indexed in {:.0} ms", index.len(), index.word_count(), took.as_secs_f64() * 1000.0);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message's categories, and its forwarded mark, as the keywords an IMAP server keeps with it
//! (RFC 3501, section 2.3.2).
//!
//! A keyword is one word of printable ASCII, and a category's name is any text. What a keyword
//! can't hold is written as `&` and two hexadecimal digits for each byte of its UTF-8 (`Project
//! Red` is `Project&20Red`), and so are an `&` of the name itself and a `$` it begins with, which
//! keywords with a meaning of their own begin with. A server that keeps categories of other
//! protocols as keywords writes them so too. A keyword that isn't written this way is the name of
//! its category as it stands.
//!
//! A server may change the letter case of a keyword: the capitals are the list of categories'.
//! What the server last said of a message ([`ServerKeywords`]) tells a change made here from one
//! made there, as [`crate::Message::synced`] does for its flags.
//!
//! No category goes to a server before the owner of the account said yes to it
//! ([`Account::categories_on_server`]); those the server has come down all the same.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::remote::category_name;
use crate::{Account, AccountKind, Message, category_key};

/// Longest keyword sent to a server or taken from one, in bytes.
pub const MAX_KEYWORD: usize = 128;
/// Longest word noted for a category that came with a message: any name written out whole.
const MAX_NOTED: usize = crate::MAX_NAME * 4 * 3;
/// Most keywords of one message taken from a server at a time.
pub const MAX_KEYWORDS: usize = 64;
/// Most kept of one message in each list of [`ServerKeywords`]: more than a message's header can
/// bring with it (500), so that none is left out of `came_with` and sent as if the owner gave it.
const MAX_KEPT: usize = 1000;
/// The keyword of a message that was forwarded (registered by RFC 5788).
pub const FORWARDED: &str = "$Forwarded";

/// Keywords with a meaning of their own that don't begin with a `$`, as mail programs and spam
/// filters set them: never a category.
const SYSTEM: [&str; 8] = ["junk", "nonjunk", "notjunk", "junkrecorded", "forwarded", "redirected", "mdnsent", "receipt-handled"];

/// What an IMAP server last said of a message's keywords.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServerKeywords {
    /// Those that are a category's or the forwarded mark's, as the server writes them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<String>,
    /// Those whose difference from what the message has here isn't sent: the server doesn't keep
    /// them, or won't take them off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept_here: Vec<String>,
    /// Those of the categories that came with the message itself and the owner never gave it
    /// ([`noted`]): they aren't sent, to any server.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub came_with: Vec<String>,
    /// Of `words`, those the server said yes to and wasn't seen to keep: one it doesn't list was
    /// lost, and wasn't taken off there.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unseen: Vec<String>,
    /// Any keyword the server doesn't list may have been lost, and wasn't taken off: the message
    /// was moved since.
    #[serde(skip_serializing_if = "is_false")]
    pub moved: bool,
    /// Of a message just come down: it may have more than `words` says ([`is_cut`]).
    #[serde(skip_serializing_if = "is_false")]
    pub cut: bool,
}

impl ServerKeywords {
    pub fn is_empty(&self) -> bool {
        self.lists().iter().all(|list| list.is_empty()) && !self.moved && !self.cut
    }

    fn lists(&self) -> [&Vec<String>; 4] {
        [&self.words, &self.kept_here, &self.came_with, &self.unseen]
    }

    /// The owner puts the category `name` on the message or takes it off: the server is asked
    /// (again) to do so too.
    pub fn ask_again(&mut self, name: &str) {
        self.kept_here.retain(|word| !means(word, name));
        self.came_with.retain(|word| !means(word, name));
    }

    /// What [`ServerKeywords::ask_again`] did between `was` and `is` is undone; what the server
    /// said since stays.
    pub fn take_back(&mut self, was: &ServerKeywords, is: &ServerKeywords) {
        let there = spelled_small(&self.words);
        for (list, was, is) in [(&mut self.kept_here, &was.kept_here, &is.kept_here), (&mut self.came_with, &was.came_with, &is.came_with)] {
            let (before, after) = (spelled_small(was), spelled_small(is));
            list.retain(|word| before.contains(&small(word)) || !after.contains(&small(word)));
            let mut listed = spelled_small(list);
            for word in was.iter().filter(|word| !after.contains(&small(word)) && !there.contains(&small(word))) {
                if listed.insert(small(word)) {
                    list.push(word.clone());
                }
            }
        }
    }

    /// The category `from` is called `to` now: one the message came with still isn't the owner's.
    pub fn renamed(&mut self, from: &str, to: &str) {
        let had = self.came_with.len();
        self.came_with.retain(|word| !means(word, from));
        if self.came_with.len() != had
            && let Some(word) = noted(to)
            && !has(&self.came_with, &word)
        {
            self.came_with.push(word);
        }
    }

    /// The server has the message anew (another version of a draft, say), without the keywords it
    /// had: they are put on it again, and not taken for ones taken off there.
    pub fn there_anew(&mut self) {
        // (With none known too: one given here may go up before the message is looked at again.)
        self.moved = true;
    }

    /// The message is another account's, or a copy: no server said anything of it yet. What came
    /// with it still isn't the owner's.
    pub fn elsewhere(&mut self) {
        *self = ServerKeywords { came_with: std::mem::take(&mut self.came_with), ..Default::default() };
    }

    /// What the server took on: `added` and `removed` are done there, and `kept_here` stay as they
    /// are on this computer.
    pub fn took(&mut self, added: &[String], removed: &[String], kept_here: &[String]) {
        self.words.retain(|word| !has(removed, word));
        self.unseen.retain(|word| !has(removed, word) && !has(added, word));
        for word in added {
            if !has(&self.words, word) {
                self.words.push(word.clone());
            }
        }
        for word in kept_here {
            if !has(&self.kept_here, word) {
                self.kept_here.push(word.clone());
            }
        }
        self.tidy();
    }

    /// The server said yes to `added` ([`ServerKeywords::took`]), and wasn't seen to keep them.
    pub fn not_seen(&mut self, added: &[String]) {
        for word in added {
            if !has(&self.unseen, word) {
                self.unseen.push(word.clone());
            }
        }
        self.tidy();
    }

    /// Whether [`ServerKeywords::tidy`] would leave it as it is.
    pub fn is_tidy(&self) -> bool {
        self.lists().iter().all(|list| list.len() <= MAX_KEPT && list.iter().all(|word| meaning(word).is_some()))
    }

    /// No more, and none longer, than are kept: a file or an answer can say anything.
    pub fn tidy(&mut self) {
        for list in [&mut self.words, &mut self.kept_here, &mut self.came_with, &mut self.unseen] {
            list.retain(|word| meaning(word).is_some());
            list.truncate(MAX_KEPT);
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// What a keyword says of a message.
enum Meaning {
    Forwarded,
    Category(String),
}

fn meaning(word: &str) -> Option<Meaning> {
    if word.eq_ignore_ascii_case(FORWARDED) { Some(Meaning::Forwarded) } else { read(word, MAX_NOTED).map(Meaning::Category) }
}

/// Whether `list` has the keyword `word`, whatever the letter case.
fn has(list: &[String], word: &str) -> bool {
    list.iter().any(|w| w.eq_ignore_ascii_case(word))
}

/// `word` as [`has`] compares it. A message can have hundreds of keywords and categories: what is
/// done with each message of a folder looks each up in a set, and never compares each with each.
fn small(word: &str) -> String {
    word.to_ascii_lowercase()
}

fn spelled_small(list: &[String]) -> HashSet<String> {
    list.iter().map(|word| small(word)).collect()
}

/// The category `name` as the names here are compared: as a list has it, which a name in a message's
/// header need not be (a longer one, or one with a line break in it).
fn key(name: &str) -> String {
    category_key(&category_name(name).unwrap_or_default())
}

/// The categories the keywords of `list` are, as [`key`] compares them.
fn named(list: &[String]) -> HashSet<String> {
    list.iter().filter_map(|word| read(word, MAX_NOTED)).map(|name| key(&name)).collect()
}

/// The categories of `m`, as [`key`] compares them.
fn carried(m: &Message) -> HashSet<String> {
    m.categories.iter().map(|name| key(name)).collect()
}

/// Whether the keyword `word` is the category `name`'s.
fn means(word: &str, name: &str) -> bool {
    read(word, MAX_NOTED).is_some_and(|category| key(&category) == key(name))
}

/// Whether a keyword holds `b` as it is.
fn is_plain(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'&' | b'(' | b')' | b'{' | b'%' | b'*' | b'"' | b'\\' | b']')
}

fn is_system(word: &str) -> bool {
    word.starts_with(['$', '\\']) || SYSTEM.iter().any(|s| word.eq_ignore_ascii_case(s))
}

/// The keyword of the category `name`; `None` when it has none: the name is too long for one, or
/// means something else to mail programs (`Junk`).
pub fn keyword_of(name: &str) -> Option<String> {
    written(name, MAX_KEYWORD).filter(|word| !is_system(word))
}

/// The category `name` as it is noted for one that came with a message: its keyword, and for one
/// that has none a word that reads back as its name and is never sent.
fn noted(name: &str) -> Option<String> {
    let word = written(&category_name(name)?, MAX_NOTED)?;
    match word.bytes().next() {
        Some(first) if is_system(&word) => Some(format!("&{first:02x}{}", word.get(1..)?)),
        _ => Some(word),
    }
}

/// `name` as a keyword writes it, in at most `longest` bytes.
fn written(name: &str, longest: usize) -> Option<String> {
    let mut word = String::new();
    for (at, b) in name.bytes().enumerate() {
        if is_plain(b) && !(at == 0 && b == b'$') {
            word.push(char::from(b));
        } else {
            word.push_str(&format!("&{b:02x}"));
        }
        if word.len() > longest {
            return None;
        }
    }
    (!word.is_empty()).then_some(word)
}

/// The name of the category a server's keyword is, in the server's letter case; `None` for a flag
/// or a keyword with a meaning of its own, and for one that couldn't be sent back.
pub fn category_of(word: &str) -> Option<String> {
    read(word, MAX_KEYWORD)
}

/// [`category_of`], for a word of at most `longest` bytes.
fn read(word: &str, longest: usize) -> Option<String> {
    let sendable = word.len() <= longest && word.bytes().all(|b| b == b'&' || is_plain(b));
    if word.is_empty() || !sendable || is_system(word) {
        return None;
    }
    category_name(&unescaped(word).unwrap_or_else(|| word.to_string()))
}

/// `word` with its `&hh` read; `None` when it isn't written that way.
fn unescaped(word: &str) -> Option<String> {
    let mut bytes = word.bytes();
    let mut out = Vec::with_capacity(word.len());
    while let Some(b) = bytes.next() {
        if b == b'&' {
            let mut digit = || bytes.next().and_then(|d| char::from(d).to_digit(16)).and_then(|d| u8::try_from(d).ok());
            out.push(digit()?.checked_mul(16)?.checked_add(digit()?)?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// Of a message's flags as its server lists them, the keywords that are a category's or the
/// forwarded mark's, each once.
pub fn known(flags: &[String]) -> Vec<String> {
    known_up_to(flags, MAX_KEYWORDS)
}

/// A new arrival can carry the union of two bounded lists when a fresh but incomplete
/// listing follows its download. Keep both parts so a newly seen mark is not sent back.
pub fn known_on_arrival(keywords: &ServerKeywords) -> Vec<String> {
    let limit = if keywords.cut { 2 * MAX_KEYWORDS } else { MAX_KEYWORDS };
    known_up_to(&keywords.words, limit)
}

fn known_up_to(flags: &[String], limit: usize) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for flag in flags.iter().take(limit) {
        if flag.len() <= MAX_KEYWORD && meaning(flag).is_some() && !has(&words, flag) {
            words.push(flag.clone());
        }
    }
    words
}

/// Whether a message may have more flags than were read of it.
pub fn is_cut(flags: &[String]) -> bool {
    flags.len() >= MAX_KEYWORDS
}

/// The keywords to add to `m` on its server, and those to take away there: what was changed here
/// since the server last said. A category that isn't on the list (`listed`) isn't one the owner
/// gave the message, and isn't sent.
pub fn changes(m: &Message, listed: impl Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    let (mut add, mut remove) = (Vec::new(), Vec::new());
    let there = &m.keywords;
    if m.categories.is_empty() && there.words.is_empty() {
        return forwarded_change(m);
    }
    let (names, here) = (named(&there.words), carried(m));
    // (By name: a rename that changes its letters alone may change how it is written.)
    let mut apart = named(&there.kept_here);
    apart.extend(named(&there.came_with));
    let mut sent = HashSet::new();
    for name in m.categories.iter().filter(|name| !names.contains(&key(name))) {
        if let Some(word) = keyword_of(name)
            && !apart.contains(&key(name))
            && sent.insert(small(&word))
            && listed(name)
        {
            add.push(word);
        }
    }
    for word in &there.words {
        if category_of(word).map(|name| key(&name)).is_some_and(|key| !here.contains(&key) && !apart.contains(&key)) {
            remove.push(word.clone());
        }
    }
    let (on, off) = forwarded_change(m);
    add.extend(on);
    remove.extend(off);
    (add, remove)
}

/// [`changes`], but for the categories: what goes to the server of an account whose owner hasn't
/// said yes to those ([`Account::categories_on_server`]).
pub fn forwarded_change(m: &Message) -> (Vec<String>, Vec<String>) {
    let there = &m.keywords;
    let listed = || there.words.iter().find(|word| word.eq_ignore_ascii_case(FORWARDED)).cloned();
    let (add, remove) = if m.forwarded { (listed().is_none().then(|| FORWARDED.to_string()), None) } else { (None, listed()) };
    let sent = |word: &String| !has(&there.kept_here, word);
    (add.into_iter().filter(sent).collect(), remove.into_iter().filter(sent).collect())
}

/// Take in what the server says of `m`'s keywords (`words`, as [`known`] gives them; `cut`: it may
/// have more). What came or went there since it last said comes or goes here; what was changed
/// here and hasn't gone up stays as it is here. `spelled` is how the list of categories writes a
/// name. Returns whether anything the owner sees changed.
pub fn take_in(m: &mut Message, words: &[String], cut: bool, spelled: impl Fn(&str) -> Option<String>) -> bool {
    let mut before = std::mem::take(&mut m.keywords);
    let (kept_here, came_with) = (std::mem::take(&mut before.kept_here), std::mem::take(&mut before.came_with));
    let (known, known_names) = (spelled_small(&before.words), named(&before.words));
    let mut there = ServerKeywords { words: words.to_vec(), kept_here, came_with, ..Default::default() };
    if cut {
        // (What isn't listed may still be there. What was known goes first, for the lists' cap.)
        let new = words.iter().filter(|word| !known.contains(&small(word))).cloned();
        there.words = before.words.iter().cloned().chain(new).collect();
        there.unseen.clone_from(&before.unseen);
        there.moved = before.moved;
    }
    there.tidy();
    let (listed, listed_names, mut here) = (spelled_small(&there.words), named(&there.words), carried(m));
    let mut seen = false;
    for word in &there.words {
        match meaning(word) {
            Some(Meaning::Forwarded) if !known.contains(&small(FORWARDED)) => {
                seen |= !m.forwarded;
                m.forwarded = true;
            }
            Some(Meaning::Category(name)) if !known_names.contains(&key(&name)) && here.insert(key(&name)) => {
                m.categories.push(spelled(&name).unwrap_or(name));
                seen = true;
            }
            _ => {}
        }
    }
    let unseen = spelled_small(&before.unseen);
    let mut gone = HashSet::new();
    let lost = |word: &str| cut || before.moved || unseen.contains(word);
    for word in before.words.iter().filter(|word| !listed.contains(&small(word)) && !lost(&small(word))) {
        match meaning(word) {
            Some(Meaning::Forwarded) => {
                seen |= m.forwarded;
                m.forwarded = false;
            }
            Some(Meaning::Category(name)) if !listed_names.contains(&key(&name)) => {
                gone.insert(key(&name));
            }
            _ => {}
        }
    }
    if !gone.is_empty() {
        let had = m.categories.len();
        m.categories.retain(|c| !gone.contains(&key(c)));
        here.retain(|name| !gone.contains(name));
        seen |= had != m.categories.len();
    }
    // What is the same on both sides again isn't kept apart any more.
    for list in [&mut there.kept_here, &mut there.came_with] {
        list.retain(|word| match meaning(word) {
            Some(Meaning::Forwarded) => m.forwarded != listed.contains(&small(word)),
            Some(Meaning::Category(name)) => here.contains(&key(&name)) != listed.contains(&small(word)),
            None => false,
        });
    }
    m.keywords = there;
    seen
}

/// Whether the server says of `m` what it said before, so that [`take_in`] has nothing to take in.
/// (What is kept apart isn't looked at, for every message of a folder: what the owner changes
/// leaves it by itself, [`ServerKeywords::ask_again`].)
pub fn as_known(m: &Message, words: &[String]) -> bool {
    let there = &m.keywords;
    !there.moved
        && there.unseen.is_empty()
        && there.words.len() == words.len()
        && (there.words == words || spelled_small(&there.words) == spelled_small(words))
}

/// A second listing of a message still on its way to the mailbox. Apply changes such as a
/// removed forwarded mark against the first listing. The header categories stay for [`arrived`]
/// to tell from server categories using the mailbox's own spellings, but one whose keyword went
/// goes with it, as it would had the message arrived between the two listings.
pub(crate) fn refresh_arrival(m: &mut Message, words: &[String], cut: bool) {
    if m.keywords.words != words {
        let mut header = std::mem::take(&mut m.categories);
        if !cut {
            let listed = named(words);
            let gone: HashSet<String> = named(&m.keywords.words).into_iter().filter(|name| !listed.contains(name)).collect();
            header.retain(|name| !gone.contains(&key(name)));
        }
        take_in(m, words, cut, |_| None);
        m.categories = header;
    }
    m.keywords.cut = cut;
}

/// A message just come down with the keywords `words`: it has their categories too, and what else
/// it came with (its sender can write categories into its header) stays on this computer.
pub fn arrived(m: &mut Message, words: &[String], spelled: impl Fn(&str) -> Option<String>) {
    let came_with = m.categories.iter().filter_map(|name| noted(name)).collect();
    m.keywords = ServerKeywords { came_with, ..Default::default() };
    take_in(m, words, false, spelled);
}

/// Whether `m` has a category its server doesn't have for it, or may not have, that it would lose
/// were it to come down again (one of the list, not one it came with).
pub fn only_here(m: &Message, listed: impl Fn(&str) -> bool) -> bool {
    if m.categories.is_empty() {
        return false;
    }
    let there = &m.keywords;
    let (names, came_with, unseen) = (named(&there.words), named(&there.came_with), named(&there.unseen));
    m.categories.iter().any(|name| {
        let key = key(name);
        (there.moved || !names.contains(&key) || unseen.contains(&key)) && !came_with.contains(&key) && listed(name)
    })
}

/// Take the categories the owner gave it off `m`, and leave the sender's: what is written into a copy
/// put on the server of an account whose owner hasn't said yes to those ([`Account::categories_on_server`]).
pub fn drop_the_owners(m: &mut Message) {
    let came_with = named(&m.keywords.came_with);
    m.categories.retain(|name| came_with.contains(&key(name)));
}

/// The owner's answer to whether the categories of an IMAP account may be kept on its mail server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KeepCategories {
    /// The server and the name it knows the owner by, as they were asked about
    /// ([`Account::sign_in_server`]): under others the answer is about nothing.
    pub server: String,
    pub keep: bool,
}

impl Account {
    /// Whether the owner lets the categories of this IMAP account go to its server; `None` when
    /// they haven't said, or it is no IMAP account.
    pub fn categories_on_server(&self) -> Option<bool> {
        let answer = self.keep_categories.as_ref().filter(|_| self.kind == AccountKind::Imap && self.incoming.is_some())?;
        (answer.server == self.sign_in_server(false)).then_some(answer.keep)
    }

    /// The owner's answer. Only theirs: a front end calls this for the owner's own click, and no
    /// command does.
    pub fn answer_categories(&mut self, keep: bool) {
        self.keep_categories = Some(KeepCategories { server: self.sign_in_server(false), keep });
    }
}

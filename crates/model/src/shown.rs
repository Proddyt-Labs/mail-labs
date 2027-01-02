// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which of a message's parts its HTML shows in place, decided in one way for every use of it
//! (AU3-15): the attachment list and its filters ([`crate::Message::listed_attachments`]), the
//! pictures a reply carries with its quote, the parts brought in with a body for a reply, and a
//! `.pst` file's inline pictures.
//!
//! A part is shown in place only when an `<img>` of the HTML that some look of the message has a
//! place for asks for it by its `Content-ID` (`src="cid:…"`, [`shown_ids`]) and it is a picture
//! the reading pane draws, a PNG, JPEG, GIF or WebP by its own bytes ([`is_picture`]). A `cid:` written anywhere else shows nothing in place:
//! in text, a comment, a link, a script, an `<img>` written inside another tag's attribute value,
//! in an `<img>` hidden in every look of the message (#2806), and behind a box (#601) too, a
//! picture the pane draws there but that stays listed. A file of any other kind is listed
//! whatever the HTML says of it.
//!
//! The HTML is the sender's: it is read as far as the reading pane reads it and as it reads it,
//! with caps on the tokens read and the ids kept, and what it came to is remembered
//! (`remembered_ids`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::{Attachment, Message};

/// Largest picture part the reading pane looks at, in bytes; Save Picture As saves up to the same.
pub const MAX_PICTURE_BYTES: usize = 24 * 1024 * 1024;
/// Most content ids kept from one body.
pub const MAX_SHOWN_IDS: usize = 4_096;
/// Most tokens (start tags, end tags and runs of text) read of one body.
pub(crate) const MAX_TOKENS: usize = 500_000;
/// Longest content id read.
const MAX_ID_BYTES: usize = 998;

/// The content ids the `<img>` elements of an HTML body ask for ([`shown_ids`]), each as the
/// reading pane reads its address (without `cid:` and any angle brackets) and with `%xx` decoded,
/// in lower case; and whether a cap was met, so that it may ask for others too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShownIds {
    /// Those some look of the message has a place for.
    shown: Arc<HashSet<String>>,
    /// The others, when not every look was read: one that wasn't may have a place for them.
    unsettled: Arc<HashSet<String>>,
    /// A cap cut the reading of the addresses short.
    cut: bool,
}

impl ShownIds {
    /// Whether `content_id` is one of them, without regard to letter case (as [`part_for`] finds
    /// the part a `cid:` address names).
    pub fn shows(&self, content_id: &str) -> bool {
        !content_id.is_empty() && self.shown.contains(&content_id.to_ascii_lowercase())
    }

    /// Whether the pane may draw the part `content_id` names: it is one of them, or an `<img>`
    /// asks for it that only a look not read may have a place for. For what is brought in for the
    /// pane to draw; never a part no `<img>` asks for.
    pub fn may_show(&self, content_id: &str) -> bool {
        self.shows(content_id) || (!self.unsettled.is_empty() && self.unsettled.contains(&content_id.to_ascii_lowercase()))
    }

    /// Whether these are all of them: no cap cut the reading short.
    pub fn is_whole(&self) -> bool {
        !self.cut
    }

    /// Whether any `<img>` asks for a part by `cid:`.
    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }
}

/// Whether `data` is a picture the reading pane draws, by its own bytes: a PNG, JPEG, GIF or WebP.
pub fn is_picture(data: &[u8]) -> bool {
    picture_kind(data).is_some()
}

/// The type of the picture `data` is, by its own bytes ([`is_picture`]).
pub fn picture_kind(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.get(..4) == Some(b"RIFF".as_slice()) && data.get(8..12) == Some(b"WEBP".as_slice()) {
        Some("image/webp")
    } else {
        None
    }
}

/// Whether `a` is a picture: by its bytes when they are in memory, else by its declared type
/// (one kept outside memory was read whole when it came, and is told by what it was said to be).
pub fn is_picture_part(a: &Attachment) -> bool {
    if a.is_loaded() {
        return is_picture(&a.data);
    }
    declares_picture(a)
}

/// Whether `a` says it is a picture, by its declared type alone: the same whether its bytes are
/// in memory or not.
pub fn declares_picture(a: &Attachment) -> bool {
    let mime = a.mime.trim().to_ascii_lowercase();
    matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/pjpeg" | "image/gif" | "image/webp")
}

/// Whether some HTML may show `a` in place: it is marked inline, has a `Content-ID` and is a
/// picture ([`is_picture_part`]). Any other part is listed whatever the HTML says.
pub(crate) fn may_be_shown(a: &Attachment) -> bool {
    a.inline && !a.content_id.is_empty() && is_picture_part(a)
}

/// Whether the HTML whose ids are `ids` shows `a` in place: an `<img>` asks for its `Content-ID`
/// and it is a picture ([`is_picture_part`]).
pub fn shown_in_place(ids: &ShownIds, a: &Attachment) -> bool {
    !a.content_id.is_empty() && is_picture_part(a) && ids.shows(&a.content_id)
}

/// The part a picture's address `src` names (`cid:…`, any letter case, angle brackets and
/// `%xx` escapes allowed), with its index: the first whose `Content-ID` is the id as written,
/// then as decoded, then either without regard to letter case. The one rule the reading pane,
/// the phone and the attachment list find a part by; [`PartIndex`] for many addresses.
pub fn part_for<'a>(attachments: &'a [Attachment], src: &str) -> Option<(usize, &'a Attachment)> {
    PartIndex::new(attachments).find(src)
}

/// The parts of a message by `Content-ID`, for finding many pictures' parts ([`part_for`]) in
/// one pass over the parts and one look-up per picture, however many of each a message has.
pub struct PartIndex<'a> {
    attachments: &'a [Attachment],
    /// The first part of each `Content-ID`, as written.
    exact: HashMap<&'a str, usize>,
    /// The first part of each `Content-ID` in lower case.
    folded: HashMap<String, usize>,
}

impl<'a> PartIndex<'a> {
    pub fn new(attachments: &'a [Attachment]) -> Self {
        let mut exact = HashMap::new();
        let mut folded = HashMap::new();
        for (i, a) in attachments.iter().enumerate().filter(|(_, a)| !a.content_id.is_empty()) {
            exact.entry(a.content_id.as_str()).or_insert(i);
            folded.entry(a.content_id.to_ascii_lowercase()).or_insert(i);
        }
        PartIndex { attachments, exact, folded }
    }

    /// The part `src` names, with its index ([`part_for`]).
    pub fn find(&self, src: &str) -> Option<(usize, &'a Attachment)> {
        if self.exact.is_empty() {
            return None;
        }
        let id = content_id(src.as_bytes())?;
        let decoded = percent_decode(&id);
        let at = self.exact.get(id.as_str()).or_else(|| self.exact.get(decoded.as_str())).copied().or_else(|| {
            let either = [self.folded.get(&id.to_ascii_lowercase()), self.folded.get(&decoded.to_ascii_lowercase())];
            either.into_iter().flatten().min().copied()
        })?;
        self.attachments.get(at).map(|a| (at, a))
    }
}

/// The content ids the `<img>` elements of `html` ask for (`src="cid:…"`), at most
/// [`MAX_SHOWN_IDS`], read as the reading pane reads them ([`mailcraft_html::cid_sources`]):
/// an `<img>` counts exactly where the pane reads one, by the address it takes for its picture
/// (the element's first `src`), and only as far as the pane reads the HTML. A `cid:` the pane
/// reads as text or passes over (in a comment, a doctype, another tag's attribute value, or the
/// content of `<script>`, `<style>`, `<title>`, `<textarea>` and the like) asks for nothing.
///
/// Of those, the ones some look of the message has a place for ([`mailcraft_html::cids_shown`]).
/// One look may draw a picture another leaves out (a style under `@media` hides it in the wide
/// pane, the narrow one draws it), and these ids also choose the parts brought in for the pane to
/// draw, in any look; a picture of two pixels or less is a spacer, no file to list: both count. A
/// picture every look leaves out (in a `<template>`, hidden by the `hidden` attribute or a style,
/// past the most blocks the pane lays out) doesn't, so that its file is listed (#2806). With more
/// looks than are read, a picture none of those read has a place for doesn't count, but the pane
/// may still draw it ([`ShownIds::may_show`]).
///
/// Asked every frame of the message shown: worked out once for a body and remembered
/// (`remembered_ids`).
pub fn shown_ids(html: &str) -> ShownIds {
    shown_ids_within(html, &mut ShownBudget::of(u64::MAX)).unwrap_or_default()
}

/// [`shown_ids`], when they are remembered, or there are none, or working them out fits in
/// `budget` (which it then spends, as [`Message::shown_within`] does); `None`: not worked out. For
/// those who ask of many bodies at once (a search) and must stop in time.
pub fn shown_ids_within(html: &str, budget: &mut ShownBudget<'_>) -> Option<ShownIds> {
    let sources = mailcraft_html::cid_sources(html, MAX_TOKENS);
    // (No `<img>`: told without a look at the rest.)
    if sources.is_done() {
        return Some(ShownIds::default());
    }
    let key = remembered::key("", html, std::iter::empty());
    if let Some(ids) = remembered_ids::get(&key) {
        return Some(ids);
    }
    let read = html.len().min(mailcraft_html::MAX_INPUT_WITH_PICTURES) as u64;
    if read > budget.work || (budget.out_of_time)() {
        return None;
    }
    let (ids, looks) = ids_of(html, sources);
    budget.work = budget.work.saturating_sub(read.saturating_mul(looks.max(1) as u64));
    remembered_ids::put(key, ids.clone());
    Some(ids)
}

/// The content ids the `<img>` elements of `html` ask for, whether or not a look of it has a place
/// for them, with the caps of [`shown_ids`]: for the quote of a reply, which keeps only the
/// pictures the original shows and in which each one kept needs its part, though the quote's own
/// header lines may push it past what the pane lays out.
pub fn asked_ids(html: &str) -> ShownIds {
    let (_, ids, cut) = asked(mailcraft_html::cid_sources(html, MAX_TOKENS));
    ShownIds { shown: Arc::new(ids), unsettled: Arc::default(), cut }
}

/// The addresses `sources` gives, as written, for the layout to find; the ids they name, which are
/// capped (however many ways one id is written, it is one); and whether a cap was met.
fn asked(mut sources: mailcraft_html::CidSources<'_>) -> (HashSet<String>, HashSet<String>, bool) {
    let (mut asked, mut ids) = (HashSet::new(), HashSet::new());
    for src in sources.by_ref() {
        if ids.len() >= MAX_SHOWN_IDS {
            break;
        }
        let Some(names) = names(&src) else { continue };
        ids.extend(names);
        asked.insert(src);
    }
    let cut = sources.cut() || ids.len() >= MAX_SHOWN_IDS;
    (asked, ids, cut)
}

/// [`shown_ids`], worked out: `sources` are the addresses `html` asks for. With how many looks it
/// was laid out in.
fn ids_of(html: &str, sources: mailcraft_html::CidSources<'_>) -> (ShownIds, usize) {
    let (asked, ids, cut) = asked(sources);
    let (found, every, looks) = mailcraft_html::cids_shown(html, &asked);
    let shown: HashSet<String> = found.iter().filter_map(|src| names(src)).flatten().collect();
    let unsettled = if every { HashSet::new() } else { ids.difference(&shown).cloned().collect() };
    (ShownIds { shown: Arc::new(shown), unsettled: Arc::new(unsettled), cut }, looks)
}

/// The id a picture's address `src` names, as written and with `%xx` decoded, in lower case.
fn names(src: &str) -> Option<[String; 2]> {
    let id = content_id(src.as_bytes())?;
    Some([percent_decode(&id).to_ascii_lowercase(), id.to_ascii_lowercase()])
}

/// The content id a `src` value names, when it is a `cid:` address.
fn content_id(src: &[u8]) -> Option<String> {
    let src = src.trim_ascii();
    let scheme = src.get(..4)?;
    if !scheme.eq_ignore_ascii_case(b"cid:") {
        return None;
    }
    let id = src.get(4..)?.trim_ascii();
    // The angle brackets as written, or as an attribute escapes them (a quote carries `&lt;…&gt;`).
    let id = id.strip_prefix(b"<").or_else(|| strip_prefix_ignore_case(id, b"&lt;")).unwrap_or(id);
    let id = id.strip_suffix(b">").or_else(|| strip_suffix_ignore_case(id, b"&gt;")).unwrap_or(id);
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return None;
    }
    std::str::from_utf8(id).ok().map(str::to_string)
}

fn strip_prefix_ignore_case<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let (head, rest) = bytes.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

fn strip_suffix_ignore_case<'a>(bytes: &'a [u8], suffix: &[u8]) -> Option<&'a [u8]> {
    let (rest, tail) = bytes.split_at_checked(bytes.len().checked_sub(suffix.len())?)?;
    tail.eq_ignore_ascii_case(suffix).then_some(rest)
}

/// Whether this build's window can download pictures on the web when the owner asks: a desktop
/// or phone one can, the browser's can't. What the pane shows of a message made of nothing but
/// such pictures turns on it ([`mailcraft_html::shows_html`]).
pub const CAN_DOWNLOAD: bool = cfg!(not(target_arch = "wasm32"));

/// The part of `m` a picture's `cid:` address refers to ([`part_for`]): the reading pane's
/// lookup, and so the one that decides whether it shows a picture.
pub fn part<'a>(m: &'a Message, src: &str) -> Option<&'a Attachment> {
    part_for(&m.attachments, src).map(|(_, a)| a)
}

/// How much work reading what bodies show may take ([`Message::shown_within`],
/// [`shown_ids_within`]): a body's HTML is
/// read only while `work` holds its bytes and time is left; each reading spends its bytes times
/// the looks it was read in (`mailcraft_html::shown_counted`), which only reading it tells, so the
/// last body read may take the work (and the time) past what was given, by its other looks.
pub struct ShownBudget<'a> {
    /// Bytes of HTML that may still be read, each look of it counting once.
    pub work: u64,
    /// Whether the time given is up (the host's clock: the browser's build has none, and
    /// counts `work` alone).
    pub out_of_time: &'a dyn Fn() -> bool,
}

impl ShownBudget<'static> {
    /// No work at all: only what is remembered, or needs no HTML read.
    pub fn none() -> Self {
        ShownBudget { work: 0, out_of_time: &|| false }
    }

    /// `work` bytes, with no clock.
    pub fn of(work: u64) -> Self {
        ShownBudget { work, out_of_time: &|| false }
    }
}

impl Message {
    /// The text of its body as the reading pane shows it ([`Message::shown`]).
    pub fn shown_text(&self) -> Cow<'_, str> {
        self.shown().text
    }

    /// What its body says to everyone who isn't the reading pane ([`mailcraft_html::shown`]): an
    /// agent, search, a rule read this as what the message says. Its HTML as text, else its text
    /// part, never the one the owner isn't shown, nor words one pane width or theme hides; with
    /// why something was left out, when it was. Nothing while its HTML is kept outside memory
    /// ([`Message::html_kept`]): bring it in first, or give it ([`Message::shown_text_of`]).
    /// Worked out once for a body and remembered ([`remembered`]).
    pub fn shown(&self) -> mailcraft_html::Shown<'_> {
        if self.html_kept() {
            return mailcraft_html::Shown { text: Cow::Borrowed(""), withheld: None };
        }
        self.shown_of(self.body.html.as_deref(), &self.body.text)
    }

    /// [`Message::shown_text`] of the body whose HTML is `html` and text part `text` (read from
    /// where they are kept), remembered as for the body in memory: the same body read from disk
    /// for the word index is found as worked out when it came.
    pub fn shown_text_of<'a>(&self, html: Option<&str>, text: &'a str) -> Cow<'a, str> {
        self.shown_of(html, text).text
    }

    /// [`Message::shown`], when it is remembered, or its body has no HTML, or working it out fits
    /// in `budget` (which it then spends); `None`: not worked out, its words not read. For those
    /// who read many bodies at once (a search) and must stop in time.
    pub fn shown_within(&self, budget: &mut ShownBudget<'_>) -> Option<mailcraft_html::Shown<'_>> {
        if self.html_kept() {
            return Some(mailcraft_html::Shown { text: Cow::Borrowed(""), withheld: None });
        }
        match self.body.html.as_deref() {
            Some(html) => self.shown_html(html, &self.body.text, Some(budget)),
            None => Some(mailcraft_html::Shown { text: Cow::Borrowed(&self.body.text), withheld: None }),
        }
    }

    /// [`Message::shown_text_of`], when the body is remembered, has no HTML, or working it out
    /// fits in `budget` (which it then spends, as [`Message::shown_within`] does); `None`
    /// otherwise: for the HTML of a body read from where it is kept.
    pub fn shown_text_of_within<'a>(&self, html: Option<&str>, text: &'a str, budget: &mut ShownBudget<'_>) -> Option<Cow<'a, str>> {
        match html {
            Some(html) => self.shown_html(html, text, Some(budget)).map(|shown| shown.text),
            None => Some(Cow::Borrowed(text)),
        }
    }

    fn shown_of<'a>(&self, html: Option<&str>, text: &'a str) -> mailcraft_html::Shown<'a> {
        let Some(html) = html else { return mailcraft_html::Shown { text: Cow::Borrowed(text), withheld: None } };
        self.shown_html(html, text, None).unwrap_or(mailcraft_html::Shown { text: Cow::Borrowed(""), withheld: None })
    }

    /// What the body whose HTML is `html` and text part `text` shows: remembered, or worked out
    /// (only within `budget`, when there is one).
    fn shown_html<'a>(&self, html: &str, text: &'a str, budget: Option<&mut ShownBudget<'_>>) -> Option<mailcraft_html::Shown<'a>> {
        let parts = self.attachments.iter().filter(|a| !a.content_id.is_empty()).map(|a| (a.content_id.as_str(), is_picture_part(a)));
        let key = remembered::key(text, html, parts);
        if let Some((shown, withheld)) = remembered::get(&key) {
            let text = shown.map_or(Cow::Borrowed(text), |t| Cow::Owned(t.to_string()));
            return Some(mailcraft_html::Shown { text, withheld });
        }
        let read = html.len().min(mailcraft_html::MAX_INPUT_WITH_PICTURES) as u64;
        if let Some(b) = &budget
            && (read > b.work || (b.out_of_time)())
        {
            return None;
        }
        remembered::count_worked();
        let index = PartIndex::new(&self.attachments);
        let (shown, looks) = mailcraft_html::shown_counted(Some(html), text, CAN_DOWNLOAD, |src| index.find(src).map(|(_, a)| is_picture_part(a)));
        if let Some(b) = budget {
            b.work = b.work.saturating_sub(read.saturating_mul(looks as u64));
        }
        // (Remembered as the text part only when it is the text part itself.)
        let text_part = matches!(&shown.text, Cow::Borrowed(t) if std::ptr::eq(t.as_ptr(), text.as_ptr()) && t.len() == text.len());
        remembered::put(key, if text_part { None } else { Some(&shown.text) }, shown.withheld);
        Some(shown)
    }

    /// Whether its HTML is kept outside memory and not brought in ([`crate::KeptBody::html`]):
    /// the text the pane shows of it isn't here, and its text part, which may say something else,
    /// is not read in its place.
    pub fn html_kept(&self) -> bool {
        self.body.html.is_none() && self.kept.as_deref().is_some_and(|k| k.html.is_some())
    }
}

/// The shown text of the bodies read lately ([`Message::shown`]), so that a search, each rule of a
/// run and each condition of a rule don't work it out again: one cache for the program, by a
/// digest of the body, at most [`remembered::BUDGET`] bytes, the least lately used going first.
pub mod remembered {
    use std::collections::HashMap;
    use std::hash::{BuildHasher, Hash, Hasher, RandomState};
    use std::sync::{Arc, Mutex, OnceLock};

    use mailcraft_html::Withheld;

    /// Most bytes of shown text remembered, with [`ENTRY`] more for each body: the text of some
    /// 15,000 messages (10,000 in the browser), so that a search through them with no word index
    /// at hand reads each once, not on every refresh.
    pub const BUDGET: usize = if cfg!(target_arch = "wasm32") { 32 } else { 48 } * 1024 * 1024;

    /// What one remembered body costs besides its text.
    const ENTRY: usize = 96;

    /// A body: two digests of it, each with a key of its own chosen at random for the run (so
    /// that a sender can't make two bodies alike), and the lengths of its text and HTML.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct Key(u64, u64, usize, usize);

    /// Its text, why some was left out, when it was last used, and the pass it was last used in.
    type Entry = (Option<Arc<str>>, Option<Withheld>, u64, u64);

    /// Bodies' shown text, at most [`BUDGET`] bytes: the program's ([`get`], [`put`]), or one of
    /// a test's own.
    #[derive(Default)]
    pub struct Cache {
        map: HashMap<Key, Entry>,
        bytes: usize,
        tick: u64,
        /// The pass under way ([`Cache::begin`]; 0: none), and the last one begun.
        pass: u64,
        passes: u64,
        /// The pass that filled the budget with what it used: nothing more is remembered while it
        /// lasts (without looking through what is remembered for each).
        full: u64,
    }

    impl Cache {
        /// What is remembered for `key`: its text (`None`: the text part) and why some was left out.
        pub fn get(&mut self, key: &Key) -> Option<(Option<Arc<str>>, Option<Withheld>)> {
            self.tick = self.tick.wrapping_add(1);
            let (tick, pass) = (self.tick, self.pass);
            let entry = self.map.get_mut(key)?;
            (entry.2, entry.3) = (tick, pass);
            Some((entry.0.clone(), entry.1))
        }

        /// A pass through many bodies begins (a search): what it uses is kept while it lasts, so
        /// that a pass through more than the budget holds keeps those it read first (the next
        /// pass, which reads them first again, finds them) rather than let each go for the next.
        /// Returns the pass, for [`Cache::end`].
        pub fn begin(&mut self) -> u64 {
            self.passes = self.passes.wrapping_add(1).max(1);
            self.pass = self.passes;
            self.pass
        }

        /// Pass `pass` is over: what it used may go again.
        pub fn end(&mut self, pass: u64) {
            if self.pass == pass {
                self.pass = 0;
            }
        }

        /// Remember `text` (`None`: the text part) for `key`. One larger than a quarter of the
        /// budget isn't remembered; past the budget, the least lately used go until three quarters
        /// is left, except those the pass under way used ([`Cache::begin`]): when only they are
        /// left, it is this one that isn't remembered.
        pub fn put(&mut self, key: Key, text: Option<&str>, withheld: Option<Withheld>) {
            let size = cost(text);
            if size > BUDGET / 4 || (self.pass != 0 && self.full == self.pass && self.bytes.saturating_add(size) > BUDGET) {
                return;
            }
            self.tick = self.tick.wrapping_add(1);
            if let Some(old) = self.map.insert(key, (text.map(Arc::from), withheld, self.tick, self.pass)) {
                self.bytes = self.bytes.saturating_sub(cost(old.0.as_deref()));
            }
            self.bytes = self.bytes.saturating_add(size);
            if self.bytes > BUDGET {
                let pass = self.pass;
                let kept = |p: u64| pass != 0 && p == pass;
                let mut by_use: Vec<(u64, Key, usize)> =
                    self.map.iter().filter(|(_, v)| !kept(v.3)).map(|(k, v)| (v.2, *k, cost(v.0.as_deref()))).collect();
                by_use.sort_unstable_by_key(|(used, _, _)| *used);
                for (_, k, size) in by_use {
                    if self.bytes <= BUDGET / 4 * 3 {
                        break;
                    }
                    self.map.remove(&k);
                    self.bytes = self.bytes.saturating_sub(size);
                }
                if self.bytes > BUDGET && self.map.remove(&key).is_some() {
                    self.bytes = self.bytes.saturating_sub(size);
                    self.full = pass;
                }
            }
        }

        /// How many bytes it holds, with [`ENTRY`] for each body.
        pub fn bytes(&self) -> usize {
            self.bytes
        }
    }

    fn seeds() -> &'static (RandomState, RandomState) {
        static SEEDS: OnceLock<(RandomState, RandomState)> = OnceLock::new();
        SEEDS.get_or_init(|| (RandomState::new(), RandomState::new()))
    }

    fn cache() -> &'static Mutex<Cache> {
        static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(Cache::default()))
    }

    /// The key of the body with text part `text`, HTML `html`, and these parts.
    /// (Each part: its content id, and whether it is a picture.)
    pub fn key<'a>(text: &str, html: &str, parts: impl Iterator<Item = (&'a str, bool)> + Clone) -> Key {
        let digest = |seed: &RandomState| {
            let mut h = seed.build_hasher();
            text.hash(&mut h);
            html.hash(&mut h);
            for part in parts.clone() {
                part.hash(&mut h);
            }
            h.finish()
        };
        let (a, b) = seeds();
        Key(digest(a), digest(b), text.len(), html.len())
    }

    fn cost(text: Option<&str>) -> usize {
        text.map_or(0, str::len).saturating_add(ENTRY)
    }

    std::thread_local! {
        /// How many bodies this thread worked out rather than found remembered (for the tests).
        static WORKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// How many bodies this thread worked out rather than found remembered ([`Message::shown`](crate::Message::shown)).
    pub fn worked() -> usize {
        WORKED.with(std::cell::Cell::get)
    }

    pub(crate) fn count_worked() {
        WORKED.with(|n| n.set(n.get().saturating_add(1)));
    }

    /// [`Cache::get`] of the program's cache.
    pub fn get(key: &Key) -> Option<(Option<Arc<str>>, Option<Withheld>)> {
        cache().lock().ok()?.get(key)
    }

    /// [`Cache::put`] into the program's cache.
    pub fn put(key: Key, text: Option<&str>, withheld: Option<Withheld>) {
        if let Ok(mut c) = cache().lock() {
            c.put(key, text, withheld);
        }
    }

    /// How many bytes the program's cache holds.
    pub fn bytes() -> usize {
        cache().lock().map_or(0, |c| c.bytes())
    }

    /// A pass through many bodies in the program's cache ([`Cache::begin`]), while it lives.
    #[must_use]
    pub struct Pass(u64);

    /// Begin a pass ([`Cache::begin`]) in the program's cache; it ends when what is returned goes.
    pub fn pass() -> Pass {
        Pass(cache().lock().map_or(0, |mut c| c.begin()))
    }

    impl Drop for Pass {
        fn drop(&mut self) {
            if let Ok(mut c) = cache().lock() {
                c.end(self.0);
            }
        }
    }
}

/// The parts the bodies read lately show in place ([`shown_ids`]): they are asked for every frame
/// for the message shown, and by each search and rule, and take laying the message out. One cache
/// for the program, by a digest of the HTML ([`remembered::key`]), at most
/// [`remembered_ids::BUDGET`] bytes, the least lately used going first.
pub(crate) mod remembered_ids {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use super::ShownIds;
    use super::remembered::Key;

    /// Most bytes of ids remembered, with [`ENTRY`] more for each body and [`ID`] for each id:
    /// those of some 50,000 messages with a picture in place (half as many in the browser). More
    /// than the ids of any one body, which are of HTML the pane reads.
    pub const BUDGET: usize = if cfg!(target_arch = "wasm32") { 8 } else { 16 } * 1024 * 1024;

    /// What one remembered body costs besides its ids, and an id besides its text.
    const ENTRY: usize = 160;
    const ID: usize = 48;

    /// Bodies' ids, each with when it was last used: the program's ([`get`], [`put`]), or one of
    /// a test's own.
    #[derive(Default)]
    pub struct Cache {
        map: HashMap<Key, (ShownIds, u64)>,
        bytes: usize,
        tick: u64,
    }

    impl Cache {
        pub fn get(&mut self, key: &Key) -> Option<ShownIds> {
            self.tick = self.tick.wrapping_add(1);
            let entry = self.map.get_mut(key)?;
            entry.1 = self.tick;
            Some(entry.0.clone())
        }

        /// Remember `ids` for `key`; past the budget, the least lately used of the others go
        /// until three quarters is left.
        pub fn put(&mut self, key: Key, ids: ShownIds) {
            self.tick = self.tick.wrapping_add(1);
            let size = cost(&ids);
            if let Some(old) = self.map.insert(key, (ids, self.tick)) {
                self.bytes = self.bytes.saturating_sub(cost(&old.0));
            }
            self.bytes = self.bytes.saturating_add(size);
            if self.bytes <= BUDGET {
                return;
            }
            let mut by_use: Vec<(u64, Key, usize)> = self.map.iter().filter(|(k, _)| **k != key).map(|(k, v)| (v.1, *k, cost(&v.0))).collect();
            by_use.sort_unstable_by_key(|(used, _, _)| *used);
            for (_, k, size) in by_use {
                if self.bytes <= BUDGET / 4 * 3 {
                    break;
                }
                self.map.remove(&k);
                self.bytes = self.bytes.saturating_sub(size);
            }
        }

        /// How many bytes it holds, with [`ENTRY`] and [`ID`].
        #[cfg(test)]
        pub fn bytes(&self) -> usize {
            self.bytes
        }
    }

    fn cost(ids: &ShownIds) -> usize {
        ids.shown.iter().chain(ids.unsettled.iter()).fold(ENTRY, |n, id| n.saturating_add(id.len()).saturating_add(ID))
    }

    fn cache() -> &'static Mutex<Cache> {
        static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(Cache::default()))
    }

    /// [`Cache::get`] of the program's cache.
    pub fn get(key: &Key) -> Option<ShownIds> {
        cache().lock().ok()?.get(key)
    }

    /// [`Cache::put`] into the program's cache.
    pub fn put(key: Key, ids: ShownIds) {
        if let Ok(mut c) = cache().lock() {
            c.put(key, ids);
        }
    }
}

/// `%40` and the like decoded; anything that isn't a valid escape, or doesn't give UTF-8, is left.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let escape = (b == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escape {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

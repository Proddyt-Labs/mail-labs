// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The word index: which messages hold which words, kept beside the mailbox file so that a search
//! answers without reading every message (R6.2).
//!
//! ```text
//! mailbox.mailcraft           the mailbox (store.rs)
//! mailbox.mailcraft.blobs/    its content
//! mailbox.mailcraft.words     this: for each message, the words of its subject, the names and
//!                             addresses it is from, to and copied to, its text and the names of
//!                             its attachments, each with the parts of the message it is in
//! ```
//!
//! - **What a word is** is the search box's ([`mailcraft_model::words`]): letters and digits,
//!   case and accents folded. A search word finds the words that start with it, in the parts of
//!   the message its keyword names (`from:`) or in any of them.
//! - **Derived data.** Everything in it can be worked out again from the mailbox, so it is never
//!   repaired: a file that is damaged, too large, or of another version is thrown away and built
//!   again. Each message is known by its id and a fingerprint of what the index read of it
//!   ([`fingerprint`]): a message whose fingerprint differs is read again; one the mailbox no
//!   longer has is taken out.
//! - **The file** is a header and a log of records, each with its length and a checksum, written
//!   as the index changes (appended; [`Index::flush`]): the words not yet in it, the messages
//!   read (each a list of word numbers and the parts they are in), the messages taken out, and
//!   the slots failed inserts used up (as `SLOTS` records).
//!   When what was taken out outweighs what is left, an account is removed, or mail is found
//!   gone that went while the file was closed (removed where no index is kept, as by
//!   `mailcraft-cli`), the file is written again whole without it ([`Index::compact`]), to a
//!   temporary file renamed over. A
//!   record cut short at the end (the program stopped while writing) is left out, and so is
//!   everything after it; any other damage makes the whole file go.
//! - **Private as the mail:** the file is for its owner only (as the mailbox file is), and
//!   nothing of what it holds is ever logged.
//! - **Bounded:** a message counts at most [`MAX_DOC_WORDS`] different words; the index at most
//!   [`MAX_WORDS`] words and [`MAX_SLOTS`] messages; a file is read only up to [`MAX_FILE`], a
//!   record up to [`MAX_RECORD`]. Everything read back is checked before it is believed.
//!
//! Not in the browser, which keeps the mailbox as one file and searches it as it is.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use mailcraft_model::chunk_follower::{ChangedChunk, ChunkFollower};
use mailcraft_model::shown::ShownBudget;
use mailcraft_model::{Id, Mailbox, Message, words};

/// The format of the file: another number is another version, thrown away and built again.
pub const VERSION: u32 = 2;

const MAGIC: &[u8; 8] = b"MCWORDS\0";
const HEADER_LEN: u64 = 16;

/// Most different words one message counts (the rest of a very long message is not indexed).
pub const MAX_DOC_WORDS: usize = 20_000;
/// Most different words in an index; past it, new words are not indexed.
pub const MAX_WORDS: usize = 16_000_000;
/// Most messages an index holds, live and taken out.
pub const MAX_SLOTS: usize = 20_000_000;
/// Largest file read (4 GB).
pub const MAX_FILE: u64 = 4 << 30;
/// Largest record read (64 MB).
pub const MAX_RECORD: u32 = 64 << 20;

/// A record's frame: its length, its kind, and after the payload an 8-byte checksum.
const FRAME: u64 = 4 + 1 + 8;

const WORDS: u8 = 1;
const DOC: u8 = 2;
const KILL: u8 = 3;
const SLOTS: u8 = 4;
const POSTINGS: u8 = 5;

/// Records of a whole file written again are at most about this large.
const CHUNK: usize = 1 << 20;

/// Minimum delta words before merging `extra` into the sorted `order` array during bulk inserts.
const MERGE_EXTRA: usize = 16_384;

/// Minimum words with overflow postings before packing `overflow` back into the flat `slab`.
const PACK_OVERFLOW_WORDS: usize = 65_536;

/// Minimum pending overflow bytes before packing `overflow` back into the flat `slab`.
const PACK_OVERFLOW_BYTES: usize = 8 << 20;

// Compile-time bounds: concatenated UTF-8 words fit in `u32` byte offsets (`word_ends`), and any
// single word's gap-encoded postings (at most 5 varint bytes + 1 mask byte per slot) fit in `u32`.
const _: () = assert!((MAX_WORDS as u64) * (words::MAX_WORD as u64) * 4 <= u32::MAX as u64);
const _: () = assert!((MAX_SLOTS as u64) * 6 <= u32::MAX as u64);

// ---- numbers ----

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// A number written by [`put_varint`] at `*at`, moving past it.
fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut n: u64 = 0;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        n |= u64::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

fn u64_at(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let end = at.checked_add(8)?;
    let raw: [u8; 8] = bytes.get(*at..end)?.try_into().ok()?;
    *at = end;
    Some(u64::from_le_bytes(raw))
}

fn byte_at(bytes: &[u8], at: &mut usize) -> Option<u8> {
    let b = *bytes.get(*at)?;
    *at += 1;
    Some(b)
}

/// FNV-1a, 64 bits: a checksum for records and the fingerprint of a message. The same on every
/// machine and in every version of the program (a fingerprint is kept in the file).
#[derive(Clone, Copy)]
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(mut self, bytes: &[u8]) -> Fnv {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }

    /// A text and a mark after it, so that `ab` + `c` differs from `a` + `bc`.
    fn text(self, text: &str, mark: u8) -> Fnv {
        self.bytes(text.as_bytes()).bytes(&[0xff, mark])
    }
}

fn checksum(kind: u8, payload: &[u8]) -> u64 {
    Fnv::new().bytes(&[kind]).bytes(payload).0
}

// ---- what is read of a message ----

/// What the index read of a message, as one number: its subject, the names and addresses it is
/// from, to and copied to, the names of its attachments, and its text (by the SHA-256 of the
/// text, whether the text is in memory or kept on disk, so that a body brought in or let go of
/// is the same message). A message whose fingerprint changed is read again.
pub fn fingerprint(m: &Message) -> u64 {
    let mut h = Fnv::new().text(&m.subject, 1).text(&m.from.name, 2).text(&m.from.email, 3);
    for a in &m.to {
        h = h.text(&a.name, 4).text(&a.email, 5);
    }
    for a in &m.cc {
        h = h.text(&a.name, 6).text(&a.email, 7);
    }
    for a in &m.attachments {
        h = h.text(&a.name, 8);
    }
    // What the sender hid is read by the index too (not for a message that hid nothing: its
    // fingerprint is what it was).
    // (By the file it is kept in, as the text is, so that it reads the same in memory or on disk.)
    let kept_hidden = m.kept.as_deref().filter(|k| m.hidden_text.is_empty() || k.failed).and_then(|k| k.hidden);
    if let Some(r) = kept_hidden {
        h = h.text("hidden", 9).bytes(&r.sha256);
    } else if !m.hidden_text.is_empty() {
        h = h.text("hidden", 9).bytes(&sha256(m.hidden_text.as_bytes()));
    }
    let text = match m.kept.as_deref() {
        // Kept on disk (or its reading failed, and its text says so): the file it is kept in.
        Some(k) if k.text.is_some() && (m.body.text.is_empty() || k.failed) => k.text.map(|r| r.sha256),
        _ => None,
    };
    let text = text.unwrap_or_else(|| sha256(m.body.text.as_bytes()));
    h = h.bytes(&text);
    // Its HTML, which decides what of the body is read ([`body_text`]); kept on disk or not.
    let html = m.kept.as_deref().and_then(|k| k.html).filter(|_| html_kept(m)).map(|r| r.sha256);
    if let Some(html) = html.or_else(|| m.body.html.as_deref().map(|h| sha256(h.as_bytes()))) {
        h = h.text("html", 10).bytes(&html);
    }
    h.0
}

/// Whether `m`'s text is kept on disk and not in memory (or its reading failed, and its text says so).
fn text_kept(m: &Message) -> bool {
    m.kept.as_deref().is_some_and(|k| k.text.is_some() && (m.body.text.is_empty() || k.failed))
}

/// Whether `m`'s HTML is kept on disk and not in memory.
fn html_kept(m: &Message) -> bool {
    m.kept.as_deref().is_some_and(|k| k.html.is_some() && m.body.html.is_none() && !k.failed)
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0u8; 32];
    for (o, b) in out.iter_mut().zip(d.as_ref()) {
        *o = *b;
    }
    out
}

/// Whether some of what [`body_text`] reads is kept on disk and not in memory.
pub fn body_on_disk(m: &Message) -> bool {
    text_kept(m) || html_kept(m)
}

/// The text of a message's body the index reads, what the reading pane shows of it
/// ([`Message::shown_text`]), its text and HTML read with `read` from where they are kept when they
/// aren't in memory (a text that can't be read is taken to be empty, and so is the body when its
/// HTML can't be: never its text part instead, which the pane may not show).
pub fn body_text(m: &Message, read: &dyn Fn(&mailcraft_model::ContentRef) -> Option<Vec<u8>>) -> String {
    let (text, html) = match kept_parts(m, read) {
        Some(parts) => parts,
        None => return String::new(),
    };
    m.shown_text_of(html.as_deref(), &text).into_owned()
}

/// [`body_text`] within `budget` ([`Message::shown_text_of_within`]). What it would read from disk
/// (and the HTML in memory beside a text kept on disk) must fit in what is left of the budget,
/// checked from sizes before any read. Then a text kept on disk is charged by its size, an HTML
/// kept on disk by its size for each look it is worked out in, and by its size once when its shown
/// text is remembered; a read that fails is charged the size of what it was to read, once.
/// `None`: it doesn't fit (nothing was read from disk), or the time is up.
pub fn body_text_within(m: &Message, read: &dyn Fn(&mailcraft_model::ContentRef) -> Option<Vec<u8>>, budget: &mut ShownBudget<'_>) -> Option<String> {
    let kept = m.kept.as_deref();
    let capped = |len: u64| len.min(mailcraft_html::MAX_INPUT_WITH_PICTURES as u64);
    let text_len = kept.and_then(|k| k.text).filter(|_| text_kept(m)).map_or(0, |r| r.len);
    let html_len = kept.and_then(|k| k.html).filter(|_| html_kept(m)).map_or(0, |r| capped(r.len));
    let html_in_memory = if html_kept(m) { 0 } else { m.body.html.as_deref().map_or(0, |h| capped(h.len() as u64)) };
    let to_read = text_len.saturating_add(html_len).saturating_add(html_in_memory);
    if budget.work == 0 || to_read > budget.work || (budget.out_of_time)() {
        return None;
    }
    let Some((text, html)) = kept_parts(m, read) else {
        budget.work = budget.work.saturating_sub(text_len.saturating_add(html_len));
        return Some(String::new());
    };
    budget.work = budget.work.saturating_sub(text_len);
    let before = budget.work;
    let shown = m.shown_text_of_within(html.as_deref(), &text, budget).map(std::borrow::Cow::into_owned);
    if budget.work == before {
        budget.work = budget.work.saturating_sub(html_len);
    }
    shown
}

/// The text and HTML of `m`'s body, read with `read` from where they are kept when they aren't in
/// memory; `None` when its HTML can't be read.
fn kept_parts(m: &Message, read: &dyn Fn(&mailcraft_model::ContentRef) -> Option<Vec<u8>>) -> Option<(String, Option<String>)> {
    let kept = m.kept.as_deref();
    let bring = |r: mailcraft_model::ContentRef| read(&r).map(|b| crate::store::text_of_bytes(&b));
    let text = match kept.and_then(|k| k.text).filter(|_| text_kept(m)) {
        Some(r) => bring(r).unwrap_or_default(),
        None => m.body.text.clone(),
    };
    let html = match kept.and_then(|k| k.html).filter(|_| html_kept(m)) {
        Some(r) => Some(bring(r)?),
        None => m.body.html.clone(),
    };
    Some((text, html))
}

/// The words of one message, worked out without the index at hand (so that reading many
/// messages holds nobody up): each word once, with the parts of the message it is in.
pub struct Doc {
    id: Id,
    fp: u64,
    words: Vec<(String, u8)>,
}

impl Doc {
    /// The words of `m`, whose body's text is `body` (its own, or read from disk).
    pub fn of(m: &Message, body: &str) -> Doc {
        Doc::with_fingerprint(m, body, fingerprint(m))
    }

    /// [`Doc::of`], with `m`'s [`fingerprint`] worked out already.
    pub fn with_fingerprint(m: &Message, body: &str, fp: u64) -> Doc {
        Doc::with_hidden(m, body, &m.hidden_text, fp)
    }

    /// [`Doc::with_fingerprint`], with `hidden` the words the sender hid, read from disk when
    /// they are kept there.
    pub fn with_hidden(m: &Message, body: &str, hidden: &str, fp: u64) -> Doc {
        let mut seen: HashMap<String, u8> = HashMap::new();
        words::texts_with(m, body, hidden, |field, text| {
            words::each(text, |w| {
                let full = seen.len() >= MAX_DOC_WORDS;
                match seen.get_mut(w) {
                    Some(mask) => *mask |= field,
                    None if !full => {
                        seen.insert(w.to_string(), field);
                    }
                    None => {}
                }
                false
            });
            false
        });
        let mut words: Vec<(String, u8)> = seen.into_iter().collect();
        words.sort_unstable();
        Doc { id: m.id, fp, words }
    }
}

// ---- sets of messages ----

/// A set of slots, one bit each.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }

    fn set(&mut self, i: u32) {
        if let Some(w) = self.0.get_mut((i / 64) as usize) {
            *w |= 1u64 << (i % 64);
        }
    }

    pub fn has(&self, i: u32) -> bool {
        self.0.get((i / 64) as usize).is_some_and(|w| w & (1u64 << (i % 64)) != 0)
    }

    fn and(&mut self, other: &Bits) {
        for (a, b) in self.0.iter_mut().zip(other.0.iter().chain(std::iter::repeat(&0))) {
            *a &= b;
        }
    }
}

// ---- the index ----

/// Decode gap-encoded `(slot, mask)` entries starting from `*slot`, calling `f` for each entry.
/// Returns `false` if the bytes are malformed or overflow `u32`.
fn decode_postings(bytes: &[u8], slot: &mut Option<u32>, f: &mut impl FnMut(u32, u8)) -> bool {
    let mut at = 0;
    while at < bytes.len() {
        let (Some(gap), Some(mask)) = (varint(bytes, &mut at), byte_at(bytes, &mut at)) else { return false };
        let next = match *slot {
            None => u32::try_from(gap).ok(),
            Some(s) => u32::try_from(gap).ok().and_then(|g| s.checked_add(g)),
        };
        let Some(next) = next else { return false };
        *slot = Some(next);
        f(next, mask);
    }
    true
}

/// Validate postings read from a file without copying them: strictly increasing slots below
/// `slots`, masks of known parts. Returns the last slot (`None` if empty).
fn validate_postings(bytes: &[u8], slots: usize) -> Option<Option<u32>> {
    let mut last: Option<u32> = None;
    let mut at = 0;
    while at < bytes.len() {
        let gap = u32::try_from(varint(bytes, &mut at)?).ok()?;
        let mask = byte_at(bytes, &mut at)?;
        let slot = match last {
            None => gap,
            Some(prev) if gap > 0 => prev.checked_add(gap)?,
            Some(_) => return None,
        };
        if slot as usize >= slots || mask == 0 || mask & !words::ALL != 0 {
            return None;
        }
        last = Some(slot);
    }
    Some(last)
}

/// The messages that hold one word, in order of slot: each as the distance from the one before
/// and the parts of the message the word is in. Used for sparse overflow appends and as a scratch
/// buffer during compaction.
#[derive(Clone, Debug, Default)]
struct Postings {
    bytes: Vec<u8>,
    last: Option<u32>,
}

impl Postings {
    fn push(&mut self, slot: u32, mask: u8) -> bool {
        let gap = match self.last {
            Some(last) if slot <= last => return false,
            Some(last) => slot - last,
            None => slot,
        };
        put_varint(&mut self.bytes, u64::from(gap));
        self.bytes.push(mask);
        self.last = Some(slot);
        true
    }
}

/// Append `bytes` to `buf` using fallible reservation, falling back to exact capacity so growth
/// near `isize::MAX` (e.g., 32-bit targets) does not abort by doubling capacity.
fn try_extend_bytes(buf: &mut Vec<u8>, bytes: &[u8]) -> bool {
    if buf.try_reserve(bytes.len()).is_err() && buf.try_reserve_exact(bytes.len()).is_err() {
        return false;
    }
    buf.extend_from_slice(bytes);
    true
}

/// Append `s` to `buf` using fallible reservation, falling back to exact capacity so growth near
/// `isize::MAX` (e.g., 32-bit targets) does not abort by doubling capacity.
fn try_push_str(buf: &mut String, s: &str) -> bool {
    if buf.try_reserve(s.len()).is_err() && buf.try_reserve_exact(s.len()).is_err() {
        return false;
    }
    buf.push_str(s);
    true
}

/// Result of appending a word to the vocabulary arena.
enum PushWord {
    Added(u32),
    /// Vocabulary limit (`MAX_WORDS`) or `u32` offset bound reached.
    Full,
    /// Arena reservation failed under memory pressure.
    OutOfMemory,
}

/// Location and last slot of one word's postings inside [`Index::slab`].
#[derive(Clone, Copy, Debug)]
struct SlabSlice {
    start: usize,
    len: u32,
    /// Last slot stored in `slab[start..start + len]`, or `u32::MAX` if empty.
    last: u32,
}

impl SlabSlice {
    const EMPTY: SlabSlice = SlabSlice { start: 0, len: 0, last: u32::MAX };
}

#[derive(Clone, Debug)]
struct Slot {
    id: Id,
    fp: u64,
    alive: bool,
    /// The message as it was last found to be what the index has: while the mailbox holds that
    /// same message (not a copy changed since), nothing of it need be looked at again. Never
    /// written.
    seen: Weak<Message>,
}

/// The word index of one mailbox (see the module's documentation).
///
/// Words and their postings are stored in flat arenas (`word_bytes`/`word_ends` and
/// `slab`/`slab_ranges`) with small delta maps (`extra` and `overflow`) for incremental inserts
/// since the last open, merge, or compaction. This avoids per-word heap allocations while keeping
/// the on-disk format unchanged.
#[derive(Debug, Default)]
pub struct Index {
    /// Concatenated UTF-8 bytes of all words, in word-number order.
    word_bytes: String,
    /// Cumulative end byte offsets into `word_bytes`, one per word number.
    word_ends: Vec<u32>,
    /// Word numbers sorted lexicographically by [`Index::word`].
    order: Vec<u32>,
    /// Words inserted since the last `open`, merge, or `compact`.
    extra: BTreeMap<Box<str>, u32>,
    /// Flat contiguous postings bytes for words read from disk or packed in memory.
    slab: Vec<u8>,
    /// Per-word slice metadata into `slab`, indexed by word number.
    slab_ranges: Vec<SlabSlice>,
    /// Sparse postings appended to a word after it was placed in `slab`.
    overflow: HashMap<u32, Postings>,
    /// Total encoded bytes currently held across `overflow`.
    overflow_bytes: usize,
    slots: Vec<Slot>,
    by_id: HashMap<Id, u32>,
    dead: usize,
    /// The file it is kept in; `None`: memory only.
    file: Option<PathBuf>,
    /// How long the file is as far as it was read or written whole; anything after it is cut off
    /// before the next record goes on.
    file_len: u64,
    /// First word number not yet written to the file.
    new_words_from: u32,
    /// Records waiting to be written; none are added while there is no file to write ([`Index::logs`]).
    pending: Vec<u8>,
    /// Writing to the file failed: the index goes on in memory only.
    broken: bool,
    /// Forces word arena allocation failure in unit tests.
    #[cfg(test)]
    fail_word_alloc: bool,
    /// Forces a posting to fail in unit tests, once this many more have gone in.
    #[cfg(test)]
    fail_posting_after: Option<usize>,
}

impl Index {
    /// An empty index kept in `file` (memory only for `None`); nothing is written until it changes.
    pub fn new(file: Option<PathBuf>) -> Index {
        Index { file, ..Default::default() }
    }

    /// The index kept in `file`, read and checked. A file that isn't there is an empty index; an
    /// error says why the file can't be used (damaged, another version, too large), and it is
    /// for the caller to throw it away.
    pub fn open(file: &Path) -> Result<Index, String> {
        Self::open_while(file, &|| true)?.ok_or_else(|| "reading the index was cancelled".into())
    }

    /// A cancelled read has no result. Only an error describes an unusable file.
    fn open_while(file: &Path, active: &impl Fn() -> bool) -> Result<Option<Index>, String> {
        let mut index = Index::new(Some(file.to_path_buf()));
        #[cfg(any(test, feature = "test-support"))]
        crate::test_support::wait_to_open(file);
        let f = match crate::store::open_single(file, |o| o.read(true)) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(active().then_some(index)),
            Err(e) => return Err(format!("it can't be read ({e})")),
        };
        let len = f.metadata().map_err(|e| format!("it can't be read ({e})"))?.len();
        if len > MAX_FILE {
            return Err("it is larger than an index is ever written".into());
        }
        let mut r = std::io::BufReader::with_capacity(1 << 20, f);
        Ok(index.read_from(&mut r, len, active)?.then_some(index))
    }

    fn read_from(&mut self, r: &mut impl std::io::Read, len: u64, active: &impl Fn() -> bool) -> Result<bool, String> {
        if !active() {
            return Ok(false);
        }
        let mut head = [0u8; HEADER_LEN as usize];
        if len < HEADER_LEN || r.read_exact(&mut head).is_err() {
            // An empty file (created, then stopped before the header): nothing in it.
            return if len == 0 { Ok(true) } else { Err("it is cut short".into()) };
        }
        if head.get(..8) != Some(MAGIC.as_slice()) {
            return Err("it isn't a word index".into());
        }
        let version = head.get(8..12).and_then(|v| <[u8; 4]>::try_from(v).ok()).map_or(0, u32::from_le_bytes);
        if version != VERSION {
            return Err(format!("it is of another version ({version})"));
        }
        let mut at = HEADER_LEN;
        let mut frame = [0u8; 5];
        let mut payload = Vec::new();
        loop {
            if !active() {
                return Ok(false);
            }
            if len - at < FRAME {
                // Nothing more, or a record cut short at its start.
                break;
            }
            r.read_exact(&mut frame).map_err(|e| format!("it can't be read ({e})"))?;
            let size = frame.get(..4).and_then(|v| <[u8; 4]>::try_from(v).ok()).map_or(0, u32::from_le_bytes);
            let kind = frame.get(4).copied().unwrap_or(0);
            if size > MAX_RECORD {
                return Err("a record is larger than any written".into());
            }
            if len - at - FRAME < u64::from(size) {
                // The last record was cut short: the program stopped while writing it.
                break;
            }
            payload.clear();
            payload.try_reserve(size as usize).map_err(|_| "not enough memory to read it".to_string())?;
            payload.resize(size as usize, 0);
            let mut sum = [0u8; 8];
            r.read_exact(&mut payload).and_then(|()| r.read_exact(&mut sum)).map_err(|e| format!("it can't be read ({e})"))?;
            if u64::from_le_bytes(sum) != checksum(kind, &payload) {
                return Err("a record is damaged".into());
            }
            self.take(kind, &payload).ok_or("a record doesn't read")?;
            at += FRAME + u64::from(size);
        }
        self.file_len = at;
        let count = self.word_ends.len();
        let mut order: Vec<u32> = (0..count as u32).collect();
        if !order.windows(2).all(|w| match (w.first(), w.get(1)) {
            (Some(&a), Some(&b)) => self.word(a) < self.word(b),
            _ => true,
        }) {
            order.sort_unstable_by(|&a, &b| self.word(a).cmp(self.word(b)));
            if order.windows(2).any(|w| match (w.first(), w.get(1)) {
                (Some(&a), Some(&b)) => self.word(a) == self.word(b),
                _ => false,
            }) {
                return Err("a record doesn't read".into());
            }
        }
        self.order = order;
        self.new_words_from = count as u32;
        self.pack_in_memory();
        Ok(active())
    }

    fn word(&self, id: u32) -> &str {
        let idx = id as usize;
        let Some(&end) = self.word_ends.get(idx) else { return "" };
        let start = if idx == 0 { 0 } else { self.word_ends.get(idx - 1).copied().unwrap_or(end) };
        self.word_bytes.get(start as usize..end as usize).unwrap_or("")
    }

    fn push_word(&mut self, word: &str) -> PushWord {
        #[cfg(test)]
        if self.fail_word_alloc {
            return PushWord::OutOfMemory;
        }
        if self.word_ends.len() >= MAX_WORDS {
            return PushWord::Full;
        }
        let Ok(id) = u32::try_from(self.word_ends.len()) else {
            return PushWord::Full;
        };
        let Some(new_end) = self.word_bytes.len().checked_add(word.len()).and_then(|e| u32::try_from(e).ok()) else {
            return PushWord::Full;
        };
        if self.word_ends.try_reserve(1).is_err() || self.slab_ranges.try_reserve(1).is_err() || !try_push_str(&mut self.word_bytes, word) {
            return PushWord::OutOfMemory;
        }
        self.word_ends.push(new_end);
        self.slab_ranges.push(SlabSlice::EMPTY);
        PushWord::Added(id)
    }

    fn lookup_word(&self, word: &str) -> Option<u32> {
        if let Ok(pos) = self.order.binary_search_by(|&id| self.word(id).cmp(word)) {
            return self.order.get(pos).copied();
        }
        self.extra.get(word).copied()
    }

    fn push_posting(&mut self, word_id: u32, slot: u32, mask: u8) -> bool {
        #[cfg(test)]
        if let Some(left) = &mut self.fail_posting_after {
            let Some(fewer) = left.checked_sub(1) else { return false };
            *left = fewer;
        }
        let Some(range) = self.slab_ranges.get(word_id as usize) else { return false };
        match self.overflow.entry(word_id) {
            std::collections::hash_map::Entry::Occupied(mut o) => {
                let p = o.get_mut();
                let before = p.bytes.len();
                if !p.push(slot, mask) {
                    return false;
                }
                self.overflow_bytes = self.overflow_bytes.saturating_add(p.bytes.len().saturating_sub(before));
                true
            }
            std::collections::hash_map::Entry::Vacant(v) => {
                let mut p = Postings { bytes: Vec::new(), last: (range.last != u32::MAX).then_some(range.last) };
                if !p.push(slot, mask) {
                    return false;
                }
                self.overflow_bytes = self.overflow_bytes.saturating_add(p.bytes.len());
                v.insert(p);
                true
            }
        }
    }

    fn each_posting(&self, word_id: u32, mut f: impl FnMut(u32, u8)) {
        let Some(range) = self.slab_ranges.get(word_id as usize) else { return };
        let mut slot: Option<u32> = None;
        if range.len > 0 {
            let Some(end) = range.start.checked_add(range.len as usize) else { return };
            let Some(bytes) = self.slab.get(range.start..end) else { return };
            if !decode_postings(bytes, &mut slot, &mut f) {
                return;
            }
        }
        if let Some(ov) = self.overflow.get(&word_id) {
            let _ = decode_postings(&ov.bytes, &mut slot, &mut f);
        }
    }

    fn should_merge_extra(&self) -> bool {
        self.extra.len() >= MERGE_EXTRA && self.extra.len().saturating_mul(4) >= self.order.len()
    }

    fn should_pack_postings(&self) -> bool {
        self.overflow.len() >= PACK_OVERFLOW_WORDS
            && self.overflow_bytes >= PACK_OVERFLOW_BYTES
            && self.overflow_bytes.saturating_mul(2) >= self.slab.len()
    }

    /// Merge the sorted delta `extra` into the sorted base `order` in linear time.
    fn merge_extra(&mut self) {
        if self.extra.is_empty() {
            return;
        }
        let extra = std::mem::take(&mut self.extra);
        let old = std::mem::take(&mut self.order);
        let mut merged = Vec::with_capacity(old.len().saturating_add(extra.len()));
        let mut a = old.into_iter().peekable();
        let mut b = extra.into_iter().peekable();
        while let (Some(&id_a), Some((w_b, _))) = (a.peek(), b.peek()) {
            if self.word(id_a) <= w_b.as_ref() {
                merged.push(id_a);
                let _ = a.next();
            } else if let Some((_, id_b)) = b.next() {
                merged.push(id_b);
            }
        }
        merged.extend(a);
        merged.extend(b.map(|(_, id)| id));
        self.order = merged;
    }

    /// Pack sparse `overflow` postings back into the flat contiguous `slab`.
    fn pack_postings(&mut self) {
        if self.overflow.is_empty() {
            return;
        }
        let extra_bytes = self.overflow.values().try_fold(0usize, |acc, p| acc.checked_add(p.bytes.len()));
        let Some(total) = extra_bytes.and_then(|e| self.slab.len().checked_add(e)) else { return };
        let mut new_slab = Vec::new();
        if new_slab.try_reserve_exact(total).is_err() {
            return;
        }
        let mut remaining: HashMap<u32, Postings> = HashMap::new();
        let mut remaining_bytes = 0usize;
        for (idx, range) in self.slab_ranges.iter_mut().enumerate() {
            let Ok(id) = u32::try_from(idx) else { break };
            let old_end = range.start.saturating_add(range.len as usize);
            let old_slice = if range.len > 0 { self.slab.get(range.start..old_end).unwrap_or(&[]) } else { &[] };
            let new_start = new_slab.len();
            new_slab.extend_from_slice(old_slice);
            if let Some(ov) = self.overflow.get(&id) {
                let combined_len = old_slice.len().checked_add(ov.bytes.len()).and_then(|n| u32::try_from(n).ok());
                if let Some(len) = combined_len {
                    new_slab.extend_from_slice(&ov.bytes);
                    range.last = ov.last.unwrap_or(u32::MAX);
                    range.start = new_start;
                    range.len = len;
                } else {
                    remaining_bytes = remaining_bytes.saturating_add(ov.bytes.len());
                    remaining.insert(id, ov.clone());
                    range.start = new_start;
                }
            } else {
                range.start = new_start;
            }
        }
        self.slab = new_slab;
        self.overflow = remaining;
        self.overflow_bytes = remaining_bytes;
    }

    fn shrink_arenas(&mut self) {
        self.word_bytes.shrink_to_fit();
        self.word_ends.shrink_to_fit();
        self.order.shrink_to_fit();
        self.slab.shrink_to_fit();
        self.slab_ranges.shrink_to_fit();
        self.slots.shrink_to_fit();
        self.by_id.shrink_to_fit();
    }

    fn pack_in_memory(&mut self) {
        self.merge_extra();
        self.pack_postings();
        self.shrink_arenas();
    }

    /// Pack deltas at the end of a background build only for an initial build or when the delta
    /// has grown enough to justify copying the existing base arena.
    fn finish_build(&mut self) {
        let mut changed = false;
        if !self.extra.is_empty() && (self.order.is_empty() || self.should_merge_extra()) {
            self.merge_extra();
            changed = true;
        }
        if !self.overflow.is_empty() && (self.slab.is_empty() || self.should_pack_postings()) {
            self.pack_postings();
            changed = true;
        }
        if changed {
            self.shrink_arenas();
        }
    }

    /// Take in one record read back from the file.
    fn take(&mut self, kind: u8, p: &[u8]) -> Option<()> {
        let mut at = 0;
        match kind {
            WORDS => {
                let n = varint(p, &mut at)?;
                for _ in 0..n {
                    let len = usize::try_from(varint(p, &mut at)?).ok()?;
                    let end = at.checked_add(len)?;
                    let word = std::str::from_utf8(p.get(at..end)?).ok()?;
                    at = end;
                    if word.is_empty() || word.chars().count() > words::MAX_WORD {
                        return None;
                    }
                    if !matches!(self.push_word(word), PushWord::Added(_)) {
                        return None;
                    }
                }
            }
            DOC => {
                let id = u64_at(p, &mut at)?;
                let fp = u64_at(p, &mut at)?;
                let n = usize::try_from(varint(p, &mut at)?).ok()?;
                if n > MAX_DOC_WORDS || self.slots.len() >= MAX_SLOTS {
                    return None;
                }
                let slot = u32::try_from(self.slots.len()).ok()?;
                for _ in 0..n {
                    let word = u32::try_from(varint(p, &mut at)?).ok()?;
                    let mask = byte_at(p, &mut at)?;
                    if mask == 0 || mask & !words::ALL != 0 || !self.push_posting(word, slot, mask) {
                        return None;
                    }
                }
                self.add_slot(id, fp);
            }
            KILL => {
                let n = varint(p, &mut at)?;
                for _ in 0..n {
                    let slot = usize::try_from(varint(p, &mut at)?).ok()?;
                    let s = self.slots.get_mut(slot)?;
                    if s.alive {
                        s.alive = false;
                        self.dead += 1;
                        if self.by_id.get(&s.id) == Some(&(slot as u32)) {
                            self.by_id.remove(&s.id);
                        }
                    }
                }
            }
            SLOTS => {
                let n = varint(p, &mut at)?;
                for _ in 0..n {
                    let (id, fp, alive) = (u64_at(p, &mut at)?, u64_at(p, &mut at)?, byte_at(p, &mut at)?);
                    if self.slots.len() >= MAX_SLOTS || alive > 1 {
                        return None;
                    }
                    let slot = self.add_slot(id, fp);
                    if alive == 0 {
                        self.kill(slot, false);
                    }
                }
            }
            POSTINGS => {
                let n = varint(p, &mut at)?;
                for _ in 0..n {
                    let word = u32::try_from(varint(p, &mut at)?).ok()?;
                    let len = usize::try_from(varint(p, &mut at)?).ok()?;
                    let end = at.checked_add(len)?;
                    let slice = p.get(at..end)?;
                    let last = validate_postings(slice, self.slots.len())?;
                    at = end;
                    let target = self.slab_ranges.get(word as usize)?;
                    if target.last != u32::MAX || self.overflow.contains_key(&word) {
                        return None;
                    }
                    let start = self.slab.len();
                    let len_u32 = u32::try_from(slice.len()).ok()?;
                    let _ = start.checked_add(len_u32 as usize)?;
                    if !try_extend_bytes(&mut self.slab, slice) {
                        return None;
                    }
                    if let Some(target) = self.slab_ranges.get_mut(word as usize) {
                        *target = SlabSlice { start, len: len_u32, last: last.unwrap_or(u32::MAX) };
                    }
                }
            }
            _ => return None,
        }
        (at == p.len()).then_some(())
    }

    /// A new slot for message `id`; an earlier one for the same message is taken out.
    fn add_slot(&mut self, id: Id, fp: u64) -> u32 {
        let slot = self.slots.len() as u32;
        self.slots.push(Slot { id, fp, alive: true, seen: Weak::new() });
        if let Some(old) = self.by_id.insert(id, slot) {
            self.kill(old, false);
        }
        slot
    }

    /// Whether what changes is recorded for the file: not in memory only, where [`Index::flush`]
    /// would throw the records away ([`Index::compact`] writes everything without them).
    fn logs(&self) -> bool {
        self.file.is_some() && !self.broken
    }

    /// Take slot `slot` out; `log`: and say so in the file.
    fn kill(&mut self, slot: u32, log: bool) {
        let Some(s) = self.slots.get_mut(slot as usize) else { return };
        if !s.alive {
            return;
        }
        s.alive = false;
        s.seen = Weak::new();
        self.dead += 1;
        if self.by_id.get(&s.id) == Some(&slot) {
            self.by_id.remove(&s.id);
        }
        if log && self.logs() {
            let mut p = Vec::new();
            put_varint(&mut p, 1);
            put_varint(&mut p, u64::from(slot));
            record(&mut self.pending, KILL, &p);
        }
    }

    // ---- asking ----

    /// How many messages it holds.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// How many different words it holds.
    pub fn word_count(&self) -> usize {
        self.word_ends.len()
    }

    /// Whether message `id` is in it as `fp` says it is now.
    pub fn current(&self, id: Id, fp: u64) -> bool {
        self.by_id.get(&id).and_then(|s| self.slots.get(*s as usize)).is_some_and(|s| s.fp == fp)
    }

    /// Whether `m` is the very message the index was last found to hold as it is (nothing to look
    /// at again).
    pub fn seen(&self, m: &Arc<Message>) -> bool {
        self.by_id.get(&m.id).and_then(|s| self.slots.get(*s as usize)).is_some_and(|s| std::ptr::eq(s.seen.as_ptr(), Arc::as_ptr(m)))
    }

    /// `m` is what the index holds of it.
    pub fn note_seen(&mut self, m: &Arc<Message>) {
        if let Some(s) = self.by_id.get(&m.id).and_then(|s| self.slots.get_mut(*s as usize)) {
            s.seen = Arc::downgrade(m);
        }
    }

    /// The slot message `id` is in, while the index holds it.
    pub fn slot_of(&self, id: Id) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    /// The messages it holds.
    pub fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.by_id.keys().copied()
    }

    /// The slots of the messages holding `wanted` (folded words, [`words::words`]), each at the
    /// start of a word, in one of the parts `fields` names. Several words: messages that hold
    /// every one of them, in any order (a phrase is checked on the message itself).
    pub fn matching(&self, wanted: &[String], fields: u8) -> Bits {
        let n = self.slots.len();
        let mut out: Option<Bits> = None;
        for w in wanted {
            let mut bits = Bits::new(n);
            let start = self.order.partition_point(|&id| self.word(id) < w.as_str());
            if let Some(tail) = self.order.get(start..) {
                for &id in tail {
                    if !self.word(id).starts_with(w.as_str()) {
                        break;
                    }
                    self.each_posting(id, |slot, mask| {
                        if mask & fields != 0 {
                            bits.set(slot);
                        }
                    });
                }
            }
            for (word, &id) in self.extra.range::<str, _>((std::ops::Bound::Included(w.as_str()), std::ops::Bound::Unbounded)) {
                if !word.starts_with(w.as_str()) {
                    break;
                }
                self.each_posting(id, |slot, mask| {
                    if mask & fields != 0 {
                        bits.set(slot);
                    }
                });
            }
            match &mut out {
                Some(acc) => acc.and(&bits),
                None => out = Some(bits),
            }
        }
        out.unwrap_or_else(|| {
            // No words: every message.
            let mut all = Bits::new(n);
            for s in self.by_id.values() {
                all.set(*s);
            }
            all
        })
    }

    // ---- changing ----

    /// Put `doc` in, in the place of what the index held of its message; `seen`: the message it
    /// was read from.
    pub fn insert(&mut self, doc: Doc, seen: Option<&Arc<Message>>) {
        let _ = self.try_insert(doc, seen);
    }

    /// Use up the next slot as one already taken out, here and in the file: the postings that
    /// went in for it before one failed must not become a later message's.
    fn add_dead_slot(&mut self, id: Id, fp: u64) {
        if self.logs() {
            let mut p = Vec::with_capacity(18);
            put_varint(&mut p, 1);
            p.extend_from_slice(&id.to_le_bytes());
            p.extend_from_slice(&fp.to_le_bytes());
            p.push(0);
            record(&mut self.pending, SLOTS, &p);
        }
        let slot = self.add_slot(id, fp);
        self.kill(slot, false);
    }

    /// Put `doc` in, returning `false` if the slot limit, an arena allocation or a posting that
    /// couldn't be added prevented indexing it. On failure, any prior slot for `doc.id` is
    /// invalidated so searches fall back to the message text instead of trusting a stale entry.
    fn try_insert(&mut self, doc: Doc, seen: Option<&Arc<Message>>) -> bool {
        if self.slots.len() >= MAX_SLOTS {
            if let Some(old) = self.by_id.get(&doc.id).copied() {
                self.kill(old, true);
            }
            return false;
        }
        let mut entries: Vec<(u32, u8)> = Vec::with_capacity(doc.words.len());
        for (word, mask) in doc.words {
            let id = match self.lookup_word(&word) {
                Some(id) => id,
                None => match self.push_word(&word) {
                    PushWord::Added(id) => {
                        self.extra.insert(word.into(), id);
                        id
                    }
                    PushWord::Full => continue,
                    PushWord::OutOfMemory => {
                        if let Some(old) = self.by_id.get(&doc.id).copied() {
                            self.kill(old, true);
                        }
                        log::warn!("search: not enough memory to index a word; leaving document for later retry");
                        return false;
                    }
                },
            };
            entries.push((id, mask));
        }
        if let Some(old) = self.by_id.get(&doc.id).copied() {
            self.kill(old, true);
        }
        let slot = self.slots.len() as u32;
        let logs = self.logs();
        let mut p = Vec::new();
        if logs {
            p.reserve(16 + entries.len() * 4);
            p.extend_from_slice(&doc.id.to_le_bytes());
            p.extend_from_slice(&doc.fp.to_le_bytes());
            put_varint(&mut p, entries.len() as u64);
        }
        for (id, mask) in entries {
            if !self.push_posting(id, slot, mask) {
                self.add_dead_slot(doc.id, doc.fp);
                log::warn!("search: a word's posting can't be added; leaving document for later retry");
                return false;
            }
            if logs {
                put_varint(&mut p, u64::from(id));
                p.push(mask);
            }
        }
        if logs {
            record(&mut self.pending, DOC, &p);
        }
        self.add_slot(doc.id, doc.fp);
        if let Some(m) = seen {
            self.note_seen(m);
        }
        if self.should_merge_extra() {
            self.merge_extra();
        }
        if self.should_pack_postings() {
            self.pack_postings();
        }
        true
    }

    /// Take message `id` out.
    pub fn remove(&mut self, id: Id) {
        if let Some(slot) = self.by_id.get(&id).copied() {
            self.kill(slot, true);
        }
    }

    /// Whether so much was taken out that the file is worth writing again ([`Index::compact`]).
    pub fn wants_compacting(&self) -> bool {
        self.dead > 4096 && self.dead > self.by_id.len()
    }

    /// Write what changed to the file, at its end. A file that can't be written leaves the
    /// index in memory only (it is built again the next time).
    pub fn flush(&mut self) {
        let count = self.word_count();
        let from = self.new_words_from as usize;
        if from >= count && self.pending.is_empty() {
            return;
        }
        let Some(file) = self.file.clone().filter(|_| !self.broken) else {
            self.new_words_from = count as u32;
            self.pending.clear();
            return;
        };
        let new_count = count.saturating_sub(from);
        let mut out = Vec::with_capacity(self.pending.len() + new_count * 12 + 32);
        let mut start = from;
        while start < count {
            let end = start.saturating_add(16_384).min(count);
            let mut p = Vec::new();
            put_varint(&mut p, (end - start) as u64);
            for id in start..end {
                let w = self.word(id as u32);
                put_varint(&mut p, w.len() as u64);
                p.extend_from_slice(w.as_bytes());
            }
            record(&mut out, WORDS, &p);
            start = end;
        }
        out.extend_from_slice(&self.pending);
        self.new_words_from = count as u32;
        self.pending.clear();
        match kept_beside(&file, || append(&file, self.file_len, &out)) {
            Ok(None) => self.file = None,
            Ok(Some(len)) => self.file_len = len,
            Err(e) => {
                log::warn!("search: the word index can't be written ({e}); it is kept in memory this time");
                self.broken = true;
            }
        }
    }

    /// Write the whole index again, without what was taken out (renumbered), to a temporary file
    /// renamed over its own: what went is gone from the disk too.
    pub fn compact(&mut self) {
        // Renumber the slots that are alive.
        let mut map: Vec<u32> = Vec::with_capacity(self.slots.len());
        let mut slots: Vec<Slot> = Vec::with_capacity(self.by_id.len());
        for s in &self.slots {
            if s.alive {
                map.push(slots.len() as u32);
                slots.push(s.clone());
            } else {
                map.push(u32::MAX);
            }
        }
        // Merge any delta words so `self.order` visits every word in sorted order.
        self.merge_extra();
        // Each word's messages, renumbered; words no message holds any more go.
        let mut word_bytes = String::new();
        let mut word_ends: Vec<u32> = Vec::new();
        let mut slab: Vec<u8> = Vec::new();
        let mut slab_ranges: Vec<SlabSlice> = Vec::new();
        let mut overflow: HashMap<u32, Postings> = HashMap::new();
        let mut overflow_bytes = 0usize;
        let mut fresh = Postings::default();
        for &id in &self.order {
            fresh.bytes.clear();
            fresh.last = None;
            self.each_posting(id, |slot, mask| {
                if let Some(to) = map.get(slot as usize).copied().filter(|s| *s != u32::MAX) {
                    fresh.push(to, mask);
                }
            });
            if fresh.last.is_some() {
                let w = self.word(id);
                let Some(new_end) = word_bytes.len().checked_add(w.len()).and_then(|e| u32::try_from(e).ok()) else {
                    log::warn!("search: word arena exceeded u32 offset limit during compaction; keeping existing index");
                    self.broken = true;
                    return;
                };
                let Ok(new_id) = u32::try_from(word_ends.len()) else {
                    log::warn!("search: word count exceeded u32 during compaction; keeping existing index");
                    self.broken = true;
                    return;
                };
                if word_ends.try_reserve(1).is_err() || slab_ranges.try_reserve(1).is_err() || !try_push_str(&mut word_bytes, w) {
                    log::warn!("search: not enough memory for word arena during compaction; keeping existing index");
                    self.broken = true;
                    return;
                }
                let start = slab.len();
                let range = match (u32::try_from(fresh.bytes.len()).ok(), start.checked_add(fresh.bytes.len())) {
                    (Some(len), Some(_)) if try_extend_bytes(&mut slab, &fresh.bytes) => {
                        SlabSlice { start, len, last: fresh.last.unwrap_or(u32::MAX) }
                    }
                    _ => {
                        if overflow.try_reserve(1).is_err() {
                            log::warn!("search: not enough memory for overflow postings during compaction; keeping existing index");
                            self.broken = true;
                            return;
                        }
                        let moved = std::mem::take(&mut fresh);
                        overflow_bytes = overflow_bytes.saturating_add(moved.bytes.len());
                        overflow.insert(new_id, moved);
                        SlabSlice::EMPTY
                    }
                };
                word_ends.push(new_end);
                slab_ranges.push(range);
            }
        }
        let new_count = word_ends.len();
        self.by_id = slots.iter().enumerate().map(|(i, s)| (s.id, i as u32)).collect();
        self.slots = slots;
        self.word_bytes = word_bytes;
        self.word_ends = word_ends;
        self.order = (0..new_count as u32).collect();
        self.extra = BTreeMap::new();
        self.slab = slab;
        self.slab_ranges = slab_ranges;
        self.overflow = overflow;
        self.overflow_bytes = overflow_bytes;
        self.dead = 0;
        self.new_words_from = new_count as u32;
        self.pending.clear();
        self.shrink_arenas();
        let Some(file) = self.file.clone() else { return };
        match kept_beside(&file, || self.write_whole(&file)) {
            Ok(None) => self.file = None,
            Ok(Some(len)) => {
                self.file_len = len;
                self.broken = false;
            }
            Err(e) => {
                log::warn!("search: the word index can't be written ({e}); it is kept in memory this time");
                self.broken = true;
            }
        }
    }

    fn write_whole(&self, file: &Path) -> std::io::Result<u64> {
        let mut out = crate::store::AtomicFile::create(file)?;
        let mut len = HEADER_LEN;
        out.write_all(&header())?;
        let mut emit = |out: &mut crate::store::AtomicFile, kind: u8, p: &[u8]| -> std::io::Result<()> {
            let mut buf = Vec::with_capacity(p.len() + FRAME as usize);
            record(&mut buf, kind, p);
            len += buf.len() as u64;
            out.write_all(&buf)
        };
        // The words in the order of their numbers.
        let count = self.word_count();
        let mut start = 0;
        while start < count {
            let end = start.saturating_add(16_384).min(count);
            let mut p = Vec::new();
            put_varint(&mut p, (end - start) as u64);
            for id in start..end {
                let w = self.word(id as u32);
                put_varint(&mut p, w.len() as u64);
                p.extend_from_slice(w.as_bytes());
            }
            emit(&mut out, WORDS, &p)?;
            start = end;
        }
        for chunk in self.slots.chunks(CHUNK / 17) {
            let mut p = Vec::new();
            put_varint(&mut p, chunk.len() as u64);
            for s in chunk {
                p.extend_from_slice(&s.id.to_le_bytes());
                p.extend_from_slice(&s.fp.to_le_bytes());
                p.push(u8::from(s.alive));
            }
            emit(&mut out, SLOTS, &p)?;
        }
        let mut p = Vec::new();
        let mut n = 0u64;
        let mut body = Vec::new();
        for (idx, range) in self.slab_ranges.iter().enumerate() {
            let id = idx as u32;
            let base = if range.len > 0 {
                let end = range.start.saturating_add(range.len as usize);
                self.slab.get(range.start..end).unwrap_or(&[])
            } else {
                &[]
            };
            let ov = self.overflow.get(&id).map_or(&[][..], |o| o.bytes.as_slice());
            let total_len = base.len().saturating_add(ov.len());
            put_varint(&mut body, u64::from(id));
            put_varint(&mut body, total_len as u64);
            body.extend_from_slice(base);
            body.extend_from_slice(ov);
            n += 1;
            if body.len() >= CHUNK {
                put_varint(&mut p, n);
                p.append(&mut body);
                emit(&mut out, POSTINGS, &p)?;
                p.clear();
                n = 0;
            }
        }
        if n > 0 {
            put_varint(&mut p, n);
            p.append(&mut body);
            emit(&mut out, POSTINGS, &p)?;
        }
        out.commit()?;
        Ok(len)
    }
}

fn header() -> [u8; HEADER_LEN as usize] {
    let mut h = [0u8; HEADER_LEN as usize];
    for (o, b) in h.iter_mut().zip(MAGIC.iter().chain(&VERSION.to_le_bytes())) {
        *o = *b;
    }
    h
}

fn record(out: &mut Vec<u8>, kind: u8, payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.push(kind);
    out.extend_from_slice(payload);
    out.extend_from_slice(&checksum(kind, payload).to_le_bytes());
}

/// Write the word index `file` with `write`, unless its mailbox is an encrypted one, which keeps its
/// index in memory alone (`None`: the words would be there in the clear). Asked at each writing, for
/// a mailbox is encrypted while its index is in use.
fn kept_beside<T>(file: &Path, write: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<Option<T>> {
    crate::store::while_form_stays(|| if crate::store::keeps_words(file) { write().map(Some) } else { Ok(None) })
}

/// Append `bytes` to `file` after its first `len` bytes (what follows them, a record cut short,
/// goes), creating it with its header when it isn't there. Returns its length now.
fn append(file: &Path, len: u64, bytes: &[u8]) -> std::io::Result<u64> {
    let (mut f, len) = if len < HEADER_LEN {
        let _ = std::fs::remove_file(file);
        let mut f = crate::store::create_private(file)?;
        f.write_all(&header())?;
        (f, HEADER_LEN)
    } else {
        let f = crate::store::open_single(file, |o| o.write(true))?;
        f.set_len(len)?;
        (f, len)
    };
    std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(len))?;
    f.write_all(bytes)?;
    Ok(len + bytes.len() as u64)
}

// ---- a session's word index ----

/// Messages a search reads into the index itself, rather than leave them to the background: a
/// few mails that came since, not a whole account's download.
pub const READ_NOW_MOST: usize = 2_000;

/// Most HTML of bodies whose shown text isn't remembered read into the index itself at once
/// (bytes, each look counting once, `mailcraft_model::shown::ShownBudget`): a sender can make one
/// body cost a third of a second to read, and a search waits on these. The rest is read in the
/// background, and searched meanwhile as without an index (within the search's own budget).
pub const READ_NOW_WORK: u64 = 16 << 20;

/// Messages the background reads between two looks at whether it should stop, and two writes to
/// the file.
const BATCH: usize = 256;

/// The word index of the mailbox file a session keeps its mailbox in, kept in step with the
/// mailbox ([`Words::in_step`]). Its file is read, and the messages it hasn't got are read into
/// it, on a thread of its own ([`Words::open`]): nothing the window does waits for that. Dropped,
/// it stops the thread at the next message (what was read by then is in the file, and the rest
/// is read the next time).
pub struct Words {
    mailbox: PathBuf,
    // The target the worker uses even if the mailbox was opened through a retargeted link.
    worker_mailbox: PathBuf,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The accounts of the mailbox when it was last brought in step: one gone since takes its
    /// words off the disk at once.
    accounts: Vec<Id>,
    /// Brought in step since its file was read: mail gone before that (removed where no index
    /// is kept, as by `mailcraft-cli`) takes its words off the disk at the first step (#325).
    stepped: bool,
    /// Messages the last [`Words::in_step`] left out of the index (for the background to read).
    left: usize,
    /// The chunks of the mailbox's messages (`Messages::chunks`) whose every message the index
    /// was found to hold as it is, at the last [`Words::in_step`], and how many of them go on the
    /// disk: one unchanged since isn't looked into again (#2594: a search brings the index in
    /// step at each key, and looked at every message each time).
    held: ChunkFollower<usize>,
    /// The archive accounts when `held` was found, whose mail doesn't go on the disk
    /// ([`on_disk`]): other ones, and every chunk is looked into again.
    archives: Vec<Id>,
}

struct Shared {
    /// `None` until the file has been read.
    index: std::sync::Mutex<Option<Index>>,
    /// The background's progress through the messages it was given.
    done: AtomicUsize,
    total: AtomicUsize,
    /// The background is reading (its file, or messages).
    building: AtomicBool,
    /// Stop at the next index record or message.
    cancel: AtomicBool,
    /// Counts the times the background finished: what was searched before may be answered
    /// otherwise now.
    finished: AtomicU64,
    /// The messages the background wrote into the index since the last [`Words::in_step`],
    /// each as it had it when it was given it: their chunks are looked into again (#3019
    /// review: the mailbox can have gone back meanwhile to what the index held, and a step found
    /// that held). Locked only with `index` held.
    written: std::sync::Mutex<Vec<Id>>,
}

/// What [`Words::in_step`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InStep {
    /// Messages read into the index.
    pub read: usize,
    /// Messages taken out (gone from the mailbox, or changed and not read again yet).
    pub removed: usize,
    /// Messages the index hasn't got as they are now (being read in the background).
    pub left: usize,
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The text of `m`'s body the index reads, from memory or from the content folder beside the
/// mailbox file ([`body_text`]).
fn text_of(m: &Message, reader: &crate::store::Reader) -> String {
    body_text(m, &|r| reader.read(r))
}

/// The words the sender hid in `m`, from memory or from the content folder.
fn hidden_of(m: &Message, reader: &crate::store::Reader) -> String {
    match m.kept.as_deref().and_then(|k| k.hidden).filter(|_| m.hidden_text.is_empty()) {
        Some(r) => reader.read(&r).map(|b| crate::store::text_of_bytes(&b)).unwrap_or_default(),
        None => m.hidden_text.clone(),
    }
}

impl Words {
    /// The word index of the mailbox file at `mailbox`, read from beside it in the background,
    /// and then `messages` it hasn't got as they are read into it, newest first. A file that
    /// can't be used is thrown away and the index starts empty.
    pub fn open(mailbox: &Path, messages: Vec<Arc<Message>>) -> Words {
        let shared = Arc::new(Shared {
            index: std::sync::Mutex::new(None),
            done: AtomicUsize::new(0),
            total: AtomicUsize::new(messages.len()),
            building: AtomicBool::new(true),
            cancel: AtomicBool::new(false),
            finished: AtomicU64::new(0),
            written: std::sync::Mutex::new(Vec::new()),
        });
        // Not complete until it has been brought in step with the mailbox as it is once read.
        let worker_mailbox = crate::store::settled_at(mailbox);
        let mut words = Words {
            mailbox: mailbox.to_path_buf(),
            worker_mailbox,
            shared,
            thread: None,
            accounts: Vec::new(),
            stepped: false,
            left: 1,
            held: ChunkFollower::default(),
            archives: Vec::new(),
        };
        words.build(messages, true);
        words
    }

    /// Read `messages` into the index on the background's thread (its file first, `open`).
    fn build(&mut self, messages: Vec<Arc<Message>>, open: bool) {
        let shared = self.shared.clone();
        let mailbox = self.worker_mailbox.clone();
        shared.done.store(0, Ordering::Relaxed);
        shared.total.store(messages.len(), Ordering::Relaxed);
        shared.building.store(true, Ordering::Relaxed);
        let work = move || {
            build(&shared, &mailbox, messages, open);
            shared.building.store(false, Ordering::Relaxed);
            shared.finished.fetch_add(1, Ordering::Relaxed);
        };
        match std::thread::Builder::new().name("word index".into()).spawn(work) {
            Ok(thread) => self.thread = Some(thread),
            Err(e) => {
                // No thread to be had: the index is read here, at the next search.
                log::warn!("search: the word index can't be built in the background ({e})");
                let file = crate::store::words_file(&self.worker_mailbox);
                let mut index = lock(&self.shared.index);
                if index.is_none() {
                    *index = open_or_new(&file, &self.shared.cancel);
                }
                self.shared.building.store(false, Ordering::Relaxed);
            }
        }
    }

    /// The mailbox file it is the index of.
    pub fn mailbox(&self) -> &Path {
        &self.mailbox
    }

    pub(crate) fn worker_mailbox(&self) -> &Path {
        &self.worker_mailbox
    }

    /// The index, while nothing else changes it; `None` while its file is being read.
    pub fn lock(&self) -> std::sync::MutexGuard<'_, Option<Index>> {
        lock(&self.shared.index)
    }

    /// Whether the background is reading the file or messages.
    pub fn building(&self) -> bool {
        self.shared.building.load(Ordering::Relaxed)
    }

    /// While the background reads messages: how many of how many it has got through.
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.building().then(|| (self.shared.done.load(Ordering::Relaxed), self.shared.total.load(Ordering::Relaxed)))
    }

    /// Counts the times the background finished.
    pub fn finished(&self) -> u64 {
        self.shared.finished.load(Ordering::Relaxed)
    }

    /// Whether the index holds every message of the mailbox as it was when it was last brought
    /// in step, with nothing being read.
    pub fn complete(&self) -> bool {
        !self.building() && self.left == 0 && self.lock().is_some()
    }

    /// Ask the worker to stop without joining it.
    pub(crate) fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn worker_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }

    /// Wait for the background to finish (tests, and the bench).
    pub fn wait(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Whether an account of the mailbox it was last brought in step with is gone from `mb`.
    pub fn account_gone(&self, mb: &Mailbox) -> bool {
        self.accounts.iter().any(|a| mb.account(*a).is_none())
    }

    /// Bring the index in step with `mb`: a message it hasn't got, or has otherwise than it is
    /// now, is read into it (its text through `read` when it is kept on disk), and one that is
    /// gone from `mb` is taken out. What a command did, an undo, mail that arrived, all come out
    /// the same: the index follows the mailbox as it is, not the way it got there. An account
    /// gone since the last time has its words taken off the disk at once ([`Index::compact`]).
    ///
    /// While the background is reading, or when more than [`READ_NOW_MOST`] messages are to be
    /// read (a whole account downloaded), they are left out of the index (taken out, if it had
    /// them otherwise) for the background, and counted in [`InStep::left`]: a search reads those
    /// itself, as it would without an index.
    pub fn in_step(&mut self, mb: &Mailbox, read: &dyn Fn(&Message, &mut ShownBudget<'_>) -> Option<String>) -> InStep {
        let gone_account = self.account_gone(mb);
        self.accounts = mb.accounts.iter().map(|a| a.id).collect();
        let mut out = InStep::default();
        let building = self.building();
        let mut later: Vec<Arc<Message>> = Vec::new();
        {
            let mut guard = lock(&self.shared.index);
            let Some(index) = guard.as_mut() else {
                self.left = mb.messages.len();
                out.left = self.left;
                return out;
            };
            let first = !self.stepped;
            self.stepped = true;
            let mut went = false;
            let mut left: Vec<(&Arc<Message>, u64)> = Vec::new();
            let archives: Vec<Id> = mb.accounts.iter().filter(|a| a.is_archive()).map(|a| a.id).collect();
            if first || archives != self.archives {
                self.held.clear();
                self.archives = archives;
            }
            // What the background wrote since, as it had it: not known to be as it is now.
            for id in std::mem::take(&mut *lock(&self.shared.written)) {
                self.held.look_again(id);
            }
            let step = self.held.step(&mb.messages);
            let mut held: usize = self.held.values().sum();
            for ChangedChunk { chunk, .. } in step.changed {
                let (mut here, mut all) = (0, true);
                for m in chunk.values().filter(|m| on_disk(mb, m)) {
                    if index.seen(m) {
                        here += 1;
                        continue;
                    }
                    let fp = fingerprint(m);
                    if index.current(m.id, fp) {
                        index.note_seen(m);
                        here += 1;
                    } else {
                        all = false;
                        left.push((m, fp));
                    }
                }
                held += here;
                // (One that isn't held whole is looked into again at the next step.)
                if all {
                    self.held.keep(chunk, here);
                }
            }
            if index.len() > held {
                // (Gone, or of an online archive, whose words never go on the disk.)
                let gone: Vec<Id> = index.ids().filter(|id| !mb.messages.get(id).is_some_and(|m| on_disk(mb, m))).collect();
                went = !gone.is_empty();
                out.removed += gone.len();
                for id in gone {
                    index.remove(id);
                }
            }
            if building || left.len() > READ_NOW_MOST {
                for (m, _) in &left {
                    if index.slot_of(m.id).is_some() {
                        index.remove(m.id);
                        out.removed += 1;
                    }
                }
                out.left = left.len();
                if !building {
                    later = left.into_iter().map(|(m, _)| m.clone()).collect();
                }
            } else {
                let mut budget = ShownBudget::of(READ_NOW_WORK);
                for (m, fp) in left {
                    // What the sender hid, kept on disk, is read by the background beside the text.
                    if m.kept.as_deref().is_some_and(|k| k.hidden.is_some()) && m.hidden_text.is_empty() {
                        later.push(m.clone());
                        out.left += 1;
                        continue;
                    }
                    // Past the budget, left to the background (and out of the index meanwhile).
                    let text = if body_on_disk(m) {
                        read(m, &mut budget).map(std::borrow::Cow::Owned)
                    } else {
                        m.shown_within(&mut budget).map(|shown| shown.text)
                    };
                    let Some(text) = text else {
                        if index.slot_of(m.id).is_some() {
                            index.remove(m.id);
                            out.removed += 1;
                        }
                        later.push(m.clone());
                        out.left += 1;
                        continue;
                    };
                    let had_slot = index.slot_of(m.id).is_some();
                    if index.try_insert(Doc::with_fingerprint(m, &text, fp), Some(m)) {
                        out.read += 1;
                    } else {
                        if had_slot {
                            out.removed += 1;
                        }
                        out.left += 1;
                    }
                }
            }
            // Mail gone while the file was closed: its words leave the disk now, as an account
            // removed here does, not only once enough has been taken out.
            if gone_account || (first && went) || index.wants_compacting() {
                index.compact();
            } else {
                index.flush();
            }
        }
        if !later.is_empty() {
            self.wait();
            self.build(later, false);
        }
        self.left = out.left;
        out
    }
}

/// Whether the words of `m` may go into the index on the disk: not those of an online archive's
/// mail, of which nothing is kept on this computer (#1818, #1834 review). A search finds that mail
/// in memory, as it finds any message the index hasn't got.
pub fn on_disk(mb: &Mailbox, m: &Message) -> bool {
    !mb.account(m.account).is_some_and(mailcraft_model::Account::is_archive)
}

impl Drop for Words {
    fn drop(&mut self) {
        self.cancel();
        self.wait();
    }
}

/// The index in `file`, or an empty one in its place when it can't be used.
fn open_or_new(file: &Path, cancel: &AtomicBool) -> Option<Index> {
    let active = || !cancel.load(Ordering::Relaxed);
    // An encrypted mailbox's index is built anew in memory each time it opens.
    if !crate::store::keeps_words(file) {
        return active().then(|| Index::new(None));
    }
    match Index::open_while(file, &active) {
        Ok(index) => index,
        Err(why) if active() => {
            log::info!("search: the mailbox's word index is built again: {why}");
            // (Asked again: reading it may have taken a while, and another's may be there by now.)
            if crate::store::keeps_words(file) {
                let _ = std::fs::remove_file(file);
            }
            Some(Index::new(Some(file.to_path_buf())))
        }
        Err(_) => None,
    }
}

/// The background's work: the file read (`open`), then each of `messages` the index hasn't got as
/// it is read into it, newest first, a batch at a time. Only one body is in memory at a time, and
/// the content cache is left alone.
fn build(shared: &Shared, mailbox: &Path, mut messages: Vec<Arc<Message>>, open: bool) {
    if open {
        let Some(index) = open_or_new(&crate::store::words_file(mailbox), &shared.cancel) else { return };
        *lock(&shared.index) = Some(index);
    }
    if shared.cancel.load(Ordering::Relaxed) {
        return;
    }
    messages.sort_by_key(|m| std::cmp::Reverse((crate::list::when(m), m.id)));
    let reader = crate::store::Reader::new(mailbox);
    let mut rest = messages.into_iter();
    loop {
        if shared.cancel.load(Ordering::Relaxed) {
            break;
        }
        let batch: Vec<Arc<Message>> = rest.by_ref().take(BATCH).collect();
        if batch.is_empty() {
            break;
        }
        let n = batch.len();
        let marked: Vec<(Arc<Message>, u64)> = batch
            .into_iter()
            .map(|m| {
                let fp = fingerprint(&m);
                (m, fp)
            })
            .collect();
        // Which of them the index has as they are (a file read back), looked at in one go.
        let wanted: Vec<(Arc<Message>, u64)> = {
            let mut guard = lock(&shared.index);
            let Some(index) = guard.as_mut() else { break };
            marked
                .into_iter()
                .filter(|(m, fp)| {
                    let have = index.current(m.id, *fp);
                    if have {
                        index.note_seen(m);
                    }
                    !have
                })
                .collect()
        };
        let mut docs = Vec::with_capacity(wanted.len());
        for (m, fp) in wanted {
            if shared.cancel.load(Ordering::Relaxed) {
                break;
            }
            docs.push((Doc::with_hidden(&m, &text_of(&m, &reader), &hidden_of(&m, &reader), fp), m));
        }
        {
            let mut guard = lock(&shared.index);
            let Some(index) = guard.as_mut() else { break };
            let mut written = lock(&shared.written);
            for (doc, m) in docs {
                written.push(m.id);
                index.insert(doc, Some(&m));
            }
            drop(written);
            index.flush();
        }
        shared.done.fetch_add(n, Ordering::Relaxed);
    }
    let mut guard = lock(&shared.index);
    if let Some(index) = guard.as_mut()
        && !shared.cancel.load(Ordering::Relaxed)
    {
        if index.wants_compacting() {
            index.compact();
        } else {
            index.finish_build();
        }
    }
}

/// Remove the word index kept beside the mailbox file at `mailbox`, as a wipe of the mailbox
/// does (#177).
pub fn remove(mailbox: &Path) -> std::io::Result<()> {
    let file = crate::store::place_of(mailbox).map_err(std::io::Error::other)?;
    match std::fs::remove_file(crate::store::words_file_at(&file)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
#[path = "words_follow_tests.rs"]
mod follow_tests;

#[cfg(test)]
#[path = "words_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "words_step_tests.rs"]
mod step_tests;

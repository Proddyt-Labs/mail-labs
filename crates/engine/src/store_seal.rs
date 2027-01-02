// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The keys and the cipher of a mailbox its owner chose to have encrypted on this computer.
//!
//! Off unless the owner turns it on ([`super::convert`]). An encrypted mailbox has the same parts
//! as any other, each sealed:
//!
//! ```text
//! mailbox.mailcraft             the log of records (store_index.rs), its header in the clear and
//!                               each record's payload encrypted
//! mailbox.mailcraft.sealed/     the content: one sealed file per body or attachment, and the
//!                               packs of header blocks (store_pack.rs), each block sealed
//! mailbox.mailcraft.sealed-dav/ calendar and contact documents (dav_raw.rs), sealed
//! ```
//!
//! ```text
//! header   16 bytes  "MailCraft sealed" (crate::io::SEALED_MAGIC): begins as every file of ours
//!                    does, so a MailCraft from before it says a newer one wrote it, and leaves it
//!           4 bytes  this sealing's version, little-endian: 1
//!           4 bytes  the format number of the log inside (index::VERSION)
//!          16 bytes  the mailbox's id: random, made when it was encrypted; the credential store's
//!                    entry of its key is named by it
//!          16 bytes  this file's id: random, new each time the file is written whole
//!          32 bytes  the salt of the first segment
//!          32 bytes  HMAC-SHA-256 of all before it, under a key from the mailbox's key: tells a
//!                    key that isn't this mailbox's before anything else is read
//! ```
//!
//! - **One key a mailbox** ([`MailboxKey`]): 256 random bits. It is never used itself: HKDF-SHA-256
//!   makes from it, with a random 256-bit salt each time, a key for one content file, one header
//!   block, one document, or one *segment* of the log (the whole rewrite, and then each save
//!   appended). Everything is sealed with AES-256-GCM.
//! - **No nonce is ever used twice:** a key made for one piece seals one piece. In a segment the
//!   nonce is the record's number in it, and a segment is written once, by one save: an append
//!   after a crash, after the file was cut back, or to a copy of the mailbox begins a segment
//!   with a new salt, and so a new key.
//! - **Everything has its place:** what a piece is, its length, and where it belongs (the name it
//!   is kept under, its pack and offset) are authenticated with it. A segment's key also depends on
//!   the file's id, its number and every segment before it, and a record's place in it is its
//!   nonce: a record or a save moved, swapped, left out from the middle or brought from another
//!   file doesn't decrypt. What can't be told is a file cut back to the end of an earlier save, or
//!   an older copy put back whole: no file can say by itself that it is the newest.
//! - **Names say nothing:** a content file is named by HMAC-SHA-256 of what a plain mailbox names it
//!   by, so nobody without the key can tell whether the mailbox has a file they know. How many
//!   pieces there are, how long each is and when it was written can still be seen.
//!
//! The key comes from the host ([`super::unlock`]): the engine reads no credential store. What is
//! kept here is what was made from it, by mailbox, for as long as the program runs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use ring::{aead, digest, hkdf, hmac};
use zeroize::Zeroizing;

pub use crate::io::SEALED_MAGIC as MAGIC;

/// This sealing's version.
pub const VERSION: u32 = 1;

/// Bytes before the first record of a sealed mailbox file.
pub const HEADER_LEN: u64 = 120;

/// What sealing one piece on its own adds to it: its salt and its tag.
pub const EXTRA: u64 = SALT as u64 + TAG as u64;

const SALT: usize = 32;
const TAG: usize = 16;

/// Goes into everything made from a mailbox's key: this use of it and no other.
const LABEL: &[u8] = b"MailCraft sealed mailbox 1";

/// The end of a sealed content folder's name (`<file>.sealed`).
pub const FOLDER: &str = ".sealed";

/// What a program that has no key for a mailbox says of it.
pub const LOCKED: &str = "this mailbox is encrypted, and its key isn't available; enter its recovery key to open it";

/// What a key that isn't the mailbox's is told by.
pub const WRONG_KEY: &str = "that isn't the key of this mailbox (or the beginning of its file is damaged)";

fn no_random<E>(_: E) -> std::io::Error {
    std::io::Error::other("this computer gave no random numbers")
}

/// `N` random bytes from the system.
pub(super) fn random<const N: usize>() -> std::io::Result<[u8; N]>
where
    [u8; N]: ring::rand::RandomlyConstructable,
{
    ring::rand::generate(&ring::rand::SystemRandom::new()).map(ring::rand::Random::expose).map_err(no_random)
}

// ---- the key ----

/// The random id of an encrypted mailbox, in the clear at the beginning of its file: what a host
/// names the mailbox's key by. It says nothing of the key or the mail.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MailboxId([u8; 16]);

impl MailboxId {
    pub fn random() -> std::io::Result<MailboxId> {
        random().map(MailboxId)
    }

    /// The id [`MailboxId::hex`] writes so.
    pub fn parse(hex: &str) -> Option<MailboxId> {
        let mut id = [0u8; 16];
        if hex.len() != 32 {
            return None;
        }
        for (n, byte) in id.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hex.get(n * 2..n * 2 + 2)?, 16).ok()?;
        }
        Some(MailboxId(id))
    }

    /// 32 lowercase hex digits.
    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl std::fmt::Debug for MailboxId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.hex())
    }
}

/// The key of an encrypted mailbox. Overwritten when dropped, and never shown but by
/// [`MailboxKey::recovery`].
#[derive(Clone)]
pub struct MailboxKey(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for MailboxKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MailboxKey(..)")
    }
}

/// The digits of a recovery key: no I, L, O or U, which are read as others or make words.
const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Bytes a recovery key says: the key and its check.
const RECOVERY_BYTES: usize = 32 + 3;

/// Digits of a recovery key, five bits each.
const RECOVERY_DIGITS: usize = RECOVERY_BYTES * 8 / 5;

/// Digits in each group of a recovery key.
const GROUP: usize = 4;

/// Groups in a recovery key.
pub const RECOVERY_GROUPS: usize = RECOVERY_DIGITS / GROUP;

/// What is wrong with a recovery key as it was typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadRecovery {
    /// So many digits, not [`RECOVERY_GROUPS`] groups of four.
    Length(usize),
    /// Something in it is no digit of a recovery key.
    Digit,
    /// Its digits don't agree with each other: one was mistyped.
    Check,
}

impl std::fmt::Display for BadRecovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BadRecovery::Length(n) => write!(f, "a recovery key has {RECOVERY_DIGITS} letters and digits; this has {n}"),
            BadRecovery::Digit => f.write_str("a recovery key has only letters and digits, in groups of four"),
            BadRecovery::Check => f.write_str("that isn't a recovery key as MailCraft writes them: look for a mistyped letter or digit"),
        }
    }
}

impl MailboxKey {
    pub fn random() -> std::io::Result<MailboxKey> {
        let mut key = Zeroizing::new([0u8; 32]);
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), key.as_mut_slice()).map_err(no_random)?;
        Ok(MailboxKey(key))
    }

    fn check(key: &[u8; 32]) -> [u8; 3] {
        let mut ctx = digest::Context::new(&digest::SHA256);
        ctx.update(b"MailCraft recovery key");
        ctx.update(key);
        let sum = ctx.finish();
        let mut out = [0u8; 3];
        for (o, b) in out.iter_mut().zip(sum.as_ref()) {
            *o = *b;
        }
        out
    }

    /// The key as its owner writes it down: 14 groups of four digits and letters, the last of them a
    /// check of the others.
    pub fn recovery(&self) -> Zeroizing<String> {
        let mut out = Zeroizing::new(String::with_capacity(RECOVERY_DIGITS + RECOVERY_GROUPS));
        let (mut bits, mut held, mut n) = (0u32, 0u32, 0usize);
        for b in self.0.iter().chain(&MailboxKey::check(&self.0)) {
            bits = (bits << 8) | u32::from(*b);
            held += 8;
            while held >= 5 {
                held -= 5;
                if n > 0 && n.is_multiple_of(GROUP) {
                    out.push('-');
                }
                out.push(DIGITS.get((bits >> held) as usize & 31).map_or('0', |d| char::from(*d)));
                n += 1;
            }
            // (No more than what is held stays.)
            bits &= (1 << held) - 1;
        }
        out
    }

    /// The key a recovery key says, however it is grouped, in either case, with the letters its
    /// digits are taken for.
    pub fn from_recovery(text: &str) -> Result<MailboxKey, BadRecovery> {
        let digits = || text.chars().filter(|c| !c.is_whitespace() && *c != '-');
        let count = digits().count();
        if count != RECOVERY_DIGITS {
            return Err(BadRecovery::Length(count));
        }
        let mut all = Zeroizing::new([0u8; RECOVERY_BYTES]);
        let (mut bits, mut held) = (0u32, 0u32);
        let mut to = all.iter_mut();
        for c in digits() {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let value = DIGITS.iter().position(|d| char::from(*d) == c).ok_or(BadRecovery::Digit)?;
            bits = (bits << 5) | value as u32;
            held += 5;
            if held >= 8 {
                held -= 8;
                if let Some(slot) = to.next() {
                    *slot = (bits >> held) as u8;
                }
                bits &= (1 << held) - 1;
            }
        }
        let mut key = Zeroizing::new([0u8; 32]);
        for (o, b) in key.iter_mut().zip(all.iter()) {
            *o = *b;
        }
        if all.get(32..) != Some(&MailboxKey::check(&key)[..]) {
            return Err(BadRecovery::Check);
        }
        Ok(MailboxKey(key))
    }

    /// Whether `typed` is group `n` (from 1) of the recovery key: what an owner types back to show
    /// they have it.
    pub fn has_group(&self, n: usize, typed: &str) -> bool {
        let typed: String = typed.trim().to_ascii_uppercase();
        n.checked_sub(1).and_then(|i| self.recovery().split('-').nth(i).map(|group| group == typed)).unwrap_or(false)
    }
}

/// Where a host finds the keys of encrypted mailboxes (the desktop: the system's credential store).
pub trait MailboxKeys: Send + Sync {
    /// The key of the mailbox `id`: `None` when there is none; an error says why it couldn't be
    /// looked for (a locked store), without anything of a key.
    fn key(&self, id: &MailboxId) -> Result<Option<MailboxKey>, String>;
}

// ---- what is made from it ----

/// What a sealed piece is: a piece of one kind is never taken for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A body or an attachment, a file of its own.
    Content,
    /// A header block in a pack.
    Block,
    /// A calendar's or an address book's document.
    Document,
}

impl Role {
    fn label(self) -> &'static [u8] {
        match self {
            Role::Content => b"content",
            Role::Block => b"block",
            Role::Document => b"document",
        }
    }
}

/// What seals and opens the pieces of one mailbox: made from its key, which isn't kept in it.
pub struct Vault {
    id: MailboxId,
    /// Makes the key of each piece and segment.
    keys: hkdf::Prk,
    names: hmac::Key,
    headers: hmac::Key,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Vault({})", self.id.hex())
    }
}

fn sealing_failed<E>(_: E) -> std::io::Error {
    std::io::Error::other("it couldn't be encrypted")
}

impl Vault {
    pub fn new(id: MailboxId, key: &MailboxKey) -> std::io::Result<Vault> {
        let keys = hkdf::Salt::new(hkdf::HKDF_SHA256, &id.0).extract(key.0.as_slice());
        let mac = |what: &[u8]| keys.expand(&[LABEL, what], hmac::HMAC_SHA256).map(hmac::Key::from).map_err(sealing_failed);
        Ok(Vault { id, names: mac(b"names")?, headers: mac(b"header")?, keys })
    }

    pub fn id(&self) -> MailboxId {
        self.id
    }

    /// The name a piece named `digest` in the clear has on disk.
    pub fn name(&self, role: Role, digest: &[u8; 32]) -> [u8; 32] {
        let mut ctx = hmac::Context::with_key(&self.names);
        ctx.update(role.label());
        ctx.update(&[0]);
        ctx.update(digest);
        let mut out = [0u8; 32];
        for (o, b) in out.iter_mut().zip(ctx.sign().as_ref()) {
            *o = *b;
        }
        out
    }

    /// A key of its own for what `info` says.
    fn key(&self, info: &[&[u8]]) -> std::io::Result<aead::LessSafeKey> {
        let okm = self.keys.expand(info, &aead::AES_256_GCM).map_err(sealing_failed)?;
        Ok(aead::LessSafeKey::new(aead::UnboundKey::from(okm)))
    }

    fn piece_key(&self, role: Role, salt: &[u8]) -> std::io::Result<aead::LessSafeKey> {
        self.key(&[LABEL, b"piece", role.label(), &[0], salt])
    }

    fn piece_aad(role: Role, len: u64, place: &[u8]) -> Vec<u8> {
        let mut aad = Vec::with_capacity(LABEL.len() + 24 + place.len());
        aad.extend_from_slice(LABEL);
        aad.extend_from_slice(role.label());
        aad.push(0);
        aad.extend_from_slice(&len.to_le_bytes());
        aad.extend_from_slice(place);
        aad
    }

    /// `bytes` sealed on their own, for the one `place` they belong in: salt, ciphertext, tag
    /// ([`EXTRA`] more than they are).
    pub fn seal(&self, role: Role, place: &[u8], bytes: &[u8]) -> std::io::Result<Vec<u8>> {
        let salt: [u8; SALT] = random()?;
        let key = self.piece_key(role, &salt)?;
        let mut out = Vec::new();
        out.try_reserve_exact(bytes.len().saturating_add(SALT + TAG)).map_err(|_| std::io::Error::other("not enough memory to encrypt it"))?;
        out.extend_from_slice(&salt);
        out.extend_from_slice(bytes);
        let aad = Vault::piece_aad(role, bytes.len() as u64, place);
        let body = out.get_mut(SALT..).unwrap_or_default();
        // (The key is this piece's alone, so its one nonce is 0.)
        let tag = key.seal_in_place_separate_tag(nonce(0), aead::Aad::from(aad), body).map_err(sealing_failed)?;
        out.extend_from_slice(tag.as_ref());
        Ok(out)
    }

    /// What [`Vault::seal`] was given for `place`, or nothing for anything else.
    pub fn open(&self, role: Role, place: &[u8], mut stored: Vec<u8>) -> Option<Vec<u8>> {
        let len = stored.len().checked_sub(SALT + TAG)?;
        let key = self.piece_key(role, stored.get(..SALT)?).ok()?;
        let aad = Vault::piece_aad(role, len as u64, place);
        let opened = key.open_within(nonce(0), aead::Aad::from(aad), &mut stored, SALT..).ok()?.len();
        stored.truncate(opened);
        (opened == len).then_some(stored)
    }

    // ---- the log ----

    /// The header of a new file, its first segment and what its next one follows.
    pub fn new_file(&self, inner: u32) -> std::io::Result<(Vec<u8>, Segment, Chain)> {
        let (file, salt): ([u8; 16], [u8; SALT]) = (random()?, random()?);
        let mut head = Vec::with_capacity(HEADER_LEN as usize);
        head.extend_from_slice(MAGIC);
        head.extend_from_slice(&VERSION.to_le_bytes());
        head.extend_from_slice(&inner.to_le_bytes());
        head.extend_from_slice(&self.id.0);
        head.extend_from_slice(&file);
        head.extend_from_slice(&salt);
        let mac = hmac::sign(&self.headers, &head);
        head.extend_from_slice(mac.as_ref());
        let (segment, chain) = self.next_segment(&Chain::new(file), &salt)?;
        Ok((head, segment, chain))
    }

    /// The first segment of the file `head` begins, if this is its key and it is whole.
    pub fn first_segment(&self, head: &Header) -> Result<(Segment, Chain), String> {
        if !self.fits(head) {
            return Err(WRONG_KEY.into());
        }
        self.next_segment(&Chain::new(head.file), &head.salt).map_err(|e| e.to_string())
    }

    /// Whether this is the key of the file `head` begins.
    pub fn fits(&self, head: &Header) -> bool {
        head.id == self.id && hmac::verify(&self.headers, &head.said, &head.mac).is_ok()
    }

    /// The segment that follows `chain`, sealed under a key of its own made with `salt`.
    pub fn next_segment(&self, chain: &Chain, salt: &[u8; SALT]) -> std::io::Result<(Segment, Chain)> {
        let key = self.key(&[LABEL, b"log", &chain.file, &chain.next.to_le_bytes(), &chain.before, salt])?;
        let mut ctx = digest::Context::new(&digest::SHA256);
        ctx.update(&chain.before);
        ctx.update(salt);
        let mut before = [0u8; 32];
        for (o, b) in before.iter_mut().zip(ctx.finish().as_ref()) {
            *o = *b;
        }
        let next = chain.next.checked_add(1).ok_or_else(|| std::io::Error::other("the mailbox file holds too many saves"))?;
        Ok((Segment { key, n: 0 }, Chain { file: chain.file, next, before }))
    }

    /// A new segment to append after `chain`, and its salt.
    pub fn new_segment(&self, chain: &Chain) -> std::io::Result<([u8; SALT], Segment, Chain)> {
        let salt: [u8; SALT] = random()?;
        let (segment, chain) = self.next_segment(chain, &salt)?;
        Ok((salt, segment, chain))
    }
}

fn nonce(n: u64) -> aead::Nonce {
    let mut out = [0u8; aead::NONCE_LEN];
    for (o, b) in out.iter_mut().skip(4).zip(n.to_be_bytes()) {
        *o = b;
    }
    aead::Nonce::assume_unique_for_key(out)
}

/// The beginning of a sealed mailbox file, in the clear: read, not yet checked.
#[derive(Clone)]
pub struct Header {
    pub id: MailboxId,
    /// The format number of the log inside.
    pub inner: u32,
    file: [u8; 16],
    salt: [u8; SALT],
    said: Vec<u8>,
    mac: Vec<u8>,
}

impl Header {
    /// From a file's first [`HEADER_LEN`] bytes: `None` when it isn't a sealed mailbox file.
    pub fn read(bytes: &[u8]) -> Option<Result<Header, String>> {
        if !bytes.starts_with(MAGIC) {
            return None;
        }
        let number = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
        let damaged = || "this mailbox file is damaged (its header)".to_string();
        match number(16) {
            Some(VERSION) => {}
            Some(newer) if newer > VERSION => return Some(Err(crate::io::NEWER.into())),
            _ => return Some(Err(damaged())),
        }
        let read = || {
            Some(Header {
                inner: number(20)?,
                id: MailboxId(bytes.get(24..40)?.try_into().ok()?),
                file: bytes.get(40..56)?.try_into().ok()?,
                salt: bytes.get(56..88)?.try_into().ok()?,
                said: bytes.get(..88)?.to_vec(),
                mac: bytes.get(88..HEADER_LEN as usize)?.to_vec(),
            })
        };
        Some(read().ok_or_else(damaged))
    }
}

/// What the next segment of a log follows: the file, and every segment there is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    file: [u8; 16],
    next: u64,
    before: [u8; 32],
}

impl Chain {
    fn new(file: [u8; 16]) -> Chain {
        Chain { file, next: 0, before: [0; 32] }
    }
}

/// One segment of a log: seals or opens its records in their order, each with its own nonce.
pub struct Segment {
    key: aead::LessSafeKey,
    n: u64,
}

impl Segment {
    fn turn(&mut self) -> std::io::Result<aead::Nonce> {
        let now = self.n;
        self.n = now.checked_add(1).ok_or_else(|| std::io::Error::other("too many records in one save"))?;
        Ok(nonce(now))
    }

    /// Encrypt the segment's next record where it is; its tag. `frame`: what stands before it in
    /// the clear (its length and kind).
    pub fn seal(&mut self, frame: &[u8], payload: &mut [u8]) -> std::io::Result<[u8; TAG]> {
        let nonce = self.turn()?;
        let tag = self.key.seal_in_place_separate_tag(nonce, aead::Aad::from(frame), payload).map_err(sealing_failed)?;
        let mut out = [0u8; TAG];
        for (o, b) in out.iter_mut().zip(tag.as_ref()) {
            *o = *b;
        }
        Ok(out)
    }

    /// Decrypt the segment's next record where it is, its tag after it. Whether it is that record.
    /// (One that isn't has had its turn all the same: the next is still the next.)
    pub fn open(&mut self, frame: &[u8], payload_and_tag: &mut [u8]) -> bool {
        let Ok(nonce) = self.turn() else { return false };
        self.key.open_in_place(nonce, aead::Aad::from(frame), payload_and_tag).is_ok()
    }

    /// The tag of a segment's own beginning (its salt, in the clear): the segment's first turn.
    pub fn mark(&mut self, frame: &[u8], salt: &[u8]) -> std::io::Result<[u8; TAG]> {
        self.seal(&[frame, salt].concat(), &mut [])
    }

    /// Whether `tag` is [`Segment::mark`]'s.
    pub fn is_marked(&mut self, frame: &[u8], salt: &[u8], mut tag: [u8; TAG]) -> bool {
        self.open(&[frame, salt].concat(), &mut tag)
    }
}

// ---- the mailboxes opened with their keys ----

/// The encrypted mailboxes this program has the keys of: by id, and by the file each was opened
/// from or is to be written to.
#[derive(Default)]
struct Unlocked {
    by_id: HashMap<MailboxId, Arc<Vault>>,
    by_file: HashMap<PathBuf, Arc<Vault>>,
    /// Files being encrypted: their sealed folder is written while the mailbox is a plain one still.
    folders: HashMap<PathBuf, Arc<Vault>>,
}

fn unlocked<T>(f: impl FnOnce(&mut Unlocked) -> T) -> T {
    static ALL: OnceLock<Mutex<Unlocked>> = OnceLock::new();
    f(&mut ALL.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()))
}

/// The one spelling of where `file` is, however it is named (relative, through a linked folder): a
/// mailbox known to be encrypted is known to be under any of them. Of the open mailbox it is the file that
/// was opened: a link put in its place later changes nothing.
fn full(file: &Path) -> PathBuf {
    super::full_of_open(file).unwrap_or_else(|| full_now(file))
}

/// [`full`], as the disk has it at this moment.
pub(super) fn full_now(file: &Path) -> PathBuf {
    if let Ok(full) = std::fs::canonicalize(file) {
        return full;
    }
    let parent = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    match (std::fs::canonicalize(parent), file.file_name()) {
        (Ok(parent), Some(name)) => parent.join(name),
        _ => std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf()),
    }
}

/// Keep `vault` for whatever mailbox has its id.
pub(super) fn keep(vault: Arc<Vault>) {
    unlocked(|u| u.by_id.insert(vault.id, vault));
}

/// The vault of the mailbox `id`, if its key was given.
pub(super) fn of_id(id: &MailboxId) -> Option<Arc<Vault>> {
    unlocked(|u| u.by_id.get(id).cloned())
}

/// The mailbox file `file` is (`Some`), or is no longer (`None`), encrypted, as this program
/// opened, wrote or converted it. (Filed under where the disk has it: what is read at the place of the
/// open mailbox, when another is there by then, says nothing of the open one.)
pub(super) fn set_file(file: &Path, vault: Option<Arc<Vault>>) {
    let file = full_now(file);
    unlocked(|u| match vault {
        Some(vault) => u.by_file.insert(file, vault),
        None => u.by_file.remove(&file),
    });
}

/// The mailbox known at `was` is at `now`: its folder was moved. (It is known at both: whoever is about to write a
/// part of it may have asked where it is before that was noted. What is opened at `was` later says for itself.)
pub(super) fn moved(was: &Path, now: &Path) {
    unlocked(|u| {
        if let Some(vault) = u.by_file.get(was).cloned() {
            u.by_file.insert(now.to_path_buf(), vault);
        }
    });
}

/// The sealed folder of `file` is being written (`Some`) or no longer is, the mailbox itself being
/// what it was ([`super::convert`]).
pub(super) fn set_folder(file: &Path, vault: Option<Arc<Vault>>) {
    let file = full(file);
    unlocked(|u| match vault {
        Some(vault) => u.folders.insert(file, vault),
        None => u.folders.remove(&file),
    });
}

/// The vault of the mailbox file `file`, as this program last knew it.
pub(super) fn of_file(file: &Path) -> Option<Arc<Vault>> {
    // (Asked for every piece of content: where nothing is encrypted that costs nothing.)
    if unlocked(|u| u.by_file.is_empty()) {
        return None;
    }
    let file = full(file);
    unlocked(|u| u.by_file.get(&file).cloned())
}

/// An error when the name of the mailbox file `file` isn't text: [`of_dir`] couldn't tell its folder.
pub(super) fn nameable(file: &Path) -> Result<(), String> {
    if file.file_name().is_some_and(|n| n.to_str().is_none()) { Err(super::convert::UNNAMEABLE.into()) } else { Ok(()) }
}

/// The vault the content folder `dir` is sealed with, by its name: `None` for a folder of a plain
/// mailbox. A sealed folder whose key isn't here is an error: nothing goes into it or comes out of
/// it in the clear, whoever asks. So is one whose name isn't text: no mailbox is encrypted under
/// such a name ([`nameable`]).
pub(super) fn of_dir(dir: &Path) -> std::io::Result<Option<Arc<Vault>>> {
    if dir.file_name().is_some_and(|n| n.to_str().is_none() && n.as_encoded_bytes().ends_with(FOLDER.as_bytes())) {
        return Err(std::io::Error::other(LOCKED));
    }
    let Some(file) = dir.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(FOLDER)).map(|n| dir.with_file_name(n)) else {
        return Ok(None);
    };
    let file = full(&file);
    unlocked(|u| u.by_file.get(&file).or_else(|| u.folders.get(&file)).cloned()).map(Some).ok_or_else(|| std::io::Error::other(LOCKED))
}

/// Let go of everything known of the mailbox `id`, as when the program is started again.
pub(super) fn forget(id: &MailboxId) {
    unlocked(|u| {
        u.by_id.remove(id);
        u.by_file.retain(|_, v| v.id != *id);
        u.folders.retain(|_, v| v.id != *id);
    });
}

#[cfg(test)]
#[path = "store_seal_tests.rs"]
mod tests;

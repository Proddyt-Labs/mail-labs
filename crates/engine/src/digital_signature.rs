// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Digital signatures checked where a message is read (#30): from the bytes a Digitally signed
//! message came as ([`mailcraft_model::Message::original`]), against the certificates the host
//! trusts ([`Session::set_trust_anchors`]: the system's certification authorities on the
//! desktop, none in the browser, whose signers are then "not verified"). The result is worked
//! out when it is first asked for and kept in memory, never written, and worked out again when
//! what it rests on changes (the bytes, the sender, the certificates kept for them, the day, the
//! authorities handed in). Nothing is sent anywhere for it, and revocation isn't checked (#30 R7).
//!
//! What an opaque signed message holds is its text and files already, read with it
//! (`mailcraft_mime_model::parse`); the file it came as is the Digital signature, told here by its bytes
//! ([`Session::digital_signature_part`]).
//!
//! A signer's certificate that rests on a trusted authority, is valid now and is for the sender
//! is kept for the sender's address ([`mailcraft_model::Mailbox::public_keys`], #30 R9), at the
//! next command: what the check learns is no step of the history (and an undo leaves it).
//!
//! OpenPGP (PGP/MIME and inline, `mailcraft-openpgp`) is checked against the keys kept for the
//! sender's address, the OpenPGP keys on the cards of the contacts with that address, and the
//! keys the message carries (attached, or in its `Autocrypt:` header). There is no web of trust
//! (#30 R6): a key is verified for an address only when the owner marked it so in the window
//! ([`Session::set_key_verified`]), or the host says the owner's GnuPG keyring holds it at full
//! validity for that address ([`Session::set_gnupg_valid`]). The key that made a valid signature,
//! when the message carried it and it is the sender's own, is kept for the sender as a
//! certificate is; a copy of a key kept already, merged with it, brings its revocations whatever
//! the result.

pub(crate) mod background;
#[cfg(test)]
mod background_tests;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use mailcraft_model::digital_signature::{Coverage, DigitalSignature, MAX_SIGNER_ADDRESSES, SignatureFormat, Signer, Verdict, Why, signer_text};
use mailcraft_model::public_keys::{MAX_KEY_BYTES, PublicKey};
use mailcraft_model::{Id, KeyKind, Message};
use mailcraft_openpgp as pgp;

use crate::{Part, Session};

/// The most results kept: past it they are all worked out again as they are asked for.
const MAX_KEPT: usize = 8_192;
/// The most certificates waiting to be kept for their senders.
const MAX_TO_KEEP: usize = 256;
/// The most opaque signed messages of an older build waiting to be read again.
const MAX_TO_READ_AGAIN: usize = 100_000;
/// How many of them are read again before one command.
const READ_AGAIN_AT_ONCE: usize = 32;
/// How many bytes they came as are read again before one command (at least one message's).
const READ_AGAIN_BYTES: u64 = 64 * 1024 * 1024;

/// What the session knows of Digital signatures. Never saved.
#[derive(Default)]
pub(crate) struct SignatureChecks {
    /// The certificates the host trusts.
    pub(crate) anchors: Arc<mailcraft_smime::Anchors>,
    /// What was found of each message, with what it was worked out from ([`Basis`]).
    kept: HashMap<Id, (Basis, Found)>,
    /// The checks under way on a thread of the front end's ([`Session::begin_signature_check`]),
    /// each with what it rests on (`None`: something else is trusted, or shown, since, so that its
    /// result won't count) and its token, and the last token given.
    pending: HashMap<Id, (Option<Basis>, u64)>,
    tokens: u64,
    /// Whether the host has handed in its authorities yet (`None`: not yet).
    anchors_read: Option<bool>,
    /// Signers' certificates to keep for their addresses at the next command.
    to_keep: Vec<(String, PublicKey)>,
    /// Opaque signed messages read by a build before #30's, to be read again from the bytes
    /// they came as ([`Session::read_opaque_again`]).
    pub(crate) to_read_again: ToReadAgain,
    /// [`READ_AGAIN_BYTES`] but where a test sets another.
    pub(crate) read_again_bytes: Option<u64>,
    /// The hash of the keys kept for each address and of those on the cards of its contacts,
    /// with the revision of the keys and of the session it was worked out at: a row's result is
    /// asked of at every frame, and the keys change seldom.
    key_hashes: Mutex<HashMap<String, (u64, u64, u64)>>,
    /// The OpenPGP keys the owner's GnuPG keyring holds at full or ultimate validity, as
    /// (fingerprint in upper-case hexadecimal, address in lower case), handed in by the host.
    gnupg: HashSet<(String, String)>,
    /// Taken anew whenever [`SignatureChecks::gnupg`] is handed in.
    gnupg_revision: u64,
    /// How many times keys were hashed, for the tests.
    #[cfg(test)]
    pub(crate) hashed: std::sync::atomic::AtomicUsize,
}

/// The messages to read again, in order, with a set beside them so that whether one is there
/// already is answered at once (a command may change a hundred thousand messages).
#[derive(Default)]
pub(crate) struct ToReadAgain {
    order: Vec<Id>,
    there: HashSet<Id>,
    /// How many times the queue was asked whether it holds a message, for the tests.
    #[cfg(test)]
    pub(crate) asked: usize,
}

impl ToReadAgain {
    /// Note `id`, unless it is noted already or [`MAX_TO_READ_AGAIN`] are.
    fn push(&mut self, id: Id) {
        #[cfg(test)]
        {
            self.asked += 1;
        }
        if self.order.len() < MAX_TO_READ_AGAIN && self.there.insert(id) {
            self.order.push(id);
        }
    }

    fn last(&self) -> Option<Id> {
        self.order.last().copied()
    }

    fn pop(&mut self) {
        if let Some(id) = self.order.pop() {
            self.there.remove(&id);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.order.clear();
        self.there.clear();
    }
}

/// What a check found of one message.
#[derive(Clone, Default)]
pub(crate) struct Found {
    /// The result; `None`: the message isn't Digitally signed in a format checked here.
    pub(crate) result: Option<Arc<DigitalSignature>>,
    /// Which of its attachments is the Digital signature itself (`smime.p7s`, or the
    /// `smime.p7m` an opaque signed message is): the very part that was checked, by its bytes.
    pub(crate) part: Option<usize>,
}

/// What a result rests on: the bytes the message came as (their size and where they are kept),
/// its From address, the Public keys kept for that address and on its contacts' cards (every one
/// of them and whether the owner marked it, not how many: one put in the place of another
/// changes it), what GnuPG was said to trust, and the day (a certificate runs out on one).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Basis {
    original: Option<(u64, Option<[u8; 32]>)>,
    from: String,
    known: u64,
    gnupg: u64,
    day: i64,
}

pub(crate) fn basis(session: &Session, m: &Message) -> Basis {
    let from = m.from.email.trim().to_lowercase();
    Basis {
        original: m.original.as_ref().filter(|o| o.is_there()).map(|o| (o.size(), o.kept.map(|k| k.sha256))),
        known: keys_hash(session, &from),
        from,
        gnupg: session.signatures.gnupg_revision,
        day: session.now().div_euclid(86_400),
    }
}

impl Basis {
    /// The same, but for the bytes the message came as (an opened message's own basis covers
    /// those: where they are kept may change without them changing).
    pub(crate) fn same_but_bytes(&self, other: &Basis) -> bool {
        self.from == other.from && self.known == other.known && self.gnupg == other.gnupg && self.day == other.day
    }
}

/// The hash of the keys kept for `address` (with whether each is Verified) and of the keys on
/// the cards of the contacts with that address: worked out once for each revision of the keys
/// and of the session (which a change to a contact moves on).
fn keys_hash(session: &Session, address: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let keys = &session.mailbox.public_keys;
    let (revision, rev) = (keys.revision(), session.rev());
    let mut cache = session.signatures.key_hashes.lock().ok();
    if let Some((at, at_rev, hash)) = cache.as_ref().and_then(|c| c.get(address))
        && *at == revision
        && *at_rev == rev
    {
        return *hash;
    }
    #[cfg(test)]
    session.signatures.hashed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for k in keys.of(address) {
        k.fingerprint.hash(&mut hasher);
        k.data.hash(&mut hasher);
        k.verified.hash(&mut hasher);
    }
    for k in contact_keys(session, address) {
        k.kind.name().hash(&mut hasher);
        k.data.hash(&mut hasher);
    }
    let hash = hasher.finish();
    if let Some(cache) = cache.as_mut() {
        if cache.len() >= MAX_KEPT {
            cache.clear();
        }
        cache.insert(address.to_string(), (revision, rev, hash));
    }
    hash
}

/// The most keys from contacts' cards a check looks at.
const MAX_CONTACT_KEYS: usize = 16;
/// The most (fingerprint, address) pairs the host may say GnuPG trusts.
pub const MAX_GNUPG_VALID: usize = 20_000;

/// The keys (with bytes, of a format checked here) on the cards of the contacts with `address`.
fn contact_keys<'a>(session: &'a Session, address: &'a str) -> impl Iterator<Item = &'a mailcraft_model::ContactKey> + 'a {
    let wanted = !address.is_empty();
    session
        .mailbox
        .contacts
        .values()
        .filter(move |c| wanted && c.has_email(address))
        .flat_map(|c| c.keys.iter())
        .filter(|k| matches!(k.kind, KeyKind::X509 | KeyKind::OpenPgp) && !k.data.is_empty())
        .take(MAX_CONTACT_KEYS)
}

/// Whether what is here of `m` (its parts, without the bytes it came as) carries an OpenPGP
/// signature: a `signature.asc` / `application/pgp-signature` part, when the pane shows all of
/// the message's words (`whole`), or a cleartext-signed
/// text that the reading pane shows (`Message::shown_text`): a signed text part beside HTML the
/// pane shows instead is no signature of what the owner reads.
fn looks_pgp_signed(m: &Message, whole: bool) -> bool {
    let attached =
        m.attachments.iter().any(|a| a.mime.to_ascii_lowercase().contains("pgp-signature") || a.name.eq_ignore_ascii_case("signature.asc"));
    (attached && whole) || m.shown_text().contains("-----BEGIN PGP SIGNED MESSAGE-----")
}

/// The value of the message's one From field (unfolded), when its header has exactly one: a
/// signature can be for its sender only then. Only the header's first 64 KB are looked at.
fn one_from_field(bytes: &[u8]) -> String {
    let head = bytes.get(..bytes.len().min(64 * 1024)).unwrap_or_default();
    let text = String::from_utf8_lossy(head);
    let mut fields: Vec<String> = Vec::new();
    let mut in_from = false;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            break;
        }
        if line.starts_with([' ', '\t']) {
            if in_from && let Some(last) = fields.last_mut() {
                last.push(' ');
                last.push_str(line.trim());
            }
            continue;
        }
        in_from = false;
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("from")
        {
            in_from = true;
            fields.push(value.trim().to_string());
            if fields.len() > 1 {
                return String::new();
            }
        }
    }
    fields.pop().unwrap_or_default()
}

/// The sender a Digital signature inside the Encrypted message `outer` is for, `entity` being
/// what it opened to: the one mailbox `outer`'s From field names, as for a signature outside an
/// encryption (the owner reads that sender), when `entity` names no sender (as it usually
/// doesn't) or the same one. `None`, nobody alone, when either names several or `entity` another
/// (#2420).
pub(crate) fn sender_inside(outer: &[u8], entity: &[u8]) -> Option<String> {
    use mailcraft_mime::Sender;
    let Sender::One(sender) = mailcraft_mime::sender(outer) else { return None };
    match mailcraft_mime::sender(entity) {
        Sender::Missing => Some(sender),
        Sender::One(inner) if inner.trim().eq_ignore_ascii_case(sender.trim()) => Some(sender),
        Sender::One(_) | Sender::Unclear => None,
    }
}

/// A key's fingerprint as it is kept and shown: upper-case hexadecimal in groups of four.
pub(crate) fn pgp_fingerprint(fp: &pgp::Fingerprint) -> String {
    fp.grouped()
}

/// `text` as a fingerprint is compared: its hexadecimal digits alone, in upper case.
pub(crate) fn fingerprint_digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_uppercase()).collect()
}

/// `checked` with the From address said to differ from the key's: a signature that checks is at
/// best not Verified.
fn address_differs(mut checked: pgp::Checked) -> pgp::Checked {
    checked.outcome = match checked.outcome {
        pgp::Outcome::Verified(signer) => {
            pgp::Outcome::Valid { signer, why: pgp::NotVerified { address_differs: true, ..pgp::NotVerified::default() } }
        }
        pgp::Outcome::Valid { signer, why } => pgp::Outcome::Valid { signer, why: pgp::NotVerified { address_differs: true, ..why } },
        other => other,
    };
    checked
}

/// What an OpenPGP check came to, as a result of the four (#30 R4).
fn openpgp_result(checked: &pgp::Checked) -> DigitalSignature {
    let coverage = if checked.coverage.whole { Coverage::Whole } else { Coverage::Part };
    let format = SignatureFormat::OpenPgp;
    let with = |verdict: Verdict, why: Option<Why>, signer: &pgp::Signer| DigitalSignature {
        format,
        verdict,
        why,
        signer: Some(signer_of(signer)),
        signed_at: Some(i64::try_from(signer.signed).unwrap_or(i64::MAX)),
        revocation_checked: false,
        coverage,
    };
    match &checked.outcome {
        pgp::Outcome::Verified(signer) => with(Verdict::Verified, None, signer),
        pgp::Outcome::Valid { signer, why } => {
            let said = if why.address_differs {
                Why::AddressMismatch
            } else if why.key_unverified {
                Why::KeyNotVerified
            } else if why.partly_signed {
                Why::PartlySigned
            } else {
                Why::KeyNotVerified
            };
            with(Verdict::NotVerified, Some(said), signer)
        }
        pgp::Outcome::Changed(signer) => with(Verdict::Changed, Some(Why::Altered), signer),
        pgp::Outcome::CantCheck { why, .. } => {
            let said = match why {
                pgp::CantCheck::NoPublicKey | pgp::CantCheck::NoMatchingKey => Why::NoPublicKey,
                pgp::CantCheck::WeakAlgorithm(_) => Why::WeakAlgorithm,
                pgp::CantCheck::UnknownAlgorithm => Why::UnknownAlgorithm,
                pgp::CantCheck::KeyRevoked => Why::KeyRevoked,
                pgp::CantCheck::KeyExpired => Why::KeyExpired,
                pgp::CantCheck::NotASigningKey => Why::NotASigningKey,
                pgp::CantCheck::SignatureExpired => Why::SignatureExpired,
                pgp::CantCheck::TooLarge => Why::TooMuch,
                pgp::CantCheck::Unreadable => Why::Unreadable,
            };
            DigitalSignature { coverage, ..DigitalSignature::bare(format, Verdict::Unchecked, said) }
        }
    }
}

/// Who made an OpenPGP signature, as the details show it: the key's own addresses, its
/// fingerprint, and when it was made. (A key names no issuer.)
fn signer_of(s: &pgp::Signer) -> Signer {
    Signer {
        name: String::new(),
        addresses: s.addresses.iter().map(|a| signer_text(a)).filter(|a| !a.is_empty()).take(MAX_SIGNER_ADDRESSES).collect(),
        fingerprint: pgp_fingerprint(&s.fingerprint),
        issuer: String::new(),
        not_before: i64::try_from(s.key_created).unwrap_or(i64::MAX),
        not_after: 0,
    }
}

/// An OpenPGP key as it is kept for an address.
pub(crate) fn kept_pgp_key(key: &pgp::PublicKey, seen: i64) -> Option<PublicKey> {
    let data = key.to_bytes();
    (!data.is_empty() && data.len() <= MAX_KEY_BYTES).then(|| PublicKey {
        format: SignatureFormat::OpenPgp,
        data: Arc::new(data),
        fingerprint: pgp_fingerprint(key.fingerprint()),
        not_after: key.expires().map_or(0, |t| i64::try_from(t).unwrap_or(i64::MAX)),
        seen,
        verified: false,
        source: Default::default(),
    })
}

/// Two copies of one OpenPGP key to keep, as one: every User ID, subkey and self-signature of both
/// ([`pgp::KeyRing::insert`]). When that is too large to keep, the later copy with the
/// revocations of the earlier one; then the earlier copy with the later one's. When neither
/// fits, one copy as it is: the one whose key is revoked, if only one is; else the earlier one
/// when it carries a revocation (of a subkey or a User ID) the later one lacks; else the later
/// one (#2222, #2420: a revocation one copy carries is lost to the size only when both carry
/// one the other lacks).
fn merged_kept(a: &PublicKey, b: &PublicKey) -> PublicKey {
    merged_within(a, b, MAX_KEY_BYTES)
}

/// [`merged_kept`], kept within `limit` bytes.
pub(crate) fn merged_within(a: &PublicKey, b: &PublicKey, limit: usize) -> PublicKey {
    let parse = |k: &PublicKey| pgp::PublicKey::parse(&k.data).unwrap_or_default();
    let seen = a.seen.max(b.seen);
    let fits = |ring: &pgp::KeyRing| match ring.keys() {
        [one] => kept_pgp_key(one, seen).filter(|k| k.data.len() <= limit),
        _ => None,
    };
    let mut ring = pgp::KeyRing::new();
    for key in parse(a).into_iter().chain(parse(b)) {
        ring.insert(key);
    }
    if let Some(kept) = fits(&ring) {
        return kept;
    }
    // One copy with the revocations of the other, and whether the other carried any it lacked.
    let with_revocations_of = |kept: &PublicKey, other: &PublicKey| {
        let mut ring = pgp::KeyRing::new();
        for key in parse(kept) {
            ring.insert(key);
        }
        let mut added = false;
        for key in parse(other) {
            added |= ring.insert_revocations(&key);
        }
        (fits(&ring), added)
    };
    let (kept, a_adds) = with_revocations_of(b, a);
    if let Some(kept) = kept {
        return kept;
    }
    if let (Some(kept), _) = with_revocations_of(a, b) {
        return kept;
    }
    let revoked = |k: &PublicKey| parse(k).iter().any(pgp::PublicKey::revoked);
    let keep_a = if revoked(a) != revoked(b) { revoked(a) } else { a_adds };
    if keep_a { PublicKey { seen, ..a.clone() } } else { b.clone() }
}

/// Whether what is here of `m` (its parts, without the bytes it came as) carries an S/MIME
/// signature: its `smime.p7s`, or S/MIME's signed data in one part.
fn looks_smime_signed(m: &Message) -> bool {
    m.attachments.iter().any(|a| {
        let mime = a.mime.to_ascii_lowercase();
        mime.contains("pkcs7-signature") || mime.contains("signed-data") || a.name.eq_ignore_ascii_case("smime.p7s")
    })
}

/// Whether `a` is a signature's own part (S/MIME or OpenPGP), not something signed.
fn is_signature_file(a: &mailcraft_model::Attachment) -> bool {
    let mime = a.mime.to_ascii_lowercase();
    ["pkcs7-signature", "signed-data", "pgp-signature"].iter().any(|t| mime.contains(t))
        || a.name.eq_ignore_ascii_case("smime.p7s")
        || a.name.eq_ignore_ascii_case("signature.asc")
}

impl SignatureChecks {
    /// Something else is trusted now: every result is worked out again. One of a check still under
    /// way won't count, but the revocations it finds do ([`Session::finish_signature_check`]).
    fn work_out_again(&mut self) {
        self.kept.clear();
        for (rests_on, _) in self.pending.values_mut() {
            *rests_on = None;
        }
    }

    /// Another mailbox took the place of the one these were worked out for.
    pub(crate) fn forget_messages(&mut self) {
        self.kept.clear();
        self.pending.clear();
        self.to_keep.clear();
        self.to_read_again.clear();
    }
}

/// Whether `m` is an opaque signed message as a build before #30's read it: the file it came
/// as and nothing else (no text, no other file), with the bytes it came as to read it again from.
fn read_bare(m: &Message) -> bool {
    !m.draft
        && m.has_original()
        && !m.body_is_kept()
        && m.body.text.trim().is_empty()
        && m.body.html.is_none()
        && matches!(m.attachments.as_slice(), [only] if only.mime.to_ascii_lowercase().contains("pkcs7-mime"))
}

impl Session {
    /// Hand in the certificates this computer trusts, in DER (the host reads them from the
    /// system; one that isn't a certificate is left out). Results worked out before are worked
    /// out again.
    pub fn set_trust_anchors<I, B>(&mut self, ders: I)
    where
        I: IntoIterator<Item = B>,
        B: AsRef<[u8]>,
    {
        self.signatures.anchors = Arc::new(mailcraft_smime::Anchors::new(ders));
        self.signatures.anchors_read = Some(!self.signatures.anchors.is_empty());
        self.signatures.work_out_again();
    }

    /// Whether the host has handed in its authorities yet, and whether any could be read.
    pub fn trust_anchors_read(&self) -> Option<bool> {
        self.signatures.anchors_read
    }

    /// How many trust anchors the host handed in.
    pub fn trust_anchor_count(&self) -> usize {
        self.signatures.anchors.len()
    }

    /// What checking message `id`'s Digital signature finds, when it is Digitally signed in a
    /// format checked here (S/MIME): worked out from the bytes it came as the first time it is
    /// asked, then kept for the session. A message that looks signed but was read before those
    /// bytes were kept can't be checked ([`Why::NoOriginal`]: Check again downloads them).
    /// `None` for any other message.
    pub fn digital_signature(&mut self, id: Id) -> Option<Arc<DigitalSignature>> {
        // An Encrypted message that was opened: the Digital signature inside it, when it has one
        // (checked again, by opening it again, when what that check rested on has changed).
        self.drop_if_signed_on_changed(id);
        if let Some(inside) = self.decrypted_signature(id) {
            return Some(inside);
        }
        self.found(id).result
    }

    /// Which attachment of message `id` is its Digital signature (the part its result was worked
    /// out from, found by its bytes): shown in the result's Details rather than among the files.
    /// `None` when there is none, or none could be told.
    pub fn digital_signature_part(&mut self, id: Id) -> Option<usize> {
        // (What is inside an Encrypted message isn't among its files.)
        if self.decrypted_signature(id).is_some() {
            return None;
        }
        self.found(id).part
    }

    /// Message `ids` show other words now, or other files, with the bytes they came as as they were
    /// (fetched again from their server, or back to a preview): what was found of them, which
    /// rests on what they show too ([`Basis`] doesn't say it), is worked out again
    /// (GHSA-fq73-px8r-vrp4).
    pub(crate) fn forget_signatures<'a>(&mut self, ids: impl IntoIterator<Item = &'a Id>) {
        for id in ids {
            self.signatures.kept.remove(id);
            if let Some((rests_on, _)) = self.signatures.pending.get_mut(id) {
                *rests_on = None;
            }
        }
    }

    fn found(&mut self, id: Id) -> Found {
        let Some(m) = self.mailbox.messages.get(&id).cloned() else { return Found::default() };
        let basis = basis(self, &m);
        if let Some((kept, found)) = self.signatures.kept.get(&id)
            && *kept == basis
        {
            return found.clone();
        }
        let found = self.check_signature(&m);
        self.keep_found(id, basis, found.clone());
        found
    }

    /// Keep what was `found` of message `id`, which rests on `basis`; a check of it still under
    /// way is waited for no longer.
    fn keep_found(&mut self, id: Id, basis: Basis, found: Found) {
        if self.signatures.kept.len() >= MAX_KEPT {
            self.signatures.kept.clear();
        }
        self.signatures.pending.remove(&id);
        self.signatures.kept.insert(id, (basis, found));
    }

    /// What was found of message `id` already, when it still holds (nothing it rests on changed).
    fn found_already(&self, id: Id) -> Option<&Found> {
        let m = self.mailbox.messages.get(&id)?;
        self.signatures.kept.get(&id).filter(|(kept, _)| *kept == basis(self, m)).map(|(_, found)| found)
    }

    /// Whether message `id` was looked at already (signed or not), and nothing it rests on has
    /// changed since: the list asks no more of it.
    pub fn digital_signature_checked(&self, id: Id) -> bool {
        self.found_already(id).is_some()
    }

    /// The result for message `id` worked out already, if it was and still holds (its keys, its
    /// sender and the day are as they were): for the list, which never reads a message's bytes to
    /// draw a row.
    pub fn digital_signature_known(&self, id: Id) -> Option<Arc<DigitalSignature>> {
        self.decrypted_signature(id).or_else(|| self.found_already(id).and_then(|f| f.result.clone()))
    }

    /// Hand in the OpenPGP keys the owner's GnuPG keyring holds at full or ultimate validity, as
    /// (fingerprint in hexadecimal, address) pairs, at most [`MAX_GNUPG_VALID`] (#30 R6): such a
    /// key is verified for that address. What isn't a fingerprint or an address is left out.
    /// Results worked out before are worked out again.
    pub fn set_gnupg_valid(&mut self, pairs: impl IntoIterator<Item = (String, String)>) {
        let mut valid = HashSet::new();
        for (fingerprint, address) in pairs {
            if valid.len() >= MAX_GNUPG_VALID {
                break;
            }
            let address = address.trim().to_lowercase();
            if let Some(fp) = pgp::Fingerprint::from_hex(&fingerprint)
                && address.contains('@')
                && address.len() <= 254
            {
                valid.insert((fp.to_hex(), address));
            }
        }
        self.signatures.gnupg = valid;
        self.signatures.gnupg_revision = self.signatures.gnupg_revision.wrapping_add(1);
        self.signatures.work_out_again();
    }

    /// Say that the key `fingerprint` of `format` kept for `address` is the one to encrypt to when
    /// several arrived (#30 part 7): the owner's word in the window only, as marking one Verified is.
    pub fn set_key_chosen(&mut self, address: &str, format: SignatureFormat, fingerprint: &str) -> Result<bool, crate::CmdError> {
        let wanted = fingerprint_digits(fingerprint);
        let Some(key) = self.mailbox.public_keys.of(address).iter().find(|k| k.format == format && fingerprint_digits(&k.fingerprint) == wanted)
        else {
            return Err(crate::cmd::fail("no Public key with that fingerprint is kept for that address"));
        };
        let exact = key.fingerprint.clone();
        let changed = self.mailbox.public_keys.choose(address, format, &exact);
        if changed {
            self.dirty = true;
        }
        Ok(changed)
    }

    /// Mark the OpenPGP key `fingerprint` (as kept, or in hexadecimal) kept for `address`
    /// Verified, or not (#30 R6, R12): the owner's word after comparing the fingerprint, given
    /// in the window only. No command's params reach it: the window's own command calls it, and
    /// it isn't one an agent can run. Saved with the mailbox; results are worked out again.
    pub fn set_key_verified(&mut self, address: &str, fingerprint: &str, verified: bool) -> Result<bool, crate::CmdError> {
        let wanted = fingerprint_digits(fingerprint);
        let Some(key) = self.mailbox.public_keys.of(address).iter().find(|k| fingerprint_digits(&k.fingerprint) == wanted) else {
            return Err(crate::cmd::fail("no Public key with that fingerprint is kept for that address"));
        };
        if key.format != SignatureFormat::OpenPgp {
            return Err(crate::cmd::fail("an S/MIME certificate is trusted through its certification authority and isn't marked Verified"));
        }
        let exact = key.fingerprint.clone();
        let changed = self.mailbox.public_keys.set_verified(address, &exact, verified);
        if changed {
            self.dirty = true;
        }
        Ok(changed)
    }

    fn check_signature(&mut self, m: &Message) -> Found {
        let bare = |format, why| Found { result: Some(Arc::new(DigitalSignature::bare(format, Verdict::Unchecked, why))), part: None };
        if m.draft {
            return Found::default();
        }
        let Some(bytes) = m.has_original().then(|| self.content(m.id, Part::Original).ok()).flatten() else {
            // Without its bytes, what a signature part signed can't be told: it is said to be the
            // message's own only of a message whose words the pane shows all of (no HTML, here or
            // kept on disk; no text listed as a file), never of one that may show other words than were signed
            // (GHSA-xh67-66vf-wmp6: a signed part tucked behind HTML).
            let whole = m.body.html.is_none()
                && !m.kept.as_deref().is_some_and(|k| k.html.is_some())
                && m.attachments.iter().all(|a| is_signature_file(a) || !a.mime.trim().to_ascii_lowercase().starts_with("text/"));
            return if looks_smime_signed(m) && whole {
                bare(SignatureFormat::Smime, Why::NoOriginal)
            } else if looks_pgp_signed(m, whole) {
                bare(SignatureFormat::OpenPgp, Why::NoOriginal)
            } else {
                Found::default()
            };
        };
        self.check_signed_bytes(m, &bytes)
    }

    /// The Digital signature of the message `bytes` (as the From address and keys of `m` go),
    /// S/MIME or OpenPGP. The bytes of a message are its own; they are also what an Encrypted
    /// message opened to ([`Session::finish_decrypt`]), whose signature rests on the same keys.
    pub(crate) fn check_signed_bytes(&mut self, m: &Message, bytes: &[u8]) -> Found {
        match mailcraft_mime::signed_parts(bytes) {
            Some(parts) if parts.kind != mailcraft_mime::SignedKind::PgpDetached => self.check_smime(m, parts, Pane::Stored),
            parts => self.check_openpgp(m, bytes, &one_from_field(bytes), parts.as_ref(), Pane::Stored),
        }
    }

    /// The Digital signature of `entity`, what the Encrypted message `m` opened to, for the
    /// sender `from` ([`sender_inside`]; empty when there is no one sender): never the From
    /// fields of the entity itself (#2420).
    pub(crate) fn check_signed_inside(&mut self, m: &Message, entity: &[u8], from: &str) -> Found {
        match mailcraft_mime::signed_parts(entity) {
            Some(mut parts) if parts.kind != mailcraft_mime::SignedKind::PgpDetached => {
                parts.one_from = !from.is_empty();
                self.check_smime(m, parts, Pane::Opened(&mailcraft_mime_model::parse(entity)))
            }
            parts => self.check_openpgp(m, entity, from, parts.as_ref(), Pane::Opened(&mailcraft_mime_model::parse(entity))),
        }
    }

    /// The OpenPGP Digital signature of `m`, whose bytes are `bytes` (PGP/MIME when `parts` says
    /// so, else perhaps inline), for the sender the From field `from` names (empty: nobody alone).
    /// What is checked is what `mailcraft-mime`, which reads what the pane shows, finds in
    /// `bytes`: the halves `parts` gives, or the text part `signed_text` gives, never what
    /// another reading of the same bytes would find (GHSA-pmw2-38rr-fqq9).
    ///
    /// `pane` says what the reading pane shows of it, or which signature packets came inside its
    /// encryption: those are checked then, with the keys `bytes` brings.
    pub(crate) fn check_openpgp(
        &mut self,
        m: &Message,
        bytes: &[u8],
        from: &str,
        parts: Option<&mailcraft_mime::SignedParts>,
        pane: Pane<'_>,
    ) -> Found {
        let address = m.from.email.trim().to_lowercase();
        let mut ring = pgp::KeyRing::new();
        for k in self.mailbox.public_keys.of(&address).iter().filter(|k| k.format == SignatureFormat::OpenPgp) {
            for key in pgp::PublicKey::parse(&k.data).unwrap_or_default() {
                ring.insert(key);
            }
        }
        let carded: Vec<Vec<u8>> = contact_keys(self, &address).filter(|k| k.kind == KeyKind::OpenPgp).map(|k| k.data.clone()).collect();
        for data in carded {
            for key in pgp::PublicKey::parse(&data).unwrap_or_default() {
                ring.insert(key);
            }
        }
        let carried = pgp::keys_in_message(bytes);
        let mut brought: Vec<pgp::PublicKey> = carried.attached;
        brought.extend(carried.autocrypt.map(|a| a.key));
        for key in &brought {
            ring.insert(key.clone());
        }
        let now = u64::try_from(self.now()).unwrap_or(0);
        // An inline signature is looked for only in a message that isn't PGP/MIME to this reader.
        let text = if !matches!(pane, Pane::Inside { .. }) && parts.is_none() { mailcraft_mime::signed_text(bytes) } else { None };
        // The signed part of a message whose signed part is only part of it, for the check that
        // the pane shows it below: none when it is the whole message.
        let wrapped = match (parts, &text) {
            (Some(p), _) => (!p.whole).then_some(p.content.as_slice()),
            (None, Some(t)) => (!t.whole).then_some(t.part.as_slice()),
            (None, None) => None,
        };
        let checked = {
            let kept = &self.mailbox.public_keys;
            let gnupg = &self.signatures.gnupg;
            let verified = |fp: &pgp::Fingerprint, at: &str| {
                let shown = pgp_fingerprint(fp);
                kept.of(at).iter().any(|k| k.format == SignatureFormat::OpenPgp && k.verified && k.fingerprint == shown)
                    || gnupg.contains(&(fp.to_hex(), at.to_string()))
            };
            match (pane, parts, &text) {
                (Pane::Inside { data, signatures, whole, .. }, _, _) => Some(pgp::verify_inside(signatures, data, from, &ring, now, whole, verified)),
                (_, Some(p), _) => Some(pgp::verify_detached(&p.content, &p.signature, from, &ring, now, p.whole, verified)),
                (_, None, Some(t)) => pgp::verify_cleartext(&t.text, from, &ring, now, t.whole, verified),
                (_, None, None) => None,
            }
        };
        // The keys were found, and what is kept is kept, by the From address the message was read
        // with; the check went by `from` (the one From field of its bytes, or of the Encrypted
        // message it was opened from, #2420). When the two aren't one address, the signature is
        // nobody's word for the sender shown.
        let checked = checked.map(|c| if pgp::from_address(from) == address { c } else { address_differs(c) });
        // A signed part beside others (a mailing list's wrapper) is a signature of what the owner
        // reads only when the reading pane shows it: not a signed text part beside HTML the pane
        // shows instead (GHSA-xh67-66vf-wmp6).
        let checked = checked.filter(|_| wrapped.is_none_or(|p| self.signed_part_shown(m, p)));
        // And it is one of all they read only when the pane shows nothing else, whatever the check
        // took for the whole message (GHSA-fq73-px8r-vrp4).
        let checked = checked.and_then(|c| match self.pane_shows(m, parts, text.as_ref(), pane) {
            Shows::OnlySigned => Some(c),
            Shows::More => Some(c.partly()),
            Shows::Other => None,
        });
        let seen = self.received_at(m);
        self.keep_pgp_keys(&address, &brought, &ring, checked.as_ref(), seen);
        let Some(checked) = checked else { return Found::default() };
        let part = parts.and_then(|p| self.signature_part(m, &p.signature));
        Found { result: Some(Arc::new(openpgp_result(&checked))), part }
    }

    /// When a message came, for ranking the keys it brought: the time it arrived here, never what
    /// its `Date:` header says (the sender writes that), and now for one that has no such time.
    /// Never later than now: a message imported from a file takes its `Date:` as its arrival
    /// (`io.rs`), and a far-future one would rank its key above every later one (#2222).
    fn received_at(&self, m: &Message) -> i64 {
        let now = self.now();
        if m.received > 0 { m.received.min(now) } else { now }
    }

    /// Whether what the reading pane shows of `m` has in it what it shows of the signed `part`
    /// (header and body) on its own, whole words at each end: the words that were signed.
    fn signed_part_shown(&self, m: &Message, part: &[u8]) -> bool {
        let signed = mailcraft_mime_model::parse(part);
        let signed = signed.shown_text();
        let signed = signed.trim();
        let shows = |m: &Message| !signed.is_empty() && has_whole(&m.shown_text(), signed);
        if !m.body_is_kept() {
            return shows(m);
        }
        self.loaded_message_where(m.id, |_| false).is_ok_and(|loaded| shows(&loaded))
    }

    /// What `pane` shows of `m` beside what is signed with OpenPGP in it (`parts`, or a text signed
    /// inline).
    fn pane_shows(
        &self,
        m: &Message,
        parts: Option<&mailcraft_mime::SignedParts>,
        text: Option<&mailcraft_mime::SignedText>,
        pane: Pane<'_>,
    ) -> Shows {
        if let Pane::Inside { data, inline, .. } = pane {
            // (All of it was signed; what is beside it in the clear, the caller looks at. But the
            // character set an inline text is read in is named outside the encryption, by whoever
            // sent it: read as `signed_text` reads one in the clear.)
            return match inline {
                None => Shows::OnlySigned,
                Some((read, _)) if shows_utf8(read, data) => Shows::OnlySigned,
                Some((_, charset)) if mailcraft_charset::keeps_ascii(charset) => Shows::More,
                Some(_) => Shows::Other,
            };
        }
        match (parts, text) {
            (Some(parts), _) => self.shows(m, pane, &parts.content, &mailcraft_mime_model::parse(&parts.content), Some(&parts.signature)),
            (None, Some(text)) => {
                let signed = mailcraft_mime_model::parse(&text.part);
                match self.shows(m, pane, &text.part, &signed, None) {
                    // (The bytes were signed, not the character set the part says they are in.)
                    Shows::OnlySigned if !shows_utf8(&signed, &text.text) => Shows::More,
                    shows => shows,
                }
            }
            (None, None) => Shows::Other,
        }
    }

    /// What `pane` shows of `m` beside `signed`, what was signed (`part`) read on its own;
    /// `signature` the bytes of the signature's own part, which is no file beside it.
    fn shows(&self, m: &Message, pane: Pane<'_>, part: &[u8], signed: &Message, signature: Option<&[u8]>) -> Shows {
        let loaded;
        let shown = match pane {
            Pane::Opened(read) => read,
            Pane::Stored if !m.body_is_kept() => m,
            _ => match self.loaded_message_where(m.id, |_| false) {
                Ok(message) => {
                    loaded = message;
                    &loaded
                }
                Err(_) => return Shows::Other,
            },
        };
        // (A file whose bytes can't be had, not fetched or lost, isn't known to be the signed one.)
        let bytes = |i: usize, a: &mailcraft_model::Attachment| match pane {
            Pane::Stored if !a.is_loaded() => self.content(m.id, Part::Attachment(i)).ok(),
            _ => Some(a.data.clone()),
        };
        // (One an older build read as its file alone shows nothing else, until it is read again.)
        if read_bare(shown) && only_signed_files(&shown.attachments, bytes, &[], &[], signature) {
            return Shows::OnlySigned;
        }
        // (The same body shows the same words: they aren't worked out, which HTML can make cost.)
        if same_body(shown, signed) {
            return if only_signed_files(&shown.attachments, bytes, &signed.attachments, part, signature) { Shows::OnlySigned } else { Shows::More };
        }
        let words = shown.shown_text();
        let text = signed.shown_text();
        let text = text.trim();
        if words.split_whitespace().eq(text.split_whitespace()) || has_whole(&words, text) { Shows::More } else { Shows::Other }
    }

    /// The OpenPGP keys of the check of a message from `address` to keep for that address (#30
    /// R9): the key that made a valid signature, when the message brought it and it is the
    /// sender's own; and any key kept for the sender already of which the message brought a copy
    /// (merged in `ring`, so that a revocation it carries counts, whatever the result).
    fn keep_pgp_keys(&mut self, address: &str, brought: &[pgp::PublicKey], ring: &pgp::KeyRing, checked: Option<&pgp::Checked>, seen: i64) {
        // Never a new key for one of the owner's own addresses: whoever writes in their name (a
        // forged message is signed by a key made for the purpose) isn't the owner, and their own
        // key comes from them alone (#30 part 7). A copy of one kept for it already is merged as
        // any is, so that a revocation it carries counts (CodeRabbit on #1116).
        if address.is_empty() {
            return;
        }
        let own = self.mailbox.is_own_address(address);
        let signer = checked.and_then(|c| match &c.outcome {
            pgp::Outcome::Verified(s) => Some(s.fingerprint.clone()),
            // (Not one whose key names another address than the message's one sender, or a message
            // from several: its key is nobody's to keep for this address, CodeRabbit on #1116.)
            pgp::Outcome::Valid { signer: s, why } if !why.address_differs => Some(s.fingerprint.clone()),
            _ => None,
        });
        // (And those waiting to be kept for it, from a message read since the last command: a
        // copy with a revocation reaches them too, review of #1116.)
        let mut kept: HashSet<String> =
            self.mailbox.public_keys.of(address).iter().filter(|k| k.format == SignatureFormat::OpenPgp).map(|k| k.fingerprint.clone()).collect();
        kept.extend(
            self.signatures
                .to_keep
                .iter()
                .filter(|(at, k)| at == address && k.format == SignatureFormat::OpenPgp)
                .map(|(_, k)| k.fingerprint.clone()),
        );
        for key in brought {
            let fp = key.fingerprint();
            let signed = !own && signer.as_ref() == Some(fp) && key.has_address(address);
            if !signed && !kept.contains(&pgp_fingerprint(fp)) {
                continue;
            }
            let Some(merged) = ring.get(fp).and_then(|k| kept_pgp_key(k, seen)) else { continue };
            // A copy waiting to be kept already (from another message read since the last
            // command) takes this one in, whatever the order they came in: a revocation either
            // brings counts (CodeRabbit on #1116).
            let mut waiting = false;
            for (at, k) in self.signatures.to_keep.iter_mut().filter(|(_, k)| k.fingerprint == merged.fingerprint) {
                *k = merged_kept(k, &merged);
                waiting |= at == address;
            }
            if !waiting && self.signatures.to_keep.len() < MAX_TO_KEEP {
                self.signatures.to_keep.push((address.to_string(), merged));
            }
        }
    }

    /// The S/MIME Digital signature of `m`, of the halves `parts`, whose message `pane` shows.
    fn check_smime(&mut self, m: &Message, parts: mailcraft_mime::SignedParts, pane: Pane<'_>) -> Found {
        let signed = match parts.kind {
            mailcraft_mime::SignedKind::SmimeDetached => mailcraft_smime::Signed::Detached { content: &parts.content, signature: &parts.signature },
            mailcraft_mime::SignedKind::SmimeOpaque => mailcraft_smime::Signed::Opaque(&parts.signature),
            mailcraft_mime::SignedKind::PgpDetached => return Found::default(),
        };
        let address = m.from.email.trim().to_lowercase();
        let mut known: Vec<Arc<Vec<u8>>> =
            self.mailbox.public_keys.of(&address).iter().filter(|k| k.format == SignatureFormat::Smime).map(|k| k.data.clone()).collect();
        // The certificates on the cards of the contacts with the sender's address too.
        known.extend(contact_keys(self, &address).filter(|k| k.kind == KeyKind::X509).map(|k| Arc::new(k.data.clone())));
        let known: Vec<&[u8]> = known.iter().map(|k| k.as_slice()).collect();
        let now = self.now();
        // (A message from several people is nobody's alone: its signer's address never matches.)
        let from = if parts.one_from { m.from.email.trim() } else { "" };
        // A signed part beside others counts only when the reading pane shows what was signed,
        // as for OpenPGP (GHSA-xh67-66vf-wmp6): beside HTML the pane shows instead, it is no
        // signature of what the owner reads. (Every kind is named, so a new one is decided here.)
        let content = match parts.kind {
            mailcraft_mime::SignedKind::SmimeDetached => Some(std::borrow::Cow::Borrowed(parts.content.as_slice())),
            mailcraft_mime::SignedKind::SmimeOpaque => mailcraft_ber::signed_content(&parts.signature).map(std::borrow::Cow::Owned),
            mailcraft_mime::SignedKind::PgpDetached => None,
        };
        if !parts.whole && !content.as_ref().is_some_and(|content| self.signed_part_shown(m, content)) {
            return Found::default();
        }
        // And it is one of the whole message only when the pane shows nothing else, as for OpenPGP
        // (GHSA-fq73-px8r-vrp4): a server may have put other words or files in their place.
        let whole = parts.whole
            && content.is_some_and(|content| {
                self.shows(m, pane, &content, &mailcraft_mime_model::parse(&content), Some(&parts.signature)) == Shows::OnlySigned
            });
        let coverage = if whole { Coverage::Whole } else { Coverage::Part };
        let context = mailcraft_smime::Context { anchors: &self.signatures.anchors, from, now, known: &known, coverage };
        let Some(mut checked) = mailcraft_smime::check(signed, &context) else { return Found::default() };
        // No authority to trust here at all: said as that (none could be read, or they haven't
        // been yet), not as an issuer this computer doesn't trust.
        if checked.signature.why == Some(Why::UnknownIssuer) && self.signatures.anchors.is_empty() {
            checked.signature.why = Some(if self.signatures.anchors_read.is_none() { Why::AuthoritiesNotRead } else { Why::NoAuthorities });
        }
        if let (Some(der), Some(signer)) = (checked.certificate, checked.signature.signer.as_ref())
            && self.signatures.to_keep.len() < MAX_TO_KEEP
        {
            let key = PublicKey {
                format: SignatureFormat::Smime,
                data: Arc::new(der),
                fingerprint: signer.fingerprint.clone(),
                not_after: signer.not_after,
                seen: self.received_at(m),
                verified: false,
                source: Default::default(),
            };
            self.signatures.to_keep.push((m.from.email.trim().to_string(), key));
        }
        Found { result: Some(Arc::new(checked.signature)), part: self.signature_part(m, &parts.signature) }
    }

    /// Note the opaque signed messages a build before #30's read (nothing but the file they came
    /// as): a mailbox was just opened. Nothing is read here; [`Session::read_opaque_again`] does.
    pub(crate) fn find_opaque_to_read_again(&mut self) {
        let found: Vec<Id> = self.mailbox.messages.values().filter(|m| read_bare(m)).map(|m| m.id).take(MAX_TO_READ_AGAIN).collect();
        self.signatures.to_read_again.clear();
        found.into_iter().for_each(|id| self.signatures.to_read_again.push(id));
    }

    /// Note again the messages among `ids` that are as an older build read them (an undo put
    /// one back as it was, or the bytes it came as arrived for it): the next command reads them.
    /// (Most messages a command changes aren't: they are let go of before the queue is looked at.)
    pub(crate) fn note_to_read_again(&mut self, ids: impl IntoIterator<Item = Id>) {
        for id in ids {
            if self.mailbox.message(id).is_some_and(read_bare) {
                self.signatures.to_read_again.push(id);
            }
        }
    }

    /// Read the text and files of up to [`READ_AGAIN_AT_ONCE`] of the messages noted
    /// ([`Session::find_opaque_to_read_again`], [`Session::note_to_read_again`]), and of at most
    /// [`READ_AGAIN_BYTES`] of the bytes they came as (always one, however big), from those
    /// bytes (with the caps every message is read with), once each: before a command, never
    /// inside one and never while a message is only looked at. No step of the history; the
    /// mailbox is changed (saved, and what is worked out from it is due again) when one was read.
    pub(crate) fn read_opaque_again(&mut self) {
        let budget = self.signatures.read_again_bytes.unwrap_or(READ_AGAIN_BYTES);
        let mut spent: u64 = 0;
        let mut changed = false;
        for _ in 0..READ_AGAIN_AT_ONCE {
            let Some(id) = self.signatures.to_read_again.last() else { break };
            let Some(m) = self.mailbox.message(id).filter(|m| read_bare(m)) else {
                self.signatures.to_read_again.pop();
                continue;
            };
            let size = m.original.as_ref().map_or(0, mailcraft_model::Original::size);
            if spent > 0 && spent.saturating_add(size) > budget {
                break;
            }
            spent = spent.saturating_add(size);
            let known_cut = m.parts_cut;
            self.signatures.to_read_again.pop();
            let Ok(bytes) = self.content(id, Part::Original) else { continue };
            if !mailcraft_mime::signed_parts(&bytes).is_some_and(|p| p.kind == mailcraft_mime::SignedKind::SmimeOpaque) {
                continue;
            }
            let read = mailcraft_mime_model::parse(&bytes);
            let files: Vec<mailcraft_model::Attachment> = read.attachments.into_iter().skip(1).collect();
            let nothing = read.body.text.trim().is_empty() && read.body.html.is_none() && files.is_empty();
            // (Nothing read of one cut short is still worth saying, once, #3139.)
            if nothing && (known_cut || !read.parts_cut) {
                continue;
            }
            if let Ok(stored) = self.mailbox.message_mut(id) {
                stored.parts_cut |= read.parts_cut;
                if !nothing {
                    stored.body = read.body;
                    stored.hidden_text = read.hidden_text;
                    stored.attachments.extend(files);
                }
                changed = true;
            }
        }
        if changed {
            self.list_due();
            self.dirty = true;
        }
    }

    /// The attachment of `m` that is the Digital signature `signature`: of S/MIME's type or
    /// OpenPGP's, and those very bytes (a file of the same name or type sent along is another part).
    pub(crate) fn signature_part(&self, m: &Message, signature: &[u8]) -> Option<usize> {
        m.attachments.iter().enumerate().find_map(|(i, a)| {
            let mime = a.mime.to_ascii_lowercase();
            let fits = (mime.contains("pkcs7") || mime.contains("pgp-signature")) && a.size() == signature.len();
            (fits && self.content(m.id, Part::Attachment(i)).is_ok_and(|bytes| bytes.as_slice() == signature)).then_some(i)
        })
    }

    /// Keep the signers' certificates the checks since the last command found (#30 R9): no step
    /// of the history, and saved with the mailbox.
    pub(crate) fn keep_found_certificates(&mut self) {
        if self.signatures.to_keep.is_empty() {
            return;
        }
        let mut changed = false;
        for (address, mut key) in std::mem::take(&mut self.signatures.to_keep) {
            // (For one of the owner's own addresses, only a copy of a key kept for it already.)
            if self.mailbox.is_own_address(&address) && !self.mailbox.public_keys.of(&address).iter().any(|k| k.fingerprint == key.fingerprint) {
                continue;
            }
            // The same OpenPGP key kept for other addresses takes this copy in too: a revocation
            // it brings stops the key for each of them, not for this address alone (CodeRabbit on
            // #1116).
            if key.format == SignatureFormat::OpenPgp {
                let others: Vec<(String, PublicKey)> = self
                    .mailbox
                    .public_keys
                    .iter()
                    .filter(|(at, _)| *at != address.trim().to_lowercase())
                    .flat_map(|(at, keys)| {
                        keys.iter()
                            .filter(|k| k.format == SignatureFormat::OpenPgp && k.fingerprint == key.fingerprint && k.data != key.data)
                            .map(move |k| (at.to_string(), k.clone()))
                    })
                    .collect();
                for (at, other) in others {
                    let merged = merged_kept(&other, &key);
                    if merged.fingerprint == other.fingerprint {
                        changed |= self.mailbox.public_keys.add(&at, PublicKey { seen: other.seen, ..merged });
                    }
                }
                // And the one kept for this address, which may have changed since this copy was
                // found: a check away from the window's thread kept a revocation (#3328).
                if let Some(kept) = self.mailbox.public_keys.of(&address).iter().find(|k| k.format == key.format && k.fingerprint == key.fingerprint)
                    && kept.data != key.data
                {
                    let merged = merged_kept(kept, &key);
                    if merged.fingerprint == key.fingerprint {
                        key = PublicKey { seen: key.seen, ..merged };
                    }
                }
            }
            changed |= self.mailbox.public_keys.add(&address, key);
        }
        if changed {
            self.dirty = true;
        }
    }
}

/// Where what an OpenPGP signature is checked over is shown to the owner.
#[derive(Clone, Copy)]
pub(crate) enum Pane<'a> {
    /// The message as the mailbox has it.
    Stored,
    /// What an Encrypted message opened to, read.
    Opened(&'a Message),
    /// What an Encrypted message opened to, `data`, is what the packets `signatures` that came
    /// inside its encryption are over; `whole` when nothing was beside it in the clear.
    /// `inline`: it is a text and no MIME, read as the message in the character set named.
    Inside { data: &'a [u8], signatures: &'a [u8], whole: bool, inline: Option<(&'a Message, &'a str)> },
}

/// What the reading pane shows of a message, next to what was signed in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shows {
    /// Nothing but what was signed.
    OnlySigned,
    /// What was signed, and more words or files.
    More,
    /// Not what was signed.
    Other,
}

/// The names mail programs give the file of a Digital signature. The name isn't signed and is
/// shown (in Details), so any other could be a sender's words (GHSA-fq73-px8r-vrp4).
const SIGNATURE_FILES: [&str; 12] = [
    "signature.asc",
    "signature.sig",
    "signature.pgp",
    "openpgp_signature.asc",
    "openpgp_signature",
    "openpgp-digital-signature.asc",
    "pgp.sig",
    "attachment.sig",
    "smime.p7s",
    "smime.p7m",
    // (One with no name, as `mailcraft-mime` calls it.)
    "attachment.asc",
    "attachment.p7s",
];

/// What `mailcraft-mime` calls the part of an opaque S/MIME message (`pkcs7-mime`, `x-pkcs7-mime`)
/// that gives it no name: counted for that type alone.
const NAMELESS_OPAQUE: [&str; 2] = ["attachment.p7m", "attachment"];

/// Whether the body of `shown` is that of `signed`: the same HTML, and the same lines of text, or a
/// text part no pane shows since the HTML has words of its own in every look (one made from the HTML,
/// say, by an older build).
fn same_body(shown: &Message, signed: &Message) -> bool {
    let html = |m: &Message| m.body.html.as_deref().map(|html| html.trim_end().to_string());
    html(shown) == html(signed)
        && (same_lines(&shown.body.text, &signed.body.text)
            || shown.body.html.as_deref().is_some_and(|html| !mailcraft_html::shown_text(Some(html), "", false, |_| None).trim().is_empty()))
}

/// Whether the text `shown` is the lines of `signed`, the white space each ends in and around them
/// all aside, but for [`MORE_SPACE`] more of it than was signed.
fn same_lines(shown: &str, signed: &str) -> bool {
    let lines = |t: &str| t.trim().split('\n').map(|line| line.trim_end().to_string()).collect::<Vec<_>>();
    shown.len() <= signed.len().saturating_add(MORE_SPACE) && lines(shown) == lines(signed)
}

/// How many bytes of white space a text may show beside what was signed: a few line ends. Enough of
/// it would put the signed words out of sight.
const MORE_SPACE: usize = 16;

/// Whether the text of `read` is the one `bytes` are in UTF-8.
fn shows_utf8(read: &Message, bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else { return false };
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    same_lines(&read.body.text, &text)
}

/// Whether every file of `shown`, whose bytes `bytes` gives, is one of the files `signed`, in their
/// order: the same name, type, `Content-ID` (by which the HTML shows it) and bytes. The part of the
/// signature itself, `signature`, is none of them, once, when it has a name of [`SIGNATURE_FILES`].
/// A file that was signed and isn't there any more is nothing shown.
///
/// `part` is what the files `signed` were read from, in the CRLF lines a signature is made over. A
/// message read from a file of LF lines shows a file sent as text in those: that is the signed one
/// when it is what `part` gives in LF lines (so one sent in base64 has to be the same bytes).
fn only_signed_files(
    shown: &[mailcraft_model::Attachment],
    bytes: impl Fn(usize, &mailcraft_model::Attachment) -> Option<Arc<Vec<u8>>>,
    signed: &[mailcraft_model::Attachment],
    part: &[u8],
    mut signature: Option<&[u8]>,
) -> bool {
    let mut signed = signed.iter().enumerate();
    let in_lf = std::cell::LazyCell::new(|| mailcraft_mime_model::parse(&lf(part).collect::<Vec<u8>>()).attachments);
    shown.iter().enumerate().all(|(i, a)| {
        let kind = a.mime.to_ascii_lowercase();
        if let Some(own) = signature
            && a.size() <= own.len()
            && (kind.contains("pgp-signature") || kind.contains("pkcs7"))
            && (SIGNATURE_FILES.iter().any(|name| a.name.eq_ignore_ascii_case(name))
                || kind.contains("pkcs7-mime") && NAMELESS_OPAQUE.contains(&a.name.as_str()))
            && bytes(i, a).is_some_and(|b| b.as_slice() == own || kind.contains("pgp-signature") && lf(own).eq(b.iter().copied()))
        {
            signature = None;
            return true;
        }
        signed.any(|(at, f)| {
            a.name == f.name
                && a.content_id == f.content_id
                // (A picture the HTML shows is kept with the type its bytes are.)
                && (a.mime == f.mime || mailcraft_model::shown::picture_kind(&f.data) == Some(a.mime.as_str()))
                && a.size() <= f.data.len()
                && bytes(i, a).is_some_and(|b| {
                    b == f.data || lf(&f.data).eq(b.iter().copied()) && in_lf.get(at).is_some_and(|f| b == f.data)
                })
        })
    })
}

/// `bytes` with every CRLF in them an LF.
fn lf(bytes: &[u8]) -> impl Iterator<Item = u8> + '_ {
    bytes.iter().enumerate().filter(|(i, b)| **b != b'\r' || bytes.get(i.saturating_add(1)) != Some(&b'\n')).map(|(_, b)| *b)
}

/// Whether `hay` has `needle` in it with no letter or digit run on at either end ("OK" is not in
/// "BOOK"), looking past characters that show nothing (`mailcraft_names::is_format`) as words do.
/// After a place that fails at an end, the next is looked for one character on (so overlapping
/// places count), at most [`MAX_PLACES`] of them: past that, hostile text that fails at every
/// place gets no answer but `false` (no signature, never a wrong one), in time linear in `hay`.
pub(crate) fn has_whole(hay: &str, needle: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let shown = |c: &char| !mailcraft_names::is_format(*c);
    let starts_word = needle.chars().find(shown).is_some_and(char::is_alphanumeric);
    let ends_word = needle.chars().rev().find(shown).is_some_and(char::is_alphanumeric);
    if needle.is_empty() {
        return false;
    }
    let mut from = 0;
    for _ in 0..MAX_PLACES {
        let Some(start) = hay.get(from..).and_then(|rest| rest.find(needle)).map(|at| from + at) else { return false };
        let before = hay.get(..start).and_then(|b| b.chars().rev().find(shown));
        let after = hay.get(start + needle.len()..).and_then(|a| a.chars().find(shown));
        if !(starts_word && word(before)) && !(ends_word && word(after)) {
            return true;
        }
        from = start + hay.get(start..).and_then(|r| r.chars().next()).map_or(1, char::len_utf8);
    }
    false
}

/// How many places of the signed words [`has_whole`] looks at before it gives up.
const MAX_PLACES: usize = 64;

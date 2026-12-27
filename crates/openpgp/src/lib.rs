// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MailCraft OpenPGP: checking a message's Digital signature, reading the Public keys it
//! carries, and writing the owner's own Digital signatures (#30). No I/O, no clock and no keys
//! of its own: the caller hands in the message's original bytes (what `Message::original`
//! keeps), the Public keys it keeps ([`KeyRing`]), the time, and whether the owner has Verified
//! a key; so it builds for the browser too, which checks but has no key holder to sign with.
//!
//! - [`verify_detached`] checks a PGP/MIME message (`multipart/signed;
//!   protocol="application/pgp-signature"`, RFC 3156 §5) over the signed part's canonical
//!   bytes, and [`verify_cleartext`] a cleartext-signed ("inline") text (RFC 9580 §7), each
//!   saying which of the four results it is ([`Outcome`]). The caller hands in the halves, or
//!   the text, as the reader that shows the message found them (`mailcraft_mime::signed_parts`,
//!   `mailcraft_mime::signed_text`), so that what is checked is what is shown: this crate finds
//!   no signed part in a message itself (GHSA-pmw2-38rr-fqq9). OpenPGP has no certificate authorities and MailCraft no web of
//!   trust (R6): a key is Verified only when the owner marked it after comparing its fingerprint
//!   or their GnuPG keyring trusts it fully, both of which the caller knows and this doesn't.
//! - [`keys_in_message`] reads the keys a message carries: attached `application/pgp-keys`
//!   parts and the `Autocrypt:` header (Autocrypt Level 1), for the caller to keep by address
//!   (R9). Nothing is fetched or sent.
//! - [`sign_detached`] writes a PGP/MIME Digital signature (RFC 3156 §5) over the bytes it is
//!   given, never with a private key of its own: the owner's key holder (gpg-agent, which keeps
//!   the private key) signs the digest it is handed, and what it gives back is checked against
//!   the key before it is written. [`signing_keys`] reads which of the owner's keys may sign.
//! - [`encrypt`] writes an OpenPGP message of a MIME entity for the recipients' Public keys
//!   (RFC 9580 §10.3, for RFC 3156 §4), using only Public keys and the random numbers the caller
//!   hands in; [`can_encrypt_to`] says whether a kept key may be encrypted to, and
//!   [`encryption_certificates`] finds the owner's own keys that may be.
//!
//! The cryptography is rPGP's (`pgp`, MIT OR Apache-2.0); the MIME around it, the armour and the
//! Cleartext Signature Framework are read here, from RFC 2045/2046, RFC 3156 and RFC 9580, so
//! that every size is capped by this crate. Everything from outside is hostile: nothing here
//! panics on any bytes (a panic inside rPGP is caught and is an unreadable signature), work is
//! linear in the input, and sizes, counts and nesting are capped.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod armour;
mod autocrypt;
mod check;
mod decrypt;
mod encrypt;
mod keys;
mod mime;
pub mod secret;
mod sign;

#[cfg(test)]
mod armour_tests;
#[cfg(test)]
mod autocrypt_tests;
#[cfg(test)]
mod coverage_tests;
#[cfg(test)]
mod decrypt_tests;
#[cfg(test)]
mod encrypt_tests;
#[cfg(test)]
#[path = "fixtures_tests.rs"]
mod fixtures;
#[cfg(test)]
mod keys_tests;
#[cfg(test)]
#[path = "message_tests.rs"]
mod message;
#[cfg(test)]
mod mime_tests;
#[cfg(test)]
mod prop_tests;
#[cfg(test)]
mod secret_tests;
#[cfg(test)]
mod sign_tests;
#[cfg(test)]
mod signature_block_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vector_tests;

pub use autocrypt::{Autocrypt, parse_autocrypt};
pub use check::{CantCheck, Checked, Coverage, Issuer, NotVerified, Outcome, Signer};
pub use decrypt::{
    AgentRequest, DecryptError, DecryptionKey, EncryptedMessage, Esk, MAX_DECRYPTION_KEYS, MAX_PLAINTEXT, Plaintext, Recipient, SessionKey,
    agent_request, decryption_keys, encrypted_message, read_opened, session_key,
};
pub use encrypt::{Certificate, EncryptError, MAX_ENCRYPTED_BYTES, MAX_RECIPIENTS, can_encrypt_to, encrypt, encryption_certificates};
pub use keys::{Fingerprint, KeyId, KeyRing, PublicKey};
pub use sign::{AgentKey, HashAlgorithm, SignError, SignatureValue, SigningKey, sign_detached, signing_keys};

/// The largest message looked at, as large as the largest any server is fetched for.
pub const MAX_MESSAGE: usize = 150 << 20;
/// How deep into wrapping `multipart/mixed` parts the signed part is looked for, and how deep
/// into multiparts an attached key.
const MAX_DEPTH: usize = 8;
/// How many parts of a message are looked at for attached keys.
const MAX_PARTS: usize = 256;

/// Why key material couldn't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Not OpenPGP key material, or none of it checks.
    #[error("no Public key that can be read")]
    Unreadable,
    /// Larger than any real key or header.
    #[error("larger than a Public key can be")]
    TooLarge,
    /// More than one key where only one is taken (a secret key to import, #30 R13).
    #[error("more than one key")]
    SeveralKeys,
}

/// The address of a From field's value, lower case: as [`verify_detached`] takes it. Empty when the
/// field names no one address (none, or several).
pub fn from_address(value: &str) -> String {
    mime::address(value).trim().to_lowercase()
}

/// Runs `f`, giving `None` instead of letting a panic out of it: rPGP is a large library
/// reading hostile bytes, and a panic in it must not take the program down (CLAUDE.md, never
/// crash). Where panics abort (the browser build) this is only a function call.
pub(crate) fn guard<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// Checks the PGP/MIME Digital signature (RFC 3156 §5) of a `multipart/signed` message whose
/// halves are `signed`, the signed part exactly as it came, MIME header and all (RFC 1847 §2.1),
/// and `signature`, the signature part's bytes with their transfer encoding undone: as the
/// reader that shows the message found them (`mailcraft_mime::signed_parts`), so that the part
/// checked is the part shown, never one another reading of the same bytes finds
/// (GHSA-pmw2-38rr-fqq9). `whole` says the signed part is all of the message (the
/// `multipart/signed` is at its top); otherwise the result is at best [`Outcome::Valid`] with
/// [`NotVerified::partly_signed`].
///
/// `from` is the From field's value or its address; `keys` the Public keys kept; `now` the time,
/// in seconds since 1970; `verified(fingerprint, address)` whether the owner has Verified that key
/// for that address (R6): marked it after comparing its fingerprint, or their GnuPG keyring trusts
/// it fully with that User ID. Never fails: what can't be read is [`CantCheck::Unreadable`].
pub fn verify_detached(
    signed: &[u8],
    signature: &[u8],
    from: &str,
    keys: &KeyRing,
    now: u64,
    whole: bool,
    verified: impl Fn(&Fingerprint, &str) -> bool,
) -> Checked {
    let coverage = Coverage { whole, path: Vec::new(), span: None };
    if signed.len() > MAX_MESSAGE || signature.len() > MAX_MESSAGE {
        return Checked { outcome: Outcome::cant(CantCheck::TooLarge), coverage };
    }
    let cx = context(from, keys, now, &verified);
    let mut checked = detached(signed, signature, coverage, &cx);
    if !whole {
        checked.outcome = partly(checked.outcome);
    }
    checked
}

/// Checks the first cleartext-signed block (RFC 9580 §7) of `text`, a text part's body with its
/// transfer encoding undone, as the reader that shows the message decoded it (the bytes its text
/// is made from), so that the words checked are the words shown (GHSA-pmw2-38rr-fqq9). `whole`
/// says the part is the message's own body, not one part of several; it covers the whole message
/// only when the block is also all of the text, and nothing in it that is shown and not signed
/// could be a sender's words: an armour header (but one short `Hash:` line), a dash before a line that needed
/// none, or anything in the signature block but that one signature, as a program writes it. `None`
/// when `text` holds no whole
/// cleartext-signed block. From, keys, time and trust go as in [`verify_detached`].
pub fn verify_cleartext(
    text: &[u8],
    from: &str,
    keys: &KeyRing,
    now: u64,
    whole: bool,
    verified: impl Fn(&Fingerprint, &str) -> bool,
) -> Option<Checked> {
    if text.len() > MAX_MESSAGE {
        let signed = text.windows(34).any(|w| w == b"-----BEGIN PGP SIGNED MESSAGE-----");
        return signed.then(|| Checked { outcome: Outcome::cant(CantCheck::TooLarge), coverage: Coverage::default() });
    }
    let cx = context(from, keys, now, &verified);
    let mut checked = cleartext(text, whole, Vec::new(), &cx)?;
    if !checked.coverage.whole {
        checked.outcome = partly(checked.outcome);
    }
    Some(checked)
}

/// What one check is made against, with nothing spent yet.
fn context<'a>(from: &str, keys: &'a KeyRing, now: u64, verified: &'a dyn Fn(&Fingerprint, &str) -> bool) -> check::Context<'a> {
    check::Context { from: mime::address(from), keys, now, verified, verifications: std::cell::Cell::new(0), data_passes: std::cell::Cell::new(0) }
}

/// The signature `signature` (a signature part's bytes, decoded) over the PGP/MIME signed part
/// `signed`, header and all, checked in its canonical form (RFC 3156 §5: CR LF).
fn detached(signed: &[u8], signature: &[u8], coverage: Coverage, cx: &check::Context<'_>) -> Checked {
    let packets = signature_packets(signature);
    Checked { outcome: check::check(&packets, &mime::crlf(signed), cx), coverage }
}

/// The first cleartext-signed block of `text` checked, for a text part at `path` that is the
/// message's own body when `top`.
fn cleartext(text: &[u8], top: bool, path: Vec<usize>, cx: &check::Context<'_>) -> Option<Checked> {
    let clear = armour::cleartext(text, check::MAX_SIGNATURE_BYTES)?;
    // Words shown in the block that aren't signed: nothing in it can be vouched for.
    let outcome = if clear.well_formed { check::check(&clear.signature, &clear.signed, cx) } else { Outcome::cant(CantCheck::Unreadable) };
    // (The base64 of the signature block is shown too, and what isn't signed in it could spell words.)
    let only = match &outcome {
        Outcome::Verified(signer) | Outcome::Valid { signer, .. } => check::is_only(&clear.signature, signer),
        _ => true,
    };
    let coverage = Coverage { whole: top && clear.alone && !clear.unsigned && only, path, span: Some(clear.span) };
    Some(Checked { outcome, coverage })
}

/// What a good signature over part of a message reads as: at best [`Outcome::Valid`], with
/// [`NotVerified::partly_signed`].
fn partly(outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Verified(signer) => Outcome::Valid { signer, why: NotVerified { partly_signed: true, ..NotVerified::default() } },
        Outcome::Valid { signer, why } => Outcome::Valid { signer, why: NotVerified { partly_signed: true, ..why } },
        other => other,
    }
}

impl Checked {
    /// The same, said of only part of what the message shows: at best [`Outcome::Valid`]. For a
    /// caller that shows more than was signed.
    pub fn partly(self) -> Checked {
        Checked { outcome: partly(self.outcome), coverage: Coverage { whole: false, ..self.coverage } }
    }
}

/// Checks the Digital signature packets `signatures` (binary) that came inside an Encrypted
/// message over the `data` it opened to ([`Plaintext`]): as [`verify_detached`] checks any other, with the
/// same keys, time and trust. The signature covers what was encrypted, so it is
/// [`Coverage::whole`] of the message unless `whole` is false (an inline message with text around
/// the encrypted block, which nobody signed).
pub fn verify_inside(
    signatures: &[u8],
    data: &[u8],
    from: &str,
    keys: &KeyRing,
    now: u64,
    whole: bool,
    verified: impl Fn(&Fingerprint, &str) -> bool,
) -> Checked {
    let cx = context(from, keys, now, &verified);
    let outcome = check::check(signatures, data, &cx);
    let outcome = if whole { outcome } else { partly(outcome) };
    Checked { outcome, coverage: Coverage { whole, path: Vec::new(), span: None } }
}

/// The signature packets of a PGP/MIME signature part: armoured, as RFC 3156 §5 says, or
/// binary from a writer that didn't armour them. Empty when it holds neither, which checks as
/// an unreadable signature: the message is still a signed one.
fn signature_packets(bytes: &[u8]) -> Vec<u8> {
    let blocks = armour::blocks(bytes, armour::Kind::Signature, 1, check::MAX_SIGNATURE_BYTES);
    match blocks.into_iter().next() {
        Some(block) => block,
        None if bytes.first().is_some_and(|b| b & 0x80 != 0) && bytes.len() <= check::MAX_SIGNATURE_BYTES => bytes.to_vec(),
        None => Vec::new(),
    }
}

/// The Public keys a message carries, for the caller to keep by address (R9).
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Keys in attached `application/pgp-keys` parts, their self-signatures checked.
    pub attached: Vec<PublicKey>,
    /// The sender's `Autocrypt:` header, when there is exactly one that reads and it is for
    /// the From address (Autocrypt Level 1 §2.3).
    pub autocrypt: Option<Autocrypt>,
}

/// How many keys are taken from one message's attachments.
const MAX_ATTACHED: usize = 16;
/// How many `Autocrypt:` headers of one message are looked at.
const MAX_AUTOCRYPT: usize = 8;

/// Reads the Public keys in the message `original`: attached key parts and the `Autocrypt:`
/// header. Nothing is fetched or sent; what can't be read is left out. All of it together costs
/// at most a fixed number of signature checks.
pub fn keys_in_message(original: &[u8]) -> Found {
    let mut found = Found::default();
    if original.len() > MAX_MESSAGE {
        return found;
    }
    let mut total = keys::Budget::new(keys::MAX_CHECKS_PER_CALL);
    let (headers, body) = mime::split(original);
    // One From mailbox, or none counts.
    let from = headers.get("from").map(mime::address).unwrap_or_default();
    // Level 1 §2.3: not in a report (a bounce quotes the message it is about), and more than
    // one header for the address is as good as none. The attributes are read first, and the
    // key, which costs, only of the one header that counts.
    if headers.content_type().value != "multipart/report" && !from.is_empty() {
        let mut headers_for_from =
            headers.all("autocrypt").take(MAX_AUTOCRYPT).filter_map(|v| autocrypt::attributes(v).ok()).filter(|a| a.address == from);
        if let (Some(one), None) = (headers_for_from.next(), headers_for_from.next()) {
            found.autocrypt = one.read(&mut total).ok();
        }
    }
    let mut parts = MAX_PARTS;
    attached(&headers, body, 0, &mut parts, &mut total, &mut found.attached);
    found
}

fn attached(headers: &mime::Headers, body: &[u8], depth: usize, parts: &mut usize, total: &mut keys::Budget, out: &mut Vec<PublicKey>) {
    if *parts == 0 || out.len() >= MAX_ATTACHED {
        return;
    }
    *parts = parts.saturating_sub(1);
    let content_type = headers.content_type();
    let media = content_type.value.as_str();
    if media == "application/pgp-keys" {
        let bytes = mime::decode(&headers.encoding(), body);
        if let Ok(keys) = PublicKey::parse_with(&bytes, total) {
            let room = MAX_ATTACHED.saturating_sub(out.len());
            out.extend(keys.into_iter().take(room));
        }
        return;
    }
    if media.starts_with("multipart/") && depth < MAX_DEPTH {
        let Some(boundary) = content_type.get("boundary").filter(|b| !b.is_empty()) else { return };
        for part in mime::parts(body, boundary, *parts) {
            let (part_headers, part_body) = mime::split(part);
            attached(&part_headers, part_body, depth.saturating_add(1), parts, total, out);
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A whole message's OpenPGP Digital signature, for the crate's tests: the signed part (or the
//! inline-signed text) found with the crate's own small MIME reading, then checked by
//! [`crate::verify_detached`]'s and [`crate::verify_cleartext`]'s own code. Never in the
//! program: what is checked there is what the reader that shows the message finds
//! (`mailcraft_mime::signed_parts`, `signed_text`), never a second reading of the same bytes
//! (GHSA-pmw2-38rr-fqq9). This file is the tests' only way in through a whole message.

use crate::{CantCheck, Checked, Coverage, Fingerprint, KeyRing, MAX_DEPTH, MAX_MESSAGE, Outcome, check, cleartext, context, detached, mime, partly};

/// Checks the OpenPGP Digital signature of the message `original` (its bytes as they came),
/// sent from `from` (the From field's value or its address), against `keys`, at `now` (seconds
/// since 1970). `verified(fingerprint, address)` says whether the owner has Verified that key
/// for that address (R6): marked it after comparing its fingerprint, or their GnuPG keyring
/// trusts it fully with that User ID.
///
/// `None` when the message has no OpenPGP Digital signature (an S/MIME one isn't this crate's,
/// and one inside `multipart/alternative` is none: the other alternative would be shown
/// unsigned). Never fails: what can't be read is [`CantCheck::Unreadable`]. A message is
/// [`Outcome::Verified`] only when the signature covers all of it ([`Coverage::whole`]); one
/// that covers part of it is at best [`Outcome::Valid`] with [`crate::NotVerified::partly_signed`].
pub(crate) fn verify(original: &[u8], from: &str, keys: &KeyRing, now: u64, verified: impl Fn(&Fingerprint, &str) -> bool) -> Option<Checked> {
    if original.len() > MAX_MESSAGE {
        return looks_signed(original).then(|| Checked { outcome: Outcome::cant(CantCheck::TooLarge), coverage: Coverage::default() });
    }
    let cx = context(from, keys, now, &verified);
    let (headers, body) = mime::split(original);
    let mut checked = find(&headers, body, &mut Vec::new(), &cx)?;
    if !checked.coverage.whole {
        checked.outcome = partly(checked.outcome);
    }
    Some(checked)
}

/// Whether a message too large to check is a signed one, told cheaply: a PGP/MIME type at the
/// top, or a cleartext-signed block anywhere in it.
fn looks_signed(original: &[u8]) -> bool {
    let (headers, _) = mime::split(original.get(..1 << 20).unwrap_or(original));
    let content_type = headers.content_type();
    let pgp_mime = content_type.value == "multipart/signed"
        && content_type.get("protocol").is_some_and(|p| p.trim().eq_ignore_ascii_case("application/pgp-signature"));
    pgp_mime || original.windows(34).any(|w| w == b"-----BEGIN PGP SIGNED MESSAGE-----")
}

/// The signed part of a message at `path`, checked.
fn find(headers: &mime::Headers, body: &[u8], path: &mut Vec<usize>, cx: &check::Context<'_>) -> Option<Checked> {
    let content_type = headers.content_type();
    match content_type.value.as_str() {
        "multipart/signed" => {
            let protocol = content_type.get("protocol").unwrap_or_default().trim().to_ascii_lowercase();
            if protocol != "application/pgp-signature" {
                return None;
            }
            // Only a PGP/MIME message at the top is all of the message.
            let coverage = Coverage { whole: path.is_empty(), path: path.clone(), span: None };
            let Some(boundary) = content_type.get("boundary").filter(|b| !b.is_empty()) else {
                return Some(Checked { outcome: Outcome::cant(CantCheck::Unreadable), coverage });
            };
            let parts = mime::parts(body, boundary, 3);
            // RFC 1847 §2.1: exactly two parts, what was signed and the signature.
            let [signed, signature] = parts.as_slice() else { return Some(Checked { outcome: Outcome::cant(CantCheck::Unreadable), coverage }) };
            let (sig_headers, sig_body) = mime::split(signature);
            Some(detached(signed, &mime::decode(&sig_headers.encoding(), sig_body), coverage, cx))
        }
        "text/plain" => cleartext(&mime::decode(&headers.encoding(), body), path.is_empty(), path.clone(), cx),
        // A mailing list's wrapper: its first part, which is then only part of the message.
        // Never into `multipart/alternative`, whose other alternatives would be shown unsigned.
        "multipart/mixed" if path.len() < MAX_DEPTH => {
            let boundary = content_type.get("boundary").filter(|b| !b.is_empty())?;
            let first = *mime::parts(body, boundary, 1).first()?;
            let (part_headers, part_body) = mime::split(first);
            path.push(0);
            find(&part_headers, part_body, path, cx)
        }
        _ => None,
    }
}

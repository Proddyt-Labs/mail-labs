// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The halves of a Digitally signed message (#30), for its Digital signature to be checked
//! (`mailcraft-smime`, and OpenPGP's checker): of `multipart/signed` (RFC 1847 §2.1), the signed
//! part exactly as it came, MIME header and all, and the signature part's bytes; of S/MIME's
//! `application/pkcs7-mime` (RFC 8551 §3.2), the CMS it carries. Read from the bytes the message
//! came as ([`crate::Message::original`]); nothing here checks anything.

use crate::header::{self, Headers, parse_params};
use crate::transfer;

/// How deep into the first part of nested multiparts a signed message is looked for, as
/// [`crate::protection`] looks.
const MAX_DEPTH: usize = 4;

/// Which kind of Digital signature a message carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignedKind {
    /// `multipart/signed` with `application/pkcs7-signature`: S/MIME, detached.
    SmimeDetached,
    /// `application/pkcs7-mime`: S/MIME's CMS in one part (signed data, or enveloped data,
    /// which the CMS itself tells).
    SmimeOpaque,
    /// `multipart/signed` with `application/pgp-signature`: PGP/MIME (RFC 3156 §5).
    PgpDetached,
}

/// The halves of a Digitally signed message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedParts {
    pub kind: SignedKind,
    /// The signed part as it came, header and body, without the line end before the next
    /// boundary (RFC 1847 §2.1). Empty for [`SignedKind::SmimeOpaque`], whose CMS holds it.
    pub content: Vec<u8>,
    /// The signature part's bytes, its transfer encoding undone (the CMS or the OpenPGP
    /// signature); for [`SignedKind::SmimeOpaque`], the CMS.
    pub signature: Vec<u8>,
    /// The signed part is the whole message body (it is the message's top level): `false` when
    /// it is only the first part of a wrapper (a list's footer added after it, say), whose other
    /// parts nobody signed.
    pub whole: bool,
    /// The message's header names exactly one From mailbox (one field, one address): a
    /// signature can be for its sender only then.
    pub one_from: bool,
}

/// The halves of the message `bytes` when it is Digitally signed (or, for
/// [`SignedKind::SmimeOpaque`], may be): at its top level, or the first part of a multipart
/// wrapping it, as deep as [`MAX_DEPTH`] ([`SignedParts::whole`] says which), never inside a
/// `multipart/alternative` (whose other versions are shown instead as often). `None` for any other
/// message. Never fails.
pub fn signed_parts(bytes: &[u8]) -> Option<SignedParts> {
    let (headers, body) = header::split(bytes, true);
    let mut parts = of_part(&headers, body, 0)?;
    parts.one_from = matches!(sender_of(&headers), Sender::One(_));
    Some(parts)
}

/// The text part of a message that may hold a cleartext-signed ("inline PGP", RFC 9580 §7)
/// block, as this reader reads it: the part whose text the message's body is made from, for
/// OpenPGP's checker to check the very words that are shown (GHSA-pmw2-38rr-fqq9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedText {
    /// The part's body, its transfer encoding undone: the bytes its text is read from.
    pub text: Vec<u8>,
    /// The part as it came, header and body.
    pub part: Vec<u8>,
    /// The part is the message's own body (its top level): `false` when it is only the first
    /// part of a `multipart/mixed` wrapping it (a list's footer added after it, say).
    pub whole: bool,
}

/// The text part of the message `bytes` a cleartext signature would be in, read as the reading
/// pane reads it (`parse`): its body when that is plain text (RFC 2045: one that doesn't say what
/// it is, or says something that isn't a media type, is), or the first part of a `multipart/mixed`
/// wrapping it, as deep as [`MAX_DEPTH`]. Never a part shown as a file (one that says
/// `attachment` or gives a file name), never inside any other multipart
/// (`multipart/alternative`'s other versions are shown instead as often), and never a text in a
/// character set whose bytes aren't the lines it shows (UTF-16, ISO-2022-JP:
/// [`mailcraft_charset::keeps_ascii`]). `None` for any other message, and for one that is
/// `multipart/signed` ([`signed_parts`]). Whether the text holds a signature is not looked at.
/// Never fails.
pub fn signed_text(bytes: &[u8]) -> Option<SignedText> {
    let (mut headers, mut body) = header::split(bytes, true);
    let mut part = bytes;
    for depth in 0..=MAX_DEPTH {
        let content_type = headers.get("content-type").map(parse_params).unwrap_or_default();
        let disposition = headers.get("content-disposition").map(parse_params).unwrap_or_default();
        let file_name = disposition.text("filename").or_else(|| content_type.text("name")).filter(|n| !n.is_empty());
        if disposition.value == "attachment" || file_name.is_some() {
            return None;
        }
        let media_type = Some(content_type.value.as_str()).filter(|t| crate::parse::is_media_type(t)).unwrap_or("text/plain");
        match media_type {
            "text/plain" => {
                if !mailcraft_charset::keeps_ascii(content_type.get("charset").unwrap_or("")) {
                    return None;
                }
                return Some(SignedText { text: decoded(&headers, body), part: part.to_vec(), whole: depth == 0 });
            }
            "multipart/mixed" if depth < MAX_DEPTH => {
                let boundary = content_type.get("boundary").filter(|b| !b.is_empty())?;
                part = crate::parse::split_multipart(body, boundary, 1).into_iter().next()?;
                (headers, body) = header::split(part, false);
            }
            _ => return None,
        }
    }
    None
}

/// Whether `media_type` (lower case) is that of a detached signature's part: S/MIME's (RFC 8551
/// §3.5), also in its old form, or PGP/MIME's (RFC 3156 §5).
pub(crate) fn is_signature_type(media_type: &str) -> bool {
    matches!(media_type, "application/pkcs7-signature" | "application/x-pkcs7-signature" | "application/pgp-signature")
}

/// Who the header of a message or entity says sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sender {
    /// It has no From field (as an entity inside an encryption usually hasn't).
    Missing,
    /// Exactly one From field, naming one mailbox: its address.
    One(String),
    /// Several From fields, or one that doesn't name exactly one mailbox with an address: nobody
    /// alone.
    Unclear,
}

/// Who the header of the message (or entity) `bytes` says sent it. Never fails.
pub fn sender(bytes: &[u8]) -> Sender {
    sender_of(&header::split(bytes, true).0)
}

fn sender_of(headers: &Headers) -> Sender {
    let froms: Vec<&str> = headers.0.iter().filter(|f| f.name.eq_ignore_ascii_case("from")).map(|f| f.value.as_str()).take(2).collect();
    match froms.as_slice() {
        [] => Sender::Missing,
        [one] => match crate::address::parse_list(one).as_slice() {
            [mailbox] if !mailbox.email.trim().is_empty() => Sender::One(mailbox.email.clone()),
            _ => Sender::Unclear,
        },
        _ => Sender::Unclear,
    }
}

fn of_part(headers: &Headers, body: &[u8], depth: usize) -> Option<SignedParts> {
    let content_type = headers.get("content-type").map(parse_params).unwrap_or_default();
    let media_type = content_type.value.as_str();
    let disposition = headers.get("content-disposition").map(parse_params).unwrap_or_default();
    let pkcs7 = matches!(media_type, "application/pkcs7-mime" | "application/x-pkcs7-mime");
    // (A part of such a type sent along as a file is not the message's: see `protection`.)
    if disposition.value == "attachment" && (depth > 0 || !pkcs7) {
        return None;
    }
    match media_type {
        "multipart/signed" => {
            let protocol = content_type.get("protocol").unwrap_or_default().trim().to_ascii_lowercase();
            let kind = match protocol.as_str() {
                "application/pkcs7-signature" | "application/x-pkcs7-signature" => SignedKind::SmimeDetached,
                "application/pgp-signature" => SignedKind::PgpDetached,
                _ => return None,
            };
            let boundary = content_type.get("boundary").filter(|b| !b.is_empty())?;
            let parts = crate::parse::split_multipart(body, boundary, 3);
            let [content, signature] = parts.as_slice() else { return None };
            let (sig_headers, sig_body) = header::split(signature, false);
            // The second part is the signature only when it is of the type `protocol` names (RFC
            // 1847 §2.1): any other is a part of the message, shown as one, and nobody's signature.
            let sig_type = sig_headers.get("content-type").map(parse_params).unwrap_or_default().value;
            let fits = match kind {
                SignedKind::SmimeDetached => matches!(sig_type.as_str(), "application/pkcs7-signature" | "application/x-pkcs7-signature"),
                _ => sig_type == "application/pgp-signature",
            };
            if !fits {
                return None;
            }
            Some(SignedParts { kind, content: content.to_vec(), signature: decoded(&sig_headers, sig_body), whole: depth == 0, one_from: false })
        }
        _ if pkcs7 => {
            // (`smime-type` names what is inside; the CMS says it too, and is what is believed.)
            let decoded = decoded(headers, body);
            (!decoded.is_empty()).then_some(SignedParts {
                kind: SignedKind::SmimeOpaque,
                content: Vec::new(),
                signature: decoded,
                whole: depth == 0,
                one_from: false,
            })
        }
        // (Never into `multipart/alternative`: a signed first version beside an unsigned one
        // would lend the other its signature.)
        multipart if multipart.starts_with("multipart/") && multipart != "multipart/alternative" && depth < MAX_DEPTH => {
            let boundary = content_type.get("boundary").filter(|b| !b.is_empty())?;
            let first = crate::parse::split_multipart(body, boundary, 1);
            let (part_headers, part_body) = header::split(first.first()?, false);
            of_part(&part_headers, part_body, depth.saturating_add(1))
        }
        _ => None,
    }
}

/// `body` with the transfer encoding its `headers` name undone: base64 or quoted-printable;
/// anything else as it is.
fn decoded(headers: &Headers, body: &[u8]) -> Vec<u8> {
    let encoding = headers.get("content-transfer-encoding").map(|e| e.trim().to_ascii_lowercase()).unwrap_or_default();
    match encoding.as_str() {
        "base64" => transfer::base64_decode(body),
        "quoted-printable" => transfer::qp_decode(body),
        _ => body.to_vec(),
    }
}

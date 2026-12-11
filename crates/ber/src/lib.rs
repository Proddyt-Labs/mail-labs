// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reading the TLVs of ASN.1 BER and DER (X.690), and turning BER into DER where they differ in
//! what CMS writers use: indefinite lengths (which streaming signers write) and OCTET STRINGs in
//! pieces (constructed). What is DER already is kept byte for byte, an element with a definite
//! length inside an indefinite one too, so that the bytes a signature covers (signed attributes,
//! a certificate's body) are those the signer wrote. For S/MIME (#30): `mailcraft-smime` checks
//! signatures with it, and a message's reader takes out what an opaque signed one holds
//! ([`signed_content`]).
//!
//! The input is hostile: lengths are checked against what is there, nesting is bounded
//! ([`MAX_DEPTH`]), and the work is linear in the input: each element is read a few times at most,
//! however deep it is.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// CMS's id-signedData and id-data (RFC 5652 §5.1, §4), as DER.
const SIGNED_DATA: &[u8] = &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02];
const DATA: &[u8] = &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];

/// What the CMS `cms` holds when it is SignedData with its content inside, of type id-data: the
/// MIME entity an opaque signed message (`application/pkcs7-mime`, RFC 8551 §3.5) signed, for
/// reading as the message. Nothing is checked here (`mailcraft-smime` checks it); `None` for any
/// other CMS (an Encrypted message's enveloped data) or bytes that aren't one.
pub fn signed_content(cms: &[u8]) -> Option<Vec<u8>> {
    let der = to_der(cms)?;
    let (info, _) = read(&der)?;
    let info = children(info.value)?;
    let [oid, explicit] = info.as_slice() else { return None };
    if oid.whole != SIGNED_DATA || explicit.tag != 0xa0 {
        return None;
    }
    let (signed, _) = read(explicit.value)?;
    let signed = children(signed.value)?;
    let encap = signed.get(2).filter(|e| e.tag == 0x30)?;
    let encap = children(encap.value)?;
    let [kind, content] = encap.as_slice() else { return None };
    if kind.whole != DATA || content.tag != 0xa0 {
        return None;
    }
    let (octets, rest) = read(content.value)?;
    (octets.tag == 0x04 && rest.is_empty()).then(|| octets.value.to_vec())
}

/// How deep elements may nest.
pub const MAX_DEPTH: usize = 48;
/// The most elements a value of `len` bytes is read as when it is written again as DER
/// ([`to_der`]): each is remembered while it is, so it is tied to the size of the input (one for
/// each 256 bytes, never fewer than 4,096), and hostile input of millions of tiny ones is refused
/// rather than remembered. Real CMS and PKCS #12 files have thousands at most, and a long value
/// in pieces has pieces of kilobytes.
pub fn max_elements(len: usize) -> usize {
    (len / 256).max(1 << 12)
}

/// The universal tag of an OCTET STRING, and of one in pieces.
const OCTET_STRING: u8 = 0x04;
const OCTET_STRING_PIECES: u8 = 0x24;

/// One element: its tag bytes, and its value (the content octets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tlv<'a> {
    /// The tag's first byte (class, constructed bit, number below 31).
    pub tag: u8,
    /// The whole element, tag and length included.
    pub whole: &'a [u8],
    /// Its content octets.
    pub value: &'a [u8],
}

/// The tag bytes at the start of `bytes`: one, or a high tag number in up to four more.
fn tag_len(bytes: &[u8]) -> Option<usize> {
    #[cfg(test)]
    tests::HEADERS.with(|n| n.set(n.get().saturating_add(1)));
    let first = *bytes.first()?;
    if first & 0x1f != 0x1f {
        return Some(1);
    }
    // High tag number: base-128 bytes, the last without its top bit.
    for (i, b) in bytes.iter().enumerate().skip(1).take(4) {
        if b & 0x80 == 0 {
            return i.checked_add(1);
        }
    }
    None
}

/// The length at the start of `bytes`: `(length, bytes it took)`, `None` for an indefinite one
/// (`Some((None, 1))`) is told apart by the caller.
fn length(bytes: &[u8]) -> Option<(Option<usize>, usize)> {
    let first = *bytes.first()?;
    if first < 0x80 {
        return Some((Some(usize::from(first)), 1));
    }
    if first == 0x80 {
        return Some((None, 1));
    }
    let n = usize::from(first & 0x7f);
    if n > 4 {
        return None;
    }
    let digits = bytes.get(1..n.checked_add(1)?)?;
    let len = digits.iter().fold(0usize, |acc, d| (acc << 8) | usize::from(*d));
    Some((Some(len), n.checked_add(1)?))
}

/// The element at the start of `bytes` with a definite length, and what follows it. `None` for
/// an indefinite length, or one longer than what is there.
pub fn read(bytes: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let t = tag_len(bytes)?;
    let tag = *bytes.first()?;
    let (len, l) = length(bytes.get(t..)?)?;
    let len = len?;
    let start = t.checked_add(l)?;
    let end = start.checked_add(len)?;
    let value = bytes.get(start..end)?;
    let whole = bytes.get(..end)?;
    Some((Tlv { tag, whole, value }, bytes.get(end..)?))
}

/// The elements of `value`, each with a definite length; `None` when one can't be read.
pub fn children(mut value: &[u8]) -> Option<Vec<Tlv<'_>>> {
    let mut out = Vec::new();
    while !value.is_empty() {
        let (tlv, rest) = read(value)?;
        out.push(tlv);
        value = rest;
    }
    Some(out)
}

/// `bytes` as DER as far as CMS needs it: indefinite lengths made definite and OCTET STRINGs in
/// pieces joined into one, everything else as it was. One element is read, and must be all of
/// `bytes` (bar trailing zero bytes, which some writers pad with). `None` when it isn't BER.
pub fn to_der(bytes: &[u8]) -> Option<Vec<u8>> {
    to_der_borrowed(bytes).map(std::borrow::Cow::into_owned)
}

/// [`to_der`] without a copy when `bytes` already are DER (the usual case: a large message is
/// not copied to be read).
pub fn to_der_borrowed(bytes: &[u8]) -> Option<std::borrow::Cow<'_, [u8]>> {
    if let Some((_, rest)) = read(bytes)
        && rest.iter().all(|b| *b == 0)
        && der_shaped(bytes.get(..bytes.len().saturating_sub(rest.len()))?, 0)
    {
        return bytes.get(..bytes.len().saturating_sub(rest.len())).map(std::borrow::Cow::Borrowed);
    }
    let mut out = Vec::with_capacity(bytes.len());
    let used = element(bytes, 0, &mut out)?;
    let rest = bytes.get(used..)?;
    rest.iter().all(|b| *b == 0).then_some(std::borrow::Cow::Owned(out))
}

/// Whether the elements of `bytes` all have definite lengths and no OCTET STRING is in pieces,
/// as deep as they go: nothing to change.
fn der_shaped(mut bytes: &[u8], depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    while !bytes.is_empty() {
        let Some((tlv, rest)) = read(bytes) else { return false };
        if tlv.tag == OCTET_STRING_PIECES || (tlv.tag & 0x20 != 0 && !der_shaped(tlv.value, depth.saturating_add(1))) {
            return false;
        }
        bytes = rest;
    }
    true
}

/// What [`measure`] found of one constructed element that is not DER-shaped already: how many
/// bytes of the input it was, and how long its content is as DER. One that is DER-shaped (a
/// definite length, and nothing in it to change) has no entry: it is copied as it is, its lengths
/// as the writer wrote them, since a signature may cover them.
#[derive(Clone, Copy)]
struct Size {
    used: usize,
    content: usize,
}

/// The sizes of the constructed elements of the input to change, by where each starts in it:
/// worked out once, so that writing them is one pass with no copy of a level for each level above
/// it.
type Sizes = std::collections::HashMap<usize, Size>;

/// One more element read on its own (a child of one to change) of the most the input may have
/// ([`max_elements`]); `None` past it.
fn count(counted: &mut usize, more: usize, input: &[u8]) -> Option<()> {
    *counted = counted.checked_add(more)?;
    (*counted <= max_elements(input.len())).then_some(())
}

/// The element at `at` in `input`: how many bytes it was, its length as DER, header and all, and
/// whether it is DER-shaped already. Each element is read once, whether DER-shaped or not: an
/// element is DER-shaped when its length is definite, it is not an OCTET STRING in pieces and its
/// children all are, decided from them as they are read (#2414). `counted` is how many elements
/// have been read on their own, as children of one to change.
fn measure(input: &[u8], at: usize, depth: usize, sizes: &mut Sizes, counted: &mut usize) -> Option<(usize, usize, bool)> {
    if depth > MAX_DEPTH {
        return None;
    }
    let bytes = input.get(at..)?;
    let t = tag_len(bytes)?;
    let tag = *bytes.first()?;
    let (len, l) = length(bytes.get(t..)?)?;
    let start = t.checked_add(l)?;
    if tag & 0x20 == 0 {
        let used = start.checked_add(len?)?;
        bytes.get(..used)?;
        return Some((used, used, true));
    }
    // The children, one after another, to the end of a definite length or to the end mark.
    let mut verbatim = len.is_some() && tag != OCTET_STRING_PIECES;
    let mut children = 0usize;
    let mut content = 0usize;
    let mut pos = start;
    let end = match len {
        Some(len) => Some(start.checked_add(len)?),
        None => None,
    };
    loop {
        match end {
            Some(end) if pos >= end => break,
            None if bytes.get(pos..)?.starts_with(&[0, 0]) => {
                pos = pos.checked_add(2)?;
                break;
            }
            _ => {}
        }
        // (The pieces of an OCTET STRING are OCTET STRINGs, in pieces themselves or not.)
        if tag == OCTET_STRING_PIECES && !matches!(bytes.get(pos), Some(&OCTET_STRING | &OCTET_STRING_PIECES)) {
            return None;
        }
        if !verbatim {
            count(counted, 1, input)?;
        }
        let (n, der, child_verbatim) = measure(input, at.checked_add(pos)?, depth.checked_add(1)?, sizes, counted)?;
        if n == 0 {
            return None;
        }
        children = children.checked_add(1)?;
        if verbatim && !child_verbatim {
            // The children read so far are read on their own too, now that this one changes.
            verbatim = false;
            count(counted, children, input)?;
        }
        // An OCTET STRING in pieces is one of their contents together.
        content = content.checked_add(if tag == OCTET_STRING_PIECES { der_content(input, at.checked_add(pos)?, sizes)? } else { der })?;
        pos = pos.checked_add(n)?;
    }
    if let Some(end) = end
        && pos != end
    {
        return None;
    }
    if verbatim {
        return Some((pos, pos, true));
    }
    sizes.insert(at, Size { used: pos, content });
    let header_tag = if tag == OCTET_STRING_PIECES { 1 } else { t };
    Some((pos, used_der(header_tag, content)?, false))
}

/// The length of a DER element with a tag of `tag` bytes and `content` bytes of content.
fn used_der(tag: usize, content: usize) -> Option<usize> {
    let mut l = Vec::new();
    put_length(&mut l, content);
    tag.checked_add(l.len())?.checked_add(content)
}

/// The DER content length of the (measured) element at `at`: as written when it is DER-shaped.
fn der_content(input: &[u8], at: usize, sizes: &Sizes) -> Option<usize> {
    if let Some(s) = sizes.get(&at) {
        return Some(s.content);
    }
    let bytes = input.get(at..)?;
    let t = tag_len(bytes)?;
    let (len, _) = length(bytes.get(t..)?)?;
    len
}

/// Write the (measured) element at `at` in `input` to `out` as DER; how many bytes it was.
fn write(input: &[u8], at: usize, sizes: &Sizes, pieces: bool, out: &mut Vec<u8>) -> Option<usize> {
    let bytes = input.get(at..)?;
    let t = tag_len(bytes)?;
    let tag_bytes = bytes.get(..t)?;
    let tag = *tag_bytes.first()?;
    let (len, l) = length(bytes.get(t..)?)?;
    let start = t.checked_add(l)?;
    let Some(size) = sizes.get(&at).copied() else {
        // DER-shaped ([`measure`]): as it was, or a piece's bytes alone. (A piece in pieces
        // itself always has its size.)
        let used = start.checked_add(len?)?;
        let keep = match (pieces, tag & 0x20 == 0) {
            (false, _) => bytes.get(..used)?,
            (true, true) => bytes.get(start..used)?,
            (true, false) => return None,
        };
        out.extend_from_slice(keep);
        return Some(used);
    };
    if tag == OCTET_STRING_PIECES {
        if !pieces {
            out.push(OCTET_STRING);
            put_length(out, size.content);
        }
    } else {
        out.extend_from_slice(tag_bytes);
        put_length(out, size.content);
    }
    let inner_pieces = tag == OCTET_STRING_PIECES;
    let mut pos = start;
    while pos < size.used {
        if bytes.get(pos..)?.starts_with(&[0, 0]) && len.is_none() {
            break;
        }
        let n = write(input, at.checked_add(pos)?, sizes, inner_pieces, out)?;
        pos = pos.checked_add(n)?;
    }
    Some(size.used)
}

/// Write the element at the start of `bytes` to `out` as DER; how many bytes of `bytes` it was.
fn element(bytes: &[u8], depth: usize, out: &mut Vec<u8>) -> Option<usize> {
    let mut sizes = Sizes::new();
    let (used, der, _) = measure(bytes, 0, depth, &mut sizes, &mut 0)?;
    out.reserve(der);
    write(bytes, 0, &sizes, false, out)?;
    Some(used)
}

/// A definite length in DER's shortest form.
fn put_length(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
        return;
    }
    let bytes = len.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count();
    let digits = bytes.get(skip..).unwrap_or_default();
    out.push(0x80 | digits.len() as u8);
    out.extend_from_slice(digits);
}

#[cfg(test)]
mod tests;

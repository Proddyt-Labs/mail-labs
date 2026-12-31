// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mail addresses a calendar server knows a person by (`calendar-user-address-set`, RFC 6638
//! section 2.4.1), as an answer to [`crate::request::Endpoint::propfind_own_addresses`] says them.

use crate::href::Origin;
use crate::xml::{self, CALDAV, DAV, Node};

/// Most addresses read of one answer.
const MAX_ADDRESSES: usize = 1_000;
/// The scheme of a mail address there; others (a path on the server, `urn:uuid:`) are none.
const MAILTO: &str = "mailto:";

/// The mail addresses in an answer about `principal`. `None` when it isn't one: not a multistatus,
/// about another address, or an error of the server's. An empty list when the principal is no person
/// (a group, a room, a thing: `calendar-user-type`, RFC 6638 section 2.4.2), or has none.
pub fn addresses(body: &[u8], origin: &Origin, principal: &str) -> Option<Vec<String>> {
    let root = xml::parse(body).ok().filter(|root| root.is(DAV, "multistatus"))?;
    let about = |r: &&Node| r.is(DAV, "response") && r.value(DAV, "href").is_some_and(|href| origin.is_same(principal, href));
    let response = root.children.iter().find(about)?;
    // (Every property has a status of its own: one that couldn't be read just now isn't one that
    // isn't there.)
    let mut parts = response.children.iter().filter(|n| n.is(DAV, "propstat")).peekable();
    parts.peek()?;
    if parts.any(unsaid) {
        return None;
    }
    let named = |name: &str| xml::properties(response).find(|p| p.is(CALDAV, name));
    let person = named("calendar-user-type").map(|p| p.text.trim()).is_none_or(|kind| kind.is_empty() || kind.eq_ignore_ascii_case("INDIVIDUAL"));
    let Some(set) = named("calendar-user-address-set").filter(|_| person) else { return Some(Vec::new()) };
    Some(set.children.iter().filter(|c| c.is(DAV, "href")).filter_map(|href| mail(&href.text)).take(MAX_ADDRESSES).collect())
}

/// Whether the server couldn't or wouldn't say these properties: neither what they are nor that it
/// hasn't them (404).
fn unsaid(propstat: &Node) -> bool {
    let code = propstat.value(DAV, "status").and_then(crate::answer::status_code);
    code.is_none_or(|code| code != 404 && !(200..300).contains(&code))
}

/// Whether an answer to [`crate::request::Endpoint::propfind_principal`] holds that who is signed in
/// couldn't be said, which isn't that it is nobody.
pub fn principal_unsaid(body: &[u8]) -> bool {
    let names_it = |part: &Node| part.child(DAV, "prop").is_some_and(|prop| prop.child(DAV, "current-user-principal").is_some());
    xml::parse(body).is_ok_and(|root| {
        let responses = root.children.iter().filter(|n| n.is(DAV, "response"));
        responses.flat_map(|r| &r.children).any(|n| n.is(DAV, "propstat") && names_it(n) && unsaid(n))
    })
}

/// The address of a `mailto:` that names one and says nothing more (RFC 6068).
fn mail(href: &str) -> Option<String> {
    let href = href.trim();
    let address = href.get(..MAILTO.len()).filter(|scheme| scheme.eq_ignore_ascii_case(MAILTO)).and_then(|_| href.get(MAILTO.len()..))?;
    if address.contains('?') {
        return None;
    }
    let mut bytes = Vec::with_capacity(address.len());
    let mut rest = address.bytes();
    while let Some(byte) = rest.next() {
        let mut digit = || rest.next().and_then(|b| char::from(b).to_digit(16)).and_then(|d| u8::try_from(d).ok());
        bytes.push(if byte == b'%' { digit()?.checked_mul(16)?.checked_add(digit()?)? } else { byte });
    }
    mailcraft_model::mail_address(std::str::from_utf8(&bytes).ok()?)
}

#[cfg(test)]
#[path = "own_tests.rs"]
mod tests;

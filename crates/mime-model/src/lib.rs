// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MailCraft's messages ([`mailcraft_model::Message`]) as Internet messages: the reader and the
//! writer of `mailcraft-mime`, which work on that crate's own types and are reusable outside the
//! client (#1235), with the conversion to and from the mailbox's model, and [`rich`] text to HTML
//! and back. Nothing here does I/O.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod rich;

use mailcraft_mime as mime;
use std::collections::BTreeSet;

use mailcraft_model::shown::{PartIndex, is_picture_part};
use mailcraft_model::{Address, Attachment, Body, FlagStatus, Importance, Message, Original};

pub use mailcraft_mime::{MboxItem, MboxReader, NOT_ENCRYPTED, NOT_SIGNED, WriteOptions, is_encrypted, multipart_encrypted, smime_enveloped};

/// Read an Internet message (an `.eml` file, or what a server hands over) as a message of the
/// mailbox: [`mailcraft_mime::parse`], with `received` the `Date` as well. Never fails.
pub fn parse(bytes: &[u8]) -> Message {
    to_model(mime::parse(bytes))
}

/// [`parse`] for a message as its server or a file gave it: a Digitally signed or Encrypted one
/// keeps the bytes it came as ([`mailcraft_mime::parse_fetched`]).
pub fn parse_fetched(bytes: &[u8]) -> Message {
    to_model(mime::parse_fetched(bytes))
}

/// [`parse_fetched`] with no part marked as drawn: for a message whose server says afterwards
/// whether it is a draft, which marks it with [`mark_drawn`] once that is known.
pub fn parse_fetched_unmarked(bytes: &[u8]) -> Message {
    unmarked(mime::parse_fetched(bytes))
}

/// [`parse`] with the files as they were attached, none opened nor given a
/// name it didn't come with ([`mailcraft_mime::parse_attached`]), and no part marked as drawn.
pub fn parse_attached(bytes: &[u8]) -> Message {
    unmarked(mime::parse_attached(bytes))
}

/// The messages of an mbox file ([`mailcraft_mime::mbox_messages`]).
pub fn parse_mbox(bytes: &[u8]) -> Vec<Message> {
    mbox_messages(bytes).collect()
}

/// How many messages an mbox file holds, without reading them ([`mailcraft_mime::count_mbox`]).
pub fn count_mbox(bytes: &[u8]) -> usize {
    mime::count_mbox(bytes)
}

/// The messages of an mbox file one at a time, so that a caller can stop early.
pub fn mbox_messages(bytes: &[u8]) -> impl Iterator<Item = Message> + '_ {
    mime::mbox_messages(bytes).map(to_model)
}

/// Write a message as RFC 5322 + MIME bytes ([`mailcraft_mime::write`]).
pub fn write(message: &Message, opts: &WriteOptions) -> Vec<u8> {
    mime::write(&from_model(message), opts)
}

/// `message` as it goes to other people (#2350): [`write()`] without the marks that are this
/// mailbox's alone (read, answered, flagged), which would go out as `Status`, `X-Status` and
/// `X-MailCraft-Flag`.
pub fn write_to_send(message: &Message, opts: &WriteOptions) -> Vec<u8> {
    let unmarked = Message { read: false, answered: false, flag: FlagStatus::None, ..message.clone() };
    write(&unmarked, opts)
}

/// `message` as [`write()`] writes it, for a copy put on a mail server
/// ([`mailcraft_mime::write_placed`]).
pub fn write_placed(message: &Message, opts: &WriteOptions, marker: &str) -> Vec<u8> {
    mime::write_placed(&from_model(message), opts, marker)
}

/// Whether [`write()`] writes `message`'s body as the bytes it came as (#30).
pub fn writes_original(message: &Message) -> bool {
    mime::writes_original(&from_model(message))
}

/// The body of `message` as the entity a Digital signature is made over (#30,
/// [`mailcraft_mime::signable`]).
pub fn signable(message: &Message) -> Vec<u8> {
    mime::signable(&from_model(message))
}

/// The kind of Digital signature carried by the original MIME body.
pub fn signed_kind(message: &Message) -> Option<mime::SignedKind> {
    mime::signed_kind(&from_model(message))
}

/// Whether `message` was to be Digitally signed at Send ([`Message::sign_with`]) and what it would
/// be written as isn't a signed message of that key's form: no signed body kept, one that isn't
/// `multipart/signed` with a signature, or one signed in the other form (S/MIME for an OpenPGP
/// key, or the other way round; [`mailcraft_mime::signed_kind`]). Every path that sends mail
/// refuses such a message (#30).
pub fn signature_missing(message: &Message) -> bool {
    use mailcraft_model::digital_signature::SignatureFormat;
    let Some(key) = &message.sign_with else { return false };
    // Signed and then Encrypted: the signed body is inside the encryption (the host signs first and
    // stops if it can't, `apps/mailcraft`'s `encrypting`), so what shows here is the encrypted body;
    // that it is one is [`encryption_missing`]'s to say.
    if message.encrypt_with.is_some() && !encryption_missing(message) {
        return false;
    }
    let wanted = match key.format {
        SignatureFormat::Smime => mime::SignedKind::SmimeDetached,
        SignatureFormat::OpenPgp => mime::SignedKind::PgpDetached,
    };
    signed_kind(message) != Some(wanted)
}

/// Write messages as an mbox file ([`mailcraft_mime::write_mbox`]).
pub fn write_mbox(messages: &[&Message], opts: &WriteOptions) -> Vec<u8> {
    let converted: Vec<mime::Message> = messages.iter().map(|m| from_model(m)).collect();
    mime::write_mbox(&converted.iter().collect::<Vec<_>>(), opts)
}

/// A message read by `mailcraft-mime` as one of the mailbox, which is new: no id, account or
/// folder, and nothing of a server's. `received` is the `Date`. The parts its HTML draws are
/// marked ([`mark_drawn`]).
pub fn to_model(m: mime::Message) -> Message {
    let mut out = unmarked(m);
    mark_drawn(&mut out);
    out
}

fn unmarked(m: mime::Message) -> Message {
    // Every field named, so a field added to mime's Message fails to compile here until it is carried.
    let mime::Message {
        message_id,
        in_reply_to,
        references,
        from,
        reply_to,
        to,
        cc,
        bcc,
        subject,
        date,
        body,
        hidden_text,
        attachments,
        read,
        flag,
        importance,
        read_receipt,
        reaction,
        categories,
        answered,
        draft,
        headers,
        read_header,
        read_header_cut,
        headers_cut,
        parts_cut,
        fresh_stamps,
        results_end_dropped,
        results_aside_end_dropped,
        original,
    } = m;
    // What is read by name stays on the message; every other line goes to its block, in place.
    let (headers, header_block) = mailcraft_model::headers::split(headers);
    Message {
        message_id,
        in_reply_to,
        references,
        from: address(from),
        reply_to: addresses(reply_to),
        to: addresses(to),
        cc: addresses(cc),
        bcc: addresses(bcc),
        subject,
        date,
        received: date,
        body: Body { text: body.text, html: body.html },
        hidden_text,
        attachments: attachments
            .into_iter()
            .map(|a| Attachment { name: a.name, mime: a.mime, content_id: a.content_id, inline: a.inline, data: a.data, ..Default::default() })
            .collect(),
        read,
        flag: match flag {
            mime::FlagStatus::None => FlagStatus::None,
            mime::FlagStatus::Flagged => FlagStatus::Flagged,
            mime::FlagStatus::Complete => FlagStatus::Complete,
        },
        importance: match importance {
            mime::Importance::Low => Importance::Low,
            mime::Importance::Normal => Importance::Normal,
            mime::Importance::High => Importance::High,
        },
        read_receipt,
        reaction,
        categories,
        answered,
        draft,
        headers,
        header_block,
        read_header,
        read_header_cut,
        headers_cut,
        parts_cut,
        fresh_stamps,
        hops_kept: true,
        // (Not when a field read into the message ended a run of them: where it ended is lost.)
        results_ends_kept: !results_end_dropped,
        // (Its run read past the lines the server writes among its results: they and the line
        // after them stayed, #2706.)
        results_asides_kept: !results_end_dropped && !results_aside_end_dropped,
        original: original.map(|data| Original { data, kept: None }),
        ..Message::default()
    }
}

/// The parts `html` draws in place, by index: a picture (by [`is_picture_part`]) that an
/// `<img>` the reading pane lays out names by `cid:` ([`part_for`], the first part of a
/// `Content-ID` only). An `<img>` that is never drawn names nothing: one hidden (`display:none`,
/// `hidden`), of two pixels or less, or only text inside `<template>`, `<style>`, `<script>`,
/// `<textarea>` or `<title>`. The HTML is laid out once, within `mailcraft-html`'s caps.
pub fn drawn_parts(html: &str, attachments: &[Attachment]) -> BTreeSet<usize> {
    if !attachments.iter().any(|a| !a.content_id.is_empty()) {
        return BTreeSet::new();
    }
    // (A speck draws nothing that can be seen.)
    let tiny = |n: &Option<u16>| n.is_some_and(|n| n <= 2);
    let parts = PartIndex::new(attachments);
    let blocks = mailcraft_html::parse_text(html);
    mailcraft_html::images(&blocks)
        .into_iter()
        .filter_map(|b| match &b.kind {
            mailcraft_html::BlockKind::Image { src, width, height, .. } if !tiny(width) && !tiny(height) => parts.find(src),
            _ => None,
        })
        .filter(|(_, a)| is_picture_part(a))
        .map(|(i, _)| i)
        .collect()
}

/// Mark inline the parts of `m` its HTML draws ([`drawn_parts`]), however the sender labelled
/// them, so that they are the body's and not attachments wherever the message is listed, with its
/// body in memory or on disk (#1970). A draft is left as it is (its parts go up as they are).
/// Whether anything changed.
pub fn mark_drawn(m: &mut Message) -> bool {
    let Some(html) = m.body.html.as_deref().filter(|_| !m.draft) else { return false };
    if !m.attachments.iter().any(|a| !a.inline && !a.content_id.is_empty()) {
        return false;
    }
    let drawn = drawn_parts(html, &m.attachments);
    mark_parts(&mut m.attachments, &drawn)
}

/// Mark inline the parts `drawn` names that aren't yet, each with the type its bytes are (so
/// that it is still known for a picture once its bytes are on disk): whether anything changed.
pub fn mark_parts(attachments: &mut [Attachment], drawn: &BTreeSet<usize>) -> bool {
    let mut changed = false;
    for i in drawn {
        if let Some(a) = attachments.get_mut(*i).filter(|a| !a.inline) {
            a.inline = true;
            if let Some(kind) = mailcraft_model::shown::picture_kind(&a.data) {
                a.mime = kind.to_string();
            }
            changed = true;
        }
    }
    changed
}

/// What of a message of the mailbox an Internet message carries, for `mailcraft-mime` to write.
/// A file or an original kept outside memory is written as what is in memory (nothing): whoever
/// writes such a message brings its bytes in first.
pub fn from_model(m: &Message) -> mime::Message {
    let address = |a: &Address| mime::Address { name: a.name.clone(), email: a.email.clone() };
    let addresses = |list: &[Address]| list.iter().map(address).collect();
    mime::Message {
        message_id: m.message_id.clone(),
        in_reply_to: m.in_reply_to.clone(),
        references: m.references.clone(),
        from: address(&m.from),
        reply_to: addresses(&m.reply_to),
        to: addresses(&m.to),
        cc: addresses(&m.cc),
        bcc: addresses(&m.bcc),
        subject: m.subject.clone(),
        date: m.date,
        body: mime::Body { text: m.body.text.clone(), html: m.body.html.clone() },
        hidden_text: m.hidden_text.clone(),
        attachments: m
            .attachments
            .iter()
            .map(|a| mime::Attachment {
                name: a.name.clone(),
                mime: a.mime.clone(),
                content_id: a.content_id.clone(),
                inline: a.inline,
                data: a.data.clone(),
            })
            .collect(),
        read: m.read,
        flag: match m.flag {
            FlagStatus::None => mime::FlagStatus::None,
            FlagStatus::Flagged => mime::FlagStatus::Flagged,
            FlagStatus::Complete => mime::FlagStatus::Complete,
        },
        importance: match m.importance {
            Importance::Low => mime::Importance::Low,
            Importance::Normal => mime::Importance::Normal,
            Importance::High => mime::Importance::High,
        },
        read_receipt: m.read_receipt,
        reaction: m.reaction,
        categories: m.categories.clone(),
        answered: m.answered,
        draft: m.draft,
        headers: m.all_headers(),
        read_header: m.read_header.clone(),
        read_header_cut: m.read_header_cut,
        headers_cut: m.headers_cut,
        parts_cut: m.parts_cut,
        fresh_stamps: m.fresh_stamps,
        results_end_dropped: !m.results_ends_kept,
        results_aside_end_dropped: !m.results_asides_kept,
        original: m.original.as_ref().filter(|o| !o.data.is_empty()).map(|o| o.data.clone()),
    }
}

fn address(a: mime::Address) -> Address {
    Address { name: a.name, email: a.email }
}

fn addresses(list: Vec<mime::Address>) -> Vec<Address> {
    list.into_iter().map(address).collect()
}

/// Whether `message` was to be Encrypted at Send ([`Message::encrypt_with`]) and what it would
/// be written as isn't an Encrypted message: no encrypted body kept, or one that isn't S/MIME's
/// enveloped data or PGP/MIME's `multipart/encrypted`; or a Bcc recipient has no message of their
/// own that is ([`Message::blind_copies`]: one message for everybody would name them in its key
/// lines). Every path that sends mail refuses such a message (#30 part 7).
pub fn encryption_missing(message: &Message) -> bool {
    match &message.encrypt_with {
        Some(_) => {
            body_not_encrypted(message)
                || message.blind_addresses().iter().any(|address| {
                    !message.blind_copies.iter().any(|c| c.address == *address && c.original.is_loaded() && is_encrypted(c.original.data.as_slice()))
                })
        }
        // Encrypt asked for and nothing decided (a message put in the Outbox otherwise than with
        // Send, a draft included, or a recipient's key gone since): it isn't sent in the clear.
        None => message.encrypt == Some(true),
    }
}

/// Whether `message`, to be Encrypted ([`Message::encrypt_with`]), has a body that isn't an Encrypted
/// message: the check for one message of its own ([`Message::blind_messages`]).
pub fn body_not_encrypted(message: &Message) -> bool {
    message.encrypt_with.is_some() && !(writes_original(message) && message.original_bytes().is_some_and(is_encrypted))
}

/// The entity that is encrypted for `message` (#30 part 7, [`mailcraft_mime::entity_to_encrypt`]):
/// the signed body when it was Digitally signed first, else its own content.
pub fn entity_to_encrypt(message: &Message) -> Vec<u8> {
    mime::entity_to_encrypt(&from_model(message))
}

#[cfg(test)]
mod adapter_tests;
#[cfg(test)]
mod drawn_tests;
#[cfg(test)]
mod encrypting_tests;
#[cfg(test)]
mod send_tests;
#[cfg(test)]
mod signing_tests;
#[cfg(test)]
mod tests;

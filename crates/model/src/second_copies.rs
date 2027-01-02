// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message the owner sent to themselves is in the mailbox twice: as it was sent, in Sent Items,
//! and as it arrived. A conversation has it once.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::{Attachment, ContentRef, Id, MailIdentity, Message};

/// How many copies of one message in Sent Items are compared with one that arrived.
const MAX_SENT_COPIES: usize = 16;

/// Of the messages `of` one conversation, those to leave out so that each one the owner sent to
/// themselves is there once. Of the two copies the one that is `kept` stays, else the one that
/// arrived; where both are, both do. `sent` is every Sent Items ([`crate::Mailbox::sent_folders`]).
///
/// They are two copies of one message by their Message-ID and who it is from; one in Sent Items and
/// one that isn't: any others that say the same id are as they come. All of that is what a sender
/// writes, so the two must be the same mail ([`MailIdentity::is_mail`]) and say the same too
/// ([`says_the_same`]): a message that only claims to be the owner's never hides what they sent.
///
/// `digest` is the SHA-256 of a part: of the words ([`bare_words`]) of a text, and of the bytes of a
/// file, as what is kept outside memory is named by; `None` when it can't be read. Asked only of
/// texts whose names differ, which the line ends alone make them do, and of a part of which one copy
/// is in memory and the other isn't.
pub fn second_copies(
    sent: &HashSet<Id>,
    of: &[&Message],
    kept: impl Fn(&Message) -> bool,
    digest: &dyn Fn(CopyPart<'_>) -> Option<[u8; 32]>,
) -> HashSet<Id> {
    let key = |m: &Message, id: &str| (id.to_string(), m.account, m.from.email.to_ascii_lowercase());
    // (By the id it was sent with too, which the one that arrived has when the server filed the sent
    // one under another.)
    let mut went: HashMap<_, Vec<&Message>> = HashMap::new();
    for m in of.iter().filter(|m| !m.draft && sent.contains(&m.folder)) {
        for id in [&m.message_id, &m.sent_id].into_iter().filter(|id| !id.is_empty()) {
            // lean: of more copies of one than this, the rest are shown; each is compared with every
            // one that arrived, and anybody can send many.
            let of_it = went.entry(key(m, id)).or_default();
            if of_it.len() < MAX_SENT_COPIES && of_it.last().is_none_or(|last| last.id != m.id) {
                of_it.push(m);
            }
        }
    }
    let mut out = HashSet::new();
    if went.is_empty() {
        return out;
    }
    for arrived in of.iter().filter(|m| !m.draft && !sent.contains(&m.folder)) {
        for went in went.get(&key(arrived, &arrived.message_id)).into_iter().flatten() {
            if !MailIdentity::of(went).is_mail(arrived, Some(true)) || !says_the_same(went, arrived, digest) {
                continue;
            }
            if !kept(went) {
                out.insert(went.id);
            } else if !kept(arrived) {
                out.insert(arrived.id);
            }
        }
    }
    out
}

/// Whether the text, the HTML and the files of two messages are the same, by what is in memory or
/// by the names of what is kept outside it. What isn't all here, or can't be compared so, isn't the
/// same: both are shown then.
fn says_the_same(a: &Message, b: &Message, digest: &dyn Fn(CopyPart<'_>) -> Option<[u8; 32]>) -> bool {
    if a.partly_here() || b.partly_here() || a.attachments.len() != b.attachments.len() {
        return false;
    }
    let alike = |a: Part<'_>, b: Part<'_>| {
        let here = |a: &str, b: &str| bare_words(a).eq(bare_words(b));
        same(a, b, here) || ((a.0.is_none() || b.0.is_none()) && words(a).and_then(digest).is_some_and(|a| words(b).and_then(digest) == Some(a)))
    };
    let same_file = |f: &Attachment, g: &Attachment| match (f.is_loaded(), g.is_loaded()) {
        (true, true) => f.data == g.data,
        (false, false) => f.kept == g.kept,
        // (One of the two was opened.)
        (here, _) => {
            let (here, outside) = if here { (f, g) } else { (g, f) };
            here.size() == outside.size() && outside.kept.is_some_and(|k| digest(CopyPart::File(&here.data)) == Some(k.sha256))
        }
    };
    // (The files first: they cost the least to compare.)
    a.attachments.iter().zip(&b.attachments).all(|(f, g)| f.name == g.name && f.content_id == g.content_id && same_file(f, g))
        && alike(text(a), text(b))
        && alike(html(a), html(b))
}

/// A part to compare with that of another copy.
#[derive(Clone, Copy)]
pub enum CopyPart<'a> {
    /// A text in memory.
    Text(&'a str),
    /// The name of a text that is kept outside.
    KeptText(ContentRef),
    /// A file in memory.
    File(&'a Arc<Vec<u8>>),
}

fn words(part: Part<'_>) -> Option<CopyPart<'_>> {
    part.0.map(CopyPart::Text).or(part.1.map(CopyPart::KeptText))
}

/// The bytes of `text` but for its line ends, which are those of the program that wrote it, or of the
/// way it came, and for the white space around it.
pub fn bare_words(text: &str) -> impl Iterator<Item = u8> + '_ {
    text.trim().bytes().filter(|c| *c != b'\r')
}

/// A part when it is in memory, and the name of what is kept of it outside.
type Part<'a> = (Option<&'a str>, Option<ContentRef>);

fn text(m: &Message) -> Part<'_> {
    let kept = m.kept.as_deref().and_then(|k| k.text);
    // (Empty while it is kept outside.)
    (Some(m.body.text.as_str()).filter(|t| !t.is_empty() || kept.is_none()), kept)
}

fn html(m: &Message) -> Part<'_> {
    (m.body.html.as_deref(), m.kept.as_deref().and_then(|k| k.html))
}

fn same(a: Part<'_>, b: Part<'_>, alike: impl Fn(&str, &str) -> bool) -> bool {
    match (a, b) {
        ((Some(a), _), (Some(b), _)) => alike(a, b),
        ((_, Some(a)), (_, Some(b))) => a == b,
        ((None, None), (None, None)) => true,
        _ => false,
    }
}

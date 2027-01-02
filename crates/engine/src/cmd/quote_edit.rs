// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Edit Original and Remove Original (#1006): the original a reply or forward in HTML carries
//! below the owner's text becomes text of the message, to be cut, copied and deleted in part as
//! any other, or goes whole. Either is one step of the message's undo, which puts the original
//! back as it was carried (with the files of a forward that went with it). Opening a reply or
//! forward folds the original in with `opening` when the message has not been edited yet: no
//! undo step, and the message is not marked changed. Opening leaves the original as it is when
//! a picture would be lost (from the web, or one a reply cannot keep): Undo would not bring it
//! back.
//!
//! The original is received mail made fit to quote (`mailcraft_html::quotable`): it is read as a
//! paste is, its links held to what a reader follows, its own pictures (`cid:`) put in the text
//! within a message's caps. A picture that can't be (on the web, past the caps, not there) is
//! left out of the text and counted in the answer. On a forward, one the original draws that the
//! text cannot take is put among the files, so it still goes (since #1632 that picture lives on
//! the quote, not among the files already). A reply never carried those as files. An original
//! the read cannot take in whole is refused, and the message is left as it was.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mailcraft_model::pictures::{self as model, MAX_PICTURE_BYTES, MAX_PICTURES, MAX_PICTURES_BYTES};
use mailcraft_model::rich::Mark;
use mailcraft_model::shown::PartIndex;
use mailcraft_model::{Attachment, RichText};
use serde_json::{Value, json};

use super::{bad, fail, p};
use crate::session::QuoteAway;
use crate::{BodyFormat, CmdResult, CommandSpec, Compose, ComposeMode, Quote, Session};

/// The picture a step of undo names when it takes the original out or puts it back: no picture
/// has it (a message's own start at [`model::FIRST_ID`]).
pub(super) const QUOTE_STEP: u32 = 0;

/// Most different pictures of the original looked for; any others are left out.
const MAX_LOOKED: usize = 1000;

/// Tokens [`mailcraft_html::cid_sources`] may read when opening weighs a forward's pictures.
const MAX_CID_TOKENS: usize = 1 << 20;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("compose.editQuote", "Edit Original", "Message", edit_quote)
            .pure()
            .params(r#"{"opening"?: bool} — the original a reply or forward in HTML carries below the text becomes text of the message, after it, to be edited, cut and deleted in part as any other; its pictures (cid:) become pictures of the text within the caps (at most 5 MB each, 20 MB and 30 together), and a forward's file it draws goes as that picture, no longer as a file. Pictures from the web and past the caps are left out of the text; on a forward, one the original draws that the text cannot take is put among the files, so it still goes. Fails, and changes nothing, when the original is too large to take in whole. One step of the message's undo (compose.undo), which puts the original back as it was and takes those added files off again. With `opening` true the original is folded in as part of opening an untouched message: no undo step, and the message is not marked changed; refused once the message has edits, when the message is plain text, and when a picture would be lost (from the web, or one a reply cannot keep). Answers {"picturesLeftOut": number}"#)
            .when_writing(needs_quote),
        CommandSpec::new("compose.removeQuote", "Remove Original", "Message", remove_quote)
            .pure()
            .params(r#"{} — the original a reply or forward in HTML carries below the text is not sent, nor are the forward's files it draws in its text; one step of the message's undo (compose.undo), which puts it back"#)
            .when_writing(needs_quote),
    ]
}

/// Enabled while the message being written carries an original in HTML.
fn needs_quote(s: &Session) -> Option<&'static str> {
    match &s.compose {
        None => Some("no message is being written"),
        Some(_) if s.signature_edit.is_some() => Some("a signature is open"),
        Some(c) if c.quote.is_none() => Some("the message carries no original in HTML below its text"),
        Some(_) => None,
    }
}

fn the_quote(s: &mut Session) -> Result<(&mut Compose, Quote), crate::CmdError> {
    if let Some(reason) = needs_quote(s) {
        return Err(fail(reason));
    }
    let c = s.compose.as_mut().ok_or_else(|| fail("no message is being written"))?;
    let quote = c.quote.clone().ok_or_else(|| fail("the message carries no original in HTML below its text"))?;
    Ok((c, quote))
}

/// The parts the original's pictures are found in, as the window draws it: its own, and for a
/// forward (or a draft whose own are among its files) the message's files, after them.
fn parts_of(c: &Compose, quote: &Quote) -> Vec<Attachment> {
    let answer = matches!(c.mode, ComposeMode::Reply | ComposeMode::ReplyAll);
    let mut parts = quote.pictures.clone();
    if !answer || quote.pictures.is_empty() {
        parts.extend(c.attachments.iter().cloned());
    }
    parts
}

fn same_part(a: &Attachment, b: &Attachment) -> bool {
    a.content_id == b.content_id && a.name == b.name && Arc::ptr_eq(&a.data, &b.data)
}

/// A forward, or a draft reopened from one. A reply never kept the original's pictures as files.
/// A reopened draft is [`ComposeMode::Draft`]; the saved message still says whether it forwards,
/// and its quote still holds the pictures the original draws (#1632).
fn keeps_forward_files(s: &Session, mode: ComposeMode, draft: Option<mailcraft_model::Id>) -> bool {
    match mode {
        ComposeMode::Forward => true,
        ComposeMode::Draft => draft.and_then(|id| s.mailbox.message(id)).and_then(|m| m.answers.as_ref()).is_some_and(|a| a.forward),
        _ => false,
    }
}

/// `added` onto `attachments`, skipping one already there ([`same_part`]).
fn put_files(attachments: &mut Vec<Attachment>, added: &[Attachment]) {
    for a in added {
        if !attachments.iter().any(|have| same_part(have, a)) {
            attachments.push(a.clone());
        }
    }
}

/// Take the original out. `files` are a forward's files the original drew, taken off with it.
/// `added` are pictures of a forward the text could not take, put among the files while it is out.
fn take_out(c: &mut Compose, quote: Quote, files: Vec<Attachment>, added: Vec<Attachment>) {
    c.attachments.retain(|a| !files.iter().any(|f| same_part(a, f)));
    put_files(&mut c.attachments, &added);
    c.quote_away = QuoteAway { quote: Some(quote), files, added };
    c.quote = None;
    c.note_body_edit();
    c.dirty = true;
}

fn edit_quote(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["opening"])?;
    let opening = match v.get("opening") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad("`opening` is true or false")),
    };
    let (mode, draft) = s.compose.as_ref().map(|c| (c.mode, c.draft)).unwrap_or_default();
    let forward = keeps_forward_files(s, mode, draft);
    let (c, quote) = the_quote(s)?;
    if opening && (c.dirty || c.body.undo_len() > 0 || c.body.can_redo()) {
        return Err(fail("the message was already edited"));
    }
    // Plain Text send leaves body pictures out, so opening would drop a forward's pictures
    // that still go as files while the original is carried.
    if opening && c.format != BodyFormat::Html {
        return Err(fail("the message is plain text; switch it to HTML first"));
    }
    let parts = parts_of(c, &quote);
    let own = quote.pictures.len();
    let index = PartIndex::new(&parts);
    let (mut pictures, mut seq) = (c.pictures.clone(), c.picture_seq);
    // The pictures the text holds, and those this puts in it: kept whatever a cap needs.
    let mut held: HashSet<u32> = c.body.text().pictures().into_iter().collect();
    let mut bytes = pictures.iter().filter(|p| held.contains(&p.id)).map(|p| p.data.len()).fold(0usize, usize::saturating_add);
    let mut looked: HashMap<String, Option<u32>> = HashMap::new();
    let mut taken: HashSet<usize> = HashSet::new();
    let mut kept_tags = 0usize;
    let rich = match mailcraft_mime_model::rich::from_quote_with_pictures(&quote.html, &mut |img| {
        let id = match looked.get(&img.cid) {
            Some(id) => *id,
            None if looked.len() >= MAX_LOOKED => None,
            None => {
                // The caps are weighed before a picture's bytes are copied.
                let fits = |a: &Attachment| {
                    model::picture_mime(a.data.as_slice()).is_some()
                        && a.data.len() <= MAX_PICTURE_BYTES
                        && held.len() < MAX_PICTURES
                        && bytes.saturating_add(a.data.len()) <= MAX_PICTURES_BYTES
                };
                let id = index.find(&format!("cid:{}", img.cid)).filter(|(_, a)| fits(a)).and_then(|(i, a)| {
                    let alt = (!img.alt.is_empty()).then_some(img.alt.as_str());
                    let id = model::add(&mut pictures, &mut seq, &held, &a.name, a.data.to_vec(), alt, img.width).ok()?;
                    held.insert(id);
                    bytes = bytes.saturating_add(a.data.len());
                    taken.insert(i);
                    Some(id)
                });
                looked.insert(img.cid.clone(), id);
                id
            }
        };
        kept_tags = kept_tags.saturating_add(usize::from(id.is_some()));
        id
    }) {
        Some(rich) => rich,
        // The closure only filled locals. The message is still as it was.
        None => return Err(fail("the original is too large to edit as text")),
    };
    let left_out = img_tags(&quote.html).saturating_sub(kept_tags);
    // Opening has no undo step, so a picture that would leave the message stays with the
    // read-only original. A forward still sends a cid picture the text cannot take, as a file.
    if opening && pictures_lost_on_open(&quote.html, &parts, &taken, forward, left_out) > 0 {
        return Err(fail("a picture of the original would be left out"));
    }
    // Its From line, under the line across it starts with, tells where it starts in the text.
    let from_line = match rich.paragraphs() {
        [rule, from, ..] if super::compose::is_rule_line(rule) => Some(from.text()),
        _ => None,
    };
    // A blank line between the owner's text and the original.
    let mut fragment = RichText::from_paragraphs(vec![Default::default()]);
    fragment.append(&rich).map_err(|e| fail(e.to_string()))?;
    if opening {
        c.body.append_initial(&fragment).map_err(|e| fail(e.to_string()))?;
    } else {
        c.body.append_marked(&fragment, Mark { picture: QUOTE_STEP, width: None }).map_err(|e| fail(e.to_string()))?;
    }
    (c.pictures, c.picture_seq) = (pictures, seq);
    c.original_lines = from_line.is_some().then(|| super::compose::original_lines(&rich));
    c.original_in_text = from_line;
    let files: Vec<Attachment> = taken.iter().filter(|i| **i >= own).filter_map(|i| parts.get(*i).cloned()).collect();
    // Everything on the quote is what a read-only forward sends with it (`attachments_of` sends
    // every `quote.pictures`, and #1632 put there exactly the parts the HTML draws). One the text
    // took stays in the text; the rest would otherwise leave with the quote. A reply leaves them out.
    let added = if forward {
        quote.pictures.iter().enumerate().filter(|(i, _)| !taken.contains(i)).map(|(_, a)| Attachment { inline: false, ..a.clone() }).collect()
    } else {
        Vec::new()
    };
    if opening {
        c.attachments.retain(|a| !files.iter().any(|f| same_part(a, f)));
        put_files(&mut c.attachments, &added);
        c.quote = None;
        c.quote_away = QuoteAway::default();
    } else {
        take_out(c, quote, files, added);
    }
    Ok(json!({"picturesLeftOut": left_out}))
}

fn remove_quote(s: &mut Session, _: &Value) -> CmdResult {
    let (c, quote) = the_quote(s)?;
    let own = quote.pictures.len();
    let parts = parts_of(c, &quote);
    let drawn = mailcraft_mime_model::drawn_parts(&quote.html, &parts);
    let files: Vec<Attachment> = parts.into_iter().enumerate().filter(|(i, _)| *i >= own && drawn.contains(i)).map(|(_, a)| a).collect();
    c.body.push_mark(Mark { picture: QUOTE_STEP, width: None });
    // (Of an Edit Original that was undone: it can't be done again after this step.)
    (c.original_in_text, c.original_lines) = (None, None);
    take_out(c, quote, files, Vec::new());
    Ok(json!({}))
}

/// A step of undo or redo that took the original out or put it back: the other way round now.
pub(super) fn swap_quote(quote: &mut Option<Quote>, away: &mut QuoteAway, attachments: &mut Vec<Attachment>) {
    if quote.is_none()
        && let Some(back) = away.quote.take()
    {
        attachments.extend(away.files.iter().cloned());
        attachments.retain(|a| !away.added.iter().any(|f| same_part(a, f)));
        *quote = Some(back);
    } else if away.quote.is_none()
        && let Some(out) = quote.take()
    {
        attachments.retain(|a| !away.files.iter().any(|f| same_part(a, f)));
        put_files(attachments, &away.added);
        away.quote = Some(out);
    }
}

/// How many pictures (`<img>` tags) `html` has.
fn img_tags(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    lower.match_indices("<img").filter(|(at, _)| bytes.get(at + 4).is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))).count()
}

/// Pictures opening would drop from the message: left out of the text, and not kept as a file.
/// A reply never keeps the original's pictures as files. A forward still sends a `cid:` picture
/// the text cannot take. The `cid:` addresses are those the reading pane reads, so text in
/// another attribute is not taken for a picture's source.
fn pictures_lost_on_open(html: &str, parts: &[Attachment], taken: &HashSet<usize>, forward: bool, left_out: usize) -> usize {
    if !forward {
        return left_out;
    }
    let index = PartIndex::new(parts);
    let mut sources = mailcraft_html::cid_sources(html, MAX_CID_TOKENS);
    let as_files = sources.by_ref().filter(|src| index.find(src).is_some_and(|(i, _)| !taken.contains(&i))).count();
    // A cut read cannot prove every picture still goes, so opening leaves the original.
    if sources.cut() {
        return left_out.max(1);
    }
    left_out.saturating_sub(as_files)
}

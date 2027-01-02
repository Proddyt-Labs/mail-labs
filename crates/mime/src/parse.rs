// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Internet messages (RFC 5322 + MIME) to [`Message`].

use std::sync::Arc;

use crate::{AUTH_AS, DIRECTIONALITY, MAX_AUTH_AS, is_results_aside};
use crate::{Attachment, FlagStatus, Importance, Message};

use crate::body_parts::{Pieces, is_exchange_name};
use crate::header::{self, Headers, Params, parse_params};
use crate::words::{decode_words, has_words};
use crate::{address, charset, media, transfer};

/// Deepest nesting of multiparts that is opened; what lies deeper is skipped.
const MAX_DEPTH: usize = 20;

/// Most MIME parts read from one message.
const MAX_PARTS: usize = 1000;

/// How many S/MIME opaque signed parts of one message are opened (#30): one. Signed data inside
/// signed data is a file, so that nesting can't make a message many times its size (each level
/// would be kept as a file and opened again).
const MAX_OPAQUE: usize = 1;
/// The most bytes opened from opaque signed parts in one message: past it they stay files.
const MAX_OPAQUE_BYTES: usize = 64 * 1024 * 1024;

/// How many TNEF streams (`winmail.dat`) of one message are opened: one. One inside another
/// (an attached message) is never opened, and nor is a second beside the first.
const MAX_TNEF: usize = 1;
/// The biggest TNEF stream opened: past it, it stays a file.
const MAX_TNEF_BYTES: usize = 64 * 1024 * 1024;

/// Most unmodelled header fields kept in [`Message::headers`], and their total size in bytes.
const MAX_KEPT_HEADERS: usize = 200;
const MAX_KEPT_BYTES: usize = 64 * 1024;

/// Most recipients (`To`, `Cc` and `Bcc` together) and most `Reply-To` addresses kept from one message.
pub const MAX_RECIPIENTS: usize = 2000;

/// Most categories (`Keywords`) kept from one message.
pub const MAX_CATEGORIES: usize = 500;

/// Most bytes [`Message::read_header`] keeps: past them, the message says those lines were cut
/// ([`Message::read_header_cut`]).
pub const MAX_READ_HEADER: usize = 64 * 1024;

/// Most message ids read from `References`.
const MAX_IDS: usize = 1000;

/// Parse an Internet message (an `.eml` file, or what a server hands over).
///
/// Never fails: parts that can't be read are skipped, and garbage gives a mostly empty message
/// with the bytes as its text.
///
/// Sets `message_id` (without angle brackets), `in_reply_to`, `references`, `from`, `reply_to`,
/// `to`, `cc`, `bcc`, `subject` (encoded-words decoded), `date` (from `Date`; 0 when it is
/// missing or unreadable), `body`, `attachments`, `importance`, `categories` (from
/// `Keywords`), `read` (`Status` has `R`), `flag` (`X-Status` has `F`), `answered` (`X-Status` has
/// `A`) and `headers` (every other field that isn't MIME structure, in order: as written, but for
/// the unstructured ones, whose encoded-words are decoded).
/// Leaves `id`, `account`, `folder` and `uid` at 0 and `draft`, `pinned`, `forwarded` false.
///
/// The body: every `text/plain` and `text/html` part that isn't an attachment, in order (a
/// mailing list's footer, or what Apple Mail writes after a file); of a `multipart/alternative`,
/// the first `text/plain` is `body.text` and the first `text/html` is `body.html`. When any part
/// is HTML, `body.html` has them all, the plain ones written as HTML. When there is HTML and no
/// plain text, `body.text` is made from the HTML, so it is always the readable text. A part that
/// the body can't show whole is an attachment besides. Line ends are `\n`.
///
/// Attachments: every part with `Content-Disposition: attachment`, every part with a file name,
/// and every part that is neither text nor multipart. A text part under a name that Exchange made
/// up (`ATT00001.htm`) is not one when it is a part of the `multipart/mixed` or
/// `multipart/related` that the text before it is in: it goes on with that text. A
/// `message/rfc822` part is one attachment; it is not opened. `inline` is set for `Content-Disposition: inline`, and for a part with a
/// `Content-ID` inside `multipart/related`. An S/MIME opaque signed part (`application/pkcs7-mime`
/// signed data, #30) is an attachment, and what it holds is read as if it stood in its place:
/// its text joins the body and its files the attachments. A TNEF stream (`winmail.dat`,
/// `application/ms-tnef`, [MS-OXTNEF]) stays an attachment, and the files it holds are added
/// before it; its text is the body only when the message has none of its own, as the MIME
/// around it is to be believed before what is inside it (2.1.3.5.2). Its other contents (its
/// rich text, an attached message, an OLE object) are not opened: they stay in the stream.
pub fn parse(bytes: &[u8]) -> Message {
    parse_opening(bytes, MAX_OPAQUE_BYTES)
}

/// [`parse`] without opening a TNEF stream (`winmail.dat`): the files as they were attached, one for
/// one, for a message to be compared with the one it was written from. One that came without a name
/// has none here ([`unnamed_file`] says what it is called).
pub fn parse_attached(bytes: &[u8]) -> Message {
    parse_walking(bytes, Walk { opaque_limit: MAX_OPAQUE_BYTES, tnef: MAX_TNEF, nameless: true, ..Walk::default() })
}

/// [`parse`], opening at most `opaque_limit` bytes of opaque signed parts (for the tests, which
/// have no 64 MB to spare).
pub(crate) fn parse_opening(bytes: &[u8], opaque_limit: usize) -> Message {
    parse_walking(bytes, Walk { opaque_limit, ..Walk::default() })
}

fn parse_walking(bytes: &[u8], mut walk: Walk) -> Message {
    let (headers, body) = header::split(bytes, true);
    let mut message = Message::default();
    read_headers(&headers, &mut message);
    walk.part(&headers, body, 0, Parent::None);
    (walk.text, walk.html) = walk.pieces.join();
    // The HTML is read once: its text (when there is no plain part to use) and the words it hides.
    let (html_text, hidden) = walk.html.as_deref().map(mailcraft_html::text_and_hidden).unzip();
    message.hidden_text = hidden.unwrap_or_default();
    // A winmail.dat's text, for a message with no text or HTML of its own.
    if walk.html.is_none()
        && walk.text.as_deref().is_none_or(|t| t.trim().is_empty())
        && let Some(text) = walk.tnef_text.take()
    {
        walk.text = Some(text);
    }
    message.body.text = match (walk.text, html_text) {
        (Some(text), Some(html)) if text.trim().is_empty() => html,
        (Some(text), _) => text,
        (None, Some(html)) => html,
        (None, None) => String::new(),
    };
    message.body.html = walk.html;
    message.attachments = walk.pieces.with_listed(walk.attachments);
    message.parts_cut = walk.cut;
    message
}

fn read_headers(headers: &Headers, m: &mut Message) {
    // Fields left out as the header was split, past its caps: what they said can't be told (#566).
    m.headers_cut |= headers.1;
    let mut kept_bytes = 0usize;
    let mut kept_auth_as = 0usize;
    let mut kept_direction = 0usize;
    let mut complete = false;
    // Whether the field before was an `Authentication-Results` kept in `headers`.
    let mut after_results = false;
    // Whether the field before was one the server writes among its results, standing in a run of
    // them and kept in `headers` (#2706).
    let mut after_aside = false;
    // Whether the topmost run of results is over: only it is read as the server's
    // (`auth_results::own_block`), so a line lost after a result or one of those lines further
    // down takes nothing from it (#3107 review).
    let mut first_run_over = false;
    for field in &headers.0 {
        let name = field.name.to_ascii_lowercase();
        let results = name == "authentication-results";
        let kept_before = m.headers.len();
        let value = field.value.as_str();
        // What is read into the message, or kept only decoded, is kept as it came too
        // ([`Message::read_header`]): with the fields kept, the header as it came.
        let into_message = !name.starts_with("x-mailcraft-")
            && (matches!(
                name.as_str(),
                "to" | "cc"
                    | "bcc"
                    | "reply-to"
                    | "references"
                    | "from"
                    | "subject"
                    | "message-id"
                    | "in-reply-to"
                    | "date"
                    | "importance"
                    | "x-priority"
                    | "mime-version"
                    | "keywords"
                    | "status"
                    | "x-status"
            ) || name.starts_with("content-")
                // (`has_words` takes the field's name: Comments, Organization and Thread-Topic, kept only decoded.)
                || has_words(&name));
        if into_message {
            read_as_it_came(m, &field.name, value);
        }
        match name.as_str() {
            "to" => {
                let room = MAX_RECIPIENTS.saturating_sub(m.to.len() + m.cc.len() + m.bcc.len());
                let list = address::parse_list(value);
                m.headers_cut |= list.len() > room;
                m.to.extend(list.into_iter().take(room));
            }
            "cc" => {
                let room = MAX_RECIPIENTS.saturating_sub(m.to.len() + m.cc.len() + m.bcc.len());
                let list = address::parse_list(value);
                m.headers_cut |= list.len() > room;
                m.cc.extend(list.into_iter().take(room));
            }
            "bcc" => {
                let room = MAX_RECIPIENTS.saturating_sub(m.to.len() + m.cc.len() + m.bcc.len());
                m.bcc.extend(address::parse_list(value).into_iter().take(room));
            }
            "reply-to" => {
                let room = MAX_RECIPIENTS.saturating_sub(m.reply_to.len());
                m.reply_to.extend(address::parse_list(value).into_iter().take(room));
            }
            "references" => {
                let room = MAX_IDS.saturating_sub(m.references.len());
                m.references.extend(message_ids(value).into_iter().take(room));
            }
            "keywords" => {
                let room = MAX_CATEGORIES.saturating_sub(m.categories.len());
                let mut words = value.split(',').map(|k| decode_words(k.trim())).filter(|k| !k.is_empty());
                m.categories.extend(words.by_ref().take(room));
                m.headers_cut |= words.next().is_some();
            }
            "status" => {
                m.read |= value.contains('R');
            }
            "x-status" => {
                if value.contains('F') {
                    m.flag = FlagStatus::Flagged;
                }
                m.answered |= value.contains('A');
            }
            "x-mailcraft-flag" => complete |= value.trim().eq_ignore_ascii_case("complete"),
            // MailCraft's own note of the file a message was opened from: never a sender's.
            "x-mailcraft-opened-file-sha256" => {}
            // Nor of where in a .pst file a message was (#815).
            "x-mailcraft-pst-item" => {}
            // Read once, below.
            "from" | "subject" | "message-id" | "in-reply-to" | "date" | "importance" | "x-priority" | "mime-version" => {}
            structural if structural.starts_with("content-") => {}
            // Kept apart from the cap below, so that a sender's padding can't push Exchange's own out.
            auth_as if auth_as.eq_ignore_ascii_case(AUTH_AS) => {
                if kept_auth_as < MAX_AUTH_AS {
                    kept_auth_as += 1;
                    // Cut short by `header::split` already.
                    m.headers.push((field.name.clone(), value.to_string()));
                    m.fresh_stamps = true;
                } else {
                    m.headers_cut = true;
                }
            }
            // So is Exchange's word on which way the message went.
            direction if direction.eq_ignore_ascii_case(DIRECTIONALITY) => {
                if kept_direction < MAX_AUTH_AS {
                    kept_direction += 1;
                    m.headers.push((field.name.clone(), value.to_string()));
                } else {
                    m.headers_cut = true;
                }
            }
            _ => {
                let size = field.name.len() + value.len();
                if m.headers.len() < MAX_KEPT_HEADERS && kept_bytes + size <= MAX_KEPT_BYTES {
                    kept_bytes += size;
                    let value = if has_words(&name) { decode_words(value) } else { value.to_string() };
                    m.headers.push((field.name.clone(), value));
                } else {
                    // Left out: what it says can't be told from the message (#566).
                    m.headers_cut = true;
                }
            }
        }
        let kept = m.headers.len() > kept_before;
        m.results_end_dropped |= after_results && !kept && !first_run_over;
        m.results_aside_end_dropped |= after_aside && !kept && !first_run_over;
        let in_run = after_results || after_aside;
        // A line the server writes among its results keeps the run going (#2706).
        after_aside = in_run && !results && is_results_aside(&name) && kept;
        after_results = results && kept;
        first_run_over |= in_run && !after_results && !after_aside;
    }
    if complete {
        m.flag = FlagStatus::Complete;
    }
    if let Some((timestamp, _)) = headers.get("date").and_then(mailcraft_time::parse_rfc5322) {
        m.date = timestamp;
    }
    if let Some(from) = headers.get("from").and_then(|v| address::parse_list(v).into_iter().next()) {
        m.from = from;
    }
    m.subject = headers.get("subject").map(decode_words).unwrap_or_default();
    let first_id = |name: &str| headers.get(name).and_then(|v| message_ids(v).into_iter().next()).unwrap_or_default();
    m.message_id = first_id("message-id");
    m.in_reply_to = first_id("in-reply-to");
    m.importance = headers.get("importance").and_then(Importance::parse).or_else(|| headers.get("x-priority").and_then(priority)).unwrap_or_default();
}

/// A line of the header read into the message itself (or kept only decoded), kept as it came in
/// [`Message::read_header`]; past [`MAX_READ_HEADER`] the message says those lines were cut, which
/// only a rule with words in the header reads (#566): what the other rules read of the fields read
/// into the message has caps of its own, which say when they are run past
/// ([`Message::headers_cut`]).
fn read_as_it_came(m: &mut Message, name: &str, value: &str) {
    let line = format!("{name}: {}", value.replace(['\r', '\n'], " "));
    if m.read_header.len().saturating_add(line.len()).saturating_add(1) <= MAX_READ_HEADER {
        m.read_header.push_str(&line);
        m.read_header.push('\n');
    } else {
        m.read_header_cut = true;
    }
}

/// `X-Priority`: 1 and 2 are high, 4 and 5 low (`1 (Highest)` is common).
fn priority(value: &str) -> Option<Importance> {
    match value.trim().chars().next()? {
        '1' | '2' => Some(Importance::High),
        '3' => Some(Importance::Normal),
        '4' | '5' => Some(Importance::Low),
        _ => None,
    }
}

/// The message ids of a `Message-ID`, `In-Reply-To` or `References` value, without angle brackets.
fn message_ids(value: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = value;
    while let Some(open) = rest.find('<') {
        let after = rest.get(open + 1..).unwrap_or("");
        let Some(close) = after.find('>') else { break };
        let id = after.get(..close).unwrap_or("").trim();
        if !id.is_empty() && ids.len() < MAX_IDS {
            ids.push(id.to_string());
        }
        rest = after.get(close + 1..).unwrap_or("");
    }
    if ids.is_empty() && !value.contains('<') {
        // Some senders leave the brackets off; words without an `@` are a comment, not an id.
        ids.extend(value.split(|c: char| c.is_whitespace() || c == ',').filter(|t| t.contains('@')).take(MAX_IDS).map(str::to_string));
    }
    ids
}

/// What kind of multipart a part sits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parent {
    None,
    Alternative,
    Related,
    Mixed,
    Other,
}

/// What a walk over the MIME tree has found.
#[derive(Default)]
struct Walk {
    /// The text parts, and the body put together of them once the walk is over.
    pieces: Pieces,
    text: Option<String>,
    html: Option<String>,
    attachments: Vec<Attachment>,
    parts: usize,
    /// Parts were left unread: past [`MAX_PARTS`], or in a multipart deeper than [`MAX_DEPTH`].
    cut: bool,
    /// Opaque signed parts opened so far, and the bytes of what they held ([`MAX_OPAQUE`],
    /// [`MAX_OPAQUE_BYTES`]).
    opaque: usize,
    opaque_bytes: usize,
    /// The most bytes opened from opaque signed parts ([`MAX_OPAQUE_BYTES`] but in tests).
    opaque_limit: usize,
    /// TNEF streams opened so far ([`MAX_TNEF`]), and the text of the first that had one.
    tnef: usize,
    tnef_text: Option<String>,
    /// A file without a name is given none ([`parse_attached`]).
    nameless: bool,
}

impl Walk {
    fn part(&mut self, headers: &Headers, body: &[u8], depth: usize, parent: Parent) {
        if self.parts >= MAX_PARTS {
            self.cut = true;
            return;
        }
        self.parts += 1;
        let content_type = headers.get("content-type").map(parse_params).unwrap_or_default();
        let declared = declared_type(&content_type);
        let media_type = declared.unwrap_or(UNDECLARED);

        if let Some(subtype) = media_type.strip_prefix("multipart/") {
            if depth >= MAX_DEPTH {
                self.cut = true;
                return;
            }
            let Some(boundary) = content_type.get("boundary").filter(|b| !b.is_empty()) else {
                // Nothing to split on: show what is there rather than nothing.
                let file = Attachment {
                    name: media::default_name(UNDECLARED),
                    mime: UNDECLARED.to_string(),
                    data: Arc::new(body.to_vec()),
                    ..Attachment::default()
                };
                self.pieces.add(charset::unix_lines(&charset::guess(body)), false, false, (self.attachments.len(), file));
                return;
            };
            let kind = match subtype {
                "alternative" => Parent::Alternative,
                "related" => Parent::Related,
                "mixed" => Parent::Mixed,
                _ => Parent::Other,
            };
            // One piece more than there is room for says whether any were left out.
            let room = MAX_PARTS.saturating_sub(self.parts);
            let pieces = split_multipart(body, boundary, room.saturating_add(1));
            self.cut |= pieces.len() > room;
            let start = self.pieces.enter();
            let mut versions = Vec::new();
            for piece in pieces.into_iter().take(room) {
                let (part_headers, part_body) = header::split(piece, false);
                self.part(&part_headers, part_body, depth + 1, kind);
                if kind == Parent::Alternative {
                    versions.push(self.pieces.take_version());
                }
            }
            self.pieces.leave(start);
            self.pieces.choose(versions);
            return;
        }

        let disposition = headers.get("content-disposition").map(parse_params).unwrap_or_default();
        let file_name = file_name(&content_type, &disposition);
        let attached = disposition.value == "attachment" || file_name.is_some();
        // A text Exchange named is the body's, marked `attachment` or not, only as a direct part of
        // the multipart whose text it goes on with.
        let goes_on = matches!(disposition.value.as_str(), "" | "inline" | "attachment")
            && matches!(parent, Parent::Mixed | Parent::Related)
            && self.pieces.has_text_here()
            && file_name.as_deref().is_some_and(|name| is_exchange_name(name, media_type));
        let content_id =
            headers.get("content-id").map(|v| v.trim().trim_start_matches('<').trim_end_matches('>').trim().to_string()).unwrap_or_default();
        let inline = disposition.value == "inline" || (!content_id.is_empty() && parent == Parent::Related);
        let encoding = headers.get("content-transfer-encoding").map(|e| e.trim().to_ascii_lowercase()).unwrap_or_default();

        if (!attached || goes_on) && (media_type == "text/plain" || media_type == "text/html") {
            // The line end that closes a message is not part of its text.
            let raw = if depth == 0 { body.strip_suffix(b"\r\n").or_else(|| body.strip_suffix(b"\n")).unwrap_or(body) } else { body };
            let data = decode(raw, &encoding);
            let text = shown_text(&data, &content_type);
            let name = file_name.unwrap_or_else(|| if self.nameless { String::new() } else { media::default_name(media_type) });
            let file = Attachment { name, mime: media_type.to_string(), content_id, inline, data: Arc::new(data) };
            self.pieces.add(text, media_type == "text/html", goes_on, (self.attachments.len(), file));
            return;
        }
        // Other text alternatives (AMP, enriched, watch) are more renderings of the body, not files.
        if !attached && parent == Parent::Alternative && media_type.starts_with("text/") && media_type != "text/calendar" {
            return;
        }

        let mime = match declared {
            Some(t) => t.to_string(),
            None => media::media_type_for(file_name.as_deref().unwrap_or("")).to_string(),
        };
        let data = Arc::new(decode(body, &encoding));
        // An attached message with no name of its own goes by its subject (#3112), as Outlook
        // shows one: several `message.eml` say nothing of what they are.
        let name = file_name.unwrap_or_else(|| if self.nameless { String::new() } else { unnamed_file(&mime, &data) });
        // A TNEF stream (`winmail.dat`): the files Outlook wrapped in it come first, then the
        // stream itself, which keeps what of it isn't read here.
        // (Never a signature's part, whatever it is called: files taken out of it would be shown as
        // the message's, and nobody signed them, GHSA-fq73-px8r-vrp4.)
        let tnef_type = matches!(mime.as_str(), "application/ms-tnef" | "application/vnd.ms-tnef")
            || (name.eq_ignore_ascii_case("winmail.dat") && !crate::signed::is_signature_type(&mime));
        // Only a stream that reads takes the one place: a broken one before it (a version that
        // can't be read) doesn't keep a good one shut.
        if tnef_type && self.tnef < MAX_TNEF && data.len() <= MAX_TNEF_BYTES && mailcraft_tnef::is_tnef(&data) && self.open_tnef(&data) {
            self.tnef = self.tnef.saturating_add(1);
        }
        // S/MIME's opaque signed data (#30): the message is what it holds, read in its place after
        // the file itself. Not one sent along as a file inside another message, and nothing is
        // checked here. The file is kept beside what it holds (about twice the room): it is the
        // Digital signature's own file, which Details opens and saves and an agent is pointed to
        // (`signaturePart`), and a message read without the bytes it came as (past the cap of
        // those) has nothing else to check its signature from; the window and `mail.get` leave it
        // out of the files.
        let pkcs7 = matches!(mime.as_str(), "application/pkcs7-mime" | "application/x-pkcs7-mime");
        let openable = pkcs7
            && (depth == 0 || disposition.value != "attachment")
            && depth < MAX_DEPTH
            && self.opaque < MAX_OPAQUE
            && data.len() <= self.opaque_limit.saturating_sub(self.opaque_bytes);
        let signed = openable.then(|| mailcraft_ber::signed_content(&data)).flatten();
        if let Some(content) = &signed {
            self.opaque = self.opaque.saturating_add(1);
            self.opaque_bytes = self.opaque_bytes.saturating_add(content.len());
        }
        self.attachments.push(Attachment { name, mime, content_id, inline, data });
        if let Some(content) = signed {
            let (inner_headers, inner_body) = header::split(&content, false);
            self.part(&inner_headers, inner_body, depth.saturating_add(1), parent);
        }
    }

    /// The files of a TNEF stream, as attachments, and its text for later. False when it can't
    /// be read at all.
    ///
    /// Its files don't count against [`MAX_PARTS`], which bounds the MIME parts read: they are
    /// bounded by the reader's own cap (`Limits::max_files`, of the one stream opened), so a
    /// stream's files never keep the message's own later parts from being read.
    fn open_tnef(&mut self, data: &[u8]) -> bool {
        let Ok(found) = mailcraft_tnef::read(data, &mailcraft_tnef::Limits::default()) else { return false };
        for file in found.files {
            let name = file.name.unwrap_or_default();
            let mime = match file.mime_type.as_deref().map(media::safe_media_type) {
                Some(t) if t != "application/octet-stream" => t,
                _ => media::media_type_for(&name).to_string(),
            };
            let name = if name.is_empty() { media::default_name(&mime) } else { name };
            // No content id: only the stream's own rich text refers to one, and it isn't shown.
            // Carried, it could clash with a part of the message's own (a `cid:` picture goes to
            // the first attachment with its id, and the stream's files stand before what follows
            // it), so the stream could put its file in the place of the message's picture.
            self.attachments.push(Attachment { name, mime, content_id: String::new(), inline: false, data: Arc::new(file.data) });
        }
        if self.tnef_text.is_none() {
            self.tnef_text = found.body.map(|t| charset::unix_lines(&t));
        }
        true
    }
}

/// What a part that doesn't say what it is, is (RFC 2045 §5.2).
const UNDECLARED: &str = "text/plain";

/// The media type a part says it is of, when it says one.
fn declared_type(content_type: &Params) -> Option<&str> {
    Some(content_type.value.as_str()).filter(|t| is_media_type(t))
}

/// What a file that came without a name is called: by its type, and an attached message by its subject.
pub fn unnamed_file(media_type: &str, data: &[u8]) -> String {
    let subject = if media::is_message_type(media_type) { message_file_name(data) } else { None };
    subject.unwrap_or_else(|| media::default_name(media_type))
}

/// The name of the file a part is sent as, when it is given one.
fn file_name(content_type: &Params, disposition: &Params) -> Option<String> {
    disposition.text("filename").or_else(|| content_type.text("name")).filter(|n| !n.is_empty())
}

/// The bytes of a text part, its transfer encoding undone, as the text that is shown.
fn shown_text(bytes: &[u8], content_type: &Params) -> String {
    let text = charset::decode(bytes, content_type.get("charset").unwrap_or(""));
    charset::unix_lines(text.trim_start_matches('\u{feff}'))
}

/// `type/subtype`, both there.
pub(crate) fn is_media_type(t: &str) -> bool {
    t.split_once('/').is_some_and(|(kind, sub)| !kind.is_empty() && !sub.is_empty() && !sub.contains('/'))
}

/// Undo a content transfer encoding; `7bit`, `8bit`, `binary` and anything unknown are the bytes themselves.
fn decode(body: &[u8], encoding: &str) -> Vec<u8> {
    match encoding {
        "base64" => transfer::base64_decode(body),
        "quoted-printable" => transfer::qp_decode(body),
        _ => body.to_vec(),
    }
}

/// The parts of a multipart body: what lies between `--boundary` lines, without the line break
/// that belongs to the delimiter. The text before the first delimiter and after the closing
/// `--boundary--` is ignored. A body that is cut short still gives its last part.
pub(crate) fn split_multipart<'a>(body: &'a [u8], boundary: &str, max: usize) -> Vec<&'a [u8]> {
    split_multipart_closed(body, boundary, max).0
}

/// [`split_multipart`], and whether the parts ended at the closing delimiter (`--boundary--`):
/// `false` for a body cut short, which reading takes all the same, and sending doesn't (#30).
pub(crate) fn split_multipart_closed<'a>(body: &'a [u8], boundary: &str, max: usize) -> (Vec<&'a [u8]>, bool) {
    let delimiter = [b"--", boundary.as_bytes()].concat();
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    let mut pos = 0;
    while pos < body.len() {
        let (line, next) = header::line_at(body, pos);
        if let Some(rest) = line.strip_prefix(delimiter.as_slice()) {
            let (closing, tail) = match rest.strip_prefix(b"--") {
                Some(tail) => (true, tail),
                None => (false, rest),
            };
            if tail.iter().all(|b| matches!(b, b' ' | b'\t')) {
                if let Some(from) = start.take()
                    && parts.len() < max
                {
                    let piece = body.get(from..pos).unwrap_or_default();
                    parts.push(piece.strip_suffix(b"\r\n").or_else(|| piece.strip_suffix(b"\n")).unwrap_or(piece));
                }
                if closing || parts.len() >= max {
                    return (parts, closing);
                }
                start = Some(next);
            }
        }
        pos = next;
    }
    if let Some(from) = start
        && parts.len() < max
    {
        parts.push(body.get(from..).unwrap_or_default());
    }
    (parts, false)
}

/// Most characters of a subject kept in the name of an attached message, as a message's file is
/// named when it is saved.
const MAX_SUBJECT_NAME: usize = 80;
/// Most bytes of an attached message looked through for its header.
const MAX_SUBJECT_HEAD: usize = 256 * 1024;

/// The name of an attached message (`bytes`, a whole message) as a file: its subject, decoded,
/// without control characters and at most [`MAX_SUBJECT_NAME`] characters, then `.eml` (#3112).
/// `None` when nothing of the subject is left. The name is the sender's text like any other: it
/// is made safe where it is shown and written.
pub fn message_file_name(bytes: &[u8]) -> Option<String> {
    let head = bytes.get(..bytes.len().min(MAX_SUBJECT_HEAD)).unwrap_or_default();
    let (headers, _) = header::split(head, false);
    let subject = decode_words(headers.get("subject")?);
    let kept: String = subject.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let kept: String = kept.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_SUBJECT_NAME).collect();
    let kept = kept.trim();
    (!kept.is_empty()).then(|| format!("{kept}.eml"))
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;

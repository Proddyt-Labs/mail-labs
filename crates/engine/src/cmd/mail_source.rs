// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! View Source: a message's header lines and the source of its body (its HTML, else its text), as
//! plain text to read and copy.
//!
//! A message is hostile, and so is its source: nothing of it is rendered or fetched here, and it
//! comes back as text alone. Its characters are already text (the message's character set was
//! read when it came in, `mailcraft-charset`); what can't be seen is made visible: a control
//! character as its picture (`␛`), a format character or another that shows nothing as its code
//! (`<U+202E>`), so that a right-to-left override or a zero-width space can't hide or turn what is
//! around it. The whole is at most [`MAX_SOURCE`] bytes.

use mailcraft_model::auth_results::Summary;
use mailcraft_model::{Account, AccountKind, Message, format_list};
use serde_json::{Value, json};

use crate::cmd::fail;
use crate::{CmdResult, Part, Session, p};

/// The most bytes of source shown; a longer one is cut at a character, and says so.
pub const MAX_SOURCE: usize = 1 << 20;

/// `mail.viewSource`.
pub(super) fn view_source(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["id"])?;
    source_of(s, v, false)
}

/// `mail.details`: the header lines alone, and what they say of where the message came from.
pub(super) fn details(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["id"])?;
    source_of(s, v, true)
}

fn source_of(s: &mut Session, v: &Value, details: bool) -> CmdResult {
    let id = p::id_strict(v, "id")?.or(s.reading()).ok_or_else(|| fail("select a message first"))?;
    let m = s.mailbox.messages.get(&id).ok_or_else(|| failed!("no message with id {id}", id))?;
    // Every header line, the block kept outside memory read in (HS).
    let m = s.with_header_block(m.clone());
    let mut raw = header_lines(&m, s.offset_at(m.date));
    // Details: the header lines alone, with what they say of where the message came from.
    if details {
        let lines = m.all_headers();
        let account = s.mailbox.account(m.account);
        let auth = mailcraft_model::auth_results::summary(s.mailbox.receiver(m.account), &m);
        let (source, truncated) = visible(&raw, MAX_SOURCE);
        let summary: Vec<Value> = trace(&lines, auth, exchange_stamped(account, &m))
            .into_iter()
            .map(|(key, value)| json!({"key": key, "value": visible(&value, MAX_VALUE).0}))
            .collect();
        let route = route(&lines);
        return Ok(
            json!({"id": id, "subject": m.subject, "source": source, "truncated": truncated, "details": true, "summary": summary, "route": route}),
        );
    }
    raw.push('\n');
    // The body as it is kept, read back from where the mailbox keeps it when it isn't in memory.
    let html = s.content(id, Part::Html)?;
    let body = if html.is_empty() { s.content(id, Part::Text)? } else { html };
    raw.push_str(&String::from_utf8_lossy(&body));
    let (source, truncated) = visible(&raw, MAX_SOURCE);
    Ok(json!({"id": id, "subject": m.subject, "source": source, "truncated": truncated}))
}

/// The longest value one line of the details shows.
const MAX_VALUE: usize = 200;

/// Whether the stamps Exchange writes (`X-MS-Exchange-Organization-*`) in `m` are Exchange's: `m`
/// is of an Exchange server or a Microsoft account, is on the server (a message brought in from a
/// file, or made here, is not), and was read by a MailCraft that leaves the stamps behind when
/// mail goes to another account ([`Message::fresh_stamps`]). Any other message may carry the
/// sender's own, and a sender could make it look internal or clean with them.
fn exchange_stamped(account: Option<&Account>, m: &Message) -> bool {
    account.is_some_and(|a| matches!(a.kind, AccountKind::Exchange | AccountKind::Microsoft)) && m.fresh_stamps && (m.uid != 0 || m.server.is_some())
}

/// What the header lines say of where the message came from, as (key, value) in the order they are
/// shown, each only when the message says it: the sender's own lines (`Return-Path`,
/// `X-Originating-IP`, as `originClaimed`) as written, and the checks its server wrote down. The
/// servers it passed (the `Received` lines) are the [`route`], not a line of this. Nothing is
/// worked out that the lines don't say, and anything below the server's own `Received` can be
/// written by the sender: the window says so. `stamps` says whether the lines Exchange stamps are Exchange's
/// ([`exchange_stamped`]): the signed-in kind and the spam level are shown only then.
pub fn trace(lines: &[(String, String)], auth: Option<Summary>, stamps: bool) -> Vec<(&'static str, String)> {
    let named =
        |name: &str| lines.iter().find(|(have, _)| have.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty());
    let stamped = |name: &str| if stamps { named(name) } else { None };
    let auth = auth.unwrap_or_default();
    let mut out = Vec::new();
    let mut put = |key: &'static str, value: Option<String>| out.extend(value.map(|v| (key, v)));
    put("returnPath", named("Return-Path"));
    // The address the sender's server connected from, as Exchange's spam report keeps it, before
    // the one the sender's own software wrote (often an address inside its network).
    let reported = stamped("X-MS-Exchange-Organization-Antispam-Report")
        .and_then(|report| report.split(';').find_map(|part| part.trim().strip_prefix("OrigIP:").map(|ip| ip.trim().to_string())))
        .filter(|ip| ip.parse::<std::net::IpAddr>().is_ok());
    // (The sender's software wrote the other: `originClaimed`, which the window says so of.)
    match reported {
        Some(ip) => put("origin", Some(ip)),
        None => put("originClaimed", named("X-Originating-IP").map(|v| v.trim_matches(['[', ']']).to_string())),
    }
    put("authAs", stamped("X-MS-Exchange-Organization-AuthAs"));
    // SPF is shown only as the account's own server wrote it, in its `Authentication-Results`. A
    // `Received-SPF` line is never taken for it: a sender can write one naming the server's host,
    // with made-up `Received` lines around it, and no place in the header tells the server's apart.
    put("spf", auth.spf);
    put("dkim", auth.dkim.map(|d| auth.dkim_domain.map_or_else(|| d.clone(), |domain| format!("{d} ({domain})"))));
    put("dmarc", auth.dmarc);
    put("scl", stamped("X-MS-Exchange-Organization-SCL"));
    out
}

/// The most servers the route shows, and the longest name, address or date in one.
pub const MAX_HOPS: usize = 16;
const MAX_HOP_TEXT: usize = 80;

/// The name and the address a `Received` part gives of a server: its first word, and the first
/// word in brackets or parentheses that is an IP address (its zone, `%10`, left off).
fn host_and_ip(part: &str) -> (String, Option<String>) {
    let host = part.split_whitespace().next().unwrap_or_default().to_string();
    let ip = part
        .split(|c: char| c.is_whitespace() || "()[]".contains(c))
        .skip(1)
        .map(|word| word.split('%').next().unwrap_or(word))
        .find(|word| word.parse::<std::net::IpAddr>().is_ok())
        .map(str::to_string);
    (host, ip)
}

/// The servers the message passed, the sender's first and the account's own last, as the
/// `Received` lines say (each is written by the server it names, on top of those before it): each
/// `{name, ip?, date?}`. The first is whom the oldest line says it came from; each after it is the
/// server a line says it was received by, with that line's date. A line that doesn't read so is
/// left out. Past [`MAX_HOPS`] lines it is the oldest that are: the route keeps the end the
/// account's own server is at.
pub fn route(lines: &[(String, String)]) -> Vec<Value> {
    let shown = |text: &str| visible(text, MAX_HOP_TEXT).0;
    let mut nodes: Vec<Value> = Vec::new();
    // The whole name of the server the last node is, which the node shows cut: two long names that
    // begin alike are two servers.
    let mut last_name = String::new();
    // The lines run newest first: the newest are kept, and the route is read from the oldest of them.
    let received: Vec<&(String, String)> = lines.iter().filter(|(have, _)| have.eq_ignore_ascii_case("Received")).take(MAX_HOPS).collect();
    for (n, value) in received.into_iter().rev().enumerate() {
        let (main, date) = value.1.rsplit_once(';').unwrap_or((value.1.as_str(), ""));
        let main = main.trim();
        // (`from`, `by` and `with` in any case: RFC 5321 doesn't fix it.)
        let (from, by) = match after_word(main, "from") {
            Some(rest) => match split_at_word(rest, "by") {
                Some((from, by)) => (Some(from), Some(by)),
                None => (Some(rest), None),
            },
            None => (None, after_word(main, "by")),
        };
        // A line's sender is a server of its own when the line before it was written by another.
        if let Some(from) = from {
            let (name, ip) = host_and_ip(from);
            if n == 0 || !name.eq_ignore_ascii_case(&last_name) {
                nodes.push(json!({"name": shown(&name), "ip": ip.map(|ip| shown(&ip))}));
                last_name = name;
            } else if let (Some(ip), Some(last)) = (ip, nodes.last_mut()) {
                // (The same server, named again by the line after: its address, if the line before
                // didn't give one, and nothing else of it changes.)
                if last["ip"].is_null() {
                    last["ip"] = json!(shown(&ip));
                }
            }
        }
        if let Some(by) = by {
            let (name, ip) = host_and_ip(split_at_word(by, "with").map_or(by, |(head, _)| head));
            let date = Some(date.trim()).filter(|d| !d.is_empty()).map(shown);
            let node = json!({"name": shown(&name), "ip": ip.map(|ip| shown(&ip)), "date": date});
            // The server a line was received by is the one the line before it came from, the same hop.
            match nodes.last_mut() {
                Some(last) if name.eq_ignore_ascii_case(&last_name) && last.get("date").is_none() => {
                    let mut node = node;
                    if node["ip"].is_null() {
                        node["ip"] = last["ip"].clone();
                    }
                    *last = node;
                }
                _ => nodes.push(node),
            }
            last_name = name;
        }
    }
    nodes
}

/// What follows `word` at the start of `text`, when it is a word of its own, in any case.
fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    let rest = text.get(word.len()..)?;
    (head.eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace)).then(|| rest.trim_start())
}

/// `text` cut at the first `word` in it that has white space on both sides (a space or a tab: both
/// fold a header line, RFC 5322 §2.2.3), in any case: what is before it and what is after. A word
/// inside a comment, in parentheses (`from a (by b) by c`), is not one: a comment is not a part of
/// the line. A quoted parenthesis in one (`\)`) neither opens nor closes it, but for a comment
/// that is then never closed: one the server closed after a sender's text that ended in `\`
/// (Exim's `helo=x\)`), read again with `\` as any other character, so the server's own hop
/// isn't lost from the route.
fn split_at_word<'a>(text: &'a str, word: &str) -> Option<(&'a str, &'a str)> {
    match split_at_word_as(text, word, true) {
        (None, true) => split_at_word_as(text, word, false).0,
        (found, _) => found,
    }
}

/// [`split_at_word`], a backslash in a comment quoting the character after it or not (`quotes`),
/// and, when the word wasn't found, whether the text ends inside a comment never closed.
fn split_at_word_as<'a>(text: &'a str, word: &str, quotes: bool) -> (Option<(&'a str, &'a str)>, bool) {
    // (ASCII lower case keeps every byte where it was, so a place in one is a place in the other.)
    let lower = text.to_ascii_lowercase();
    // How deep in comments the text is where the word was found: counted once along the text, the
    // places in order.
    // A backslash in a comment quotes the character after it (RFC 5322 §3.2.1): `\)` doesn't end it.
    let (mut depth, mut counted, mut quoted) = (0u32, 0, false);
    let mut count = |chars: &str, depth: &mut u32| {
        for c in chars.chars() {
            match c {
                _ if quoted => quoted = false,
                '\\' if quotes && *depth > 0 => quoted = true,
                '(' => *depth = depth.saturating_add(1),
                ')' => *depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    };
    for (at, _) in lower.match_indices(&word.to_ascii_lowercase()) {
        let (Some(between), Some(before), Some(after)) = (text.get(counted..at), text.get(..at), text.get(at.saturating_add(word.len())..)) else {
            return (None, false);
        };
        count(between, &mut depth);
        counted = at;
        let spaced = before.chars().next_back().is_some_and(char::is_whitespace) && after.starts_with(char::is_whitespace);
        if depth == 0 && spaced {
            return (Some((before.trim_end(), after.trim_start())), false);
        }
    }
    count(text.get(counted..).unwrap_or_default(), &mut depth);
    (None, depth > 0)
}

/// The message's header lines, as it was read: those MailCraft models, then the rest it kept.
fn header_lines(m: &Message, offset: i32) -> String {
    let mut out = String::new();
    let mut line = |name: &str, value: &str| {
        if !value.is_empty() {
            out.push_str(name);
            out.push_str(": ");
            out.push_str(value);
            out.push('\n');
        }
    };
    line("From", &m.from.full());
    line("Reply-To", &format_list(&m.reply_to));
    line("To", &format_list(&m.to));
    line("Cc", &format_list(&m.cc));
    line("Bcc", &format_list(&m.bcc));
    line("Subject", &m.subject);
    line("Date", &mailcraft_time::format_rfc5322(m.date, offset));
    line("Message-ID", &angled(&m.message_id));
    line("In-Reply-To", &angled(&m.in_reply_to));
    line("References", &m.references.iter().map(|r| angled(r)).collect::<Vec<_>>().join(" "));
    for (name, value) in &m.all_headers() {
        line(name, value);
    }
    out
}

/// A message id in its angle brackets, as a header writes it.
fn angled(id: &str) -> String {
    let id = id.trim();
    if id.is_empty() || id.starts_with('<') { id.to_string() } else { format!("<{id}>") }
}

/// `text` with what can't be seen made visible, at most `max` bytes: line ends and tabs stay; a
/// carriage return before a line end goes; any other control character becomes its picture
/// (U+2400 on) and a format character, a line or paragraph separator, or another that shows
/// nothing becomes `<U+XXXX>`. Whether it was cut.
pub fn visible(text: &str, max: usize) -> (String, bool) {
    let mut out = String::with_capacity(text.len().min(max));
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let picture = match c {
            '\n' | '\t' => None,
            '\r' if chars.peek() == Some(&'\n') => continue,
            // The pictures of the C0 controls, and of Delete.
            '\u{0}'..='\u{1f}' => Some(char::from_u32(0x2400 + c as u32).unwrap_or('\u{fffd}').to_string()),
            '\u{7f}' => Some("\u{2421}".to_string()),
            _ if c.is_control() || shows_nothing(c) => Some(format!("<U+{:04X}>", c as u32)),
            _ => None,
        };
        let len = picture.as_ref().map_or(c.len_utf8(), String::len);
        if out.len().saturating_add(len) > max {
            return (out, true);
        }
        match picture {
            Some(p) => out.push_str(&p),
            None => out.push(c),
        }
    }
    (out, false)
}

/// Whether `c` shows nothing itself or changes how what is around it shows: a format character
/// (`mailcraft-names`), a line or paragraph separator, a variation selector, a filler.
fn shows_nothing(c: char) -> bool {
    mailcraft_names::is_format(c)
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{034f}' | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'
        )
}

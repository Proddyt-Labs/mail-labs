// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! E-mail addresses as people type and read them.

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

/// Whether `email` looks deliverable: `local@domain`, no spaces.
pub fn is_valid_email(email: &str) -> bool {
    match email.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !email.contains(char::is_whitespace)
        }
        None => false,
    }
}

/// A mailbox: an optional display name and an address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Address {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub email: String,
}

/// How many characters of an address [`shown_address`] reads, as a name's cleaning reads no more
/// ([`mailcraft_names::shown`]): a message may hold an address of any length.
const ADDRESS_READ: usize = 65_536;

/// An address as it is shown, whole (#454): one line, without control characters or the
/// characters Unicode marks as showing nothing, trimmed. Its spaces stay as they are, unlike a
/// name's: inside quotes they are part of the address (`"a  b"@example.org` is another mailbox
/// than `"a b"@example.org`). Empty when nothing of it shows. Only for showing it: what is sent
/// or compared is the address as kept.
pub fn shown_whole_address(email: &str) -> String {
    let kept: String = email
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|&c| !c.is_control() && !mailcraft_names::is_format(c) && !mailcraft_names::is_ignorable(c))
        .collect();
    let kept = kept.trim();
    // An address of nothing that shows, as a name's cleaning judges it (a braille blank, variation
    // selectors alone), is none.
    if mailcraft_names::incoming(kept, 1).is_none() { String::new() } else { kept.to_string() }
}

/// An address in a name's place (#454): [`shown_whole_address`] at most `max` characters, the
/// last of them an ellipsis when it was longer, cut where a letter ends as a name is (a letter
/// goes with its accents).
pub(crate) fn shown_address(email: &str, max: usize) -> String {
    let read = email.char_indices().nth(ADDRESS_READ).map_or(email.len(), |(at, _)| at);
    let kept = shown_whole_address(email.get(..read).unwrap_or(email));
    if kept.chars().nth(max).is_none() {
        return kept;
    }
    if max == 0 {
        return String::new();
    }
    let room = max.saturating_sub(1);
    let mut out = String::new();
    let mut count = 0usize;
    for letter in kept.graphemes(true) {
        count = count.saturating_add(letter.chars().count());
        if count > room {
            break;
        }
        out.push_str(letter);
    }
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

impl Address {
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Address {
        Address { name: name.into().trim().to_string(), email: email.into().trim().to_string() }
    }

    /// From `Name <a@b>`, `"Last, First" <a@b>`, `<a@b>` or `a@b`. `None` for an empty string.
    pub fn parse(s: &str) -> Option<Address> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        if let (Some(open), Some(close)) = (s.rfind('<'), s.rfind('>'))
            && open < close
        {
            let email = s.get(open + 1..close)?.trim();
            let name = s.get(..open)?.trim();
            // (Between quotes `\"` and `\\` stand for what they escape, as [`Address::full`] writes
            // them; any other `\` is the name's own, `DOMAIN\ada`.)
            let name = match name.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
                Some(inner) => unescape(inner, |c| matches!(c, '"' | '\\')),
                None => name.trim_matches('"').replace("\\\"", "\""),
            };
            return Some(Address::new(name.trim(), email));
        }
        // Wholly quoted (a name written back as it was typed): `\"` and `\\` stand for what they
        // escape.
        if let Some(inner) = s.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
            return Some(Address::new("", unescape(inner, |_| true)));
        }
        // (The quotes of a quoted local part are the address's own: `"last,first"@example.org`.)
        let local_quoted = s.starts_with('"') && s.contains("\"@");
        Some(Address::new("", if local_quoted { s } else { s.trim_matches('"') }))
    }

    /// The address part quoted for a recipient line, `"` and `\` escaped, so that a comma, a
    /// semicolon or a quote in it stays inside the quotes.
    pub fn quoted(&self) -> String {
        format!("\"{}\"", self.email.replace('\\', "\\\\").replace('"', "\\\""))
    }

    /// Split a recipient line on `,` and `;` (outside quotes and angle brackets) and parse each part.
    pub fn parse_list(s: &str) -> Vec<Address> {
        let mut out = Vec::new();
        let mut part = String::new();
        let (mut quoted, mut angle) = (false, false);
        let mut prev = '\0';
        for c in s.chars() {
            match c {
                '"' if prev != '\\' => quoted = !quoted,
                '<' if !quoted => angle = true,
                '>' if !quoted => angle = false,
                ',' | ';' if !quoted && !angle => {
                    out.extend(Address::parse(&part));
                    part.clear();
                    prev = c;
                    continue;
                }
                _ => {}
            }
            part.push(c);
            // (The second of `\\` escapes nothing.)
            prev = if c == '\\' && prev == '\\' { '\0' } else { c };
        }
        out.extend(Address::parse(&part));
        out
    }

    /// What a list shows: the name, or the address when there is none.
    pub fn display(&self) -> &str {
        if self.name.is_empty() { &self.email } else { &self.name }
    }

    /// [`Address::display`] as a name is shown (#454): the name cleaned and cut to at most `max`
    /// characters ([`mailcraft_names::shown`]), or, when the name shows nothing, the address
    /// without what shows nothing but with its spaces as they are ([`shown_address`]). Empty when
    /// neither shows anything.
    pub fn shown_name(&self, max: usize) -> String {
        let name = mailcraft_names::shown(&self.name, max);
        if name.is_empty() { shown_address(&self.email, max) } else { name }
    }

    /// `Name <a@b>` (the name quoted when it needs it), or just the address.
    pub fn full(&self) -> String {
        if self.name.is_empty() {
            return self.email.clone();
        }
        let plain = self.name.chars().all(|c| c.is_alphanumeric() || " .'-_".contains(c));
        if plain {
            format!("{} <{}>", self.name, self.email)
        } else {
            format!("\"{}\" <{}>", self.name.replace('\\', "\\\\").replace('"', "\\\""), self.email)
        }
    }

    /// [`Address::full`] as a name is shown (#454): the name through [`mailcraft_names::shown`]
    /// at most `max` characters, beside the address as it is kept, or the address alone when the
    /// name shows nothing.
    pub fn shown_full(&self, max: usize) -> String {
        Address { name: mailcraft_names::shown(&self.name, max), email: self.email.clone() }.full()
    }

    /// Up to two initials for an avatar.
    pub fn initials(&self) -> String {
        let source = if self.name.is_empty() { self.email.split('@').next().unwrap_or("") } else { self.name.as_str() };
        let letters: String = source
            .split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-')
            .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
            .take(2)
            .collect();
        letters.to_uppercase()
    }

    /// Whether the address looks deliverable ([`is_valid_email`]).
    pub fn is_valid(&self) -> bool {
        is_valid_email(&self.email)
    }

    /// The same mailbox, whatever the display name or letter case.
    pub fn same_mailbox(&self, other: &Address) -> bool {
        self.email.eq_ignore_ascii_case(&other.email)
    }
}

/// Longest address a mailbox may have (RFC 5321's longest path, less its angle brackets).
pub const MAX_ADDRESS: usize = 254;

/// A mailbox's own address, strictly: `local@domain` in plain ASCII, with nothing that could
/// carry it out of a piece of a URL's path or a protocol line. For an address that is used to
/// name a mailbox to a server (a shared mailbox, `/users/{address}/…` in Microsoft Graph): the
/// local part is RFC 5322's dot-atom, the domain dot-separated labels of letters, digits and
/// hyphens, at most [`MAX_ADDRESS`] long. Trimmed, letter case kept; `None` when it isn't one.
pub fn mailbox_address(text: &str) -> Option<String> {
    plain_address(text, b"")
}

/// As [`mailbox_address`], with the characters of a local part that a URL reads as well
/// (`ada/news@example.org`). Only for an address that is compared with others: never for one that
/// goes into a URL.
pub fn mail_address(text: &str) -> Option<String> {
    plain_address(text, b"#%/?")
}

fn plain_address(text: &str, more: &[u8]) -> Option<String> {
    let address = text.trim();
    if address.is_empty() || address.len() > MAX_ADDRESS || !address.is_ascii() {
        return None;
    }
    let (local, domain) = address.split_once('@')?;
    // RFC 5322's `atext`, of which a URL reads `#`, `%`, `/` and `?`: those only when asked for.
    let atext = |b: u8| b.is_ascii_alphanumeric() || b"!$&'*+-=^_`{|}~".contains(&b) || more.contains(&b);
    let dot_atom =
        |part: &str, allowed: &dyn Fn(u8) -> bool| !part.is_empty() && part.split('.').all(|piece| !piece.is_empty() && piece.bytes().all(allowed));
    let label = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    let labels_ok = domain.split('.').all(|piece| !piece.starts_with('-') && !piece.ends_with('-'));
    let fits = local.len() <= 64
        && dot_atom(local, &atext)
        && dot_atom(domain, &label)
        && labels_ok
        && domain.contains('.')
        && domain.split('.').all(|piece| piece.len() <= 63);
    fits.then(|| address.to_string())
}

/// A recipient line: `Ada <ada@example.org>; bob@example.org`.
pub fn format_list(list: &[Address]) -> String {
    list.iter().map(Address::full).collect::<Vec<_>>().join("; ")
}

/// A recipient line of at most `max` names, and how many more there were: for showing a list a
/// sender wrote (which can hold thousands of names) without building all of it.
pub fn format_list_capped(list: &[Address], max: usize) -> (String, usize) {
    let shown = list.get(..max).unwrap_or(list);
    (format_list(shown), list.len().saturating_sub(shown.len()))
}

/// [`format_list_capped`] as names are shown (#454): each person by [`Address::shown_full`], a
/// name at most `name_chars` characters, one that shows nothing at all left out; at most `max` of
/// them, and how many more there were. Nothing and no count when nobody on the whole list shows
/// anything.
pub fn shown_list_capped(list: &[Address], max: usize, name_chars: usize) -> (String, usize) {
    let shown = list.get(..max).unwrap_or(list);
    let line = shown.iter().map(|who| who.shown_full(name_chars)).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("; ");
    let rest = list.get(shown.len()..).unwrap_or_default();
    // (The rest is looked at only when the first ones all show nothing.)
    if line.is_empty() && rest.iter().all(|who| who.shown_full(name_chars).is_empty()) {
        return (String::new(), 0);
    }
    // (The count is of everybody past the first ones, somebody who shows nothing among them
    // included, on purpose. Such an entry, with no address and a name of nothing but characters
    // that show nothing, is only in a line a sender made up so; there it makes the count a little
    // high and hides nobody, which isn't worth one more rule here.)
    (line, rest.len())
}

/// Text between quotes with each `\x` read as `x`, for each `x` that is `escaped`.
fn unescape(inner: &str, escaped: fn(char) -> bool) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek().is_some_and(|x| escaped(*x)) => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_usual_forms() {
        assert_eq!(Address::parse("Ada Lovelace <ada@example.org>"), Some(Address::new("Ada Lovelace", "ada@example.org")));
        assert_eq!(Address::parse("\"Lovelace, Ada\" <ada@example.org>"), Some(Address::new("Lovelace, Ada", "ada@example.org")));
        assert_eq!(Address::parse("<ada@example.org>"), Some(Address::new("", "ada@example.org")));
        assert_eq!(Address::parse(" ada@example.org "), Some(Address::new("", "ada@example.org")));
        assert_eq!(Address::parse("  "), None);
    }

    #[test]
    fn lists_split_outside_quotes() {
        let l = Address::parse_list("\"Lovelace, Ada\" <ada@example.org>; bob@example.org, Carol <carol@example.org>;;");
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].name, "Lovelace, Ada");
        assert_eq!(l[1].email, "bob@example.org");
        assert_eq!(format_list(&l), "\"Lovelace, Ada\" <ada@example.org>; bob@example.org; Carol <carol@example.org>");
        assert_eq!(Address::parse_list(&format_list(&l)), l);
        assert!(Address::parse_list("").is_empty());
    }

    #[test]
    fn display_and_validity() {
        let a = Address::new("Ada Lovelace", "ada@example.org");
        assert_eq!((a.display(), a.initials().as_str()), ("Ada Lovelace", "AL"));
        assert_eq!(Address::new("", "grace.hopper@example.org").initials(), "GH");
        assert!(a.is_valid());
        for bad in ["", "ada", "ada@", "@example.org", "ada@example", "a da@example.org", "ada@.org"] {
            assert!(!Address::new("", bad).is_valid(), "{bad}");
        }
        assert!(a.same_mailbox(&Address::new("A.", "ADA@example.org")));
    }

    #[test]
    fn a_mailbox_address_is_plain_and_can_name_nothing_else() {
        for good in ["support@example.org", " Team.Sales+eu@mail.example.org ", "o'brien@example.org", "a@b-c.example"] {
            assert_eq!(mailbox_address(good).as_deref(), Some(good.trim()), "{good}");
        }
        let long = format!("{}@example.org", "a".repeat(65));
        for bad in [
            "",
            "support",
            "support@",
            "@example.org",
            "support@example",
            "sup port@example.org",
            "a@b@example.org",
            "a/../b@example.org",
            "a@example.org/messages",
            "a@example.org?x=1",
            "a%40b@example.org",
            "a#b@example.org",
            "a\\b@example.org",
            "a..b@example.org",
            ".a@example.org",
            "a@-example.org",
            "a@example-.org",
            "a@example..org",
            "\"a\"@example.org",
            "a@[127.0.0.1]",
            "a\r\n@example.org",
            "a@example.org\u{0}",
            "ü@example.org",
            long.as_str(),
        ] {
            assert_eq!(mailbox_address(bad), None, "{bad:?}");
        }
    }

    proptest::proptest! {
        /// Whatever it is given, what it lets through is plain and can't break out of a path.
        #[test]
        fn a_mailbox_address_never_lets_through_what_a_path_would_read(text in "\\PC{0,300}") {
            if let Some(address) = mailbox_address(&text) {
                proptest::prop_assert!(address.len() <= MAX_ADDRESS);
                proptest::prop_assert!(address.bytes().all(|b| b.is_ascii_graphic() && !b"/?#%\\\"<>[]".contains(&b)));
                proptest::prop_assert_eq!(address.matches('@').count(), 1);
            }
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The SOAP envelope of a request, and the elements it carries.
//!
//! Everything written here is escaped: attribute values pass through [`crate::xml::escape`] and
//! lose every control character (CR, LF and NUL among them); text passes through
//! [`crate::xml::escape_text`], which keeps its tabs and line feeds (a body of text keeps its
//! lines), writes a carriage return as a character reference and drops NUL and the other
//! controls XML forbids; and a name keeps only the characters a qualified name is made of.
//! Nothing a caller hands in can therefore end an element, open another, or break a line of the
//! protocol.

use crate::xml::{escape, escape_text};

/// The SOAP 1.1 envelope's namespace.
pub const SOAP: &str = "http://schemas.xmlsoap.org/soap/envelope/";
/// The namespace of the types ([MS-OXWSCDATA]).
pub const TYPES: &str = "http://schemas.microsoft.com/exchange/services/2006/types";
/// The namespace of the messages (the operations and their answers).
pub const MESSAGES: &str = "http://schemas.microsoft.com/exchange/services/2006/messages";
/// The namespace of the errors a fault carries.
pub const ERRORS: &str = "http://schemas.microsoft.com/exchange/services/2006/errors";

/// The version of the schema a request asks the server to answer in (`RequestServerVersion`,
/// [MS-OXWSCDATA] `ExchangeVersionType`). They are in the order the server versions came, so an
/// older one compares as less.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    /// Exchange 2007.
    Exchange2007,
    /// Exchange 2007 with service pack 1.
    Exchange2007Sp1,
    /// Exchange 2010.
    Exchange2010,
    /// Exchange 2010 with service pack 1.
    Exchange2010Sp1,
    /// Exchange 2010 with service pack 2.
    Exchange2010Sp2,
    /// Exchange 2013: what a request asks for unless told otherwise, as every server that
    /// speaks the service today understands it.
    #[default]
    Exchange2013,
    /// Exchange 2013 with service pack 1.
    Exchange2013Sp1,
    /// Exchange 2015.
    Exchange2015,
    /// Exchange 2016.
    Exchange2016,
}

impl Version {
    /// Every name the schema has for a version.
    pub const NAMES: [&'static str; 9] = [
        "Exchange2007",
        "Exchange2007_SP1",
        "Exchange2010",
        "Exchange2010_SP1",
        "Exchange2010_SP2",
        "Exchange2013",
        "Exchange2013_SP1",
        "Exchange2015",
        "Exchange2016",
    ];

    /// Every version, oldest first, in the order of [`Version::NAMES`].
    pub const ALL: [Version; 9] = [
        Self::Exchange2007,
        Self::Exchange2007Sp1,
        Self::Exchange2010,
        Self::Exchange2010Sp1,
        Self::Exchange2010Sp2,
        Self::Exchange2013,
        Self::Exchange2013Sp1,
        Self::Exchange2015,
        Self::Exchange2016,
    ];

    /// The newest version an Exchange 2010 server knows (#1349): what a request steps down to when
    /// a server answers `ErrorInvalidServerVersion`.
    pub const FALLBACK: Version = Self::Exchange2010Sp2;

    /// Whether a server answering in this version has the item properties Exchange 2013 brought
    /// (`item:Preview`, `item:Flag`; [MS-OXWSCORE]): Exchange 2007 and 2010 have neither, and
    /// refuse a request naming them as one that doesn't fit their schema.
    pub fn has_preview(self) -> bool {
        self >= Self::Exchange2013
    }

    /// Whether a request in this version may tell the server not to answer read receipts
    /// ([`SUPPRESS_READ_RECEIPTS`] on `UpdateItem` and `DeleteItem`, [MS-OXWSCORE]): the
    /// attribute came with Exchange 2013 SP1's schema.
    pub fn has_receipt_suppression(self) -> bool {
        self >= Self::Exchange2013Sp1
    }

    /// Whether a request that could have a read receipt answered is raised from this version to
    /// Exchange 2013 SP1's: Exchange 2013's own, between the last without the attribute and the
    /// first with it.
    pub(crate) fn raised_for_receipts(self) -> bool {
        self.has_preview() && !self.has_receipt_suppression()
    }

    /// Its place in [`Version::ALL`].
    pub(crate) fn index(self) -> u8 {
        match self {
            Self::Exchange2007 => 0,
            Self::Exchange2007Sp1 => 1,
            Self::Exchange2010 => 2,
            Self::Exchange2010Sp1 => 3,
            Self::Exchange2010Sp2 => 4,
            Self::Exchange2013 => 5,
            Self::Exchange2013Sp1 => 6,
            Self::Exchange2015 => 7,
            Self::Exchange2016 => 8,
        }
    }

    /// The version at `index` in [`Version::ALL`]; the default for a place that has none.
    pub(crate) fn from_index(index: u8) -> Self {
        Self::ALL.get(usize::from(index)).copied().unwrap_or_default()
    }

    /// The name the schema gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exchange2007 => "Exchange2007",
            Self::Exchange2007Sp1 => "Exchange2007_SP1",
            Self::Exchange2010 => "Exchange2010",
            Self::Exchange2010Sp1 => "Exchange2010_SP1",
            Self::Exchange2010Sp2 => "Exchange2010_SP2",
            Self::Exchange2013 => "Exchange2013",
            Self::Exchange2013Sp1 => "Exchange2013_SP1",
            Self::Exchange2015 => "Exchange2015",
            Self::Exchange2016 => "Exchange2016",
        }
    }
}

/// A name as a qualified name may be written: letters, digits, `_`, `-`, `.` and one `:`
/// between the prefix and the local name; anything else is dropped.
fn clean_name(name: &str) -> String {
    let mut colon = false;
    name.chars()
        .filter(|c| match c {
            ':' if !colon => {
                colon = true;
                true
            }
            c => c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'),
        })
        .collect()
}

/// One element of a request: a name (with its prefix, `m:GetFolder`), attributes, and text and
/// children.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    text: String,
    children: Vec<Element>,
}

impl std::fmt::Debug for Element {
    /// The name and how much is inside: the text and the attributes may be somebody's mail.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Element")
            .field("name", &self.name)
            .field("attributes", &self.attributes.len())
            .field("children", &self.children.len())
            .finish()
    }
}

impl Element {
    /// An element called `name`.
    pub fn new(name: &str) -> Self {
        Self { name: clean_name(name), ..Self::default() }
    }

    /// Its name, as it is written (`m:MoveItem`).
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Its name without the prefix (`MoveItem`).
    fn local_name(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or_default()
    }

    /// Whether the server could answer a message's read-receipt request on being asked this: any
    /// `DeleteItem` (a message deleted unread), and any `UpdateItem` that sets `IsRead`.
    pub(crate) fn may_answer_receipts(&self) -> bool {
        match self.local_name() {
            "DeleteItem" => true,
            "UpdateItem" => self.sets_read(),
            _ => false,
        }
    }

    /// Whether it, or anything inside it, names the read mark: the property's address
    /// (`message:IsRead`) or its value (`t:IsRead`).
    fn sets_read(&self) -> bool {
        self.local_name() == "IsRead"
            || self.attributes.iter().any(|(name, value)| name == "FieldURI" && value == "message:IsRead")
            || self.children.iter().any(Element::sets_read)
    }

    /// The same without its attribute `name`.
    fn without(&self, name: &str) -> Self {
        let mut out = self.clone();
        out.attributes.retain(|(n, _)| n != name);
        out
    }

    /// With the attribute `name` set to `value`.
    #[must_use]
    pub fn attr(mut self, name: &str, value: &str) -> Self {
        self.attributes.push((clean_name(name), escape(value)));
        self
    }

    /// With `text` inside it.
    #[must_use]
    pub fn text(mut self, text: &str) -> Self {
        self.text = escape_text(text);
        self
    }

    /// With `child` inside it, after the ones before.
    #[must_use]
    pub fn child(mut self, child: Element) -> Self {
        self.children.push(child);
        self
    }

    /// The element as text.
    pub fn write(&self) -> String {
        let mut out = String::new();
        self.write_into(&mut out);
        out
    }

    fn write_into(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        for (name, value) in &self.attributes {
            out.push(' ');
            out.push_str(name);
            out.push_str("=\"");
            out.push_str(value);
            out.push('"');
        }
        if self.text.is_empty() && self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        out.push_str(&self.text);
        for child in &self.children {
            child.write_into(out);
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }
}

/// The attribute of `UpdateItem` and `DeleteItem` that tells the server not to answer the
/// read-receipt request of the items they mark read or delete ([MS-OXWSCORE]): without it, the
/// server sends the receipt the sender asked for. [`envelope`] is the one place that writes it.
pub const SUPPRESS_READ_RECEIPTS: &str = "SuppressReadReceipts";

/// How a request that could have a read receipt answered ([`Element::may_answer_receipts`]) tells
/// an Exchange 2013 server not to. A newer version always says it, and an older one (Exchange 2010's
/// schema has no such attribute) never can.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Suppression {
    /// Asked in Exchange 2013 SP1's version, where Microsoft documents the attribute.
    Raised,
    /// Asked in the version named, with the attribute: a server from before SP1 may have it.
    AsAsked,
    /// Asked without it: the server has just refused this very request both ways.
    Unsaid,
}

/// The whole request: a SOAP envelope whose header names `version` and whose body holds
/// `operation` (an element of the messages' namespace, `m:GetFolder`).
///
/// Here, and nowhere else, a request is made to tell the server not to answer read receipts
/// ([`SUPPRESS_READ_RECEIPTS`]): every `DeleteItem`, and every `UpdateItem` that sets `IsRead`,
/// whoever built it. It is asked in a version whose schema has the attribute: Exchange 2013 SP1's
/// at least, when `version` is Exchange 2013's. A version older than Exchange 2013 (a server that
/// said it knows no later one) has no such attribute, and a request naming it would be refused
/// whole: it goes without it.
pub fn envelope(version: Version, operation: &Element) -> String {
    envelope_as(version, operation, Suppression::Raised)
}

/// [`envelope`], for a server that `suppression` says how to ask.
pub(crate) fn envelope_as(version: Version, operation: &Element, suppression: Suppression) -> String {
    let settled;
    let (version, operation) = if operation.may_answer_receipts() {
        let (version, said) = match suppression {
            _ if !version.raised_for_receipts() => (version, version.has_receipt_suppression()),
            Suppression::Raised => (Version::Exchange2013Sp1, true),
            Suppression::AsAsked => (version, true),
            Suppression::Unsaid => (version, false),
        };
        // (Whatever a caller wrote for itself is not what goes.)
        let plain = operation.without(SUPPRESS_READ_RECEIPTS);
        settled = if said { plain.attr(SUPPRESS_READ_RECEIPTS, "true") } else { plain };
        (version, &settled)
    } else {
        (version, operation)
    };
    let header = Element::new("t:RequestServerVersion").attr("Version", version.as_str());
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"{SOAP}\" xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\">\
         <s:Header>{}</s:Header><s:Body>{}</s:Body></s:Envelope>",
        header.write(),
        operation.write()
    )
}

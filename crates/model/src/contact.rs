// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! People.

use std::sync::Arc;

use mailcraft_time::Date;
use serde::{Deserialize, Serialize};

use crate::{Address, Id, Origin};

/// A value with a label (`work`, `home`, `mobile`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Labeled {
    pub label: String,
    pub value: String,
}

impl Labeled {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Labeled {
        Labeled { label: label.into(), value: value.into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PostalAddress {
    pub label: String,
    pub street: String,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
    /// Which of its server's addresses this is: the key a JMAP card keeps it under, as read
    /// (#3036). Empty for one made here or read from any other server. A change sent up edits
    /// that entry, whatever its text became, so what MailCraft doesn't show of it (an apartment,
    /// coordinates) stays with it and goes to no other. Not shown, and not written to a vCard.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// What the entry under [`PostalAddress::key`] said when that key was read
    /// ([`PostalAddress::said`]): a change sent up edits the entry only while it still says
    /// that, so a key the server has since given another address (another device removed this
    /// one and added that one) names nothing. Never set by a command.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub read_as: String,
}

impl PostalAddress {
    /// The address on one line, skipping empty parts.
    pub fn one_line(&self) -> String {
        let city = [self.city.as_str(), self.region.as_str(), self.postal_code.as_str()]
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        [self.street.as_str(), city.as_str(), self.country.as_str()].into_iter().filter(|p| !p.trim().is_empty()).collect::<Vec<_>>().join(", ")
    }

    pub fn is_empty(&self) -> bool {
        self.one_line().is_empty()
    }

    /// What the address says (its label and parts, not which entry it is), as one text: what
    /// [`PostalAddress::read_as`] keeps.
    pub fn said(&self) -> String {
        [&self.label, &self.street, &self.city, &self.region, &self.postal_code, &self.country].map(String::as_str).join("\u{1f}")
    }

    /// The address with nothing of which entry it is: what it says alone.
    pub fn text(&self) -> PostalAddress {
        PostalAddress { key: String::new(), read_as: String::new(), ..self.clone() }
    }
}

/// What a key on a contact's card is. In JSON its name: `x509`, `openPgp`, `uri`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KeyKind {
    /// An S/MIME certificate (X.509, DER).
    #[default]
    X509,
    /// An OpenPGP public key, binary or ASCII-armoured, as the card had it.
    OpenPgp,
    /// Where the card says a key is ([`ContactKey::uri`]); never fetched.
    Uri,
    /// A kind written by a later version, by the name it was written under (at most
    /// [`KeyKind::MAX_NAME`] bytes), so that saving here keeps it; never written to a vCard.
    Unknown(String),
}

impl KeyKind {
    /// Longest name of an unknown kind kept, in bytes.
    pub const MAX_NAME: usize = 64;

    /// The kind's name in JSON.
    pub fn name(&self) -> &str {
        match self {
            KeyKind::X509 => "x509",
            KeyKind::OpenPgp => "openPgp",
            KeyKind::Uri => "uri",
            KeyKind::Unknown(name) => name,
        }
    }

    /// The kind a name gives; a name this version doesn't know is kept as it is, cut to
    /// [`KeyKind::MAX_NAME`] bytes on a character boundary.
    pub fn named(name: &str) -> KeyKind {
        match name {
            "x509" => KeyKind::X509,
            "openPgp" => KeyKind::OpenPgp,
            "uri" => KeyKind::Uri,
            other => {
                let mut end = other.len().min(KeyKind::MAX_NAME);
                while end > 0 && !other.is_char_boundary(end) {
                    end -= 1;
                }
                KeyKind::Unknown(other.get(..end).unwrap_or("").to_string())
            }
        }
    }
}

impl Serialize for KeyKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for KeyKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<KeyKind, D::Error> {
        let name = String::deserialize(d)?;
        Ok(KeyKind::named(&name))
    }
}

/// A public key or certificate a contact's card carries (vCard `KEY`). The vCard reader keeps
/// only what has the shape of a certificate or of an OpenPGP public key, never secret key
/// material; nothing here checks a signature or trusts it: these are bytes that travel with the
/// contact through import and export.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactKey {
    pub kind: KeyKind,
    /// The key's bytes; empty for a [`KeyKind::Uri`]. Base64 in JSON.
    #[serde(with = "key_bytes", skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<u8>,
    /// For a [`KeyKind::Uri`]: the address the card gave (`https:`, `ldap:`, `openpgp4fpr:`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub uri: String,
    /// For a [`KeyKind::Uri`]: what the card says is there, [`ContactKey::X509_MEDIA_TYPE`] or
    /// [`ContactKey::OPENPGP_MEDIA_TYPE`]; empty when it doesn't say.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub media_type: String,
}

impl ContactKey {
    /// Most bytes of one key kept.
    pub const MAX_BYTES: usize = 64 * 1024;
    /// Longest address of a key kept, in bytes.
    pub const MAX_URI: usize = 2048;
    /// The media type of an S/MIME certificate.
    pub const X509_MEDIA_TYPE: &str = "application/pkix-cert";
    /// The media type of OpenPGP keys.
    pub const OPENPGP_MEDIA_TYPE: &str = "application/pgp-keys";
}

/// A key's bytes as base64 text in JSON.
mod key_bytes {
    use serde::{Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&mailcraft_charset::base64::STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        mailcraft_charset::base64::STANDARD.decode(text.trim()).map_err(serde::de::Error::custom)
    }
}

/// The picture a contact's card carries (vCard `PHOTO` given inline, the contact picture of an
/// Outlook data file): what People and the reading pane show in place of the initials. Only a
/// PNG, JPEG or GIF of at most [`ContactPicture::MAX_BYTES`] is kept, its kind read from its own
/// first bytes ([`crate::signature::picture_mime`]), never from what the card or file says it is.
/// A picture the card gives as an address (`PHOTO;VALUE=uri:https://…`) is never fetched, and not
/// kept. Nothing here decodes it: the window does, within its own caps on pixels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactPicture {
    /// `image/png`, `image/jpeg` or `image/gif`, from its own bytes.
    pub mime: String,
    /// Its bytes, base64 in JSON; shared, so that a copy of the contact doesn't copy them.
    #[serde(with = "crate::b64")]
    pub data: Arc<Vec<u8>>,
}

impl ContactPicture {
    /// Most bytes of a contact's picture kept: a card's photo is small (Outlook keeps one a few
    /// tens of kilobytes), and every copy of the mailbox, its undo and its file hold it.
    pub const MAX_BYTES: usize = 512 * 1024;

    /// The picture `bytes` are, when they are a PNG, JPEG or GIF within [`ContactPicture::MAX_BYTES`].
    pub fn new(bytes: Vec<u8>) -> Option<ContactPicture> {
        if bytes.len() > ContactPicture::MAX_BYTES {
            return None;
        }
        let mime = crate::signature::picture_mime(&bytes)?;
        Some(ContactPicture { mime: mime.to_string(), data: Arc::new(bytes) })
    }

    /// The vCard `TYPE` of its kind: `PNG`, `JPEG` or `GIF`.
    pub fn vcard_type(&self) -> &'static str {
        match self.mime.as_str() {
            "image/png" => "PNG",
            "image/gif" => "GIF",
            _ => "JPEG",
        }
    }
}

/// A contact's picture as a mailbox file has it, read leniently: one that isn't a picture within
/// the caps (damaged, too large, of another kind, of a later version's shape) is left out rather
/// than the contact, or the mailbox, failing to open. Its kind is read again from its bytes.
fn read_picture<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ContactPicture>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Picture { data: String },
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Raw>::deserialize(d)? {
        // (Base64 of more than the cap is never decoded.)
        Some(Raw::Picture { data }) if data.len() <= ContactPicture::MAX_BYTES.saturating_mul(4) / 3 + 8 => {
            mailcraft_charset::base64::STANDARD.decode(data.trim()).ok().and_then(ContactPicture::new)
        }
        _ => None,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Contact {
    pub id: Id,
    /// The name lists show; when empty, [`Contact::name`] builds one.
    pub display_name: String,
    pub first: String,
    pub middle: String,
    pub last: String,
    pub nickname: String,
    pub company: String,
    pub title: String,
    pub department: String,
    pub emails: Vec<Labeled>,
    pub phones: Vec<Labeled>,
    pub addresses: Vec<PostalAddress>,
    pub websites: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub birthday: Option<Date>,
    pub notes: String,
    pub categories: Vec<String>,
    pub favorite: bool,
    /// The S/MIME certificates and OpenPGP keys the contact's card carried (vCard `KEY`), at most
    /// [`Contact::MAX_KEYS`]: written back on export, kept by an edit and a merge, not searched.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<ContactKey>,
    /// The contact's picture, when its card or file carried one ([`ContactPicture`]): shown in
    /// place of the initials, written back on export, kept by an edit, a merge and a server's
    /// download (no server is sent it, nor asked for it, yet), not searched. An older version
    /// opens a mailbox that has it, and leaves it out.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_picture")]
    pub picture: Option<ContactPicture>,
    /// vCard `UID`, kept so an exported card updates the same contact elsewhere.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub uid: String,
    /// Where in imported .pst files the contact was, each as the file's identity and the item's
    /// node id, separated by spaces (a merge keeps those of every contact it joins): how a second
    /// import of the file knows it is here already. Private: never shown,
    /// exported or handed to an agent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub imported: String,
    /// The name of the .pst file the contact was imported from (empty for any other). Shown on
    /// the contact's card, found by a search for `is:imported`, kept by an edit and a merge, and
    /// never set by a command's params. Not written to a vCard.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub imported_from: String,
    /// An agent made the contact, or changed its name or its addresses, and the owner has not
    /// edited it since (#891): its addresses are not trusted for pictures, as the owner's own contacts are. Set by
    /// the engine after an agent's command and carried into a merge if any input has it. Only
    /// the owner's `people.edit` clears it. A command's params cannot set it and vCards omit it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub by_agent: bool,
    /// For a contact marked [`Contact::by_agent`]: the addresses it had of the owner's before an
    /// agent first changed it (in lower case), each with the contact's name then; none for one an
    /// agent made. They, and not the contact as it is now, are what it gives the known
    /// correspondents of the sender and send warnings until the owner edits it, so an address an
    /// agent added never quiets a warning, and a name or an address it took away still raises one.
    /// Set by the engine with the mark, and cleared with it. `None` for a marked one where nothing
    /// was noted of it (the mark alone is in a file of 0.19 or before): see
    /// [`Contact::doubted_addresses`].
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::sync::lenient")]
    pub owner_addresses: Option<Vec<(String, String)>>,
    /// For a marked contact of which nothing was noted when it was first changed after that: what it
    /// had then, as [`Contact::owner_addresses`] is written. Who gave it which isn't known, so it
    /// raises warnings and quiets none.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::sync::lenient_list")]
    pub doubted: Vec<(String, String)>,
    /// Set for a contact that an account's server keeps: it is a copy of the server's, and what
    /// the server calls it is how the next download finds it again.
    #[serde(skip_serializing_if = "Origin::is_local")]
    pub origin: Origin,
    /// The contacts folder it is kept in ([`crate::contact_sync::ContactFolder`]); 0 for On this
    /// computer.
    #[serde(skip_serializing_if = "is_no_folder")]
    pub folder: Id,
    /// Made here by Move to contacts folder (#1144) from the contact that had this id in a
    /// server's folder: that one's deletion there waits until the server has made this one, and
    /// comes back if the server won't. 0 for none. This computer's only: never sent or shown.
    #[serde(skip_serializing_if = "is_no_folder")]
    pub moved_from: Id,
    /// Which of its entries its server would have a place for and doesn't have yet (#3113). This
    /// computer's only: never sent or shown.
    #[serde(skip_serializing_if = "crate::contact_sync::Waiting::is_empty")]
    pub waiting: crate::contact_sync::Waiting,
    /// Made here, and an Exchange server said it made it (Unix seconds), but no list of its folder
    /// has shown it yet; 0 once one has, and for any other. One that a later whole list doesn't
    /// have was not deleted there: it is kept here ([`crate::remote::ContactsDownload::read_at`]).
    #[serde(skip_serializing_if = "is_no_time")]
    pub unlisted: mailcraft_time::Timestamp,
    /// How many times the owner changed each of its e-mail addresses, numbers and postal addresses
    /// while a server kept it ([`crate::contact_sync::count_edits`]): a read changes those lists too,
    /// so they don't say it. This computer's only: never sent or shown.
    #[serde(skip_serializing_if = "no_edits")]
    pub list_edits: [u32; 3],
}

fn no_edits(edits: &[u32; 3]) -> bool {
    *edits == [0; 3]
}

fn is_no_time(at: &mailcraft_time::Timestamp) -> bool {
    *at == 0
}

/// The name that a first, a middle and a last name make; empty when none says anything.
pub fn full_name(first: &str, middle: &str, last: &str) -> String {
    [first.trim(), middle.trim(), last.trim()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A phone number without the `tel:` of one kept as an address (`tel:+1-201-555-0123`), as a JMAP
/// server may give it (RFC 9553 section 2.3.3): what is shown of it, and what is called.
pub fn without_tel(number: &str) -> &str {
    let blank = |c: char| c.is_whitespace() || c.is_control();
    let mut number = number.trim_matches(blank);
    while let (Some(scheme), Some(rest)) = (number.get(..4), number.get(4..)) {
        if !scheme.eq_ignore_ascii_case("tel:") {
            break;
        }
        number = rest.trim_start_matches(blank);
    }
    number
}

fn is_no_folder(id: &Id) -> bool {
    *id == 0
}

impl Contact {
    /// Most keys kept for one contact.
    pub const MAX_KEYS: usize = 32;

    /// What the contact tells the sender and send warnings of the owner's correspondents: each
    /// address (trimmed, in lower case) with the contact's name. For one an agent made or gave an
    /// address ([`Contact::by_agent`]), only what the owner had given it before
    /// ([`Contact::owner_addresses`]).
    pub fn known_addresses(&self) -> Vec<(String, String)> {
        if self.by_agent { self.owner_addresses.clone().unwrap_or_default() } else { self.addresses_with_name() }
    }

    fn addresses_with_name(&self) -> Vec<(String, String)> {
        let name = self.name();
        self.emails.iter().map(|e| (e.value.trim().to_lowercase(), name.clone())).collect()
    }

    /// What a contact an agent made or changed may have of the owner's, when that wasn't noted:
    /// each address with the name beside it. The warnings compare others with them (a name that
    /// passes for this one, a domain that looks like its), and take none of them for known.
    pub fn doubted_addresses(&self) -> Vec<(String, String)> {
        if self.by_agent && self.owner_addresses.is_none() && self.doubted.is_empty() { self.addresses_with_name() } else { self.doubted.clone() }
    }

    /// Mark the contact as an agent's, made or changed from `old` (`None`: it wasn't there, and
    /// nothing of it is the owner's). What the owner had given it stays noted, and what isn't
    /// known to be theirs stays in doubt; what is doubted of a contact that came with the mark is
    /// kept as that alone.
    pub fn mark_by_agent(&mut self, old: Option<&Contact>) {
        let (owners, doubted) = match old {
            Some(old) => (old.known_addresses(), old.doubted_addresses()),
            None if self.by_agent => (Vec::new(), [self.known_addresses(), self.doubted_addresses()].concat()),
            None => (Vec::new(), Vec::new()),
        };
        (self.by_agent, self.owner_addresses, self.doubted) = (true, Some(owners), doubted);
    }

    /// [`Contact::mark_by_agent`] of one that came unmarked with a mailbox an agent opened: it may
    /// well be the owner's, and nobody noted whose. What it tells is in doubt.
    pub fn mark_opened(&mut self, old: Option<&Contact>) {
        let doubt = if self.by_agent { Vec::new() } else { self.addresses_with_name() };
        self.mark_by_agent(old);
        self.doubted.extend(doubt.into_iter().filter(|(address, _)| !address.is_empty()));
    }

    /// The owner made the contact their own: nothing of it is an agent's any more.
    pub fn confirm(&mut self) {
        (self.by_agent, self.owner_addresses, self.doubted) = (false, None, Vec::new());
    }

    /// The name to show: the display name, else first and last, the company, or the first address.
    pub fn name(&self) -> String {
        if !self.display_name.trim().is_empty() {
            return self.display_name.trim().to_string();
        }
        let full = full_name(&self.first, &self.middle, &self.last);
        if !full.is_empty() {
            return full;
        }
        if !self.company.trim().is_empty() {
            return self.company.trim().to_string();
        }
        self.emails.first().map(|e| e.value.clone()).unwrap_or_default()
    }

    /// [`Contact::name`] as a name is shown (#454): each step through [`mailcraft_names::shown`]
    /// at most `max` characters, so that one that shows nothing gives way to the next. Empty when
    /// none shows anything.
    pub fn shown_name(&self, max: usize) -> String {
        // (First, middle and last are cleaned and cut once, as one name: a part that shows
        // nothing leaves no space behind.)
        let full = [self.first.as_str(), self.middle.as_str(), self.last.as_str()].join(" ");
        let email = self.emails.first().map_or("", |e| e.value.as_str());
        [self.display_name.as_str(), full.as_str(), self.company.as_str(), email]
            .into_iter()
            .map(|text| mailcraft_names::shown(text, max))
            .find(|text| !text.is_empty())
            .unwrap_or_default()
    }

    /// `Last, First` for sorting by surname.
    pub fn file_as(&self) -> String {
        match (self.last.trim(), self.first.trim()) {
            ("", _) => self.name(),
            (last, "") => last.to_string(),
            (last, first) => format!("{last}, {first}"),
        }
    }

    pub fn primary_email(&self) -> Option<&str> {
        self.emails.iter().map(|e| e.value.as_str()).find(|e| !e.trim().is_empty())
    }

    /// The contact as a recipient, when it has an address.
    pub fn address(&self) -> Option<Address> {
        self.primary_email().map(|e| Address::new(self.name(), e))
    }

    /// The address the contact's name stands for by the owner's word: [`Contact::address`], or of a
    /// contact an agent made or changed ([`Contact::by_agent`]) the first the owner had given it,
    /// under the name it had then. `None` when only an agent gave it one.
    pub fn owners_address(&self) -> Option<Address> {
        if !self.by_agent {
            return self.address();
        }
        self.owner_addresses
            .iter()
            .flatten()
            .find(|(email, _)| !email.trim().is_empty())
            .map(|(email, name)| Address::new(name.as_str(), email.as_str()))
    }

    pub fn has_email(&self, email: &str) -> bool {
        self.emails.iter().any(|e| e.value.trim().eq_ignore_ascii_case(email.trim()))
    }

    /// Whether any name, company, address or phone contains `needle` (case-insensitive). The file
    /// a contact was imported from is not text to find it by: only `is:imported` finds those.
    pub fn matches(&self, needle: &str) -> bool {
        let mut n = needle.trim();
        // `is:imported`, alone or before other words ("is:imported smith"): imported ones only.
        // A loop, not a call of itself: a query of the term many times over can't use up the stack.
        while let Some(rest) = n
            .get(..11)
            .filter(|t| t.eq_ignore_ascii_case("is:imported"))
            .and_then(|_| n.get(11..))
            .filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))
        {
            if self.imported_from.is_empty() {
                return false;
            }
            n = rest.trim();
        }
        n.is_empty()
            || [&self.display_name, &self.first, &self.middle, &self.last, &self.nickname, &self.company, &self.title, &self.department, &self.notes]
                .into_iter()
                .any(|f| crate::contains_ci(f, n))
            || self.emails.iter().chain(&self.phones).any(|l| crate::contains_ci(&l.value, n))
            || self.categories.iter().any(|c| crate::contains_ci(c, n))
    }
}

#[cfg(test)]
#[path = "contact_picture_tests.rs"]
mod picture_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fall_back() {
        let mut c = Contact { first: "Ada".into(), last: "Lovelace".into(), ..Default::default() };
        assert_eq!((c.name().as_str(), c.file_as().as_str()), ("Ada Lovelace", "Lovelace, Ada"));
        c.display_name = "Countess of Lovelace".into();
        assert_eq!(c.name(), "Countess of Lovelace");
        let org = Contact { company: "Analytical Engines Ltd".into(), ..Default::default() };
        assert_eq!((org.name().as_str(), org.file_as().as_str()), ("Analytical Engines Ltd", "Analytical Engines Ltd"));
        let mail = Contact { emails: vec![Labeled::new("work", "x@example.org")], ..Default::default() };
        assert_eq!(mail.name(), "x@example.org");
        assert_eq!(Contact::default().name(), "");
    }

    #[test]
    fn addresses_and_search() {
        let c = Contact {
            first: "Grace".into(),
            last: "Hopper".into(),
            emails: vec![Labeled::new("work", ""), Labeled::new("home", "grace@example.org")],
            phones: vec![Labeled::new("mobile", "+1 555 0100")],
            addresses: vec![PostalAddress {
                street: "1 Navy Way".into(),
                city: "Arlington".into(),
                region: "VA".into(),
                postal_code: "22201".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(c.address(), Some(Address::new("Grace Hopper", "grace@example.org")));
        assert!(c.has_email(" GRACE@example.org"));
        assert!(c.matches("hopp") && c.matches("555 01") && c.matches("") && !c.matches("lovelace"));
        assert_eq!(c.addresses[0].one_line(), "1 Navy Way, Arlington VA 22201");
        assert!(PostalAddress::default().is_empty());
    }
}

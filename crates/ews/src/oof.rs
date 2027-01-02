// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Automatic replies ("out of office", #2110): the operations `GetUserOofSettings` and
//! `SetUserOofSettings` of [MS-OXWOOF], for the mailbox of the account itself and nobody else's.
//!
//! What a server answers is read as hostile as everything else: the state, the audience outside
//! the organisation, the time range and the two replies, each capped (a reply to
//! [`MAX_REPLY_HTML`] bytes, the schema's own advice), and nothing more. A reply whose
//! text was too long to be read, or that held a reference to who knows what, makes the whole
//! answer unreadable ([`Error::TooLarge`]): read as empty, it would be written back as empty, over
//! the owner's words.
//!
//! The setting is carried in Microsoft Graph's names ([`AutoReplies`]), which the engine already
//! knows for a Microsoft account, so that the same commands and dialog serve both: Enabled is
//! `alwaysEnabled`, Known is `contactsOnly`, and the times are UTC (the schema says they SHOULD be,
//! and a time with no zone is taken as such).
//!
//! `SetUserOofSettings` replaces the whole setting (its state and audience are required), so a
//! change is always made on what was just read ([`automatic_replies`]: read, change, read again):
//! what the owner left alone goes back as the server had it, a reply byte for byte. A reply the
//! owner wrote that is longer than [`MAX_REPLY_HTML`] is refused ([`Error::TooLarge`],
//! [`OofRun::refused`]), never cut: a cut could end inside a tag, and a server refuses it too.

use std::sync::atomic::{AtomicBool, Ordering};

use mailcraft_model::auto_replies::{AutoReplies, AutoReplyStatus, ExternalAudience, MAX_REPLY_HTML, ZonedTime};
use mailcraft_time::{DateTime, Timestamp, Zone};

use crate::client::Client;
use crate::error::{Error, ResponseClass, ResponseCode};
use crate::http::{HttpExchange, TransportError};
use crate::reply::{Message, Reply};
use crate::soap::{Element, MESSAGES, TYPES};
use crate::xml::Node;

/// The earliest and latest year a time is taken in (anything else is no time anybody means).
const FIRST_YEAR: i32 = 1990;
const LAST_YEAR: i32 = 2200;
/// The longest address the mailbox is named by (RFC 5321's path, less the brackets).
const MAX_ADDRESS: usize = 254;
/// How often a busy server is asked again, at most, in one job.
const BUSY_TRIES: u32 = 2;

/// Whether the mailbox answers by itself ([MS-OXWOOF] `OofState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OofState {
    /// No replies.
    #[default]
    Disabled,
    /// Replies until they are turned off.
    Enabled,
    /// Replies between the start and the end of `Duration`.
    Scheduled,
}

impl OofState {
    fn from_name(name: &str) -> Option<Self> {
        match name.trim() {
            "Disabled" => Some(Self::Disabled),
            "Enabled" => Some(Self::Enabled),
            "Scheduled" => Some(Self::Scheduled),
            _ => None,
        }
    }

    /// The schema's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Enabled => "Enabled",
            Self::Scheduled => "Scheduled",
        }
    }

    fn of_status(status: AutoReplyStatus) -> Self {
        match status {
            AutoReplyStatus::Disabled => Self::Disabled,
            AutoReplyStatus::AlwaysEnabled => Self::Enabled,
            AutoReplyStatus::Scheduled => Self::Scheduled,
        }
    }

    fn status(self) -> AutoReplyStatus {
        match self {
            Self::Disabled => AutoReplyStatus::Disabled,
            Self::Enabled => AutoReplyStatus::AlwaysEnabled,
            Self::Scheduled => AutoReplyStatus::Scheduled,
        }
    }
}

/// Who outside the organisation gets the reply for outside it ([MS-OXWOOF] `ExternalAudience`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Audience {
    /// Nobody outside.
    None,
    /// Only people in the owner's contacts.
    Known,
    /// Everybody outside.
    #[default]
    All,
}

impl Audience {
    fn from_name(name: &str) -> Option<Self> {
        match name.trim() {
            "None" => Some(Self::None),
            "Known" => Some(Self::Known),
            "All" => Some(Self::All),
            _ => None,
        }
    }

    /// The schema's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Known => "Known",
            Self::All => "All",
        }
    }

    fn of_graph(audience: ExternalAudience) -> Self {
        match audience {
            ExternalAudience::None => Self::None,
            ExternalAudience::ContactsOnly => Self::Known,
            ExternalAudience::All => Self::All,
        }
    }

    fn graph(self) -> ExternalAudience {
        match self {
            Self::None => ExternalAudience::None,
            Self::Known => ExternalAudience::ContactsOnly,
            Self::All => ExternalAudience::All,
        }
    }
}

/// The automatic replies of a mailbox as the server has them.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OofSettings {
    /// Whether, and when, replies go out.
    pub state: OofState,
    /// Who outside the organisation gets one.
    pub audience: Audience,
    /// The time range (`Duration`), in UTC; both or neither.
    pub range: Option<(Timestamp, Timestamp)>,
    /// The reply inside the organisation, as HTML, as the server wrote it.
    pub internal: String,
    /// The reply outside it.
    pub external: String,
}

impl std::fmt::Debug for OofSettings {
    /// The state and the audience: the replies are the owner's words.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OofSettings").field("state", &self.state).field("audience", &self.audience).finish_non_exhaustive()
    }
}

impl OofSettings {
    /// In Microsoft Graph's names, as the engine takes a server's setting in
    /// (`sync.applyAutomaticReplies`). A reply with no markup at all (a server or another program
    /// that wrote plain text) is made HTML first, so that its lines stay lines.
    pub fn to_graph(&self) -> AutoReplies {
        let utc = |at: Timestamp| ZonedTime { date_time: DateTime::from_timestamp(at, 0).iso(), time_zone: "UTC".into() };
        let mut out = AutoReplies {
            status: Some(self.state.status()),
            scheduled_start_date_time: self.range.map(|(start, _)| utc(start)),
            scheduled_end_date_time: self.range.map(|(_, end)| utc(end)),
            internal_reply_message: Some(as_html(&self.internal)),
            external_reply_message: Some(as_html(&self.external)),
            external_audience: Some(self.audience.graph()),
        };
        out.tidy();
        out
    }

    /// These settings with `change` (in Graph's names, only what changes) made to them. A time
    /// that can't be read refuses the change ([`Error::Unexpected`]), and so does a schedule with
    /// no range or one that ends before it starts: nothing is sent that the server would have to
    /// guess at. A reply longer than [`MAX_REPLY_HTML`] is refused ([`Error::TooLarge`]), never
    /// cut.
    pub fn with_change(&self, change: &AutoReplies) -> Result<OofSettings, Error> {
        let mut out = self.clone();
        if let Some(status) = change.status {
            out.state = OofState::of_status(status);
        }
        match (&change.scheduled_start_date_time, &change.scheduled_end_date_time) {
            (Some(start), Some(end)) => {
                let (start, end) = (instant_of(start).ok_or(Error::Unexpected)?, instant_of(end).ok_or(Error::Unexpected)?);
                out.range = Some((start, end));
            }
            (None, None) => {}
            _ => return Err(Error::Unexpected),
        }
        for (reply, to) in [(&change.internal_reply_message, &mut out.internal), (&change.external_reply_message, &mut out.external)] {
            if let Some(reply) = reply {
                if reply.len() > MAX_REPLY_HTML {
                    return Err(Error::TooLarge);
                }
                reply.clone_into(to);
            }
        }
        if let Some(audience) = change.external_audience {
            out.audience = Audience::of_graph(audience);
        }
        if out.state == OofState::Scheduled && !out.range.is_some_and(|(start, end)| start < end) {
            return Err(Error::Unexpected);
        }
        Ok(out)
    }
}

/// The request `GetUserOofSettings` for the mailbox of one address.
#[derive(Clone, PartialEq, Eq)]
pub struct GetUserOofSettings {
    address: String,
}

impl std::fmt::Debug for GetUserOofSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GetUserOofSettings(..)")
    }
}

impl GetUserOofSettings {
    /// For the mailbox of `address`; None when it is no address.
    pub fn new(address: &str) -> Option<Self> {
        address_of(address).map(|address| Self { address })
    }

    /// The operation: `m:GetUserOofSettingsRequest` with the `t:Mailbox`.
    pub fn element(&self) -> Element {
        Element::new("m:GetUserOofSettingsRequest").child(mailbox(&self.address))
    }

    /// The settings of the answer. A refusal is [`Error::Server`] (or [`Error::Busy`]); an answer
    /// that says all is well and holds no settings, or settings that aren't the schema's (no
    /// state, no audience, a state or audience it doesn't have, a reply that couldn't be read
    /// whole), is no answer: nothing of it is taken.
    pub fn answer(&self, reply: &Reply) -> Result<OofSettings, Error> {
        let response = single(reply, "GetUserOofSettings", true)?;
        let settings = response.child_in(TYPES, "OofSettings").ok_or(Error::Unexpected)?;
        read_settings(settings)
    }
}

/// The request `SetUserOofSettings`: the whole setting of the mailbox of one address.
#[derive(Clone, PartialEq, Eq)]
pub struct SetUserOofSettings {
    address: String,
    settings: OofSettings,
}

impl std::fmt::Debug for SetUserOofSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetUserOofSettings").field("settings", &self.settings).finish_non_exhaustive()
    }
}

impl SetUserOofSettings {
    /// `settings` for the mailbox of `address`; None when it is no address, or the settings are a
    /// schedule without a range that ends after it starts (the schema requires one).
    pub fn new(address: &str, settings: &OofSettings) -> Option<Self> {
        if settings.state == OofState::Scheduled && !settings.range.is_some_and(|(start, end)| start < end) {
            return None;
        }
        address_of(address).map(|address| Self { address, settings: settings.clone() })
    }

    /// The operation, children in the schema's order: `Mailbox`, then `UserOofSettings` with
    /// `OofState`, `ExternalAudience`, the `Duration` when there is one (in UTC), and the two
    /// replies. Nothing else of the setting is sent (declining meetings is Outlook's business,
    /// and the server keeps it as it was).
    pub fn element(&self) -> Element {
        let s = &self.settings;
        let mut settings = Element::new("t:UserOofSettings")
            .child(Element::new("t:OofState").text(s.state.as_str()))
            .child(Element::new("t:ExternalAudience").text(s.audience.as_str()));
        if let Some((start, end)) = s.range {
            settings = settings.child(
                Element::new("t:Duration").child(Element::new("t:StartTime").text(&utc(start))).child(Element::new("t:EndTime").text(&utc(end))),
            );
        }
        let reply = |name: &str, text: &str| Element::new(name).child(Element::new("t:Message").text(text));
        settings = settings.child(reply("t:InternalReply", &s.internal)).child(reply("t:ExternalReply", &s.external));
        Element::new("m:SetUserOofSettingsRequest").child(mailbox(&self.address)).child(settings)
    }

    /// Whether the server took it: Ok, or the refusal it named.
    pub fn answer(&self, reply: &Reply) -> Result<(), Error> {
        // (The schema lets the answer leave its message out; none is no refusal.)
        single(reply, "SetUserOofSettings", false).map(|_| ())
    }
}

/// What a job of [`automatic_replies`] came to.
#[derive(Default)]
pub struct OofRun {
    /// The setting as the server has it at the end, in Graph's names, when it could be read.
    pub setting: Option<AutoReplies>,
    /// A change was asked for and the server took it.
    pub changed: bool,
    /// A change was asked for and the server said the account may not make it (`ErrorAccessDenied`).
    pub denied: bool,
    /// A change was asked for and never went: it was no change a server takes (a reply too long,
    /// [`Error::TooLarge`]; a time that can't be read, [`Error::Unexpected`]).
    pub refused: bool,
    /// What went wrong, when something did.
    pub error: Option<Error>,
}

impl std::fmt::Debug for OofRun {
    /// Whether the setting was read, and how the change went: the replies are the owner's words.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OofRun")
            .field("setting", &self.setting.is_some())
            .field("changed", &self.changed)
            .field("denied", &self.denied)
            .field("refused", &self.refused)
            .field("error", &self.error)
            .finish()
    }
}

/// Reads the automatic replies of the mailbox of `address`, after making `change` to them when
/// there is one: read, change what was read, write it whole, read again. A busy server is waited
/// for (`wait` sleeps that many milliseconds, false when the job was called off) and asked again,
/// [`BUSY_TRIES`] times at most. Nothing goes once `cancel` is set.
pub async fn automatic_replies<E: HttpExchange>(
    client: &Client,
    exchange: &E,
    address: &str,
    change: Option<&AutoReplies>,
    cancel: &AtomicBool,
    wait: &mut dyn FnMut(u32) -> bool,
) -> OofRun {
    let mut run = OofRun::default();
    let Some(get) = GetUserOofSettings::new(address) else {
        run.error = Some(Error::Unexpected);
        return run;
    };
    let mut read = match ask(client, exchange, &get.element(), &|r| get.answer(r), cancel, wait).await {
        Ok(read) => read,
        Err(e) => {
            run.error = Some(e);
            return run;
        }
    };
    if let Some(change) = change {
        let set = read.with_change(change).and_then(|settings| SetUserOofSettings::new(address, &settings).ok_or(Error::Unexpected));
        let set = match set {
            Ok(set) => set,
            Err(e) => {
                run.refused = true;
                run.error = Some(e);
                return run;
            }
        };
        match ask(client, exchange, &set.element(), &|r| set.answer(r), cancel, wait).await {
            Ok(()) => run.changed = true,
            Err(e) => {
                run.denied = matches!(e, Error::Server(ResponseCode::AccessDenied));
                run.error = Some(e);
                // (What the server has is still worth showing: it is read below.)
            }
        }
        match ask(client, exchange, &get.element(), &|r| get.answer(r), cancel, wait).await {
            Ok(again) => read = again,
            Err(e) => {
                run.error.get_or_insert(e);
                return run;
            }
        }
    }
    run.setting = Some(read.to_graph());
    run
}

async fn ask<E: HttpExchange, T>(
    client: &Client,
    exchange: &E,
    operation: &Element,
    read: &dyn Fn(&Reply) -> Result<T, Error>,
    cancel: &AtomicBool,
    wait: &mut dyn FnMut(u32) -> bool,
) -> Result<T, Error> {
    let mut tries = 0u32;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Transport(TransportError::Aborted));
        }
        tries = tries.saturating_add(1);
        match client.call(exchange, operation).await.and_then(|reply| read(&reply)) {
            Err(Error::Busy { back_off_ms }) if tries <= BUSY_TRIES => {
                if !wait(back_off_ms) {
                    return Err(Error::Transport(TransportError::Aborted));
                }
            }
            other => return other,
        }
    }
}

/// The answer element of `operation` (`GetUserOofSettingsResponse`) when its one
/// `ResponseMessage` says it was done; the refusal it names when it doesn't. `required`: an answer
/// without the message is no answer (else it is taken as done, as the schema allows).
fn single<'r>(reply: &'r Reply, operation: &str, required: bool) -> Result<&'r Node, Error> {
    let response = reply.response(operation).ok_or(Error::Unexpected)?;
    match response.child_in(MESSAGES, "ResponseMessage") {
        Some(message) => {
            let read = Message::read(message)?;
            if read.class() == ResponseClass::Error {
                read.ok()?;
            }
        }
        None if required => return Err(Error::Unexpected),
        None => {}
    }
    Ok(response)
}

fn read_settings(node: &Node) -> Result<OofSettings, Error> {
    let state = node.child_in(TYPES, "OofState").and_then(|n| OofState::from_name(&n.text)).ok_or(Error::Unexpected)?;
    let audience = node.child_in(TYPES, "ExternalAudience").and_then(|n| Audience::from_name(&n.text)).ok_or(Error::Unexpected)?;
    let range = node.child_in(TYPES, "Duration").and_then(|duration| {
        let at = |name: &str| duration.child_in(TYPES, name).and_then(|n| time_of(&n.text));
        let (start, end) = (at("StartTime")?, at("EndTime")?);
        (start < end).then_some((start, end))
    });
    Ok(OofSettings { state, audience, range, internal: reply_of(node, "InternalReply")?, external: reply_of(node, "ExternalReply")? })
}

/// The `Message` of the reply `name`: empty when there is none; an error when it was too long or
/// unreadable, so that it is never taken for empty.
fn reply_of(node: &Node, name: &str) -> Result<String, Error> {
    let Some(message) = node.child_in(TYPES, name).and_then(|reply| reply.child_in(TYPES, "Message")) else { return Ok(String::new()) };
    // (`Message` is a string: elements in it break the schema, and its text would be only a part.)
    if message.text_cut || !message.children.is_empty() || message.text.len() > MAX_REPLY_HTML {
        return Err(Error::TooLarge);
    }
    Ok(message.text.clone())
}

/// An `xs:dateTime` as the service writes one: with `Z` or an offset, or with none (taken as UTC,
/// which the schema says it is), in a year anybody means.
fn time_of(text: &str) -> Option<Timestamp> {
    let text = text.trim();
    if text.len() > 40 {
        return None;
    }
    let (wall, offset) = mailcraft_time::parse_iso(text)?;
    (FIRST_YEAR..=LAST_YEAR).contains(&wall.date.year).then(|| wall.to_timestamp(offset.unwrap_or(0)))
}

/// A time of Graph's names (the engine writes UTC; a zone is honoured when one is named).
fn instant_of(at: &ZonedTime) -> Option<Timestamp> {
    let text = at.date_time.trim();
    if text.len() > 40 {
        return None;
    }
    let (wall, offset) = mailcraft_time::parse_iso(text)?;
    if !(FIRST_YEAR..=LAST_YEAR).contains(&wall.date.year) {
        return None;
    }
    if let Some(offset) = offset {
        return Some(wall.to_timestamp(offset));
    }
    let zone = at.time_zone.trim();
    if zone.is_empty() || zone.eq_ignore_ascii_case("UTC") {
        return Some(wall.to_timestamp(0));
    }
    Zone::named(zone).map(|zone| zone.instant(wall))
}

/// `at` as the schema writes a time in UTC.
fn utc(at: Timestamp) -> String {
    format!("{}Z", DateTime::from_timestamp(at, 0).iso())
}

fn mailbox(address: &str) -> Element {
    Element::new("t:Mailbox").child(Element::new("t:Address").text(address))
}

/// `text` as an address a mailbox is named by: one `@` with something either side, no white
/// space, control characters, brackets or quotes, not too long.
fn address_of(text: &str) -> Option<String> {
    let text = text.trim();
    let (local, domain) = text.split_once('@')?;
    let fine = !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && text.len() <= MAX_ADDRESS
        && !text.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | ',' | ';' | '(' | ')'));
    fine.then(|| text.to_owned())
}

/// A reply as HTML: as it is when it has markup; plain text (no `<` at all) escaped, with its
/// line breaks kept as breaks. Escaped text that grows past [`MAX_REPLY_HTML`] (it is shown, never
/// written back: a change goes from the server's own text) ends before the character that would
/// take it past, so that it never ends inside a `<br>` or a reference.
fn as_html(text: &str) -> String {
    if text.contains('<') || text.trim().is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len().saturating_add(16).min(MAX_REPLY_HTML));
    let mut one = [0u8; 4];
    for c in text.chars() {
        let piece = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '\n' => "<br>",
            '\r' => "",
            c => c.encode_utf8(&mut one),
        };
        if out.len().saturating_add(piece.len()) > MAX_REPLY_HTML {
            break;
        }
        out.push_str(piece);
    }
    out
}

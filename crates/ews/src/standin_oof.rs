// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stand-in's automatic replies (#2110): `GetUserOofSettings` and `SetUserOofSettings` over
//! [`State::oof`], held to [MS-OXWOOF]: the request elements by their own names
//! (`GetUserOofSettingsRequest`), the `Mailbox` of the account itself and nobody else's (anyone
//! else's is the fault the specification shows, `ErrorAccessDenied`), the children of
//! `UserOofSettings` in the schema's order with `OofState` and `ExternalAudience` required and
//! of the schema's values, a `Duration` in UTC whose end is after its start (else
//! `ErrorInvalidScheduledOofDuration`), and a schedule never without one.
//!
//! A change replaces what it names and keeps the rest (a reply it leaves out, the reply for
//! declined meetings, which a client of this crate never sends).

use crate::soap::{MESSAGES, TYPES};
use crate::standin::{Check, Refusal, State, envelope, invalid};
use crate::xml::{Node, escape, escape_text};

/// The automatic replies the stand-in's mailbox has, as the server keeps them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Oof {
    /// The mailbox's own address: the only one whose settings may be had.
    pub owner: String,
    /// `Disabled`, `Enabled` or `Scheduled`.
    pub state: String,
    /// `None`, `Known` or `All`.
    pub audience: String,
    /// The `Duration`, as written (`2026-12-01T08:00:00Z`).
    pub duration: Option<(String, String)>,
    /// The replies' `Message`s, as written (HTML).
    pub internal: Option<String>,
    pub external: Option<String>,
    /// The reply for declined meetings, which Outlook sets and a client of this crate never
    /// does: a change must leave it as it is.
    pub decline: Option<String>,
    /// What the organisation lets go outside (`AllowExternalOof`).
    pub allow_external: String,
    /// Changes are refused with `ErrorAccessDenied` (the organisation keeps them).
    pub denies_set: bool,
    /// The answer to `GetUserOofSettings` is this, inside the envelope, instead of the settings.
    pub get_answer: Option<String>,
    /// The same, once a change has been taken: the read after a change fails, the change stays.
    pub get_answer_after_set: Option<String>,
    /// How many changes were taken.
    pub sets: usize,
}

impl Default for Oof {
    fn default() -> Self {
        Self {
            owner: "owner@example.org".into(),
            state: "Disabled".into(),
            audience: "All".into(),
            duration: None,
            internal: None,
            external: None,
            decline: None,
            allow_external: "All".into(),
            denies_set: false,
            get_answer: None,
            get_answer_after_set: None,
            sets: 0,
        }
    }
}

type Answer = Result<(u16, String, String), Refusal>;

/// The operations this module answers, by the names of their request elements.
pub const HANDLED: &[&str] = &["GetUserOofSettingsRequest", "SetUserOofSettingsRequest"];

/// The children of `UserOofSettings`, in the schema's order.
const SETTINGS: [&str; 12] = [
    "OofState",
    "ExternalAudience",
    "Duration",
    "InternalReply",
    "ExternalReply",
    "DeclineMeetingReply",
    "DeclineEventsForScheduledOOF",
    "DeclineAllEventsForScheduledOOF",
    "CreateOOFEvent",
    "OOFEventSubject",
    "AutoDeclineFutureRequestsWhenOOF",
    "EventsToDeleteIDs",
];

fn single(operation: &str, class: &str, code: &str, after: &str) -> String {
    let text = if class == "Error" { "<m:MessageText>The request was refused.</m:MessageText>" } else { "" };
    envelope(&format!(
        "<m:{operation}Response xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><m:ResponseMessage ResponseClass=\"{class}\">{text}\
         <m:ResponseCode>{code}</m:ResponseCode></m:ResponseMessage>{after}</m:{operation}Response>"
    ))
}

/// One message by itself, as these operations answer a busy server.
pub(crate) fn busy_answer(operation: &str, code: &str, inner: &str, back_off: u64) -> String {
    envelope(&format!(
        "<m:{operation}Response xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><m:ResponseMessage ResponseClass=\"Error\">\
         <m:MessageText>The server cannot service this request right now.</m:MessageText><m:ResponseCode>{code}</m:ResponseCode>\
         <m:DescriptiveLinkKey>0</m:DescriptiveLinkKey><m:MessageXml>{inner}<t:Value Name=\"BackOffMilliseconds\">{back_off}</t:Value></m:MessageXml>\
         </m:ResponseMessage></m:{operation}Response>"
    ))
}

/// Whether `text` is an `xs:dateTime` in UTC as the schema wants it: `YYYY-MM-DDTHH:MM:SS`, any
/// fraction, and `Z`.
/// A UTC `xs:dateTime` to compare: the whole seconds, then the fraction as digits (so `.5Z` is
/// after `Z`, though `.` sorts before `Z` as text).
fn instant_key(text: &str) -> (String, String) {
    let body = text.trim().trim_end_matches('Z');
    let (main, fraction) = body.split_once('.').unwrap_or((body, ""));
    (main.to_owned(), format!("{fraction:0<9}"))
}

fn is_utc(text: &str) -> bool {
    let Some(body) = text.trim().strip_suffix('Z') else { return false };
    let main = body.split('.').next().unwrap_or_default();
    let b = main.as_bytes();
    b.len() == 19
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            _ => c.is_ascii_digit(),
        })
}

impl State {
    pub(crate) fn oof(&mut self, name: &str, operation: &Node) -> Answer {
        if name == "GetUserOofSettingsRequest" { self.get_oof(operation) } else { self.set_oof(operation) }
    }

    /// The `Mailbox` of a request: the owner's, or the fault the specification shows.
    fn oof_mailbox(&self, mailbox: &Node) -> Result<(), Refusal> {
        Check::is(mailbox, TYPES, "Mailbox", &[])?;
        let parts = Check::children(mailbox, TYPES, &["Name", "Address", "RoutingType"])?;
        let address = Check::required(mailbox, parts.get(1).copied().flatten(), "Address")?;
        Check::no_children(address)?;
        if !address.text.trim().eq_ignore_ascii_case(self.oof.owner.trim()) {
            return Err(Refusal { code: "ErrorAccessDenied", why: "User is not mailbox owner.".into() });
        }
        Ok(())
    }

    fn get_oof(&self, operation: &Node) -> Answer {
        Check::is(operation, MESSAGES, "GetUserOofSettingsRequest", &[])?;
        let parts = Check::children(operation, TYPES, &["Mailbox"])?;
        self.oof_mailbox(Check::required(operation, parts.first().copied().flatten(), "Mailbox")?)?;
        let after_set = self.oof.get_answer_after_set.as_ref().filter(|_| self.oof.sets > 0);
        if let Some(raw) = self.oof.get_answer.as_ref().or(after_set) {
            return Ok((200, "NoError".into(), envelope(raw)));
        }
        let o = &self.oof;
        let duration = o.duration.as_ref().map_or(String::new(), |(start, end)| {
            format!("<t:Duration><t:StartTime>{}</t:StartTime><t:EndTime>{}</t:EndTime></t:Duration>", escape(start), escape(end))
        });
        let reply = |name: &str, text: &Option<String>| match text {
            Some(text) => format!("<t:{name}><t:Message>{}</t:Message></t:{name}>", escape_text(text)),
            None => format!("<t:{name}><t:Message/></t:{name}>"),
        };
        let settings = format!(
            "<t:OofSettings><t:OofState>{}</t:OofState><t:ExternalAudience>{}</t:ExternalAudience>{duration}{}{}{}\
             <t:DeclineEventsForScheduledOOF>false</t:DeclineEventsForScheduledOOF></t:OofSettings><m:AllowExternalOof>{}</m:AllowExternalOof>",
            escape(&o.state),
            escape(&o.audience),
            reply("InternalReply", &o.internal),
            reply("ExternalReply", &o.external),
            reply("DeclineMeetingReply", &o.decline),
            escape(&o.allow_external),
        );
        Ok((200, "NoError".into(), single("GetUserOofSettings", "Success", "NoError", &settings)))
    }

    fn set_oof(&mut self, operation: &Node) -> Answer {
        const OP: &str = "SetUserOofSettings";
        Check::is(operation, MESSAGES, "SetUserOofSettingsRequest", &[])?;
        let parts = Check::children(operation, TYPES, &["Mailbox", "UserOofSettings"])?;
        self.oof_mailbox(Check::required(operation, parts.first().copied().flatten(), "Mailbox")?)?;
        let settings = Check::required(operation, parts.get(1).copied().flatten(), "UserOofSettings")?;
        Check::is(settings, TYPES, "UserOofSettings", &[])?;
        let got = Check::children(settings, TYPES, &SETTINGS)?;
        let at = |n: usize| got.get(n).copied().flatten();
        let state = Check::required(settings, at(0), "OofState")?;
        Check::no_children(state)?;
        let state = state.text.trim();
        if !["Disabled", "Enabled", "Scheduled"].contains(&state) {
            return Err(invalid("OofState is Disabled, Enabled or Scheduled"));
        }
        let audience = Check::required(settings, at(1), "ExternalAudience")?;
        Check::no_children(audience)?;
        let audience = audience.text.trim();
        if !["None", "Known", "All"].contains(&audience) {
            return Err(invalid("ExternalAudience is None, Known or All"));
        }
        let duration = match at(2) {
            Some(duration) => {
                Check::is(duration, TYPES, "Duration", &[])?;
                let times = Check::children(duration, TYPES, &["StartTime", "EndTime"])?;
                let start = Check::required(duration, times.first().copied().flatten(), "StartTime")?;
                let end = Check::required(duration, times.get(1).copied().flatten(), "EndTime")?;
                if !is_utc(&start.text) || !is_utc(&end.text) {
                    return Err(invalid("the times of a Duration are xs:dateTime in UTC"));
                }
                if instant_key(&end.text) <= instant_key(&start.text) {
                    return Ok((200, "ErrorInvalidScheduledOofDuration".into(), single(OP, "Error", "ErrorInvalidScheduledOofDuration", "")));
                }
                Some((start.text.trim().to_owned(), end.text.trim().to_owned()))
            }
            None => None,
        };
        if state == "Scheduled" && duration.is_none() {
            return Ok((200, "ErrorInvalidScheduledOofDuration".into(), single(OP, "Error", "ErrorInvalidScheduledOofDuration", "")));
        }
        let mut replies: [Option<String>; 2] = [None, None];
        for (slot, place) in replies.iter_mut().zip([3usize, 4]) {
            let Some(reply) = at(place) else { continue };
            Check::is(reply, TYPES, SETTINGS.get(place).copied().unwrap_or_default(), &["lang"])?;
            let inside = Check::children(reply, TYPES, &["Message"])?;
            let text = match inside.first().copied().flatten() {
                Some(message) => {
                    Check::no_children(message)?;
                    if message.text_cut {
                        return Err(invalid("a reply's Message is 128 000 bytes at most"));
                    }
                    message.text.clone()
                }
                None => String::new(),
            };
            if text.len() > 128_000 {
                return Err(invalid("a reply's Message is 128 000 bytes at most"));
            }
            *slot = Some(text);
        }
        if self.oof.denies_set {
            return Ok((200, "ErrorAccessDenied".into(), single(OP, "Error", "ErrorAccessDenied", "")));
        }
        let o = &mut self.oof;
        o.state = state.to_owned();
        o.audience = audience.to_owned();
        if duration.is_some() {
            o.duration = duration;
        }
        let [internal, external] = replies;
        if internal.is_some() {
            o.internal = internal;
        }
        if external.is_some() {
            o.external = external;
        }
        o.sets = o.sets.saturating_add(1);
        Ok((200, "NoError".into(), single(OP, "Success", "NoError", "")))
    }
}

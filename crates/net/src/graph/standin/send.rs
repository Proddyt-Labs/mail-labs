// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stand-in's sending, as Graph v1.0 documents it ("user: sendMail", "message: send"):
//!
//! - `POST /v1.0/me/sendMail` sends a message never saved as a draft: from JSON (`{"message":
//!   {…}, "saveToSentItems"}`, the message as a new one is written) or from MIME
//!   (`Content-Type: text/plain`, the message in base64). Answered 202 with no body.
//! - `POST /v1.0/me/messages/{id}/send` sends a draft (400 for a message that isn't one), with
//!   no body. Answered 202. The draft leaves Drafts.
//!
//! Another mailbox (#70) sends the same way at `/v1.0/users/{address}/…`, its copy in its own
//! Sent Items; one whose owner of the token may not send as it nor on its behalf answers 403
//! `ErrorSendAsDenied` ([`super::OtherMailbox::send_as_denied`]) and sends nothing.
//!
//! Either way the server files its own copy in Sent Items (unless `saveToSentItems` is false),
//! which a client finds by the delta of Sent Items: a draft under the (immutable) id it had
//! ("Obtain immutable identifiers for Outlook resources", Immutable ID with sending mail) or, with
//! [`State::new_id_on_send`](super::State::new_id_on_send), a new one (the overview of the mail API
//! names sending a draft as an exception), anything else under an id of its own; and it keeps what it sent ([`State::sent`](super::State::sent)), for a test to count. Faults: a message's own
//! ([`super::Fault`]), [`State::fail_next`](super::State::fail_next) and
//! [`State::lose_next`](super::State::lose_next) (sent, and the answer lost).

use mailcraft_charset::base64::STANDARD;
use serde_json::Value;

use super::messages::{Mail, Message};
use super::{Answer, Asked, Refusal, State, bad, not_found, refuse};

/// A message the stand-in sent: its subject, its recipients, and how it was asked to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sent {
    pub subject: String,
    pub to: Vec<String>,
    /// `sendMail` or `send` (a draft).
    pub how: String,
    /// It said it answers this Message-ID (`In-Reply-To`).
    pub in_reply_to: String,
    /// Whose mailbox sent it: `me`, or `users/{address}` for another (#70), whose Sent Items
    /// has the copy.
    pub mailbox: String,
    /// For one sent as MIME: the bytes it was handed, as they came (#30: a Digitally signed
    /// message goes byte for byte).
    pub mime: Vec<u8>,
}

/// Put `m`, whose folder is `mail`'s Sent Items, in there under the id it has, or a new one.
fn file_in_sent(mail: &mut Mail, m: Message) {
    if m.id.is_empty() {
        mail.put(m);
    } else {
        mail.put_back(m);
    }
}

impl State {
    /// File `m` in Sent Items as sent, under the id it has or, without one, an id of its own, and
    /// keep a word of it.
    fn file_sent(&mut self, mut m: Message, how: &str, save: bool) {
        let mailbox = self.whose().to_string();
        // As create-reply set it, or as a draft made by itself wrote it (`PidTagInReplyToId`, #1814).
        let in_reply_to = Some(m.in_reply_to.clone()).filter(|v| !v.is_empty()).unwrap_or_else(|| {
            let [answers, _] = super::drafts::THREAD_PROPERTIES;
            m.extended.iter().find(|(id, _)| id.eq_ignore_ascii_case(answers)).map(|(_, v)| v.clone()).unwrap_or_default()
        });
        self.sent.push(Sent { subject: m.subject.clone(), to: m.to.clone(), how: how.into(), in_reply_to, mailbox, mime: Vec::new() });
        if m.to.is_empty() && m.cc.is_empty() && m.bcc.is_empty() {
            return;
        }
        if save {
            m.folder = self.well_known("sentitems");
            (m.draft, m.read) = (false, true);
            // Of what was written with it, only what became its headers stays with the copy (#1814).
            m.extended.retain(|(id, _)| super::drafts::THREAD_PROPERTIES.iter().any(|kept| id.eq_ignore_ascii_case(kept)));
            m.received = self.clock;
            match self.sent_late.as_mut().filter(|_| how == "send") {
                Some(late) => late.push((self.at.clone(), m)),
                None => file_in_sent(&mut self.mailbox, m),
            }
        }
    }

    /// File what [`State::sent_late`] holds now, each in the Sent Items of the mailbox it was sent
    /// from, and hold nothing back from then on.
    pub fn file_late(&mut self) {
        for (at, m) in self.sent_late.take().unwrap_or_default() {
            if at.is_empty() {
                file_in_sent(&mut self.mailbox, m);
            } else if let Some(other) = self.other(at.trim_start_matches("users/")) {
                file_in_sent(&mut other.mailbox, m);
            }
        }
    }

    /// `POST /me/sendMail`.
    pub(super) fn send_mail(&mut self, asked: &Asked) -> Result<Answer, Refusal> {
        let mime = asked.header("content-type").to_ascii_lowercase().starts_with("text/plain");
        let mut bytes = Vec::new();
        let (m, save) = if mime {
            let raw = STANDARD
                .decode(asked.body.trim().as_bytes())
                .map_err(|_| refuse(400, "ErrorMimeContentInvalidBase64String", "The MIME content is not valid base64."))?;
            let m = self.message_of_mime(&String::from_utf8_lossy(&raw))?;
            bytes = raw;
            (m, true)
        } else {
            let body = asked.json();
            let map = body.as_object().ok_or_else(|| bad("sendMail takes a message."))?;
            if map.keys().any(|key| !matches!(key.as_str(), "message" | "saveToSentItems")) {
                return Err(refuse(400, "RequestBodyRead", "sendMail takes a message and saveToSentItems, and nothing else."));
            }
            let save = map.get("saveToSentItems").map_or(Ok(true), |v| v.as_bool().ok_or_else(|| bad("'saveToSentItems' is true or false.")))?;
            let message = map.get("message").ok_or_else(|| bad("sendMail takes a message."))?;
            (self.message_of_json(message)?, save)
        };
        if m.to.is_empty() && m.cc.is_empty() && m.bcc.is_empty() {
            return Err(refuse(400, "ErrorInvalidRecipients", "At least one recipient is required."));
        }
        self.file_sent(m, "sendMail", save);
        if let Some(sent) = self.sent.last_mut() {
            sent.mime = bytes;
        }
        Ok((202, None))
    }

    /// `POST /me/messages/{id}/send`.
    pub(super) fn send_draft(&mut self, asked: &Asked, id: &str) -> Result<Answer, Refusal> {
        let id = State::message_id(id)?;
        if !asked.body.trim().is_empty() && asked.json() != Value::Object(Default::default()) {
            return Err(bad("A draft is sent with no body."));
        }
        let mut m = self.mailbox.messages.get(&id).cloned().ok_or_else(not_found)?;
        if !m.draft {
            return Err(refuse(400, "ErrorInvalidRequest", "Only a draft can be sent."));
        }
        if m.to.is_empty() && m.cc.is_empty() && m.bcc.is_empty() {
            return Err(refuse(400, "ErrorInvalidRecipients", "At least one recipient is required."));
        }
        self.fault(&id)?;
        self.mailbox.delete(&id);
        // (A draft marked `PidTagDeleteAfterSubmit` is taken away once sent: no copy in Sent Items.)
        let filed = !m.extended.iter().any(|(id, value)| super::changes::same_property(id, "Boolean 0x0E01") && value == "true");
        if self.new_id_on_send {
            m.id.clear();
        }
        self.file_sent(m, "send", filed);
        Ok((202, None))
    }
}

#[cfg(test)]
mod tests;

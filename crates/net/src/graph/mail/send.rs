// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Microsoft account's Outbox through Graph (R3.4.2; R3 spec S27, S28, "never twice").
//!
//! After the drafts, each message waiting in the Outbox is sent:
//!
//! - **A draft the server has** (it was saved as one) is brought up to date first, as a draft is
//!   ([`super::drafts`]), and then sent with `POST /me/messages/{id}/send`. One that isn't whole
//!   on the server yet (an attachment that didn't go) waits for the next run.
//! - **A message never saved as a draft** goes with `POST /me/sendMail`, as MIME, with its Bcc.
//!   One that asks for a delivery receipt is made from that same MIME as a draft first, the flag
//!   set (`isDeliveryReceiptRequested` is not a header, so `sendMail` would drop it), and that
//!   draft is sent. A draft left from an earlier attempt is removed and made again from the
//!   message as it is now, so a corrected send is not the earlier copy.
//!
//! A shared mailbox's (#70) goes the same way at its own address (`/users/{address}/sendMail`,
//! `/users/{address}/messages/{id}/send`): the copy is in **its** Sent Items, and Exchange says
//! whether it goes as the mailbox or on its behalf. One Exchange won't let the owner send at
//! all (`ErrorSendAsDenied`) is held with that reason ([`SEND_AS_DENIED`]); it is never sent
//! from the owner's own address instead, and nothing of it ever goes to `/me`.
//!
//! The server files the copy in Sent Items, which comes down by delta: nothing is uploaded. There
//! is no SMTP and no other way, but for a personal account's, which goes over SMTP alone
//! ([`super::smtp_send`], #2603) and never here. Neither request is ever asked twice by itself: when its answer
//! is lost (or is one that doesn't say whether it went: 500, 502, 504) the message is **held**,
//! "may have been sent"; when the server refuses it, held with why. A server that says it is busy
//! (429, 503) hasn't taken it: it waits for the next run. No subject, address or id goes into a
//! log line.

use mailcraft_model::sync::{DraftDone, MAX_SENDS, SEND_AS_DENIED, SendDone, SendOutcome, SendUp};
use mailcraft_model::{Id, Message};
use serde_json::{Value, json};

use super::super::pace::Kind;
use super::super::{Doing, Graph, MAX_PAGE, SEND_TIMEOUT, WRITE_TIMEOUT, code_of, mime_body, text};
use super::id_of;
use crate::NetError;
use crate::http::{self, Reply};

/// Send what waits in the Outbox, putting what became of each into `out`. One that wasn't tried
/// isn't there. An error is what stops the run's sending (busy, no sign-in, no answer before
/// anything was asked to go).
pub(super) fn sends(graph: &Graph<'_>, sends: &[SendUp], out: &mut Vec<SendDone>) -> Result<(), NetError> {
    for send in sends.iter().take(MAX_SENDS) {
        let mut done = SendDone {
            message: send.message,
            outcome: SendOutcome::Waits,
            draft: None,
            draft_left: String::new(),
            blind_sent: Vec::new(),
            filed_as: String::new(),
        };
        let result = one(graph, send, &mut done);
        // (A message cut off after some of its Bcc recipients had theirs is told, so that a retry
        // sends only the rest.)
        let tried = done.draft.is_some() || done.outcome != SendOutcome::Waits || !done.blind_sent.is_empty();
        if tried {
            out.push(done);
        }
        result?;
    }
    if !sends.is_empty() {
        let sent = out.iter().filter(|d| d.outcome == SendOutcome::Sent).count();
        log::info!("graph sending: {sent} of {} messages sent", sends.len().min(MAX_SENDS));
    }
    Ok(())
}

fn one(graph: &Graph<'_>, send: &SendUp, done: &mut SendDone) -> Result<(), NetError> {
    let url = match (&send.draft, &send.mime) {
        // A message to be Digitally signed goes only as its own bytes (#30 R19): sending the
        // server's draft would have Microsoft build it again, unsigned. Never sent that way.
        (Some(_), Some(message)) if message.sign_with.is_some() => {
            done.outcome = SendOutcome::Held { lost: false, why: mailcraft_mime::NOT_SIGNED.to_string() };
            return Ok(());
        }
        // The same for one to be Encrypted (#30 part 7): never sent as the server's draft, which is clear.
        (Some(_), Some(message)) if message.encrypt_with.is_some() || message.encrypt == Some(true) => {
            done.outcome = SendOutcome::Held { lost: false, why: mailcraft_mime::NOT_ENCRYPTED.to_string() };
            return Ok(());
        }
        (Some(draft), _) => {
            let mut up = DraftDone { change: draft.without_data(), id: draft.id.clone(), ..Default::default() };
            let brought = super::drafts::one(graph, draft, &mut up);
            let whole = !up.id.is_empty() && up.fields && (draft.attachments.is_none() || up.attachments.is_some()) && !up.conflict;
            let (refused, id) = (up.refused, up.id.clone());
            if !up.id.is_empty() || up.refused.is_some() {
                done.draft = Some(up);
            }
            brought?;
            if let Some(status) = refused {
                done.outcome = held_refused(status, "", graph.shared());
                return Ok(());
            }
            if !whole {
                log::info!("graph sending: a message isn't whole on the server yet; it waits for the next run");
                return Ok(());
            }
            let Some(id) = id_of(&id).map(|id| http::encode(&id)) else { return Ok(()) };
            graph.url(&graph.mail_path(&format!("/messages/{id}/send")))
        }
        (None, Some(message)) => {
            // Each of an Encrypted message's Bcc recipients is sent a message of their own first, to
            // them alone (#30 part 7: one message for everybody would name their keys); then the
            // message goes without them (or not at all when it has nobody but them). Whatever can't
            // go is found before any goes. (Each body is made again as it goes, and let go of
            // after: never all of them held at once, CodeRabbit on #1116.) The whole message is
            // checked first, as SMTP and Exchange do: a Bcc recipient with no Encrypted message of
            // their own holds it, never leaves them out (#2222).
            if mailcraft_mime_model::encryption_missing(message) {
                done.outcome = SendOutcome::Held { lost: false, why: mailcraft_mime::NOT_ENCRYPTED.to_string() };
                return Ok(());
            }
            let mut parts: Vec<(Option<String>, std::borrow::Cow<'_, mailcraft_model::Message>)> = Vec::new();
            for (address, copy) in message.blind_messages(true) {
                if mailcraft_mime_model::body_not_encrypted(&copy) {
                    done.outcome = SendOutcome::Held { lost: false, why: mailcraft_mime::NOT_ENCRYPTED.to_string() };
                    return Ok(());
                }
                parts.push((Some(address), std::borrow::Cow::Owned(copy)));
            }
            if message.has_main_recipients() {
                parts.push((None, message.for_main()));
            } else if parts.is_empty() && message.blind_sent.is_empty() {
                done.outcome = SendOutcome::Held { lost: false, why: "the message has no recipients".to_string() };
                return Ok(());
            }
            if let Some(e) = parts.iter().find_map(|(_, m)| mime_body(m).err()) {
                done.outcome = SendOutcome::Held { lost: false, why: e.to_string() };
                return Ok(());
            }
            // Everybody who was to get a message of their own has had it: nothing is left to send,
            // and the draft it was saved as still goes below (#2425).
            if parts.is_empty() {
                done.outcome = SendOutcome::Sent;
            }
            let last = parts.len().saturating_sub(1);
            for (at, (address, part)) in parts.iter().enumerate() {
                let body = match mime_body(part) {
                    Ok(body) => body,
                    Err(e) => {
                        done.outcome = SendOutcome::Held { lost: false, why: e.to_string() };
                        return Ok(());
                    }
                };
                let body = body.as_str();
                // The message itself files the one copy in Sent Items (a message to Bcc recipients
                // alone, the last of theirs does); the copies of the others are not filed.
                // A delivery receipt is not a header. The copy that is filed is made a draft so the
                // flag can be set; an Encrypted message's Bcc copies stay their own messages, each
                // with the flag, and never one body that names them.
                let filed = at == last;
                done.outcome = SendOutcome::Waits;
                if filed && message.delivery_receipt {
                    send_with_receipt(graph, send.message, part, body, &send.discard, done)?;
                } else if filed {
                    let asked = graph.call(
                        Kind::Once,
                        &graph.url(&graph.mail_path("/sendMail")),
                        "POST",
                        &[("Content-Type", "text/plain")],
                        Some(body),
                        SEND_TIMEOUT,
                        MAX_PAGE,
                    );
                    settle(graph, asked, body, done)?;
                } else {
                    send_unfiled(graph, body, &part.message_id, message.delivery_receipt, done)?;
                }
                if done.outcome != SendOutcome::Sent {
                    // (Held, or told to wait: what went already is remembered, and a send again
                    // gives them nothing more. Only the message itself, last, makes it Sent.)
                    return Ok(());
                }
                if let Some(address) = address {
                    done.blind_sent.push(address.clone());
                }
                if !filed {
                    done.outcome = SendOutcome::Waits;
                }
            }
            // A Digitally signed message saved as a draft went as its own bytes (#30 R19): the
            // draft the server has goes now. One that couldn't be taken away is named, and goes
            // with the next run as any other delete; the send is never made again.
            if done.outcome == SendOutcome::Sent && !send.discard.is_empty() {
                match discard(graph, &send.discard) {
                    Ok(true) => {}
                    Ok(false) => done.draft_left = send.discard.clone(),
                    // It went: the rest of the run's sends go on, and the draft goes next run.
                    Err(e) => {
                        log::info!("graph sending: the draft of a signed message sent couldn't be taken away ({e}); it goes next run");
                        done.draft_left = send.discard.clone();
                    }
                }
            }
            return Ok(());
        }
        (None, None) => return Ok(()),
    };
    let asked = graph.call(Kind::Once, &url, "POST", &[("Content-Type", "application/json")], Some("{}"), SEND_TIMEOUT, MAX_PAGE);
    settle(graph, asked, "{}", done)
}

pub(in crate::graph) fn send_with_receipt(
    graph: &Graph<'_>,
    local: Id,
    message: &Message,
    body: &str,
    keep: &str,
    done: &mut SendDone,
) -> Result<(), NetError> {
    // `body` is the MIME already written for this send, in the zone the caller asked for.
    // A draft an earlier try made and never marked (the answer to making it was lost, or the flag
    // was refused and the draft could not be removed) carries this Message-ID and no marker. Taken
    // away before another is made. `keep` is a draft the owner saved, which goes only once the
    // send has: it is the same message, and is not this try's leftover.
    if let Some(filter) = super::drafts::by_internet_id(&message.message_id)
        && let Err(e) = super::drafts::purge_matching(graph, &filter, keep)
    {
        log::info!("graph sending: a draft left by an earlier try couldn't be looked for ({e})");
    }
    // The marker names this message, not the id the mailbox file gave it. Two files on this
    // account can both have a message 9; a marker of that id alone lets one send delete the
    // other's draft. The Message-ID stays put when the same send is tried again.
    let marker = receipt_marker(&message.message_id, local);
    if let Some((id, _)) = super::drafts::look(graph, &marker)?
        && !forget_draft(graph, &id, done)?
    {
        return Ok(());
    }
    let id = match make_mime_draft(graph, body, done)? {
        Some(id) => id,
        None => return Ok(()),
    };
    let stamped = stamp_receipt(graph, &id, &marker, done);
    if !matches!(stamped, Ok(true)) {
        // The flag and the marker are written together. A draft that never got them would stay in
        // Drafts, and the next run would make another. Remove this one; the message was not sent.
        drop_unmarked(graph, &id);
        return stamped.map(|_| ());
    }
    let Some(id) = id_of(&id).map(|id| http::encode(&id)) else {
        done.outcome = SendOutcome::Held { lost: false, why: "Microsoft wouldn't take the message".to_string() };
        return Ok(());
    };
    let url = graph.url(&graph.mail_path(&format!("/messages/{id}/send")));
    let asked = graph.call(Kind::Once, &url, "POST", &[("Content-Type", "application/json")], Some("{}"), SEND_TIMEOUT, MAX_PAGE);
    settle(graph, asked, "{}", done)
}

/// The marker written on the draft a delivery receipt makes, so the next try of this send finds
/// that draft and no other. A hash of the Message-ID: the id a mailbox file assigns is its own,
/// and two files on one account can give it to different messages. The same message, tried again,
/// hashes the same. One with no Message-ID falls back to its id here, which is all a retry can
/// match. The text stays inside what a marker may be (letters, digits, a hyphen), so it can go
/// in the filter that looks for it.
pub(super) fn receipt_marker(message_id: &str, local: Id) -> String {
    let id = message_id.trim().trim_start_matches('<').trim_end_matches('>');
    let fallback = format!("local:{local:x}");
    let key = if id.is_empty() { fallback.as_str() } else { id };
    let left = fnv1a64(1, key.as_bytes());
    let right = fnv1a64(2, key.as_bytes());
    format!("mailcraft-send-{left:016x}{right:016x}")
}

/// FNV-1a over `bytes`, started from `tag`, so two tags of the same bytes differ.
fn fnv1a64(tag: u8, bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash ^= u64::from(tag);
    hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

/// Remove the draft `id` left by an earlier attempt. True when it is gone (or already was) and the
/// current message can be made. False when `done` says why it was not: the old copy is not sent.
fn forget_draft(graph: &Graph<'_>, id: &str, done: &mut SendDone) -> Result<bool, NetError> {
    let Some(id) = id_of(id).map(|id| http::encode(&id)) else {
        done.outcome = SendOutcome::Held { lost: false, why: "Microsoft wouldn't take the message".to_string() };
        return Ok(false);
    };
    // Nothing has been sent yet. A server that can't be reached leaves the message in the Outbox
    // for the next run: it is not held as one that may have gone.
    let reply = graph.call(Kind::Once, &graph.url(&graph.mail_path(&format!("/messages/{id}"))), "DELETE", &[], None, WRITE_TIMEOUT, MAX_PAGE)?;
    super::refusing(graph, &reply)?;
    match reply.status {
        200..=299 | 404 => Ok(true),
        401 | 429 | 503 => Err(graph.refusal(Doing::Sending, &reply, "")),
        400 | 403 | 413 | 415 => {
            hold_refused_reply(graph, &reply, "", done, "an earlier draft could not be removed");
            Ok(false)
        }
        // Nothing has been sent. A timeout or a 5xx is not a send: `refusal` of one while
        // sending is `Rejected`, which the Outbox reads as "it may have gone". Tried again.
        408 | 500..=599 => Err(flag_not_set_yet()),
        // Another answer is a refusal. The old copy is not sent, and this one was not either.
        _ => {
            hold_refused_reply(graph, &reply, "", done, "an earlier draft could not be removed");
            Ok(false)
        }
    }
}

/// Make a draft from the MIME `body`. `Some` is its id. `None` when `done` already says what
/// became of it (refused, or the answer was lost).
fn make_mime_draft(graph: &Graph<'_>, body: &str, done: &mut SendDone) -> Result<Option<String>, NetError> {
    let asked = graph.call(
        Kind::Once,
        &graph.url(&graph.mail_path("/messages")),
        "POST",
        &[("Content-Type", "text/plain")],
        Some(body),
        WRITE_TIMEOUT,
        MAX_PAGE,
    );
    let reply = match asked {
        Ok(reply) => reply,
        // The draft may have been made. Nothing asked for it to be sent. The next try finds it
        // by its Message-ID. Not reported as one that may have gone.
        Err(e) if e.is_unreachable() => {
            done.outcome = SendOutcome::Held { lost: false, why: "Microsoft didn't answer".to_string() };
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    super::refusing(graph, &reply)?;
    match reply.status {
        200 | 201 => {
            let json = serde_json::from_slice::<Value>(&reply.body).unwrap_or(Value::Null);
            match id_of(text(&json, "id")) {
                Some(id) => Ok(Some(id)),
                None => {
                    done.outcome = SendOutcome::Held { lost: false, why: "Microsoft didn't say what it made".to_string() };
                    Ok(None)
                }
            }
        }
        401 | 429 | 503 => Err(graph.refusal(Doing::Sending, &reply, body)),
        400 | 403 | 404 | 413 | 415 => {
            hold_refused_reply(graph, &reply, body, done, "a draft for a delivery receipt was refused");
            Ok(None)
        }
        // Not a send. An answer that doesn't say a draft was made leaves the message to be tried
        // again, rather than telling the owner it may have gone.
        _ => {
            done.outcome = SendOutcome::Held { lost: false, why: "Microsoft didn't make the draft".to_string() };
            Ok(None)
        }
    }
}

/// The receipt flag was not set, and the message was not sent. It waits for the next run.
fn flag_not_set_yet() -> NetError {
    NetError::Busy { text: "Microsoft Graph is busy; try again later".into(), retry_after: None }
}

/// Set the delivery-receipt flag and the marker on the draft `id`. False when that was refused
/// and `done` says so: the message is not sent without the flag.
fn stamp_receipt(graph: &Graph<'_>, id: &str, marker: &str, done: &mut SendDone) -> Result<bool, NetError> {
    let Some(id) = id_of(id).map(|id| http::encode(&id)) else {
        done.outcome = SendOutcome::Held { lost: false, why: "Microsoft wouldn't take the message".to_string() };
        return Ok(false);
    };
    let body = json!({
        "isDeliveryReceiptRequested": true,
        "singleValueExtendedProperties": [{"id": super::up::MARKER, "value": marker}],
    })
    .to_string();
    let reply = graph.call(
        Kind::Same,
        &graph.url(&graph.mail_path(&format!("/messages/{id}"))),
        "PATCH",
        &[("Content-Type", "application/json")],
        Some(&body),
        WRITE_TIMEOUT,
        MAX_PAGE,
    )?;
    super::refusing(graph, &reply)?;
    match reply.status {
        200..=299 => Ok(true),
        401 | 429 | 503 => Err(graph.refusal(Doing::Sending, &reply, &body)),
        // A timeout or a 5xx is not a send. `refusal` of a 500 is `Rejected`, which the
        // Outbox reads as "it may have gone". Nothing was sent: the message waits.
        408 | 500..=599 => Err(flag_not_set_yet()),
        // Another answer, a 4xx included, is a refusal. The message is held with the reason.
        _ => {
            hold_refused_reply(graph, &reply, &body, done, "a delivery receipt could not be set");
            Ok(false)
        }
    }
}

/// Remove a draft made for the flag that never received it. Best effort: the message is already
/// not going out, and a draft that cannot be removed is left.
fn drop_unmarked(graph: &Graph<'_>, id: &str) {
    let Some(id) = id_of(id).map(|id| http::encode(&id)) else { return };
    match graph.call(Kind::Once, &graph.url(&graph.mail_path(&format!("/messages/{id}"))), "DELETE", &[], None, WRITE_TIMEOUT, MAX_PAGE) {
        Ok(reply) if (200..300).contains(&reply.status) || reply.status == 404 => {}
        Ok(reply) => log::info!("graph sending: a draft made for a delivery receipt was left (status {})", reply.status),
        Err(_) => log::info!("graph sending: a draft made for a delivery receipt could not be removed"),
    }
}

/// The property that has the server take a message away once it is sent, so that no copy is filed in
/// Sent Items (`PidTagDeleteAfterSubmit`, a Boolean).
const DELETE_AFTER_SUBMIT: &str = "Boolean 0x0E01";

/// Send the message `body` (MIME in base64) to whom it names without a copy of it staying in Sent
/// Items: `sendMail` with MIME files one, and has no way not to, so it is made a draft, marked to be
/// taken away once it is sent, and sent as a draft (#30 part 7: each Bcc recipient of an Encrypted
/// message has a message of their own, and the owner's Sent Items has the one). A server that won't
/// mark it sends it all the same, and its copy stays: logged. Whatever became of it is `done.outcome`,
/// as for any send.
pub(in crate::graph) fn send_unfiled(graph: &Graph<'_>, body: &str, message_id: &str, receipt: bool, done: &mut SendDone) -> Result<(), NetError> {
    // An earlier try that was cut short may have left its draft behind (the answer to making it
    // lost, or a send that was told to wait): found by the Message-ID the message carries, checked
    // as every purge is, and taken away first.
    if let Some(filter) = super::drafts::by_internet_id(message_id)
        && let Err(e) = super::drafts::purge_matching(graph, &filter, "")
    {
        log::info!("graph sending: a draft left by an earlier try couldn't be looked for ({e})");
    }
    let made = graph.call(
        Kind::Once,
        &graph.url(&graph.mail_path("/messages")),
        "POST",
        &[("Content-Type", "text/plain")],
        Some(body),
        SEND_TIMEOUT,
        MAX_PAGE,
    );
    let reply = match made {
        Ok(reply) => reply,
        // (Not known whether it was made; it was not sent, as nothing asked for that. If it was made,
        // the next try finds it by its Message-ID and takes it away.)
        Err(e) if e.is_unreachable() => {
            done.outcome = SendOutcome::Held { lost: false, why: "Microsoft didn't answer".to_string() };
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    super::refusing(graph, &reply)?;
    let id = match reply.status {
        200..=299 => {
            let json = serde_json::from_slice::<Value>(&reply.body).unwrap_or(Value::Null);
            id_of(text(&json, "id")).map(|id| http::encode(&id))
        }
        _ => None,
    };
    let Some(id) = id else {
        // Made with no id to send it by: it was not sent, and goes again with the next try (whose
        // sweep finds the draft by its Message-ID). Never taken for sent (CodeRabbit on #1116).
        // (Any answer that says it was made: none of them says it was sent, #2222.)
        if (200..=299).contains(&reply.status) {
            done.outcome = SendOutcome::Held { lost: false, why: "Microsoft didn't say what it made".to_string() };
            return Ok(());
        }
        // Refused or not understood: what a send says of it.
        return settle(graph, Ok(reply), body, done);
    };
    let result = send_made(graph, &id, receipt, done);
    // Whatever became of it but being sent, the draft made for it doesn't stay (it holds a message
    // only its recipient can read, and the owner would find it in Drafts): taken away, best effort.
    // (Not when the answer to the send was lost: the draft may be on its way, and the next try's
    // sweep decides. And asked outside the mailbox's gate: a throttled mailbox pauses it, and the
    // delete would wait behind the very pause that made it needed.)
    let lost = matches!(done.outcome, SendOutcome::Held { lost: true, .. });
    if !lost && (result.is_err() || done.outcome != SendOutcome::Sent) {
        let url = graph.url(&graph.mail_path(&format!("/messages/{id}")));
        let _ = graph.ask_as(Kind::Same, &url, "DELETE", &[], None, SEND_TIMEOUT, MAX_PAGE);
    }
    result
}

/// Mark the draft `id` to go without a copy, and send it.
fn send_made(graph: &Graph<'_>, id: &str, receipt: bool, done: &mut SendDone) -> Result<(), NetError> {
    // (And our marker, so that a draft this leaves behind is found by a later run: `drafts::purge_orphan_copies`.)
    // A delivery receipt is not a header: the flag is set on the draft, with the mark that keeps
    // it out of Sent Items.
    let mut mark = serde_json::json!({"singleValueExtendedProperties": [
        {"id": DELETE_AFTER_SUBMIT, "value": "true"},
        {"id": super::up::MARKER, "value": super::drafts::BCC_COPY_MARKER},
    ]});
    if receipt {
        mark["isDeliveryReceiptRequested"] = serde_json::Value::Bool(true);
    }
    let mark = mark.to_string();
    let url = graph.url(&graph.mail_path(&format!("/messages/{id}")));
    match graph.call(Kind::Same, &url, "PATCH", &[("Content-Type", "application/json")], Some(&mark), SEND_TIMEOUT, MAX_PAGE) {
        Ok(reply) if matches!(reply.status, 200..=299) => {}
        // The receipt is the point of this copy. It does not go without the flag, and the draft
        // made for it is taken away by the caller. Filing without a copy stays best effort when
        // no receipt was asked for.
        patched if receipt => {
            return match patched {
                Err(e) if e.is_unreachable() => {
                    done.outcome = SendOutcome::Held { lost: false, why: "Microsoft didn't answer".to_string() };
                    Ok(())
                }
                Err(e) => Err(e),
                Ok(reply) if matches!(reply.status, 401 | 429 | 503) => Err(graph.refusal(Doing::Sending, &reply, &mark)),
                // A timeout or a 5xx on this mark is not a send. Retry it. Do not hold the
                // message as refused, and do not say it may have gone.
                Ok(reply) if reply.status == 408 || (500..600).contains(&reply.status) => Err(flag_not_set_yet()),
                Ok(reply) => {
                    hold_refused_reply(graph, &reply, &mark, done, "a delivery receipt could not be set");
                    Ok(())
                }
            };
        }
        _ => log::info!("graph sending: a Bcc recipient's message couldn't be marked not to be filed; it is sent, and its copy stays in Sent Items"),
    }
    let url = graph.url(&graph.mail_path(&format!("/messages/{id}/send")));
    let asked = graph.call(Kind::Once, &url, "POST", &[("Content-Type", "application/json")], Some("{}"), SEND_TIMEOUT, MAX_PAGE);
    settle(graph, asked, "{}", done)
}

/// What the answer to a send means: sent, held, or the error that stops the run (it wasn't taken).
fn settle(graph: &Graph<'_>, asked: Result<Reply, NetError>, sent: &str, done: &mut SendDone) -> Result<(), NetError> {
    let reply = match asked {
        Ok(reply) => reply,
        Err(e) if e.is_unreachable() => {
            log::info!("graph sending: the answer to a send was lost; the message is held, not sent again by itself");
            done.outcome = SendOutcome::Held { lost: true, why: String::new() };
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    // A shared mailbox that won't let the owner in at all, by Graph's code (#70): not taken, so it
    // waits here, and the mailbox shows No access.
    super::refusing(graph, &reply)?;
    match reply.status {
        200..=299 => done.outcome = SendOutcome::Sent,
        // Not taken: it goes next run.
        401 | 429 | 503 => return Err(graph.refusal(Doing::Sending, &reply, sent)),
        400 | 403 | 404 | 413 | 415 => hold_refused_reply(graph, &reply, sent, done, "a message was refused"),
        // An answer that doesn't say whether it went.
        status => {
            log::info!("graph sending: a send was answered with status {status}; the message is held");
            done.outcome = SendOutcome::Held { lost: true, why: String::new() };
        }
    }
    Ok(())
}

/// The server refused `reply`. The message is held, with why in plain words.
fn hold_refused_reply(graph: &Graph<'_>, reply: &Reply, sent: &str, done: &mut SendDone, refused: &str) {
    let code = code_of(&reply.body, &[graph.token, sent]);
    log::info!("graph sending: {refused} (status {}{code})", reply.status);
    let json = serde_json::from_slice::<Value>(&reply.body).unwrap_or(Value::Null);
    done.outcome = held_refused(reply.status, text(json.get("error").unwrap_or(&Value::Null), "code"), graph.shared());
}

/// Why a message is held when Microsoft refuses this account sending it (403).
pub(in crate::graph) const MAY_NOT_SEND: &str = "Microsoft says this account may not send it";

/// Held for a refusal: why, in plain words. `shared`: it was to go from a shared mailbox (#70).
fn held_refused(status: u16, code: &str, shared: bool) -> SendOutcome {
    let why = match (status, code) {
        // Exchange's own permission, not the program's: nothing goes from another address.
        (_, "ErrorSendAsDenied") if shared => SEND_AS_DENIED.to_string(),
        (_, "ErrorSendAsDenied") => "Microsoft says this account may not send as that address".to_string(),
        (413, _) => "the message is too large for Microsoft to send".to_string(),
        (_, "ErrorInvalidRecipients") => "Microsoft says a recipient isn't valid".to_string(),
        (403, _) => MAY_NOT_SEND.to_string(),
        (404, _) => "Microsoft no longer has the draft it was saved as".to_string(),
        _ => "Microsoft wouldn't take the message".to_string(),
    };
    SendOutcome::Held { lost: false, why }
}

/// Take away the server's draft of a message that went another way: whether it is gone (or never
/// was there), or nothing more can be done about it. Graph's delete keeps it recoverable for the
/// retention period.
pub(super) fn discard(graph: &Graph<'_>, id: &str) -> Result<bool, NetError> {
    let Some(id) = id_of(id).map(|id| http::encode(&id)) else {
        // No request can name it, now or at a later run: said, and not tried again (a delete
        // queued for it could never go either).
        log::warn!("graph sending: the draft of a signed message sent has an id that can't be used in a request, so it is left on the server");
        return Ok(true);
    };
    let url = graph.url(&graph.mail_path(&format!("/messages/{id}")));
    let reply = graph.call(Kind::Same, &url, "DELETE", &[], None, SEND_TIMEOUT, MAX_PAGE)?;
    super::refusing(graph, &reply)?;
    match reply.status {
        200..=299 | 404 | 410 => Ok(true),
        status => {
            log::info!("graph sending: the draft of a signed message sent couldn't be taken away (status {status}); it goes next run");
            Ok(false)
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Digital signatures made at send (#30 R16, R16a, R19, R23).
//!
//! An account names the key it signs with and whether it always signs
//! ([`mailcraft_model::signing::AccountSigning`], `account.setSigning`, the window's only: an agent
//! never chooses a key). A message being written follows that setting until the owner (or an
//! agent, R23) turns Sign on or off for it (`compose.sign`); an open message follows a change of
//! the setting meanwhile, because what it will be is worked out from both at Send and not before
//! ([`will_sign`]). At Send the message waiting in the Outbox is given the key it goes signed
//! with ([`mailcraft_model::Message::sign_with`]), or, when it goes unsigned with Sign left to
//! the account's setting, marked so ([`mailcraft_model::Message::unsigned_at_send`], #2168): a
//! change of the setting after Send changes neither. The host signs it on its way out and nothing
//! sends it unsigned. A message that couldn't be signed is held in the Outbox with why
//! ([`hold_unsigned`]), never sent in the clear.
//!
//! The engine holds no key and makes no signature: those are the host's (`apps/mailcraft`), which
//! the browser build has none of.

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::signing::{SigningKey, Unsigned};
use mailcraft_model::{Account, AccountKind, FolderKind, Id, Mailbox};
use serde_json::{Value, json};

use super::{bad, fail, needs_compose};
use crate::{CmdError, CmdResult, CommandSpec, Compose, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("compose.sign", "Sign", "Options › Encrypt", sign)
            .pure()
            .params(r#"{"value"?: bool} (default: the other way round) — whether the message being written goes with a Digital signature, made at Send with the key its account signs with (File › Info › Settings › Digital Signatures); until this is set the account's Always add a Digital signature holds, and a change of that setting applies to it. Kept with its draft. Answers {"sign": bool, "key"?: string, "form": "clear-signed"}"#)
            .when_writing(needs_compose),
        CommandSpec::new("account.setSigning", "Digital Signatures", "File › Info › Settings", set_signing).params(
            r#"{"account": number, "key"?: {"format": "smime"|"openpgp", "fingerprint": string, "label"?: string} | null, "always"?: bool} — the certificate or OpenPGP key the account signs with (by its fingerprint; null: none) and whether every message from it is Digitally signed. The window's only"#,
        ),
    ]
}

/// Whether `account` can send a Digital signature at all: an account whose mail goes from here
/// (IMAP and SMTP, Microsoft Graph, Exchange Web Services). A JMAP account sends, but nothing signs
/// or Encrypts what it sends yet (its send holds such a message); a local one sends nothing.
pub fn can_sign(account: &Account) -> bool {
    matches!(account.kind, AccountKind::Imap | AccountKind::Microsoft | AccountKind::Exchange)
}

/// Why a message to be signed can't be sent as it is.
pub const NOT_HERE: &str = "this account doesn't send mail from here, so its messages can't be Digitally signed: turn Sign off";
/// Why Always can't be on.
pub const NO_KEY_FOR_ALWAYS: &str = "choose the certificate or key to sign with before turning Always on";
/// Why a message to be signed can't be sent yet.
pub const NO_KEY: &str = "choose the certificate or key to sign with first (File › Info › Settings › Digital Signatures), or turn Sign off";

/// What the message being written will be at Send (R16a): `Ok(None)` unsigned, `Ok(Some(key))`
/// Digitally signed with that key, `Err` signed but it can't be (no key chosen, an account that
/// can't sign): [`NOT_HERE`] or [`NO_KEY`], in words for the owner.
pub fn will_sign(s: &Session, c: &Compose) -> Result<Option<SigningKey>, &'static str> {
    let Some(account) = s.mailbox.account(c.account).or(s.mailbox.default_account()) else { return Ok(None) };
    if !account.signing.signs(c.sign) {
        return Ok(None);
    }
    if !can_sign(account) {
        return Err(NOT_HERE);
    }
    account.signing.key.as_ref().and_then(SigningKey::checked).map(Some).ok_or(NO_KEY)
}

/// Whether the message being written goes with a Digital signature, as it stands.
pub(crate) fn signs_now(s: &Session) -> Option<bool> {
    let c = s.compose.as_ref()?;
    Some(s.mailbox.account(c.account).or(s.mailbox.default_account()).is_some_and(|a| a.signing.signs(c.sign)))
}

/// Sign: on or off for the message being written, or the other way round from what it would be.
fn sign(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["value"])?;
    let wanted = match v.get("value") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(bad("`value` is true or false")),
    };
    let c = s.compose.as_ref().ok_or_else(|| fail("no message is being written"))?;
    let account = s.mailbox.account(c.account).or(s.mailbox.default_account()).cloned();
    let on = wanted.or(signs_now(s).map(|now| !now)).unwrap_or(false);
    if on && account.as_ref().is_some_and(|a| !can_sign(a)) {
        return Err(fail(NOT_HERE));
    }
    let c = s.compose.as_mut().ok_or_else(|| fail("no message is being written"))?;
    if c.sign != Some(on) {
        c.sign = Some(on);
        c.dirty = true;
    }
    let key = account.and_then(|a| a.signing.key).map(|k| k.label);
    Ok(json!({"sign": on, "key": key, "form": "clear-signed"}))
}

/// The key an account signs with, and whether always.
fn set_signing(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["account", "key", "always"])?;
    let id = p::req_id(v, "account")?;
    let key = match v.get("key") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Object(k)) => {
            let format = match k.get("format").and_then(Value::as_str) {
                Some("smime") => SignatureFormat::Smime,
                Some("openpgp") => SignatureFormat::OpenPgp,
                _ => return Err(bad("`key.format` is smime or openpgp")),
            };
            let fingerprint = k.get("fingerprint").and_then(Value::as_str).ok_or_else(|| bad("`key.fingerprint` is required"))?;
            let label = k.get("label").and_then(Value::as_str).unwrap_or_default();
            Some(Some(SigningKey::new(format, fingerprint, label).ok_or_else(|| bad("`key.fingerprint` isn't a fingerprint"))?))
        }
        Some(_) => return Err(bad("`key` is an object or null")),
    };
    let always = p::opt_bool(v, "always")?;
    let account = s.mailbox.account(id).ok_or_else(|| failed!("no account with id {id}", id = id))?;
    if !can_sign(account) && (always == Some(true) || matches!(key, Some(Some(_)))) {
        return Err(fail(NOT_HERE));
    }
    // Always needs a key: a message from the account is never to be signed with none.
    let will_have_key = match &key {
        Some(k) => k.is_some(),
        None => account.signing.key.is_some(),
    };
    if always.unwrap_or(account.signing.always) && !will_have_key {
        return Err(fail(NO_KEY_FOR_ALWAYS));
    }
    let account = s.mailbox.account_mut(id)?;
    if let Some(key) = key {
        account.signing.key = key;
    }
    if let Some(always) = always {
        account.signing.always = always;
    }
    Ok(json!({"account": id, "key": account.signing.key, "always": account.signing.always}))
}

/// Hold in the Outbox of `account` the messages its host couldn't Digitally sign, each with why:
/// none of them went, and none goes again by itself (Send Again sends it). Whether anything
/// changed; a line for the owner for each.
pub fn hold_unsigned(mb: &mut Mailbox, account: Id, unsigned: &[Unsigned], now: i64, lang: mailcraft_i18n::Lang, said: &mut Vec<String>) -> bool {
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox);
    let mut changed = false;
    for u in unsigned {
        // The requirement the run acted on is kept with the message: Send Again then signs it, or
        // holds it again, and never lets it go unsigned, whatever the account's setting has
        // become since (turning Always off doesn't release it; reopening it and turning Sign off
        // does). A message with Sign off is never given one.
        // (One held for its encryption is given no signing requirement it didn't have: review of
        // #1116; nor by Always turned on after Send queued it unsigned, #2168.)
        let required = mb
            .message(u.message)
            .filter(|m| m.sign != Some(false))
            .and_then(|m| signing_decided(mb, m.clone()).sign_with.or_else(|| (!u.encrypting).then(no_usable_key)));
        // One that can't be Encrypted in the form the owner was shown is held for that once when the
        // other form will do: they are told, and sent again it takes that.
        let other_form =
            u.encrypting && mb.message(u.message).is_some_and(|m| super::encrypting::other_form_will_do(mb, &signing_decided(mb, m.clone()), now));
        let Ok(m) = mb.message_mut(u.message) else { continue };
        if m.account != account || Some(m.folder) != outbox {
            continue;
        }
        m.sending = false;
        if other_form {
            (m.encrypt, m.encrypt_with) = (Some(true), None);
        }
        if m.sign_with.is_none() {
            m.sign_with = required;
        }
        changed = true;
        let why: String = u.why.chars().filter(|c| !c.is_control()).take(300).collect();
        // One held already keeps the reason it has; the owner is told all the same, as it
        // didn't go this time either.
        if !m.on_hold() {
            m.set_held(
                if u.encrypting {
                    mailcraft_i18n::fmt(lang.t("It couldn't be Encrypted: {why}. It wasn't sent; Send Again tries again."), &[("why", &why)])
                } else {
                    mailcraft_i18n::fmt(lang.t("It couldn't be Digitally signed: {why}. It wasn't sent; Send Again tries again."), &[("why", &why)])
                },
                false,
            );
        }
        let subject: String = m.subject.chars().filter(|c| !c.is_control()).take(60).collect();
        let subject = if subject.trim().is_empty() { lang.t("(no subject)").to_string() } else { subject };
        let template = if u.encrypting {
            lang.t("'{subject}' couldn't be Encrypted, so it wasn't sent: {why}. It is held in the Outbox.")
        } else {
            lang.t("'{subject}' couldn't be Digitally signed, so it wasn't sent: {why}. It is held in the Outbox.")
        };
        said.push(mailcraft_i18n::fmt(template, &[("subject", &subject), ("why", &why)]));
    }
    changed
}

/// A message on its way out of `mb`'s Outbox, with the key it goes signed with when its
/// account always signs and it wasn't sent with Sign off, or it was sent with Sign on: whatever
/// queued it (Send, a meeting's answer, Send Again, #704), it isn't sent unsigned while it is to
/// be signed. What Send decided stays (#2168): one it gave a key stays to be signed, and one it
/// queued unsigned ([`mailcraft_model::Message::unsigned_at_send`]) isn't signed because the
/// account's Always was turned on since; only a message with no such record (a meeting's answer,
/// one moved into the Outbox, one queued by a build before #2168) follows the account's setting
/// as it is when it goes. When the account has no key that can be used (none chosen, or one that
/// can't be read from the mailbox's file), the message still carries one, [`NO_USABLE_KEY`]'s: no
/// host can sign with that, so the run holds the message in the Outbox with why
/// ([`hold_unsigned`]), and every path that sends refuses it as long as it has no signature
/// (`signature_missing`).
///
/// A message with Sign on from an account that can't sign (a JMAP account's, moved into its
/// Outbox from another account) carries [`no_usable_key`]'s too: its run refuses it, held with
/// why, rather than sending it unsigned.
pub fn decided(mb: &Mailbox, m: mailcraft_model::Message, now: i64) -> mailcraft_model::Message {
    // (And, once it is known whom it goes to, what it is Encrypted to.)
    super::encrypting::decided(mb, signing_decided(mb, m), now)
}

/// [`decided`]'s signing half alone: the key `m` goes signed with.
fn signing_decided(mb: &Mailbox, mut m: mailcraft_model::Message) -> mailcraft_model::Message {
    // Sign as the owner set it, else as Send decided it (#2168), else the account's Always as it
    // is now. (Sign on in a file that also says unsigned at Send stays on: never unsigned in
    // doubt.)
    let sign = m.sign.or(m.unsigned_at_send.then_some(false));
    if m.sign_with.is_none()
        && let Some(account) = mb.account(m.account).filter(|a| a.signing.signs(sign))
    {
        let key = if can_sign(account) { account.signing.key.as_ref().and_then(SigningKey::checked) } else { None };
        m.sign_with = Some(key.unwrap_or_else(no_usable_key));
    }
    m
}

/// What a message to be signed carries when its account has no key that can be used: a key with
/// no fingerprint, which [`SigningKey::checked`] refuses, so nothing signs with it and nothing
/// sends the message without a signature.
pub fn no_usable_key() -> SigningKey {
    SigningKey { format: SignatureFormat::Smime, fingerprint: String::new(), label: String::new() }
}

/// Why a message carrying [`no_usable_key`] (or a key that can't be read) isn't sent.
pub const NO_USABLE_KEY: &str = "no certificate or key to sign with is chosen for its account, or the one chosen can't be read: choose one in File › Info › Settings › Digital Signatures, or turn Sign off";

/// The error a Send gets when the message can't go as [`will_sign`] says it must.
pub(crate) fn send_refused(why: &'static str) -> CmdError {
    if why == NOT_HERE { fail(NOT_HERE) } else { fail(NO_KEY) }
}

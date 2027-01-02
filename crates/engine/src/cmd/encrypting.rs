// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypting what the owner sends (#30 part 7: R16, R16a, R17, R18, R20, R21).
//!
//! An account says whether its mail is encrypted whenever every recipient has a Public key
//! (`account.setEncryption`, the window's only: an agent never changes how an account handles
//! mail). A message being written follows that until the owner turns Encrypt on or off for it
//! (`compose.encrypt`); what it will be is worked out from both at Send and not before
//! ([`will_encrypt`]), so an open message follows a change of the setting meanwhile.
//!
//! Encrypting needs only Public keys, which are the mailbox's own ([`mailcraft_model::public_keys`]):
//! at Send the message waiting in the Outbox is given what it is encrypted to
//! ([`mailcraft_model::Message::encrypt_with`]), a key for each recipient and the owner's own
//! (R17); the host encrypts it on its way out and nothing sends it in the clear. A recipient with
//! no key, when Encrypt was asked for, stops the send and is named (R18): the window then offers
//! Send unencrypted, Remove and Cancel. Sending unencrypted is the owner's choice alone: an agent
//! may turn Encrypt on and may remove recipients, never turn it off. A draft with Encrypt on stays
//! on this computer ([`Message::local_only`], R20).
//!
//! The engine holds no private key and makes no encryption: that is the host's
//! (`apps/mailcraft`), which the browser build has none of.

use std::collections::HashSet;

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::encrypting::{EncryptTo, Encryption, MAX_ENCRYPT_TO};
use mailcraft_model::public_keys::{KeySource, PublicKey};
use mailcraft_model::signing::SigningKey;
use mailcraft_model::{Account, Address, Mailbox, Message, format_list};
use serde_json::{Value, json};

use super::{bad, fail, needs_compose};
use crate::{CmdResult, CommandSpec, Compose, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("compose.encrypt", "Encrypt", "Options › Encrypt", encrypt)
            .pure()
            .params(r#"{"value"?: bool} (default: the other way round) — whether the message being written is Encrypted at Send, to every recipient's Public key and to the owner's own; until this is set the account's Encrypt when every recipient has a key holds, and a change of that setting applies to it. A recipient with no key stops the send and is named. Kept with its draft, which then stays on this computer. Agents may turn it on, never off. Answers {"encrypt": bool, "form"?: "smime"|"openpgp", "missing"?: [address], "conflicts"?: [address]} (conflicts: addresses several keys that arrived with mail were found for, none known to be theirs: the owner chooses in the window)"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.removeRecipients", "Remove Recipients", "Options › Encrypt", remove_recipients)
            .pure()
            .params(r#"{"addresses": [string]} — takes these addresses off the To, Cc and Bcc lines of the message being written (the ones a send named as having no key, say). Answers {"removed": number}"#)
            .when_writing(needs_compose),
        CommandSpec::new("account.setEncryption", "Encryption", "File › Account Settings", set_encryption)
            .params(r#"{"account": number, "whenPossible"?: bool} — whether every message from the account is Encrypted when every recipient has a Public key (it goes as it is when some recipient has none). The window's only"#),
    ]
}

/// Whether `account` can send an Encrypted message at all: those whose mail goes from here (as
/// [`super::signing::can_sign`]).
pub fn can_encrypt(account: &Account) -> bool {
    super::signing::can_sign(account)
}

/// Why a message to be Encrypted can't be sent as it is.
pub const NOT_HERE: &str = "this account doesn't send mail from here, so its messages can't be Encrypted: turn Encrypt off";
/// Why a message to be Encrypted (and signed) can't be.
pub const TOO_MANY: &str = "there are too many recipients to encrypt to: remove some, or turn Encrypt off";
/// Why a message with so many Bcc recipients can't be: each gets a message of their own.
pub const TOO_MANY_BLIND: &str = "there are too many Bcc recipients to encrypt for, each in a message of their own: remove some, or turn Encrypt off";

/// Why a message isn't Encrypted in another form than the owner was shown.
const OTHER_FORM: &str = "it can't be Encrypted in the form you were shown";

/// A key kept for an address, offered to the owner to choose from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// As the key store has it.
    pub fingerprint: String,
    /// When the mail that brought it arrived here, or it was imported.
    pub seen: i64,
    /// It came from a file the owner imported, not with mail.
    pub from_file: bool,
}

/// An address with several different keys, or one an earlier version imported, none of which the
/// owner vouched for: nothing says which is theirs, and the owner is asked (the window's stop)
/// before mail is encrypted to one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyConflict {
    pub address: String,
    pub candidates: Vec<Candidate>,
}

/// What the message will be at Send, as far as Encrypt goes (R16a).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Will {
    /// It goes as it is: Encrypt isn't on for it (the owner turned it off, or the account doesn't
    /// ask for it).
    Clear,
    /// The account's Encrypt when every recipient has a key finds a recipient with none (or
    /// several keys for one, none known to be theirs): it goes as it is, and the window says so and why.
    ClearBecause { addresses: Vec<String> },
    /// It is Encrypted, to these keys. `unverified` names the recipients whose key the owner
    /// didn't vouch for and was collected from their mail; `unconfirmed` those whose key came from
    /// a file the owner imported, which named them among others. `blind` names the Bcc recipients,
    /// each given a message of their own so that nobody's key names them.
    Encrypted { to: Encryption, unverified: Vec<String>, unconfirmed: Vec<String>, blind: Vec<String> },
    /// Encrypt was asked for and these recipients have no key (in the form the message would be
    /// Encrypted in): the send stops and names them (R18).
    Missing { format: SignatureFormat, addresses: Vec<String> },
    /// These addresses have keys and none the owner vouched for, and which is theirs is the owner's
    /// to say ([`KeyConflict`]): the send stops until they do (the window's, never an agent's).
    Conflict { format: SignatureFormat, conflicts: Vec<KeyConflict> },
    /// It is to be Encrypted, and the host is still looking for the owner's own key: what it will be is
    /// known in a moment, and nothing goes until then.
    LookingUp,
    /// It can't be Encrypted, and why, in words.
    Refused(&'static str),
}

impl Will {
    /// Whether nothing of the message may go to a server as it is: it will be Encrypted, or Send stops for
    /// it, by its account's setting too.
    pub fn holds_back(&self) -> bool {
        matches!(self, Will::Encrypted { .. } | Will::Conflict { .. } | Will::LookingUp | Will::Refused(_))
    }
}

/// What the host says of the owner's own key in a form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnKey {
    Found,
    NotFound,
    /// It is being looked for, away from the window's thread: asked again, it will be known.
    LookingUp,
}

/// The addresses a message goes to, in lower case, each once.
pub fn addresses_of(lists: &[&[Address]]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for a in lists.iter().flat_map(|l| l.iter()) {
        let email = a.email.trim().to_lowercase();
        if !email.is_empty() && a.is_valid() && seen.insert(email.clone()) {
            out.push(email);
        }
    }
    out
}

/// What the message being written will be at Send, as far as Encrypt goes.
pub fn will_encrypt(s: &Session, c: &Compose) -> Will {
    let Some(account) = s.mailbox.account(c.account).or(s.mailbox.default_account()) else { return Will::Clear };
    let (to, cc, bcc) = (Address::parse_list(&c.to), Address::parse_list(&c.cc), Address::parse_list(&c.bcc));
    let recipients = addresses_of(&[&to, &cc, &bcc]);
    let visible = addresses_of(&[&to, &cc]);
    let blind: Vec<String> = recipients.iter().filter(|a| !visible.contains(a)).cloned().collect();
    // (To be signed with no key that can: planned as the run plans it, with the key it then
    // carries, `signing::no_usable_key`, #2424.)
    let sign = super::signing::will_sign(s, c).unwrap_or_else(|_| Some(super::signing::no_usable_key()));
    let own = account.email.trim().to_lowercase();
    let found = |format, _| s.sealer.as_ref().map_or(OwnKey::NotFound, |host| host.finds_own_key(format, &own, s.now()));
    plan_with(&s.mailbox, account, &recipients, &blind, sign.as_ref(), c.encrypt, s.now(), None, &found)
}

/// [`plan_with`] for a message with no Bcc recipients.
pub fn plan(mb: &Mailbox, account: &Account, recipients: &[String], sign: Option<&SigningKey>, choice: Option<bool>, now: i64) -> Will {
    plan_with(mb, account, recipients, &[], sign, choice, now, None, &|_, waits| if waits { OwnKey::Found } else { OwnKey::NotFound })
}

/// What a message from `account` to `recipients` is, as far as Encrypt goes: `blind` are those of
/// them who are written to blind (each is given a message of their own), `choice` the owner's for
/// the message (`None`: they didn't, and the account's setting holds), `sign` the key it is
/// Digitally signed with, whose form it is then encrypted in too (the signed part goes inside).
/// `now` is seconds since 1970.
///
/// Encrypt when every recipient has a key never leaves a message in the clear for a key that is there and
/// only waits for the owner's word: that is [`Will::Conflict`], and the owner is asked. Only a recipient
/// with no key that can be used does. So too for the account's own address; but the owner's own key,
/// whose private half the host holds, needs no word: `own_found` says whether it finds one in a format
/// (a run, which can ask nobody, says that it does: the host then looks, and holds the message when there is
/// none). It is asked when a key is kept for that address that waits for the owner's word (`true`), and for a
/// message to the owner alone that no key kept is for (`false`). A message that goes in the clear anyway, as
/// another recipient has no key, isn't stopped for it.
///
/// `only`: the one form it may be Encrypted in, as the owner was shown.
#[allow(clippy::too_many_arguments)]
pub fn plan_with(
    mb: &Mailbox,
    account: &Account,
    recipients: &[String],
    blind: &[String],
    sign: Option<&SigningKey>,
    choice: Option<bool>,
    now: i64,
    only: Option<SignatureFormat>,
    own_found: &dyn Fn(SignatureFormat, bool) -> OwnKey,
) -> Will {
    let asked = choice == Some(true);
    if !asked && !(choice.is_none() && account.encryption.when_possible) {
        return Will::Clear;
    }
    if !can_encrypt(account) {
        return if asked { Will::Refused(NOT_HERE) } else { Will::Clear };
    }
    if recipients.is_empty() {
        return Will::Clear;
    }
    let own = account.email.trim().to_lowercase();
    // Past what is Encrypted: refused when asked; under the account's setting, refused too when
    // every recipient has a key (it would otherwise go in the clear for the limit alone, CodeRabbit
    // on #1116), and in the clear as ever when one has none. Every recipient's key and the owner's
    // own (once, when the owner is a recipient too: #2222). Never in the clear before several keys
    // for a recipient are looked for, however many there are (#2222).
    let keys = recipients.len().saturating_add(usize::from(!recipients.contains(&own)));
    let over = if keys > MAX_ENCRYPT_TO {
        Some(TOO_MANY)
    } else if blind.len() > mailcraft_model::encrypting::MAX_BLIND {
        Some(TOO_MANY_BLIND)
    } else {
        None
    };
    if let Some(why) = over
        && asked
    {
        return Will::Refused(why);
    }
    // The form it is Encrypted in: the one it is signed in; else the one the account signs with,
    // else S/MIME, and the other one when that is the one every recipient has a key for.
    let first = sign.map(|k| k.format).or(account.signing.key.as_ref().map(|k| k.format)).unwrap_or(SignatureFormat::Smime);
    let second = if first == SignatureFormat::Smime { SignatureFormat::OpenPgp } else { SignatureFormat::Smime };
    let mut formats: Vec<SignatureFormat> = if sign.is_some() { vec![first] } else { vec![first, second] };
    formats.retain(|f| only.is_none_or(|only| only == *f));
    if formats.is_empty() {
        return Will::Refused(OTHER_FORM);
    }
    let mut attempts: Vec<Attempt> = Vec::new();
    for format in formats {
        let mut attempt = Attempt {
            format,
            keys: Vec::new(),
            missing: Vec::new(),
            conflicts: Vec::new(),
            unverified: Vec::new(),
            unconfirmed: Vec::new(),
            own_waits: None,
            by_host: OwnKey::NotFound,
        };
        // (The owner's own, a recipient or not: Sent Items stays readable, R17.)
        let and_own = (!recipients.contains(&own)).then_some(&own);
        for address in recipients.iter().chain(and_own) {
            match pick(mb, address, format, now) {
                Pick::Key(k) => {
                    // (A key in use that isn't the owner's word: where it came from is said.)
                    if !k.is_owners() && *address != own {
                        if k.source.from_file() { &mut attempt.unconfirmed } else { &mut attempt.unverified }.push(address.clone());
                    }
                    attempt.keys.push(EncryptTo {
                        address: address.clone(),
                        fingerprint: k.fingerprint.clone(),
                        key: k.data.clone(),
                        own: *address == own,
                    });
                }
                // (The sending account's own address, with no key kept that is the owner's word: the
                // host finds the owner's own key. With keys kept that aren't, and none found, the owner
                // says which is theirs.)
                Pick::None if *address == own => {}
                Pick::None => attempt.missing.push(address.clone()),
                Pick::Several(keys) => {
                    let conflict = KeyConflict {
                        address: address.clone(),
                        candidates: keys
                            .iter()
                            .map(|k| Candidate { fingerprint: k.fingerprint.clone(), seen: k.seen, from_file: k.source.from_file() })
                            .collect(),
                    };
                    if *address != own {
                        attempt.conflicts.push(conflict);
                        continue;
                    }
                    attempt.by_host = own_found(format, true);
                    if attempt.by_host == OwnKey::NotFound {
                        attempt.own_waits = Some(conflict);
                    }
                }
            }
        }
        // (A message to the owner alone with no key of theirs to be had, here or by the host: as for any
        // recipient without one, never a plan with nobody in it, CodeRabbit on #1116.)
        if attempt.keys.is_empty() && attempt.lacking() == 0 && attempt.by_host == OwnKey::NotFound {
            attempt.by_host = own_found(format, false);
            if attempt.by_host == OwnKey::NotFound {
                attempt.missing.push(own.clone());
            }
        }
        attempts.push(attempt);
    }
    // (The form with fewest recipients who have no key, which nobody can say anything about; then the one
    // with fewest whose key is to be chosen; then the one with the fewest keys the owner never
    // vouched for; then the first.)
    let unvouched = |a: &Attempt| a.unverified.len().saturating_add(a.unconfirmed.len());
    let at = attempts
        .iter()
        .enumerate()
        .min_by_key(|(i, a)| (a.missing.len(), a.conflicts.len().saturating_add(usize::from(a.own_waits.is_some())), unvouched(a), *i))
        .map(|(i, _)| i);
    let Some(mut best) = at.map(|i| attempts.swap_remove(i)) else { return Will::Clear };
    // (The owner's own is asked about with the others', and only when it is what is left to know.)
    if best.missing.is_empty() {
        best.conflicts.extend(best.own_waits.take());
    }
    // A recipient with no key in one form and several in the other is not one with no key at all:
    // the conflict stops Send rather than the message going in the clear (review of #1116).
    if !asked
        && !best.missing.is_empty()
        && best.conflicts.is_empty()
        && let Some(other) = attempts.into_iter().find(|a| !a.conflicts.is_empty())
    {
        return Will::Conflict { format: other.format, conflicts: other.conflicts };
    }
    // Several different keys for a recipient stop Send, whatever governs the message (Encrypt asked
    // for, or the account's setting): never a message in the clear because one forged message made
    // a second key (N3). Only a recipient with no key at all goes clear under the account's setting.
    if !asked && !best.conflicts.is_empty() {
        return Will::Conflict { format: best.format, conflicts: best.conflicts };
    }
    if !best.missing.is_empty() {
        return if asked {
            Will::Missing { format: best.format, addresses: best.missing }
        } else {
            Will::ClearBecause { addresses: best.missing.into_iter().chain(best.conflicts.into_iter().map(|c| c.address)).collect() }
        };
    }
    if !best.conflicts.is_empty() {
        return Will::Conflict { format: best.format, conflicts: best.conflicts };
    }
    if let Some(why) = over {
        return Will::Refused(why);
    }
    if best.by_host == OwnKey::LookingUp {
        return Will::LookingUp;
    }
    let blind = blind.iter().filter(|b| **b != own).cloned().collect();
    Will::Encrypted {
        to: Encryption { format: best.format, recipients: best.keys, own_address: own },
        unverified: best.unverified,
        unconfirmed: best.unconfirmed,
        blind,
    }
}

/// One form's try at finding every recipient a key.
struct Attempt {
    format: SignatureFormat,
    keys: Vec<EncryptTo>,
    missing: Vec<String>,
    conflicts: Vec<KeyConflict>,
    unverified: Vec<String>,
    unconfirmed: Vec<String>,
    /// The keys kept for the owner's own address that wait for their word, when the host finds none.
    own_waits: Option<KeyConflict>,
    /// Whether the host finds the owner's own key, where none kept for their address is their word.
    by_host: OwnKey,
}

impl Attempt {
    fn lacking(&self) -> usize {
        self.missing.len().saturating_add(self.conflicts.len()).saturating_add(usize::from(self.own_waits.is_some()))
    }
}

/// What the keys kept give for one address.
enum Pick<'a> {
    Key(&'a PublicKey),
    None,
    /// Keys the owner is to choose from, each usable: several different ones that arrived with mail,
    /// or those kept beside one an earlier version imported (that one alone, maybe).
    Several(Vec<&'a PublicKey>),
}

/// The key of `address` to encrypt to, in `format`. A key that can be used and isn't the owner's word is
/// never passed over in silence: it is used, or asked about ([`Pick::Several`]); only when there is none is
/// there no key. What is kept for the address in **either** form says what each is worth, usable or
/// not, so that a file's word stands in for no other key because that is of the other form or has run out:
/// - one the owner vouched for ([`PublicKey::vouched`]) and that can be used, a Verified one before any
///   other, then the newest: no other takes its place;
/// - else the owner is asked for one of their own addresses ([`Mailbox::takes_mail_at`]: whoever writes in
///   their name could have made one that arrived, and their own key comes from them alone), when they
///   vouched for another, which is of the other form or has run out, and when an earlier version imported
///   one ([`KeySource::Earlier`]), here or in the other form;
/// - else the one key that arrived with mail; when several different ones did, the owner is
///   to say which, ordered by when their mail arrived here (never by what its `Date:` header says);
/// - one from a file that named the address among others ([`KeySource::Unconfirmed`]) without asking only
///   when nothing else at all is kept for the address.
// WKD hook (#30, not built): a Web Key Directory look-up would go here, for an address with no key in
// the store; it needs a host that fetches (the engine does no I/O), so it would arrive as a key the
// host adds with source Collected before Send. Listed in docs/gaps.md, gap 16.
fn pick<'a>(mb: &'a Mailbox, address: &str, format: SignatureFormat, now: i64) -> Pick<'a> {
    let own = mb.takes_mail_at(address);
    let kept = mb.public_keys.of(address);
    // (`of` gives the newest seen first.)
    let vouched = || kept.iter().filter(|k| k.format == format && k.vouched(own) && usable(k, now));
    if let Some(k) = vouched().find(|k| k.verified).or_else(|| vouched().next()) {
        return Pick::Key(k);
    }
    let mut found: Vec<&PublicKey> = Vec::new();
    for k in kept.iter().filter(|k| k.format == format && !k.vouched(own) && usable(k, now)) {
        if !found.iter().any(|f| f.fingerprint == k.fingerprint) {
            found.push(k);
        }
    }
    if found.is_empty() {
        return Pick::None;
    }
    if own || kept.iter().any(|k| k.vouched(own) || k.source == KeySource::Earlier) {
        return Pick::Several(found);
    }
    let unconfirmed = |k: &PublicKey| k.source == KeySource::Unconfirmed;
    let only_unconfirmed = kept.iter().all(unconfirmed);
    let came: Vec<&PublicKey> = found.iter().copied().filter(|k| only_unconfirmed || !unconfirmed(k)).collect();
    match came.as_slice() {
        [] => Pick::Several(found),
        [one] => Pick::Key(one),
        _ => Pick::Several(came),
    }
}

/// The key mail to `address` is encrypted to in `format`, when it is known.
pub(crate) fn goes_to<'a>(mb: &'a Mailbox, address: &str, format: SignatureFormat, now: i64) -> Option<&'a PublicKey> {
    match pick(mb, address, format, now) {
        Pick::Key(k) => Some(k),
        _ => None,
    }
}

/// Whether mail may be encrypted to `k` at `now`, read from the key every time: an OpenPGP key's
/// subkeys each have their own times, so no answer holds for another second (CodeRabbit on #1116;
/// the window keeps its preview for the second, `crate::encryption` in the interface).
fn usable(k: &PublicKey, now: i64) -> bool {
    match k.format {
        SignatureFormat::Smime => mailcraft_smime::can_encrypt_to(&k.data, now).is_ok(),
        SignatureFormat::OpenPgp => mailcraft_openpgp::can_encrypt_to(&k.data, u64::try_from(now).unwrap_or(0)).is_ok(),
    }
}

/// Encrypt: on or off for the message being written, or the other way round from what it would be.
fn encrypt(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["value"])?;
    let wanted = match v.get("value") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(bad("`value` is true or false")),
    };
    let c = s.compose.as_ref().ok_or_else(|| fail("no message is being written"))?;
    let account = s.mailbox.account(c.account).or(s.mailbox.default_account()).cloned();
    // (Without a choice of its own: as it would go now, a recipient's key missing or not; one
    // refused past a limit under the account's setting is on, as its draft is kept: #2222. Worked
    // out only when no value is given.)
    let on = match wanted {
        Some(on) => on,
        None => !c.encrypt.unwrap_or_else(|| will_encrypt(s, c).holds_back()),
    };
    if on && account.as_ref().is_some_and(|a| !can_encrypt(a)) {
        return Err(fail(NOT_HERE));
    }
    let c = s.compose.as_mut().ok_or_else(|| fail("no message is being written"))?;
    if c.encrypt != Some(on) {
        c.encrypt = Some(on);
        c.dirty = true;
    }
    let c = s.compose.clone().ok_or_else(|| fail("no message is being written"))?;
    let (form, missing, conflicts) = match will_encrypt(s, &c) {
        Will::Encrypted { to, .. } => (Some(to.format.as_str()), Vec::new(), Vec::new()),
        Will::Missing { format, addresses } => (Some(format.as_str()), addresses, Vec::new()),
        Will::Conflict { format, conflicts } => (Some(format.as_str()), Vec::new(), conflicts.into_iter().map(|c| c.address).collect()),
        _ => (None, Vec::new(), Vec::new()),
    };
    Ok(json!({"encrypt": on, "form": form, "missing": missing, "conflicts": conflicts}))
}

/// Take recipients off the lines of the message being written.
fn remove_recipients(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["addresses"])?;
    let Some(Value::Array(list)) = v.get("addresses") else { return Err(bad("`addresses` is a list of addresses")) };
    if list.len() > 1_000 {
        return Err(bad("`addresses` names too many"));
    }
    let mut gone: HashSet<String> = HashSet::new();
    for a in list {
        let Value::String(a) = a else { return Err(bad("`addresses` is a list of addresses")) };
        gone.insert(a.trim().to_lowercase());
    }
    let c = s.compose.as_mut().ok_or_else(|| fail("no message is being written"))?;
    let mut removed = 0usize;
    for line in [&mut c.to, &mut c.cc, &mut c.bcc] {
        let before = Address::parse_list(line);
        let kept: Vec<Address> = before.iter().filter(|a| !gone.contains(&a.email.trim().to_lowercase())).cloned().collect();
        if kept.len() != before.len() {
            removed = removed.saturating_add(before.len().saturating_sub(kept.len()));
            *line = format_list(&kept);
        }
    }
    // (One of Always Cc among them is the owner's when they write it again, #1996.)
    c.always_cc.retain(|a| !gone.contains(&a.email.trim().to_lowercase()));
    if removed > 0 {
        c.dirty = true;
    }
    Ok(json!({"removed": removed}))
}

/// Whether Encrypt, when every recipient has a key, is on for the account.
fn set_encryption(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["account", "whenPossible"])?;
    let id = p::req_id(v, "account")?;
    let when = p::opt_bool(v, "whenPossible")?;
    let account = s.mailbox.account(id).ok_or_else(|| failed!("no account with id {id}", id = id))?;
    if when == Some(true) && !can_encrypt(account) {
        return Err(fail(NOT_HERE));
    }
    let account = s.mailbox.account_mut(id)?;
    if let Some(when) = when {
        account.encryption.when_possible = when;
    }
    Ok(json!({"account": id, "whenPossible": account.encryption.when_possible}))
}

/// Whether `m`, a message that arrived, was Encrypted: its bytes say so, or, when they aren't here,
/// the part it carries does.
pub fn was_encrypted(m: &Message) -> bool {
    // (One kept as Encrypted whose bytes aren't here: a note where its text was.)
    if m.sealed_draft {
        return true;
    }
    match m.original_bytes() {
        Some(bytes) => mailcraft_mime::is_encrypted(bytes),
        // (Without its bytes: what an Encrypted message reads as, no text of its own and the
        // Encrypted part. A file of that name sent with a message that says something isn't one.)
        None => {
            m.shown_text().trim().is_empty()
                && m.attachments.iter().any(|a| {
                    a.mime.eq_ignore_ascii_case("application/pgp-encrypted")
                        || (a.name.eq_ignore_ascii_case("smime.p7m") && a.mime.to_ascii_lowercase().contains("pkcs7-mime"))
                })
        }
    }
}

/// Whether `m` is kept as Encrypted bytes (a draft kept Encrypted, or a message that went or arrived
/// Encrypted, its bytes here): what it holds where its text was is a note, so it is never sent
/// (#30 part 7). Judged by its own bytes, never by the name of a file it carries.
pub fn kept_encrypted(m: &Message) -> bool {
    m.sealed_draft || m.original_bytes().is_some_and(mailcraft_mime::is_encrypted)
}

/// Why the host didn't Encrypt a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotSealed {
    /// The owner's own key is still being looked for: asked again, it will be known.
    LookingUp,
    /// It can't, in words.
    Because(String),
}

impl From<String> for NotSealed {
    fn from(why: String) -> NotSealed {
        NotSealed::Because(why)
    }
}

impl From<&str> for NotSealed {
    fn from(why: &str) -> NotSealed {
        NotSealed::Because(why.to_string())
    }
}

/// What the host does so that a draft that is to be Encrypted is kept Encrypted (#30 part 7): a
/// draft is Encrypted to the owner's own key alone, so that nothing in the mailbox file, and
/// nothing any server is given, holds what the owner wrote in the clear. The host has the owner's
/// key and the random numbers; the engine has neither.
pub trait Sealer: Send + Sync {
    /// The body of an Encrypted message (content fields and body, as a message is kept) of the MIME
    /// entity `entity`, in `format`, to the owner's own key for `address`; why not, in words, one that is
    /// still being looked for too: never waits for it.
    fn seal(&self, format: SignatureFormat, address: &str, entity: &[u8], now: i64) -> Result<Vec<u8>, NotSealed>;
    /// Whether it finds the owner's own key in `format` for `address`: one whose private half is theirs.
    /// Asked as a message is written, each second: never waits for it.
    fn finds_own_key(&self, format: SignatureFormat, address: &str, now: i64) -> OwnKey;
}

/// The forms an account's own key may be in: the one it signs with, else S/MIME, before the other.
fn forms(account: &Account) -> [SignatureFormat; 2] {
    match account.signing.key.as_ref().map(|k| k.format) {
        Some(SignatureFormat::OpenPgp) => [SignatureFormat::OpenPgp, SignatureFormat::Smime],
        _ => [SignatureFormat::Smime, SignatureFormat::OpenPgp],
    }
}

/// Whether the host is still looking for `account`'s own key, in either form; asking has it look.
pub fn looking_up(s: &Session, account: &Account) -> bool {
    let address = account.email.trim().to_lowercase();
    s.sealer.as_ref().is_some_and(|host| forms(account).map(|f| host.finds_own_key(f, &address, s.now())).contains(&OwnKey::LookingUp))
}

/// Whether saving the message `compose` as a draft would be refused for now because the host is still
/// looking for the owner's own key ([`seal_draft`]); asking has it look.
pub fn save_waits(s: &Session, compose: u64) -> bool {
    let Some(c) = s.composing_by_id(compose).filter(|c| keeps_draft_here(s, c)) else { return false };
    let (Some(host), Some(account)) = (&s.sealer, s.mailbox.account(c.account).or(s.mailbox.default_account())) else { return false };
    let address = account.email.trim().to_lowercase();
    let known = forms(account).map(|f| host.finds_own_key(f, &address, s.now()));
    known.contains(&OwnKey::LookingUp) && !known.contains(&OwnKey::Found)
}

/// Why a draft kept Encrypted can't be opened to edit yet.
pub const SEALED_DRAFT: &str = "this draft is kept Encrypted to your own key, and opening a draft kept Encrypted to edit isn't possible in this version of MailCraft yet: what you wrote is safe here, and it can still be deleted";

/// Keep the draft `m` Encrypted (#30 part 7): what it holds of the owner's text and files becomes an
/// Encrypted message to the owner's own key ([`Message::original`]), the body it keeps is a note, and
/// it can't be opened to edit until MailCraft decrypts ([`Message::sealed_draft`]). Why not when
/// it can't be sealed; the draft is then left as it is (and stays on this computer).
pub(crate) fn seal_draft(s: &Session, m: &mut Message) -> Result<(), NotSealed> {
    let sealer = s.sealer.clone().ok_or("this program can't encrypt a draft here")?;
    let account = s.mailbox.account(m.account).ok_or("the account is gone")?;
    let entity = mailcraft_mime_model::signable(m);
    if entity.len() > mailcraft_smime::MAX_ENCRYPTED_BYTES {
        return Err("the draft is too large to keep Encrypted".into());
    }
    let address = account.email.trim().to_lowercase();
    let mut why = NotSealed::from("");
    for format in forms(account) {
        match sealer.seal(format, &address, &entity, s.now()) {
            Ok(body) => {
                m.original = Some(mailcraft_model::Original::new(body).ok_or("the draft is too large to keep Encrypted")?);
                m.body = mailcraft_model::Body { text: s.interface_language.t("This draft is kept Encrypted.").to_string(), html: None };
                m.attachments.clear();
                m.hidden_text.clear();
                m.kept = None;
                m.signature = None;
                m.sealed_draft = true;
                return Ok(());
            }
            // (One still looked for may be there: that is the answer, whatever the other form's is.)
            Err(e) if why != NotSealed::LookingUp => why = e,
            Err(_) => {}
        }
    }
    Err(why)
}

/// Whether a message with this `choice` stays on this computer when saved as a draft (R20): it is
/// to be Encrypted, so what a server would be given of it is its clear text.
pub fn keeps_draft_here(s: &Session, c: &Compose) -> bool {
    match c.encrypt {
        Some(on) => on,
        None => {
            // (A conflict between keys stops Send as Encrypt would: the draft stays here too; so
            // does one past a limit of what is Encrypted, every recipient keyed, CodeRabbit on #1116.)
            s.mailbox.account(c.account).or(s.mailbox.default_account()).is_some_and(|a| a.encryption.when_possible)
                && will_encrypt(s, c).holds_back()
        }
    }
}

/// A message on its way out of `mb`'s Outbox, with what it is encrypted to worked out again from
/// the keys kept now (a key removed or replaced since Send, or since a failed try, is no longer
/// encrypted to): whatever queued it (Send, a meeting's answer, Send Again). A message the owner
/// asked to be Encrypted ([`Message::encrypt`], which Send sets when it will be) that can't be now
/// is left without, and every path that sends refuses it
/// ([`mailcraft_mime_model::encryption_missing`]): it is held, never sent in the clear. One the account's
/// Encrypt when every recipient has a key governs goes as it is when it can't be.
///
/// One decided at Send is Encrypted in the form the owner was shown then, or not at all: when it can't be
/// in that form any more it is held, and opening it and pressing Send shows what it would be now.
pub fn decided(mb: &Mailbox, mut m: Message, now: i64) -> Message {
    let shown = m.encrypt_with.take().map(|to| to.format);
    if let Some(will) = will_run(mb, &m, shown, now) {
        m.encrypt_with = match will {
            Will::Encrypted { to, .. } => Some(to),
            // Several keys for a recipient since it was queued: held for the owner to choose, never
            // sent in the clear, whatever governed it.
            // (Refused too: every recipient has a key but it is past what is Encrypted. Held,
            // never sent in the clear, CodeRabbit on #1116.)
            will => {
                if will.holds_back() || shown.is_some() {
                    m.encrypt = Some(true);
                }
                None
            }
        };
    }
    m
}

/// What a run would do with `m`, in the form `shown` alone when there is one; `None` when its account is gone.
fn will_run(mb: &Mailbox, m: &Message, shown: Option<SignatureFormat>, now: i64) -> Option<Will> {
    let account = mb.account(m.account)?;
    // (Not a Bcc recipient who had theirs already: nothing more goes to them, so their key is
    // not needed, and its lack never holds back the rest.)
    let mut recipients = addresses_of(&[&m.to, &m.cc, &m.bcc]);
    let visible = addresses_of(&[&m.to, &m.cc]);
    recipients.retain(|r| visible.contains(r) || !m.blind_sent.contains(r));
    let own_found = |format, waits| if shown == Some(format) || (shown.is_none() && waits) { OwnKey::Found } else { OwnKey::NotFound };
    Some(plan_with(mb, account, &recipients, &m.blind_addresses(), m.sign_with.as_ref(), m.encrypt, now, shown, &own_found))
}

/// Whether `m` can't be Encrypted in the form it was shown in any more, and can in the other with keys the
/// owner vouched for alone. (With any other key it is for them to see first, by opening it.)
pub(crate) fn other_form_will_do(mb: &Mailbox, m: &Message, now: i64) -> bool {
    let Some(shown) = m.encrypt_with.as_ref().map(|to| to.format) else { return false };
    !matches!(will_run(mb, m, Some(shown), now), Some(Will::Encrypted { .. }))
        && matches!(will_run(mb, m, None, now), Some(Will::Encrypted { unverified, unconfirmed, .. }) if unverified.is_empty() && unconfirmed.is_empty())
}

/// The error a Send gets when the message can't go as [`will_encrypt`] says it must.
pub(crate) fn send_refused(will: &Will) -> Option<crate::CmdError> {
    match will {
        Will::Missing { addresses, .. } => {
            let shown: Vec<String> = addresses.iter().take(10).map(|a| a.chars().filter(|c| !c.is_control()).take(80).collect()).collect();
            let more = addresses.len().saturating_sub(shown.len());
            let mut list = shown.join(", ");
            if more > 0 {
                list = format!("{list} and {more} more");
            }
            Some(failed!(
                "there is no Public key for {recipients}, so the message can't be Encrypted: remove them, import their keys, or send it unencrypted",
                recipients = list
            ))
        }
        Will::Conflict { conflicts, .. } => {
            let shown: Vec<String> = conflicts.iter().take(10).map(|c| c.address.chars().filter(|c| !c.is_control()).take(80).collect()).collect();
            Some(failed!(
                "none of the keys kept for {recipients} is known to be theirs: choose one in the window (the stop that Send opens), or import their key, or send it unencrypted",
                recipients = shown.join(", ")
            ))
        }
        Will::LookingUp => Some(failed!("your own key is still being looked up: press Send again in a moment")),
        Will::Refused(why) => Some(fail(*why)),
        _ => None,
    }
}

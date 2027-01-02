// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Digital signature of a large message, checked away from the window's thread
//! (#3328), as an Encrypted message is opened ([`crate::decrypt`]).
//!
//! Checking reads every byte the message came as, several times over: a message of tens of
//! megabytes held the window for as long. A front end with threads asks for a job
//! ([`Session::begin_signature_check`]), has it checked on a thread of its own
//! ([`SignatureJob::check`]) and hands in what came of it ([`Session::finish_signature_check`]).
//! The job carries a copy of all a result rests on, so nothing the mailbox does meanwhile reaches
//! it; what it found counts only while all of that is as it was. Until then the message has no
//! result at all ([`Session::digital_signature_waits`]). A small message is checked at once, as
//! everything is in the browser, which has no threads, and for a command.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use mailcraft_model::digital_signature::{DigitalSignature, SignatureFormat, Verdict, Why};
use mailcraft_model::public_keys::PublicKey;
use mailcraft_model::{Id, Mailbox};

use super::{Basis, Found, basis, looks_smime_signed};
use crate::Session;
use crate::session::Clock;

/// The most bytes a message came as that are checked at once, on the thread that asks: a few
/// milliseconds' work, so that such a message is never seen being checked.
pub const CHECK_AT_ONCE: u64 = 1 << 20;

/// A message whose Digital signature is to be checked, with all that rests on.
pub struct SignatureJob {
    pub id: Id,
    /// Which check of the message this is, for [`Session::finish_signature_check`].
    pub token: u64,
    /// The message alone, the keys, and of the contacts and accounts those with the sender's address.
    mailbox: Mailbox,
    clock: Clock,
    path: Option<PathBuf>,
    source: Option<Arc<dyn crate::io::ContentSource>>,
    anchors: Arc<mailcraft_smime::Anchors>,
    anchors_read: Option<bool>,
    gnupg: HashSet<(String, String)>,
}

/// What a [`SignatureJob`] came to.
pub struct SignatureChecked {
    found: Found,
    /// The signers' keys to keep for their addresses.
    keys: Vec<(String, PublicKey)>,
}

impl SignatureJob {
    /// Check it: on a thread of the front end's own.
    pub fn check(self) -> SignatureChecked {
        let mut s = Session::with_clock(Mailbox::default(), self.clock);
        s.mailbox = self.mailbox;
        s.path = self.path;
        s.content_source = self.source;
        s.signatures.anchors = self.anchors;
        s.signatures.anchors_read = self.anchors_read;
        s.signatures.gnupg = self.gnupg;
        let found = s.mailbox.messages.get(&self.id).cloned().map(|m| s.check_signature(&m)).unwrap_or_default();
        SignatureChecked { found, keys: std::mem::take(&mut s.signatures.to_keep) }
    }
}

impl Session {
    /// Whether message `id`'s Digital signature is yet to be checked and is not to be on the
    /// window's thread: it came as more than [`Session::signature_at_once`] bytes. It has no
    /// result then, and is said to be verified nowhere.
    pub fn digital_signature_waits(&self, id: Id) -> bool {
        self.mailbox
            .messages
            .get(&id)
            .is_some_and(|m| !m.draft && m.original.as_ref().is_some_and(|o| o.is_there() && o.size() > self.signature_at_once))
            && !self.digital_signature_checked(id)
            && self.decrypted_signature(id).is_none()
    }

    /// The check of message `id`, when it waits for one ([`Session::digital_signature_waits`]) and
    /// none that would still count is under way.
    pub fn begin_signature_check(&mut self, id: Id) -> Option<SignatureJob> {
        if !self.digital_signature_waits(id) {
            return None;
        }
        let m = self.mailbox.messages.get(&id).cloned()?;
        if self.signatures.pending.get(&id).is_some_and(|(at, _)| *at == Some(basis(self, &m))) {
            return None;
        }
        // (Keys other checks found are kept first, so that this one rests on them, a revoked one
        // among them included.)
        self.keep_found_certificates();
        self.signatures.tokens = self.signatures.tokens.wrapping_add(1);
        let token = self.signatures.tokens;
        let rests_on = basis(self, &m);
        let from = m.from.email.trim();
        let mut mailbox = Mailbox::default();
        mailbox.public_keys = self.mailbox.public_keys.clone();
        mailbox.accounts = self.mailbox.accounts.iter().filter(|a| a.email.trim().eq_ignore_ascii_case(from)).cloned().collect();
        mailbox.contacts = self
            .mailbox
            .contacts
            .iter()
            .filter(|(_, c)| !c.keys.is_empty() && c.has_email(&rests_on.signer.from))
            .map(|(id, c)| (*id, c.clone()))
            .collect();
        mailbox.messages.insert(id, m);
        self.signatures.pending.insert(id, (Some(rests_on), token));
        Some(SignatureJob {
            id,
            token,
            mailbox,
            clock: Clock { now: Some(self.now()), ..self.clock },
            path: self.path.clone(),
            source: self.content_source.clone(),
            anchors: self.signatures.anchors.clone(),
            anchors_read: self.signatures.anchors_read,
            gnupg: self.signatures.gnupg.clone(),
        })
    }

    /// Take in what the check with `token` of message `id` came to (`None`: it ended without an
    /// answer, which is a signature that can't be read). Let go of when it is another check than
    /// the one waited for, when the message is gone or another mailbox took its place, or when
    /// anything it rests on has changed since: the message then still waits for a check, and
    /// only copies of the keys still kept are taken from it, as one may bring a revocation.
    pub fn finish_signature_check(&mut self, id: Id, token: u64, checked: Option<SignatureChecked>) {
        if self.signatures.pending.get(&id).is_none_or(|(_, waiting)| *waiting != token) {
            return;
        }
        let Some((rested_on, _)) = self.signatures.pending.remove(&id) else { return };
        // (Another mailbox in this one's place leaves no check waited for.)
        let Some(m) = self.mailbox.messages.get(&id).cloned().filter(|m| rested_on == Some(basis(self, m))) else {
            self.keep_copies_of_kept_keys(checked.map(|c| c.keys).unwrap_or_default());
            return;
        };
        let checked = checked.unwrap_or_else(|| {
            let format = if looks_smime_signed(&m) { SignatureFormat::Smime } else { SignatureFormat::OpenPgp };
            let result = DigitalSignature::bare(format, Verdict::Unchecked, Why::Unreadable);
            SignatureChecked { found: Found { result: Some(Arc::new(result)), part: None }, keys: Vec::new() }
        });
        // (The keys it found are kept now, and no others: what the result rests on is then what it
        // will be, and the next command doesn't send the message to be checked again.)
        self.keep_these_keys(checked.keys);
        let rests_on: Basis = basis(self, &m);
        self.keep_found(id, rests_on, checked.found);
    }

    /// Of the keys `found` by a check whose result no longer counts, keep the copies of OpenPGP
    /// keys that are kept still, for whichever address: no new key, and none the owner removed.
    fn keep_copies_of_kept_keys(&mut self, found: Vec<(String, PublicKey)>) {
        let keys = &self.mailbox.public_keys;
        let has = |at: &str, key: &PublicKey| keys.of(at).iter().any(|k| k.format == key.format && k.fingerprint == key.fingerprint);
        let copies = found
            .into_iter()
            .filter(|(_, key)| key.format == SignatureFormat::OpenPgp)
            .filter_map(|(at, key)| {
                let at = if has(&at, &key) { at } else { keys.iter().find(|(other, _)| has(other, &key))?.0.to_string() };
                Some((at, key))
            })
            .collect();
        self.keep_these_keys(copies);
    }

    /// Keep `keys` now, and none of those other checks found, which wait for the next command.
    fn keep_these_keys(&mut self, keys: Vec<(String, PublicKey)>) {
        let waiting = std::mem::replace(&mut self.signatures.to_keep, keys);
        self.keep_found_certificates();
        self.signatures.to_keep = waiting;
    }
}

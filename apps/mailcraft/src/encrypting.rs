// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypting at Send (#30 part 7): the one place that turns a message to be Encrypted into the
//! bytes it goes as, after it has been Digitally signed when it is to be ([`crate::signing`]
//! calls this once its signature is made, so that the signed part is what goes inside).
//!
//! A message the owner sent with Encrypt on carries what it is encrypted to
//! ([`Message::encrypt_with`]): a Public key for each recipient, copied from the mailbox's key
//! store when Send was pressed, and the owner's own when the store had one. Here the owner's own
//! key is found when it didn't (R17: Sent Items stays readable): an S/MIME certificate of theirs in
//! the system's store, or an OpenPGP key GnuPG has for their address. Only Public keys are used,
//! nothing here opens a private key, and the random numbers come from the operating system.
//!
//! One message goes to everybody but the Bcc recipients, encrypted to them and the owner; each
//! Bcc recipient is sent a message of their own, encrypted to them and the owner alone
//! ([`Message::blind_copies`]): one message for everybody would carry each recipient's key
//! (S/MIME names the certificate, OpenPGP the key id), which tells the others who was Bcc'd.
//!
//! The encrypted body is kept as the bytes the message goes as ([`Message::original`]), so SMTP,
//! the copy in Sent Items, Graph's `sendMail` and EWS's `MimeContent` all carry the same bytes; and
//! it is handed back ([`Message::sealed`]) so that the copy kept here in Sent Items is that and
//! never the clear text. One that can't be encrypted is taken out of the run and held in the Outbox
//! with why: it is never sent in the clear (and every path that sends refuses one that isn't,
//! `mailcraft_mime_model::encryption_missing`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailcraft_engine::cmd::encrypting::{NotSealed, OwnKey};
use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::encrypting::BlindCopy;
use mailcraft_model::{Message, Original};

/// The most the encrypted messages of one send take in all (the message itself and one for each Bcc
/// recipient, held at once).
const MAX_TOTAL: usize = 256 * 1024 * 1024;

/// Fill `buf` with random bytes from the operating system.
fn random(buf: &mut [u8]) -> bool {
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), buf).is_ok()
}

/// Encrypt `m` when it is to be: its body becomes the encrypted message it goes as, made now from
/// the message as it is (the signed body when it was signed first), and each Bcc recipient has
/// their own. Why not, in words, when it can't be.
pub(crate) fn encrypt(m: &mut Message, now: i64) -> Result<(), String> {
    encrypt_with(m, now, &mut random, &own_key)
}

/// [`encrypt`] with its random numbers and the finding of the owner's own key handed in.
pub(crate) fn encrypt_with(
    m: &mut Message,
    now: i64,
    random: &mut dyn FnMut(&mut [u8]) -> bool,
    own: &dyn Fn(SignatureFormat, &str, Option<&str>, i64) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    m.blind_copies.clear();
    let Some(plan) = m.encrypt_with.clone() else {
        // Asked for and nothing decided what it is encrypted to: never sent in the clear.
        return if mailcraft_mime_model::encryption_missing(m) {
            Err("the keys it was to be Encrypted to can't be used any more, or which key is somebody's, or your own, isn't known for sure: open the message and press Send to see which".into())
        } else {
            Ok(())
        };
    };
    // (One with no key is for a message to the owner alone, whose own key is found here.)
    let own_alone = || m.to.iter().chain(&m.cc).all(|a| a.email.trim().eq_ignore_ascii_case(&plan.own_address));
    let plan = plan
        .checked()
        .filter(|plan| !plan.recipients.is_empty() || own_alone())
        .ok_or_else(|| "what it is to be encrypted to can't be read".to_string())?;
    if m.sign_with.is_none() {
        // (Whatever bytes it held before are let go of: made again from the message as it is.)
        m.original = None;
    } else if mailcraft_mime_model::signature_missing(m) {
        // Signed first and then encrypted: without its signature it goes nowhere.
        return Err("it wasn't Digitally signed, which comes first".into());
    }
    let entity = mailcraft_mime_model::entity_to_encrypt(m);
    // The owner's own key: the plan's, else the one found. It is in every message.
    let own_keys: Vec<Vec<u8>> = if plan.own_wanted() {
        let hint = m.sign_with.as_ref().map(|k| k.fingerprint.as_str());
        vec![own(plan.format, &plan.own_address, hint, now)?]
    } else {
        plan.recipients.iter().filter(|r| r.own).map(|r| r.key.to_vec()).collect()
    };
    let blind = m.blind_addresses();
    // The message everybody else gets: not the Bcc recipients' keys, those who had theirs in a run
    // that stopped half way included (their key in it would name them to the others).
    let every_blind = m.blind_all();
    let mut keys: Vec<Vec<u8>> =
        plan.recipients.iter().filter(|r| r.own || !every_blind.contains(&r.address.trim().to_lowercase())).map(|r| r.key.to_vec()).collect();
    if plan.own_wanted() {
        keys.extend(own_keys.iter().cloned());
    }
    let main = seal(plan.format, &entity, &keys, now, random)?;
    let mut total = main.len();
    // (One for each Bcc recipient: theirs and the owner's.)
    let mut copies = Vec::new();
    for address in &blind {
        let mut theirs: Vec<Vec<u8>> = if *address == plan.own_address {
            Vec::new()
        } else {
            let entry =
                plan.recipients.iter().find(|r| r.address == *address).ok_or_else(|| "a Bcc recipient has no key to encrypt to".to_string())?;
            vec![entry.key.to_vec()]
        };
        theirs.extend(own_keys.iter().cloned());
        let body = seal(plan.format, &entity, &theirs, now, random)?;
        total = total.saturating_add(body.len());
        if total > MAX_TOTAL {
            return Err("the encrypted messages for the Bcc recipients are too large together".into());
        }
        let original = Original::new(body).ok_or_else(|| "the encrypted message is too large".to_string())?;
        copies.push(BlindCopy { address: address.clone(), original });
    }
    let original = Original::new(main).ok_or_else(|| "the encrypted message is too large".to_string())?;
    m.original = Some(original.clone());
    m.blind_copies = copies;
    if mailcraft_mime_model::encryption_missing(m) {
        m.original = None;
        m.blind_copies.clear();
        return Err("the encrypted message is too large".into());
    }
    // What the copy kept in Sent Items is (the main message, never the clear text).
    m.sealed.put(original);
    Ok(())
}

/// The body of an Encrypted message of `entity` for `keys`, in `format`.
pub(crate) fn seal(
    format: SignatureFormat,
    entity: &[u8],
    keys: &[Vec<u8>],
    now: i64,
    random: &mut dyn FnMut(&mut [u8]) -> bool,
) -> Result<Vec<u8>, String> {
    match format {
        SignatureFormat::Smime => {
            let request = mailcraft_smime::EncryptRequest { content: entity, recipients: keys, now };
            let der = mailcraft_smime::encrypt(&request, random).map_err(|e| e.to_string())?;
            mailcraft_mime::smime_enveloped(&der).map_err(|e| e.to_string())
        }
        SignatureFormat::OpenPgp => {
            let armoured = mailcraft_openpgp::encrypt(entity, keys, u64::try_from(now).unwrap_or(0), random).map_err(|e| e.to_string())?;
            mailcraft_mime::multipart_encrypted(armoured.as_bytes()).map_err(|e| e.to_string())
        }
    }
}

/// The owner's own Public key in `format` for `address`: the one for the key they sign with when
/// that can be encrypted to, else any of theirs for the address.
pub(crate) fn own_key(format: SignatureFormat, address: &str, signing: Option<&str>, now: i64) -> Result<Vec<u8>, String> {
    let found = match format {
        SignatureFormat::Smime => own_smime(address, signing, now),
        SignatureFormat::OpenPgp => own_openpgp(address, signing, now),
    };
    found.ok_or_else(|| {
        "none of your own keys for this account could be found to encrypt to as well, so Sent Items couldn't be read: import your certificate or key as a Public key and choose Confirm address beside it (File › Options › Security), or turn Encrypt off".to_string()
    })
}

fn own_smime(address: &str, signing: Option<&str>, now: i64) -> Option<Vec<u8>> {
    let held = crate::signing::held().ok()?;
    let signing = signing.and_then(crate::signing::sha256_named);
    held.iter()
        .filter(|h| {
            h.certificate.emails.iter().any(|e| e.eq_ignore_ascii_case(address)) && mailcraft_smime::can_encrypt_to(&h.certificate.der, now).is_ok()
        })
        .min_by_key(|h| Some(h.certificate.fingerprint) != signing)
        .map(|h| h.certificate.der.clone())
}

fn own_openpgp(address: &str, signing: Option<&str>, now: i64) -> Option<Vec<u8>> {
    let gpg = crate::signing::gpg().ok()?;
    let export = crate::signing::exported(&gpg, &crate::signing::own_keys(&gpg).ok()?).ok()?;
    let found = mailcraft_openpgp::encryption_certificates(&export, u64::try_from(now).unwrap_or(0));
    found
        .into_iter()
        .filter(|c| c.addresses.iter().any(|a| a.eq_ignore_ascii_case(address)))
        .min_by_key(|c| !signing.is_some_and(|s| s.eq_ignore_ascii_case(&c.fingerprint)))
        .map(|c| c.bytes)
}

/// Whether the owner's own key `key`, found a while ago, can still be encrypted to at `now`.
pub(crate) fn still_usable(format: SignatureFormat, key: &[u8], now: i64) -> bool {
    match format {
        SignatureFormat::Smime => mailcraft_smime::can_encrypt_to(key, now).is_ok(),
        SignatureFormat::OpenPgp => !mailcraft_openpgp::encryption_certificates(key, u64::try_from(now).unwrap_or(0)).is_empty(),
    }
}

/// How long the owner's own key found for an address is kept before it is looked for again (a draft is
/// saved every few seconds, and finding an OpenPGP key asks GnuPG).
const OWN_KEY_KEPT: Duration = Duration::from_secs(300);
/// How long a look for it that found none is kept (#2222).
const NOT_FOUND_KEPT: Duration = Duration::from_secs(60);
/// How long an answer is waited for: past it there is no own key at that address, until the look ends after all.
const LOOK_LASTS: Duration = Duration::from_secs(120);

/// What looking for the owner's own key does ([`own_key`]).
type Look = fn(SignatureFormat, &str, Option<&str>, i64) -> Result<Vec<u8>, String>;

/// What is known of the owner's own key in one form for one address.
struct Known {
    format: SignatureFormat,
    address: String,
    /// Since when a look for it is going on.
    looking: Option<Instant>,
    /// What the last one came to, and when.
    found: Option<(Instant, Result<Vec<u8>, String>)>,
}

/// A look going on: whatever way it ends, a panic included, what it came to is kept and the window drawn.
struct Going {
    known: Arc<Mutex<Vec<Known>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    format: SignatureFormat,
    address: String,
    found: Result<Vec<u8>, String>,
}

impl Drop for Going {
    fn drop(&mut self) {
        let found = std::mem::replace(&mut self.found, Err(String::new()));
        if let Ok(mut known) = self.known.lock()
            && let Some(k) = known.iter_mut().find(|k| k.format == self.format && k.address == self.address)
        {
            (k.looking, k.found) = (None, Some((Instant::now(), found)));
        }
        (self.wake)();
    }
}

/// Keeps a draft that is to be Encrypted Encrypted (#30 part 7): to the owner's own key alone, with
/// the operating system's random numbers. That key is looked for on a thread of its own: GnuPG and the
/// system's store may take their time, and who asks is the window's thread.
pub(crate) struct DraftSealer {
    known: Arc<Mutex<Vec<Known>>>,
    look: Look,
    pub(crate) lasts: Duration,
    /// Draws the window again once a look is done.
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl DraftSealer {
    pub(crate) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> DraftSealer {
        DraftSealer::looking_with(own_key, wake)
    }

    /// One that finds the owner's own key with `look`.
    pub(crate) fn looking_with(look: Look, wake: Arc<dyn Fn() + Send + Sync>) -> DraftSealer {
        DraftSealer { known: Arc::default(), look, lasts: LOOK_LASTS, wake }
    }

    /// The owner's own key in `format` for `address`, or why there is none, from a look a while ago;
    /// `None` while it is being looked for, for as long as [`LOOK_LASTS`]. One kept a while is looked for
    /// again meanwhile. One look at a time for each address and form, so that only one that was looked for is
    /// ever not found: a store that never answers holds a thread for each of the owner's accounts.
    fn key(&self, format: SignatureFormat, address: &str, now: i64) -> Option<Result<Vec<u8>, String>> {
        let mut known = self.known.lock().ok()?;
        let at = match known.iter().position(|k| k.format == format && k.address == address) {
            Some(at) => at,
            None => {
                known.push(Known { format, address: address.to_string(), looking: None, found: None });
                known.len().saturating_sub(1)
            }
        };
        let k = known.get_mut(at)?;
        let kept = |found: &Result<Vec<u8>, String>| if found.is_ok() { OWN_KEY_KEPT } else { NOT_FOUND_KEPT };
        // (One kept is checked again at `now`: it may have expired since, CodeRabbit on #1116.)
        let holds = k
            .found
            .as_ref()
            .filter(|(at, found)| at.elapsed() < kept(found).saturating_mul(2) && found.as_ref().map_or(true, |key| still_usable(format, key, now)));
        let fresh = holds.is_some_and(|(at, found)| at.elapsed() < kept(found));
        let answer = holds.map(|(_, found)| found.clone());
        if fresh {
            return answer;
        }
        let since = k.looking.unwrap_or_else(Instant::now);
        if k.looking.is_none() {
            k.looking = Some(since);
            let (known, look, wake, address) = (self.known.clone(), self.look, self.wake.clone(), address.to_string());
            let looking = std::thread::Builder::new().name("own-key".into()).spawn(move || {
                let mut going = Going { known, wake, format, address, found: Err("the look for your own key broke off".into()) };
                going.found = look(format, &going.address, None, now);
            });
            if let Err(e) = looking {
                log::warn!("no thread to look for your own key on: {e}");
                (k.looking, k.found) = (None, Some((Instant::now(), Err(e.to_string()))));
            }
        }
        answer.or_else(|| (since.elapsed() >= self.lasts).then(|| Err("your own key wasn't found in time".to_string())))
    }
}

impl mailcraft_engine::cmd::encrypting::Sealer for DraftSealer {
    fn seal(&self, format: SignatureFormat, address: &str, entity: &[u8], now: i64) -> Result<Vec<u8>, NotSealed> {
        let key = self.key(format, address, now).ok_or(NotSealed::LookingUp)??;
        Ok(seal(format, entity, &[key], now, &mut random)?)
    }

    fn finds_own_key(&self, format: SignatureFormat, address: &str, now: i64) -> OwnKey {
        match self.key(format, address, now) {
            Some(Ok(_)) => OwnKey::Found,
            Some(Err(_)) => OwnKey::NotFound,
            None => OwnKey::LookingUp,
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The platform's credential store. Secrets never appear in an error's text or in `Debug` output.

use std::fmt;

/// The platform's credential store. Keys are `password:<address>` and `refresh:<address>`.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError>;
    fn delete(&self, key: &str);
    /// `get`, telling a store that couldn't be read from one that holds nothing under `key`. The
    /// default can't tell them apart (`Ok(None)` for both); a store that can, says so.
    fn read(&self, key: &str) -> Result<Option<String>, SecretError> {
        Ok(self.get(key))
    }
    /// `delete`, saying whether the store removed the entry. The default can't tell (`Ok` always);
    /// a store that can, says so.
    fn remove(&self, key: &str) -> Result<(), SecretError> {
        self.delete(key);
        Ok(())
    }
    /// Why the store itself couldn't be used the last time something was asked of it (none is
    /// running, or it is locked), as opposed to there being nothing kept under a key. Taking it
    /// clears it. (`get` may wait for the owner to unlock the store: the window never calls it
    /// itself, only a background thread does.)
    fn take_trouble(&self) -> Option<StoreTrouble> {
        None
    }
    /// `remove`, saying also whether anything was there: `Ok(false)` when the store finds nothing,
    /// which shows it is gone only while the whole store is open ([`Self::state`]).
    fn remove_found(&self, key: &str) -> Result<bool, SecretError> {
        let there = self.get(key).is_some();
        self.remove(key).map(|()| there)
    }
    /// What can be seen of the store now: asked without ever prompting the owner. A store that
    /// can't tell says it is open (and answers a question with its trouble when it isn't).
    fn state(&self) -> StoreState {
        StoreState::Open
    }
}

/// What can be seen of a credential store ([`SecretStore::state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreState {
    /// All of it: what isn't found isn't there.
    Open,
    /// A part of it is locked, and may hold what isn't found.
    PartlyShut,
    /// Nothing: it is locked.
    Shut,
    /// There is no store, or it doesn't answer.
    Unreachable,
}

/// Why a secret could not be kept. The text is ours and never carries the secret, a key or
/// anything a platform said (platform errors may echo what was being stored).
#[derive(Clone, PartialEq, Eq)]
pub enum SecretError {
    /// The store refused or failed to keep it.
    Refused,
    /// The secret is longer than the store can keep.
    TooLong,
    /// Some other reason, in our own words (a fixed phrase written here, never text the system
    /// returned, which may echo a secret); shown as it is.
    Other(&'static str),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretError::Refused => f.write_str("the system's credential store could not keep this sign-in"),
            SecretError::TooLong => f.write_str("it is too long for the system's credential store"),
            SecretError::Other(why) => f.write_str(why),
        }
    }
}

impl fmt::Debug for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretError::Refused => f.write_str("Refused"),
            SecretError::TooLong => f.write_str("TooLong"),
            SecretError::Other(_) => f.write_str("Other(..)"),
        }
    }
}

impl std::error::Error for SecretError {}

/// Why the system's credential store couldn't keep or give back a sign-in
/// ([`SecretStore::take_trouble`]). Then nothing is remembered between runs: the owner is asked
/// at each start, as on a system without a store, and is told why once a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreTrouble {
    /// No store answered: on Linux, no Secret Service (GNOME Keyring, KWallet) is running.
    Unavailable,
    /// The store is locked, or unlocking it was refused.
    Locked,
}

/// The name of a Microsoft account's secret of this kind (`password` or `refresh`): such an
/// account is kept in step through Graph, which goes to Microsoft alone, so its name holds the
/// address and nothing about servers. (A Microsoft-kind account that signs in with another
/// provider is not named so: [`secret_key`] binds that provider's settings in.)
pub fn microsoft_secret_key(kind: &str, address: &str) -> String {
    format!("{kind}:{}|graph", address.trim().to_ascii_lowercase())
}

/// What a DAV server's password is kept under in the credential store (`kind`: `dav-password`).
pub const DAV_PASSWORD: &str = "dav-password";

/// The name an account's DAV password for one origin is kept under in the credential store (#209):
/// bound to the account's address, to the origin it is sent to (scheme, host and port,
/// [`mailcraft_model::origin_of`]; the password for one origin is never borrowed for another, nor
/// is the account's mail password named here), to the user name it signs in with (the account's
/// address when none is given) and to the certificate it trusts besides the system's, when it does
/// (a password remembered for the server the system vouches for is never handed to a connection a
/// pin lets through). `None` when the account has no DAV settings or `origin` is none.
pub fn dav_secret_key(a: &mailcraft_model::Account, origin: &str) -> Option<String> {
    let dav = a.dav.as_ref()?;
    let origin = mailcraft_model::origin_of(origin)?;
    let address = a.email.trim().to_ascii_lowercase();
    // (The name keeps its case: a server may take "Ada" and "ada" for two users. The address,
    // which is the name when none is given, is not case-sensitive.)
    let user = match dav.username.trim() {
        "" => address.clone(),
        name => name.to_string(),
    };
    let pin = dav.trusted.trim().to_ascii_lowercase();
    Some(format!("{DAV_PASSWORD}:{address}|dav={origin}|user={user}|pin={pin}"))
}

/// Every name the account's DAV passwords may be kept under, one per origin its settings name:
/// for forgetting, never for reading.
pub fn dav_secret_keys(a: &mailcraft_model::Account) -> Vec<String> {
    a.dav.as_ref().into_iter().flat_map(|dav| dav.origins()).filter_map(|origin| dav_secret_key(a, &origin)).collect()
}

/// What the client secret of an account that signs in with an own identity provider is kept
/// under in the credential store (`kind`). Only such an account has one; it is never written
/// anywhere else ([`mailcraft_model::OAuth::has_secret`] says whether there is one).
pub const OAUTH_CLIENT: &str = "oauth-client";

/// The name secrets were kept under before they were bound to servers.
pub fn legacy_secret_key(kind: &str, address: &str) -> String {
    format!("{kind}:{}", address.trim().to_ascii_lowercase())
}

pub fn legacy_secret_key_for(kind: &str, account: &mailcraft_model::Account) -> Option<String> {
    (!matches!(account.kind, mailcraft_model::AccountKind::Exchange | mailcraft_model::AccountKind::Zimbra))
        .then(|| legacy_secret_key(kind, &account.email))
}

/// The name a host with no window keeps an IMAP account's `password`, or its outgoing server's own
/// (`smtp`), under: [`secret_key`], and the name the server knows the owner by, so that a password typed
/// for one user is never sent for another (#2804). What the session holds is held to it too
/// ([`crate::sync::SendReceive`]).
pub fn mail_password_key(kind: &str, a: &mailcraft_model::Account) -> String {
    let key = secret_key(kind, a);
    if kind != "password" || a.kind != mailcraft_model::AccountKind::Imap {
        // (An outgoing server's own names its user already.)
        return key;
    }
    format!("{key}|user={}", a.login().replace('%', "%25").replace('|', "%7C"))
}

/// The name the servers know the owner by, as one user of theirs: the address is the same one in
/// whatever case it is written, and any other name keeps its case (a server may take "Ada" and "ada"
/// for two).
pub fn user_of(a: &mailcraft_model::Account) -> String {
    let login = a.login();
    if login.eq_ignore_ascii_case(a.email.trim()) { login.to_ascii_lowercase() } else { login.to_string() }
}

/// The name the window keeps an account's secret of `kind` under: [`secret_key`], which for an IMAP
/// account's `password` and `refresh` says nothing of the user, and there [`user_of`] too. What was
/// kept for one user is then never found for another, whoever changed the name and whether or not
/// the store let go of the entry.
pub fn user_secret_key(kind: &str, a: &mailcraft_model::Account) -> String {
    match nameless_secret_key(kind, a) {
        Some(key) => format!("{key}|user={}", user_of(a).replace('%', "%25").replace('|', "%7C")),
        None => secret_key(kind, a),
    }
}

/// The name the window kept it under before the user was part of it; `None` where the name is as it was.
pub fn nameless_secret_key(kind: &str, a: &mailcraft_model::Account) -> Option<String> {
    use mailcraft_model::AccountKind::{Exchange, Jmap, Microsoft, Zimbra};
    (matches!(kind, "password" | "refresh") && !matches!(a.kind, Exchange | Jmap | Microsoft | Zimbra)).then(|| secret_key(kind, a))
}

/// The name an account's secret of `kind` (`password`, `refresh` or `smtp`) is kept under in the
/// credential store: bound to the address and to the server it is for, so that a secret remembered
/// for one server is never handed to another. (`smtp` is the outgoing server's own password,
/// #1089; it is also bound to the name that server knows the owner by.)
pub fn secret_key(kind: &str, a: &mailcraft_model::Account) -> String {
    let address = a.email.trim().to_ascii_lowercase();
    let server = |s: &Option<mailcraft_model::Server>| match s {
        Some(s) => format!("{}:{}", s.host.trim().to_ascii_lowercase(), s.port),
        None => "none".to_string(),
    };
    if a.kind == mailcraft_model::AccountKind::Microsoft {
        // (By its address alone only while it signs in with Microsoft. One that names another
        // provider, as a mailbox file may, is bound to that provider's settings as an IMAP
        // account's is: it never finds the owner's remembered Microsoft sign-in, which removing it
        // would otherwise hand to the revocation address the file gives.)
        let base = microsoft_secret_key(kind, &address);
        match a.oauth.as_ref().filter(|o| o.provider != mailcraft_model::OAuthProvider::Microsoft) {
            Some(oauth) => format!("{base}|oauth={}", oauth.binding()),
            None => base,
        }
    } else if a.kind == mailcraft_model::AccountKind::Jmap {
        // (Its whole session address: another one, on the same server or not, is another server;
        // and a bearer token is no password.)
        let (session, bearer) = a.jmap.as_ref().map_or(("none", false), |j| (j.session.trim(), j.bearer));
        format!("{kind}:{address}|jmap={session}|bearer={bearer}")
    } else if a.kind == mailcraft_model::AccountKind::Exchange {
        // (Its whole EWS address: another one, on the same server or not, is another server;
        // the user name it signs in with: a password is for one name; and the certificate it
        // trusts besides the system's, when it does: a password remembered for the server the
        // system vouches for is never handed to a connection that a pin lets through, AU3-02.)
        let url = a.ews.as_ref().map_or("none", |e| e.url.trim());
        let user = a.ews.as_ref().map_or_else(String::new, |e| e.username.trim().to_ascii_lowercase());
        match a.ews.as_ref().map(|e| e.trusted.trim().to_ascii_lowercase()).filter(|pin| !pin.is_empty()) {
            Some(pin) => format!("{kind}:{address}|ews={url}|user={user}|pin={pin}"),
            None => format!("{kind}:{address}|ews={url}|user={user}"),
        }
    } else if a.kind == mailcraft_model::AccountKind::Zimbra {
        // (As an Exchange server account's: its whole address, the user name it signs in with,
        // and the certificate it trusts besides the system's, when it does. A user name may carry
        // `|` itself: quoted, so that a name of `a|pin=x` never reads as the key of another's.)
        let esc = |s: &str| s.replace('%', "%25").replace('|', "%7C");
        // (The address as one server is named, whatever the case or a port its scheme goes to
        // anyway: an edit that names the same server keeps the password, #2427.)
        let url = a.zimbra.as_ref().map_or("none".to_string(), |z| esc(&z.server_key()));
        let user = a.zimbra.as_ref().map_or_else(String::new, |z| esc(&z.username.trim().to_ascii_lowercase()));
        match a.zimbra.as_ref().map(|z| z.trusted.trim().to_ascii_lowercase()).filter(|pin| !pin.is_empty()) {
            Some(pin) => format!("{kind}:{address}|zimbra-v2={url}|user={user}|pin={pin}"),
            None => format!("{kind}:{address}|zimbra-v2={url}|user={user}"),
        }
    } else if kind == "smtp" {
        // The outgoing server's own password (#1089), bound to that server and to the name it
        // knows the owner by: one kept for another server or another name is never sent.
        let esc = |s: &str| s.replace('%', "%25").replace('|', "%7C");
        // (No name of its own, no outgoing password. The name the incoming server uses is not part
        // of this key: an outgoing server with a sign-in of its own keeps its password when only
        // that one changes.)
        let user = if a.outgoing_own_sign_in { esc(&a.outgoing_login().trim().to_ascii_lowercase()) } else { String::new() };
        format!("smtp:{address}|imap={}|smtp={}|user={user}", server(&a.incoming), server(&a.outgoing))
    } else {
        let base = format!("{kind}:{address}|imap={}|smtp={}", server(&a.incoming), server(&a.outgoing));
        // (An own identity provider's sign-in is also bound to the provider, its token address
        // and the client: a changed setting, whoever made it, finds nothing remembered and needs
        // a fresh sign-in on the provider's page, so that no remembered token goes anywhere new.)
        match a.oauth.as_ref().filter(|o| o.provider == mailcraft_model::OAuthProvider::Custom) {
            Some(oauth) => format!("{base}|oauth={}", oauth.binding()),
            None => base,
        }
    }
}

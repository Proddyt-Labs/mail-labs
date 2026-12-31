// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Signing in to a DAV server with a user name and a password: Basic (RFC 7617) when the server
//! offers it, else Digest (RFC 7616, #3373), which some servers offer alone (Baïkal).
//!
//! Digest is answered with MD5 and `qop=auth`, what those servers ask for. MD5 is weak, but the
//! password isn't sent, and the connection is encrypted as for Basic. An `MD5-sess`, `SHA-256` or
//! `auth-int` challenge, and one without a `qop` (RFC 2069), is not answered.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use md5::{Digest as _, Md5};

use crate::href::Origin;
use crate::http::{CredentialError, HttpResponse, Method, Secret};
use crate::status;

/// The longest realm, nonce or opaque value of a challenge that is answered: each goes back with
/// every request.
const MAX_VALUE: usize = 1_024;

/// The owner's user name and password, and how they answer a server's challenge. Nothing of them
/// is shown in `Debug` output.
#[derive(Clone)]
pub struct Login {
    user: String,
    password: String,
    basic: Secret,
    cnonce: String,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Login(<redacted>)")
    }
}

impl Login {
    /// `user` and `password`, with `random` bytes of the host's for Digest's client nonce. A `:` in
    /// the user name is refused, as neither way of signing in can carry one.
    pub fn new(user: &str, password: &str, random: [u8; 16]) -> Result<Self, CredentialError> {
        Ok(Self { user: user.into(), password: password.into(), basic: Secret::basic(user, password)?, cnonce: hex(&random) })
    }

    /// Whether any user name and password can answer this 401 of `origin`.
    pub fn can_answer(response: &HttpResponse, origin: &Origin) -> bool {
        status::basic_may_answer(response, origin) || Asked::all(response).next().is_some()
    }

    /// What answers this 401 of `origin`: Basic when it may ([`status::basic_may_answer`]), else
    /// Digest when it is offered in a way that is known here. Whether the password may be used for
    /// the host at all is not said here.
    pub fn answer(&self, response: &HttpResponse, origin: &Origin) -> Option<Auth> {
        if status::basic_may_answer(response, origin) {
            return Some(self.basic.clone().into());
        }
        let asked = Asked::all(response).next()?;
        Some(Auth(Way::Digest(Arc::new(Digest { asked, login: self.clone(), count: AtomicU32::new(0) }))))
    }
}

/// What signs the requests to one origin in.
#[derive(Clone)]
pub struct Auth(Way);

#[derive(Clone)]
enum Way {
    Basic(Secret),
    Digest(Arc<Digest>),
}

impl From<Secret> for Auth {
    fn from(secret: Secret) -> Self {
        Self(Way::Basic(secret))
    }
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Auth(<redacted>)")
    }
}

impl PartialEq for Auth {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Way::Basic(a), Way::Basic(b)) => a == b,
            (Way::Digest(a), Way::Digest(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl Eq for Auth {}

impl Auth {
    /// The `Authorization` value for one request of `method` to `target` (the path and the query,
    /// as they are sent). With Digest each request has its own, so it is asked for once for each.
    pub(crate) fn value(&self, method: Method, target: &str) -> Secret {
        match &self.0 {
            Way::Basic(secret) => secret.clone(),
            Way::Digest(digest) => digest.value(method, target),
        }
    }

    /// What signs in after this 401 to a request that was signed in with `self`: the server took
    /// the password but not its own old nonce any more (`stale=true`), and gave a new one. None
    /// when the password was refused, or the nonce is no other one.
    pub fn renewed(&self, response: &HttpResponse) -> Option<Auth> {
        let Way::Digest(old) = &self.0 else { return None };
        let asked = Asked::all(response).find(|a| a.stale && a.realm == old.asked.realm && a.nonce != old.asked.nonce)?;
        Some(Auth(Way::Digest(Arc::new(Digest { asked, login: old.login.clone(), count: AtomicU32::new(0) }))))
    }

    /// Whether this 401 to a request signed in with `self` says that the nonce was too old, and so
    /// nothing against the password. (Also when the new one can't be used.)
    pub fn too_old(&self, response: &HttpResponse) -> bool {
        matches!(self.0, Way::Digest(_)) && response.headers_named("www-authenticate").flat_map(challenges).any(|c| c.is_digest() && c.stale())
    }
}

/// A Digest challenge being answered.
struct Digest {
    asked: Asked,
    login: Login,
    /// The requests signed with this nonce so far.
    count: AtomicU32,
}

impl Digest {
    fn value(&self, method: Method, target: &str) -> Secret {
        let count = self.count.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let (Login { user, password, cnonce, .. }, Asked { realm, nonce, .. }) = (&self.login, &self.asked);
        let who = md5(&format!("{user}:{realm}:{password}"));
        let what = md5(&format!("{}:{target}", method.as_str()));
        let response = md5(&format!("{who}:{nonce}:{count:08x}:{cnonce}:auth:{what}"));
        let mut out = format!(
            "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", response=\"{response}\", qop=auth, nc={count:08x}, cnonce=\"{cnonce}\"",
            quoted(user),
            quoted(realm),
            quoted(nonce),
            quoted(target),
        );
        if let Some(opaque) = &self.asked.opaque {
            out.push_str(&format!(", opaque=\"{}\"", quoted(opaque)));
        }
        if self.asked.named {
            out.push_str(", algorithm=MD5");
        }
        Secret::new(&out)
    }
}

/// What a Digest challenge says.
struct Asked {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    /// It names the algorithm (MD5), so the answer does too.
    named: bool,
    stale: bool,
}

impl Asked {
    /// The Digest challenges of `response` that are answered here.
    fn all(response: &HttpResponse) -> impl Iterator<Item = Self> {
        response.headers_named("www-authenticate").flat_map(challenges).filter_map(|c| Self::read(&c))
    }

    /// Reads `challenge` when it is a Digest one that is answered here (see the [module](self)).
    fn read(challenge: &Challenge) -> Option<Self> {
        if !challenge.is_digest() {
            return None;
        }
        let get = |name: &str| challenge.get(name).map(str::to_owned);
        let algorithm = get("algorithm");
        let known = algorithm.as_ref().is_none_or(|a| a.eq_ignore_ascii_case("md5"));
        let auth = get("qop")?.split(',').any(|q| q.trim().eq_ignore_ascii_case("auth"));
        let asked = Self { realm: get("realm")?, nonce: get("nonce")?, opaque: get("opaque"), named: algorithm.is_some(), stale: challenge.stale() };
        // (U+FFFD: it was no UTF-8, and what is made with it would look like a wrong password.)
        let fits = |v: &str| v.len() <= MAX_VALUE && !v.chars().any(|c| c.is_control() || c == char::REPLACEMENT_CHARACTER);
        (known && auth && !asked.nonce.is_empty() && fits(&asked.realm) && fits(&asked.nonce) && asked.opaque.as_deref().is_none_or(fits))
            .then_some(asked)
    }
}

/// One challenge of a `WWW-Authenticate` value: its scheme and its parameters.
#[derive(Default)]
pub(crate) struct Challenge {
    scheme: String,
    pub(crate) params: Vec<(String, String)>,
}

impl Challenge {
    pub(crate) fn is_digest(&self) -> bool {
        self.scheme.eq_ignore_ascii_case("digest")
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(have, _)| have.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    fn stale(&self) -> bool {
        self.get("stale").is_some_and(|s| s.eq_ignore_ascii_case("true"))
    }
}

/// The challenges of one `WWW-Authenticate` value (RFC 9110 §11.6.1): a word followed by `=` is a
/// parameter of the scheme before it, any other word a scheme.
pub(crate) fn challenges(value: &str) -> Vec<Challenge> {
    let word = |c: &char| !c.is_whitespace() && !matches!(c, ',' | '=' | '"');
    let mut out: Vec<Challenge> = Vec::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.peek() {
        if !word(c) {
            chars.next();
            continue;
        }
        let name: String = std::iter::from_fn(|| chars.next_if(word)).collect();
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.next_if_eq(&'=').is_none() {
            out.push(Challenge { scheme: name, params: Vec::new() });
            continue;
        }
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let text: String = if chars.next_if_eq(&'"').is_some() {
            std::iter::from_fn(|| match chars.next()? {
                '"' => None,
                '\\' => chars.next(),
                c => Some(c),
            })
            .collect()
        } else {
            std::iter::from_fn(|| chars.next_if(word)).collect()
        };
        if let Some(challenge) = out.last_mut() {
            challenge.params.push((name, text));
        }
    }
    out
}

/// `text` as the inside of a quoted string (RFC 9110 §5.6.4).
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub(crate) fn md5(text: &str) -> String {
    hex(&Md5::digest(text.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;

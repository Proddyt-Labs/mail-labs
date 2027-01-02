// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! **A sign-in a server turned away without saying the password is wrong** (#2804): the password is
//! kept, and until the server lets it in what nobody asked for waits before showing it again, longer
//! each time, so that the account isn't locked. One for each of an account's servers, kept with the
//! mailbox: the wait outlives the process. No secret is in it. Any protocol with a password can use
//! it; the engine's `sync_driver::sign_in` notes it and asks it.

use serde::{Deserialize, Serialize};

use crate::Account;
use crate::sync::SignInNo;

/// How long the first wait is, in seconds; each after it is twice as long. Servers lock an account
/// after a handful of tries within minutes.
pub const FIRST_WAIT: i64 = 300;
/// The one before those when the server gave a reason that isn't the password, or the connection was
/// cut off or timed out: a passing one costs a minute, one that comes again what any no does.
const PASSING_WAIT: i64 = 60;
/// The longest wait: when the password may be the reason.
pub const MOST_WAIT: i64 = 4 * 3600;
/// The longest for an outgoing server, whose owner waits for mail to go, and for one that is busy.
pub const MOST_WAIT_SHORT: i64 = 1800;
/// The most of a server's words that is kept.
const MOST_SAID: usize = 400;

/// What one of an account's servers said to its password, and when it may be shown again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SignInWait {
    /// The outgoing server's, else the incoming one's.
    pub outgoing: bool,
    /// The server and the name it was asked with ([`Account::sign_in_server`]): once either changes,
    /// this is about nothing.
    pub server: String,
    /// What went wrong, in the server's words, for the owner.
    pub said: String,
    /// The password may be the reason: the owner is asked for it.
    pub ask: bool,
    /// How many times in a row.
    pub tries: u32,
    /// When it last said so, and until when nothing shows it the password by itself (Unix seconds).
    pub since: i64,
    pub until: i64,
}

/// How long the wait is after `tries` before it, `most` at most.
pub fn wait_after(tries: u32, most: i64) -> i64 {
    FIRST_WAIT.saturating_mul(1 << tries.min(10)).min(most)
}

/// The waits of an account read from a file, which can say anything: the owner is shown their words.
pub(crate) fn read<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<SignInWait>, D::Error> {
    let mut waits: Vec<SignInWait> = crate::sync::lenient_list(from)?;
    waits.truncate(2);
    for w in &mut waits {
        w.said = mailcraft_names::shown(&w.said, MOST_SAID);
    }
    Ok(waits)
}

impl SignInWait {
    /// Whether it still holds at `now`. (A clock set back ends it: a wait that begins later than now
    /// was measured with another clock, and holds nobody up.)
    fn holds(&self, now: i64) -> bool {
        self.since <= now && now < self.until && self.until.saturating_sub(self.since) <= MOST_WAIT
    }
}

impl Account {
    /// Whether the account's mail servers are shown a password, and no token.
    pub fn signs_in_with_password(&self) -> bool {
        self.oauth.is_none() && self.goa.is_none()
    }

    /// The incoming server, or the `outgoing` one, and the name it knows the owner by.
    pub fn sign_in_server(&self, outgoing: bool) -> String {
        let (server, login) = if outgoing { (&self.outgoing, self.outgoing_login()) } else { (&self.incoming, self.login()) };
        server.as_ref().map_or_else(String::new, |s| format!("{}:{} {login}", s.host.trim().to_ascii_lowercase(), s.port))
    }

    /// What the incoming server, or the `outgoing` one, last said to the password, while it hasn't
    /// let it in since.
    pub fn sign_in_trouble(&self, outgoing: bool) -> Option<&SignInWait> {
        let wait = self.sign_in_waits.iter().find(|w| w.outgoing == outgoing);
        wait.filter(|_| self.signs_in_with_password()).filter(|w| w.server == self.sign_in_server(outgoing))
    }

    /// Whether nothing that starts by itself may show that server the password at `now`.
    pub fn sign_in_waits_at(&self, outgoing: bool, now: i64) -> bool {
        self.sign_in_trouble(outgoing).is_some_and(|w| w.holds(now))
    }

    /// The server turned the password away again, saying `no`.
    pub fn note_sign_in_no(&mut self, outgoing: bool, no: &SignInNo, now: i64) {
        let before = self.sign_in_trouble(outgoing);
        let tries = before.map_or(0, |w| w.tries);
        let most = if outgoing || !no.ask { MOST_WAIT_SHORT } else { MOST_WAIT };
        let wait = SignInWait {
            outgoing,
            server: self.sign_in_server(outgoing),
            said: mailcraft_names::shown(&no.said, MOST_SAID),
            ask: no.ask,
            tries: tries.saturating_add(1),
            since: now,
            until: now.saturating_add(if no.ask {
                wait_after(tries, most)
            } else {
                tries.checked_sub(1).map_or(PASSING_WAIT, |tries| wait_after(tries, most))
            }),
        };
        self.end_sign_in_wait(outgoing);
        self.sign_in_waits.push(wait);
    }

    /// The server let the password in, or it is another password now: nothing waits any more.
    /// Whether anything did.
    pub fn end_sign_in_wait(&mut self, outgoing: bool) -> bool {
        let before = self.sign_in_waits.len();
        self.sign_in_waits.retain(|w| w.outgoing != outgoing);
        self.sign_in_waits.len() != before
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which sign-ins an Exchange server took since the program started, and so when a refusal is
//! worth one more try (#2325).
//!
//! Behind a load balancer one of several servers may answer 401 to a password that the others take.
//! Taken for a wrong password, that one answer has the window forget it and ask. So a refusal of a
//! sign-in this server took before is tried once more, on a new connection, before it counts.
//!
//! **Nobody is locked out by it.** Directories lock an account after a few refusals in a row, and a
//! sign-in that is taken sets their count back:
//! - A password that was never taken, or was refused since, is never tried again. A changed one is
//!   another password here, and starts with nothing.
//! - A password that really is refused now goes out once more than it did, in all: every run of every
//!   account with the same server, user name and password shares that one try. A run refused while
//!   another tries, or by an answer older than that try, forgets nothing, and before it sends anything
//!   more it looks at how the try ended ([`Waiting`]). The password was taken: it goes on. It was
//!   turned down: that is its answer too, and nothing is sent. The try is still under way, or came
//!   to nothing (no connection, no answer): it sends nothing, and ends as one that couldn't reach
//!   the server. So does the run that made a try that came to nothing.
//! - That holds for the account's next run as well, until it was told of a refusal
//!   ([`Waiting::told`]). After a try that came to nothing, the first request of the next run of any
//!   of them is sent, and what it is answered holds for all of them.
//! - A download that waits for its place when the password is turned down sends nothing once it has one
//!   ([`SignIns::turned_down_since`]), whoever was told of that refusal.
//! - The next try needs a sign-in taken after the last one, and after every refusal since: what the
//!   last try itself was answered will do, unless another run was refused meanwhile. A request
//!   is taken when its answer begins, however long the rest is in coming. With Basic, a server may
//!   take a sign-in from memory without asking its directory, so there it is
//!   [`MOST_BASIC_TRIES`] in half an hour too, whatever was taken in between.
//! - It never goes where the sign-in wasn't taken: another server, another address of this one, or
//!   one that shows another certificate than the connection did that the sign-in was taken on.
//!
//! What is kept is a number made of the server, the user name and the password with a key of this run
//! of the program, in memory alone: neither the password nor the name can be read from it, and
//! nothing here can be printed.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often one password sent with Basic is tried once more in [`BASIC_WINDOW`]: with the refusal
/// that then counts, three refusals at most.
const MOST_BASIC_TRIES: usize = 2;
const BASIC_WINDOW: Duration = Duration::from_secs(30 * 60);

/// The most sign-ins kept, and addresses for each: far more than anybody has.
const MOST_KNOWN: usize = 256;
const MOST_ADDRESSES: usize = 16;
/// The most accounts kept that wait to hear of one sign-in.
const MOST_WAITING: usize = 64;

/// The sign-ins of this run of the program.
pub(crate) fn of_this_run() -> Arc<SignIns> {
    static KNOWN: LazyLock<Arc<SignIns>> = LazyLock::new(Arc::default);
    KNOWN.clone()
}

/// One request with a sign-in, as it goes out.
#[derive(Clone)]
pub(crate) struct Asked {
    /// The server, the user name and the password.
    sign_in: u64,
    /// The address on that server.
    address: String,
    /// What had happened when it went: what comes back says nothing of anything later.
    began: u64,
}

/// What a refusal is.
pub(crate) enum Refusal {
    /// The password was turned down.
    Counts,
    /// It says nothing: another run is trying, or has tried since this one asked.
    Unclear,
    /// To be tried once more, by whoever holds this.
    TryOnce(Trial),
}

#[derive(Default)]
struct Known {
    /// Taken since it was last tried once more or refused.
    good: bool,
    /// Where it was taken, and the certificate shown there.
    addresses: Vec<(String, Vec<u8>)>,
    /// It is being tried once more.
    trying: bool,
    /// When the last such try was over without a refusal, and when the last refusal came that no
    /// try followed.
    tried: u64,
    refused: u64,
    /// The tries with Basic in the last half hour.
    basic: Vec<Instant>,
    /// When the last try began, when the sign-in was last taken, and when it was last turned down
    /// (a refusal that counts).
    began: u64,
    taken: u64,
    turned_down: u64,
    /// The accounts that wait to hear how a try ended, and when that one began.
    waiting: Vec<(u64, u64)>,
}

impl Known {
    /// It was taken at `address`, where `certificate` was shown.
    fn shown(&mut self, address: &str, certificate: &[u8]) {
        if let Some((_, shown)) = self.addresses.iter_mut().find(|(known, _)| known == address) {
            if shown != certificate {
                *shown = certificate.to_vec();
            }
        } else if self.addresses.len() < MOST_ADDRESSES {
            self.addresses.push((address.to_owned(), certificate.to_vec()));
        }
    }
}

#[derive(Default)]
struct Kept {
    /// Goes up with everything that is over.
    now: u64,
    known: HashMap<u64, Known>,
}

impl Kept {
    fn next(&mut self) -> u64 {
        self.now = self.now.saturating_add(1);
        self.now
    }
}

#[derive(Default)]
pub(crate) struct SignIns {
    key: RandomState,
    kept: Mutex<Kept>,
}

impl SignIns {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A request to `url` with `authorization` (the Basic credential: the user name and the password,
    /// however the server is signed in to) is about to go.
    pub(crate) fn asking(&self, url: &str, authorization: &str) -> Asked {
        // (No request goes to an address that isn't one.)
        let (server, address) = mailcraft_net::https::server_and_path(url).unwrap_or_else(|| (url.to_owned(), String::new()));
        Asked { sign_in: self.key.hash_one((server, authorization)), address: address.to_ascii_lowercase(), began: self.kept().now }
    }

    /// How much has happened up to now, for [`SignIns::turned_down_since`].
    pub(crate) fn now(&self) -> u64 {
        self.kept().now
    }

    /// Whether the password of `asked` was turned down after `began` ([`SignIns::now`]) and not
    /// taken since.
    pub(crate) fn turned_down_since(&self, asked: &Asked, began: u64) -> bool {
        self.kept().known.get(&asked.sign_in).is_some_and(|known| known.turned_down > began.max(known.taken))
    }

    /// Whether the sign-in of `asked` is being tried once more just now.
    #[cfg(test)]
    pub(crate) fn is_trying(&self, asked: &Asked) -> bool {
        self.kept().known.get(&asked.sign_in).is_some_and(|known| known.trying)
    }

    /// The server took the sign-in of `asked`, showing `certificate`.
    pub(crate) fn taken(&self, asked: &Asked, certificate: &[u8]) {
        let mut kept = self.kept();
        let now = kept.now.saturating_add(1);
        if !kept.known.contains_key(&asked.sign_in) && kept.known.len() >= MOST_KNOWN {
            return;
        }
        let known = kept.known.entry(asked.sign_in).or_default();
        // (Older than the last refusal or try: it says nothing of the password since.)
        if known.trying || asked.began < known.refused.max(known.tried) {
            return;
        }
        known.good = true;
        known.taken = now;
        known.waiting.clear();
        known.shown(&asked.address, certificate);
        kept.now = now;
    }

    /// The server, showing `certificate` (none: unknown), refused the sign-in of `asked`, sent with
    /// Basic or not. `at` is the time.
    pub(crate) fn refused(self: &Arc<Self>, asked: &Asked, certificate: Option<&[u8]>, basic: bool, at: Instant) -> Refusal {
        let mut kept = self.kept();
        let now = kept.now.saturating_add(1);
        let Some(known) = kept.known.get_mut(&asked.sign_in) else { return Refusal::Counts };
        // (An address it was never taken at says nothing of the others.)
        let shown = known.addresses.iter().find(|(address, _)| *address == asked.address).map(|(_, shown)| shown.clone());
        if known.trying || asked.began < known.tried {
            // (One more refusal at the directory all the same: no other try before the sign-in is
            // taken again.)
            if shown.is_some() {
                known.good = false;
                known.refused = now;
                kept.now = now;
            }
            return Refusal::Unclear;
        }
        let Some(shown) = shown else { return Refusal::Counts };
        let same = certificate == Some(shown.as_slice());
        known.basic.retain(|tried| at.saturating_duration_since(*tried) < BASIC_WINDOW);
        if !known.good || !same || (basic && known.basic.len() >= MOST_BASIC_TRIES) {
            known.good = false;
            (known.refused, known.turned_down) = (now, now);
            kept.now = now;
            return Refusal::Counts;
        }
        known.good = false;
        known.trying = true;
        if basic {
            known.basic.push(at);
        }
        known.began = now.saturating_sub(1);
        let began = known.began;
        drop(kept);
        Refusal::TryOnce(Trial { known: self.clone(), asked: asked.clone(), certificate: shown, began, became: Became::Nothing })
    }

    /// `asked`, of `account`, waits to hear how the last try of its sign-in ends: when that began.
    fn wait(&self, asked: &Asked, account: Option<u64>) -> Option<u64> {
        let mut kept = self.kept();
        let known = kept.known.get_mut(&asked.sign_in)?;
        let began = known.began;
        // (Taken since: the account's next run has nothing to hear.)
        if let Some(account) = account.filter(|_| known.taken <= began) {
            known.waiting.retain(|(other, _)| *other != account);
            if known.waiting.len() < MOST_WAITING {
                known.waiting.push((account, began));
            }
        }
        Some(began)
    }

    /// Since when `account` waits to hear of the sign-in of `asked`, if it does.
    fn waits(&self, asked: &Asked, account: u64) -> Option<u64> {
        self.kept().known.get(&asked.sign_in)?.waiting.iter().find(|(other, _)| *other == account).map(|(_, since)| *since)
    }

    /// What goes for `asked`, which waits to hear of a try that began at `since`. With `settles` it
    /// may be the one that is sent when that try came to nothing.
    fn next(self: &Arc<Self>, asked: &Asked, since: u64, settles: bool) -> Next {
        let mut kept = self.kept();
        let now = kept.now;
        let Some(known) = kept.known.get_mut(&asked.sign_in) else { return Next::Send };
        if known.trying {
            return Next::Wait;
        }
        if known.taken > since.max(known.turned_down) {
            return Next::Send;
        }
        if known.turned_down > since {
            return Next::TurnedDown;
        }
        // (An address the sign-in was never taken at would settle nothing for the others.)
        let shown = known.addresses.iter().find(|(address, _)| *address == asked.address).filter(|_| settles);
        let Some((_, shown)) = shown else { return Next::Wait };
        let certificate = shown.clone();
        (known.trying, known.good, known.began) = (true, false, now);
        drop(kept);
        Next::Settle(Trial { known: self.clone(), asked: asked.clone(), certificate, began: now, became: Became::Nothing })
    }
}

/// What goes for a request ([`Waiting::next`]).
pub(crate) enum Next {
    /// It is sent.
    Send,
    /// It is sent, and what it is answered holds for everybody who waits.
    Settle(Trial),
    /// The password was turned down meanwhile: that is the answer, and nothing is sent.
    TurnedDown,
    /// Nobody knows yet whether the password is right: nothing is sent.
    Wait,
}

/// What one run, or the watch, of an account waits to hear, once its sign-in was refused and that
/// did not count: how the one more try ended. (Not whether a refusal is worth a try again, which
/// may stay "no" for long after a try that was taken.)
#[derive(Default)]
pub(crate) struct Waiting {
    /// Whose it is; none for an account that isn't set up yet.
    account: Option<u64>,
    /// The sign-in of the first request, once there was one.
    begun: Option<u64>,
    /// The sign-in, and when the try began.
    since: Option<(u64, u64)>,
}

impl Waiting {
    pub(crate) fn of(account: u64) -> Self {
        Self { account: Some(account), ..Self::default() }
    }

    /// `asked` was refused, which didn't count or is about to be tried once more.
    pub(crate) fn begin(&mut self, known: &SignIns, asked: &Asked) {
        self.since = known.wait(asked, self.account).map(|since| (asked.sign_in, since));
    }

    /// What goes for `asked`, before anything of it is sent. The first request looks at what an
    /// earlier run of the account waited for, and is the only one that may settle it.
    pub(crate) fn next(&mut self, known: &Arc<SignIns>, asked: &Asked) -> Next {
        let first = self.begun.is_none();
        self.begun.get_or_insert(asked.sign_in);
        if let Some(account) = self.account.filter(|_| first) {
            self.since = known.waits(asked, account).map(|since| (asked.sign_in, since));
        }
        let Some((_, since)) = self.since.filter(|(sign_in, _)| *sign_in == asked.sign_in) else { return Next::Send };
        let next = known.next(asked, since, first);
        if matches!(next, Next::Send) {
            self.since = None;
        }
        next
    }

    /// The owner of the account is told that this password was turned down, and asked for it: what
    /// is typed then, the same one too, is sent.
    pub(crate) fn told(&self, known: &SignIns) {
        let Some(sign_in) = self.begun else { return };
        if let Some(known) = known.kept().known.get_mut(&sign_in) {
            known.waiting.retain(|(other, _)| Some(*other) != self.account);
        }
    }
}

/// What became of the one more try.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Became {
    /// No answer, or one that says nothing of the password.
    Nothing,
    Taken,
    Refused,
}

/// The one more try of a sign-in. It is over when this is dropped, whatever became of it, and what
/// did is noted in the same step: nobody else's answer comes between.
pub(crate) struct Trial {
    known: Arc<SignIns>,
    asked: Asked,
    /// The certificate the server showed when it took the sign-in.
    certificate: Vec<u8>,
    /// What had happened when it began.
    began: u64,
    became: Became,
}

impl Trial {
    /// Whether `certificate` is the one the server showed when it took the sign-in.
    pub(crate) fn same_server(&self, certificate: Option<&[u8]>) -> bool {
        certificate == Some(self.certificate.as_slice())
    }

    /// The server refused it again: the password was turned down.
    pub(crate) fn refused(mut self) {
        self.became = Became::Refused;
    }

    /// The server, showing `certificate` (none: unknown), took it: the next refusal is worth a try
    /// again, unless there was one meanwhile.
    pub(crate) fn taken(mut self, certificate: Option<&[u8]>) {
        self.became = Became::Taken;
        if let Some(certificate) = certificate {
            self.certificate = certificate.to_vec();
        }
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        let mut kept = self.known.kept();
        let now = kept.next();
        if let Some(known) = kept.known.get_mut(&self.asked.sign_in) {
            known.trying = false;
            if self.became == Became::Refused {
                (known.refused, known.turned_down) = (now, now);
            } else {
                known.tried = now;
                if self.became == Became::Taken {
                    known.taken = now;
                    known.waiting.clear();
                    known.shown(&self.asked.address, &self.certificate);
                }
                known.good = self.became == Became::Taken && known.refused <= self.began;
            }
        }
    }
}

#[cfg(test)]
#[path = "ews_known_sign_in_tests.rs"]
mod tests;

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Send/Receive run of an account kept in step over IMAP and SMTP (#2804): what a run is told
//! ([`ImapJob`], plain data that builds for the browser), the run itself ([`run`], native only), and
//! what its answer says of the sign-in it went with ([`sign_in_refused`], [`Verdict`]), which the
//! desktop's window and a host with no window ([`crate::sync::SendReceive`]) read the same way.
//!
//! An account signs in with a password or with an access token of its provider's
//! ([`mailcraft_model::Account::oauth`]): [`Credential`] is either. What the engine asks and takes
//! in (`sync_request`, `apply_sync_parts`) is the same for both.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::SyncSender;

use mailcraft_engine::cmd::account::SyncTotals;
use mailcraft_model::Id;
use mailcraft_model::secret::Secret;
use mailcraft_model::sync::{SyncRequest, SyncResult};

use crate::fetch::{Access, Renewal};

/// What an account signs in to its mail servers with. Never in `Debug` output.
pub enum Credential {
    /// Its password, and the outgoing server's own where the account has one
    /// ([`mailcraft_model::Account::outgoing_own_sign_in`]).
    Password { incoming: Secret, outgoing: Option<Secret> },
    /// The provider's access token: one that is still good, or one to be renewed on the job's
    /// thread from the account's refresh token.
    Token(Access),
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credential::Password { .. } => f.write_str("Credential::Password"),
            Credential::Token(access) => f.debug_tuple("Credential::Token").field(access).finish(),
        }
    }
}

/// A run to do. The credential goes into the request on the job's thread.
#[derive(Debug)]
pub struct ImapJob {
    pub request: SyncRequest,
    pub credential: Credential,
    /// Where the run's answer goes, piece by piece; the last one isn't `partial`.
    pub pieces: SyncSender<SyncResult>,
    pub cancel: Arc<AtomicBool>,
}

/// What a run came to, beside the pieces it handed over.
#[derive(Debug, Default)]
pub struct ImapAnswer {
    pub account: Id,
    /// What getting an access token came to (nothing for a password).
    pub renewal: Renewal,
}

/// Whether `piece` says that a server refused the sign-in the run went with.
pub fn sign_in_refused(piece: &SyncResult) -> bool {
    piece.auth_refused.unwrap_or_else(|| {
        piece.errors.iter().any(|e| {
            let e = e.to_lowercase();
            // Microsoft's word for a token that ran out during the run.
            e.contains("sign-in") || e.contains("sign in") || e.contains("accesstokenexpired")
        })
    })
}

/// What a run that is over says of the secrets it went with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The run went through with the account's password (or token): worth remembering.
    pub keep: bool,
    /// The account's password or token was refused: it is forgotten, so that it is asked for (or
    /// renewed) and never tried again by itself.
    pub forget: bool,
    /// The outgoing server took its own password (#1089).
    pub keep_outgoing: bool,
    /// The outgoing server refused its own password.
    pub forget_outgoing: bool,
}

impl Verdict {
    /// The verdict of a run whose pieces added up to `totals`, `refused` being whether any of them
    /// said so ([`sign_in_refused`]). With an outgoing sign-in of its own (`own_outgoing`) the run's
    /// refusal is the incoming server's alone, so both are forgotten when both refused; otherwise
    /// an outgoing refusal never forgets the account's password.
    pub fn of(refused: bool, totals: &SyncTotals, own_outgoing: bool) -> Verdict {
        let forget_outgoing = totals.smtp_auth_refused == Some(true);
        Verdict {
            // (A run called off may have been before it signed in, and proves nothing.)
            keep: !refused && totals.errors.is_empty() && !totals.stopped,
            forget: refused && (!forget_outgoing || own_outgoing),
            keep_outgoing: totals.smtp_signed_in == Some(true) && !forget_outgoing,
            forget_outgoing,
        }
    }
}

/// Do the run over the network: the token is renewed first where it must be, and a token that is
/// somebody else's ends the run before anything goes.
#[cfg(not(target_arch = "wasm32"))]
pub fn run(job: ImapJob) -> ImapAnswer {
    run_renewing(job, &mailcraft_net::oauth::refresh)
}

/// [`run`], with how a token is renewed as `renew` (the tests' own, which asks nobody).
#[cfg(not(target_arch = "wasm32"))]
pub fn run_renewing(job: ImapJob, renew: crate::fetch::Renew) -> ImapAnswer {
    let ImapJob { mut request, credential, pieces, cancel } = job;
    let account = request.account.id;
    let signer = request.account.clone();
    let (_, renewal) = with_credential(&signer, credential, renew, |credential| {
        match credential {
            Signed::Password { incoming, outgoing } => {
                request.password = incoming;
                if signer.outgoing_own_sign_in {
                    request.smtp_username = Some(signer.outgoing_login().to_string());
                    request.smtp_password = outgoing;
                }
            }
            Signed::Token(token) => request.access_token = token,
        }
        mailcraft_net::sync_with_password_retry(&request, &cancel, &mut |piece| {
            // Nobody is listening any more (the mailbox closed): stop.
            if pieces.send(piece).is_err() {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    });
    ImapAnswer { account, renewal }
}

/// A credential as a server is given it.
#[cfg(not(target_arch = "wasm32"))]
pub enum Signed {
    Password { incoming: Secret, outgoing: Option<Secret> },
    Token(Secret),
}

#[cfg(not(target_arch = "wasm32"))]
impl Signed {
    /// What the incoming server is given.
    pub fn secret(&self) -> &str {
        match self {
            Signed::Password { incoming, .. } => incoming,
            Signed::Token(token) => token,
        }
    }
}

/// Run `work` with `signer`'s `credential`: the password, or the access token, renewed first when
/// none is held. `None` as the answer when there is no token, or it is somebody else's (what the
/// renewal brought is handed back all the same, for the host to refuse).
#[cfg(not(target_arch = "wasm32"))]
pub fn with_credential<T>(
    signer: &mailcraft_model::Account,
    credential: Credential,
    renew: crate::fetch::Renew,
    work: impl FnOnce(Signed) -> T,
) -> (Option<T>, Renewal) {
    let access = match credential {
        Credential::Password { incoming, outgoing } => return (Some(work(Signed::Password { incoming, outgoing })), Renewal::default()),
        Credential::Token(access) => access,
    };
    let provider = signer.oauth.as_ref().map_or("the provider", |oauth| oauth.provider.label());
    let mut renewal = Renewal::default();
    let Some(token) = crate::fetch::token_of(access, renew, provider, &mut renewal) else { return (None, renewal) };
    if crate::job_sign_in::foreign_sign_in(signer, renewal.tokens.as_ref()).is_some() {
        return (None, renewal);
    }
    (Some(work(Signed::Token(token.into()))), renewal)
}

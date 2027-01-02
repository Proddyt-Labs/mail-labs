// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An agent's read of a message of which only the headers and the server's preview are here (older
//! than its account's mail to keep offline, or not downloaded yet): `mail.get`, or saving, opening
//! or showing what is in it ([`agent_read_needs_whole`]). The message is downloaded first, as it is
//! when the owner opens it, on a way of its own beside the owner's (a read of an agent's never
//! calls off a download the owner waits for, nor the other way round), and the command runs once
//! it is here; its answer goes back to the agent then, within the control channel's wait.
//!
//! When it can't be downloaded (not signed in this session, working offline, the server unreachable
//! or without it), `mail.get` answers with what is here, its `bodyWithheld` saying it is only the
//! preview and `notDownloaded` why; `mail.details`, which reads the header alone, answers from the
//! header that is here, with the same `notDownloaded`; the other commands do nothing and say why.
//! Work Offline calls off the downloads under way, and what they bring is let go of.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use mailcraft_engine::agent::{Class, Unanswered};
use mailcraft_engine::sync_driver::SignInFor;
use mailcraft_engine::sync_driver::fetch::agent_read_needs_whole;
use mailcraft_engine::sync_driver::sign_in::SignedInAs;
use mailcraft_model::secret::Secret;
use mailcraft_model::sync::GraphFetchResult;
use mailcraft_model::{AccountKind, Id};
use serde_json::{Value, json};

use super::{imap_secret, take_in, way};
use crate::control::Outcome;
use crate::{MailApp, now_ms};

/// How long an agent's read waits for its message (the control channel gives up at 60 s).
pub const WAIT_MS: f64 = 45_000.0;

/// Most agents' reads waiting for their message at once.
pub const MOST: usize = 4;

/// Why a message couldn't be downloaded for an agent: MailCraft's own words, never a server's.
const NOT_SIGNED_IN: &str = "its account isn't signed in to its server in this session (a Send/Receive signs it in)";
const WORKING_OFFLINE: &str = "MailCraft is working offline";
const NOT_ASKED: &str = "its server has nothing more of it to send";
const TOO_MANY: &str = "too many messages are being downloaded for agents at once; try again in a moment";
const TOO_LONG: &str = "its server didn't send it in time";
const STOPPED: &str = "the download stopped before it came";
const UNREACHABLE: &str = "its server couldn't be reached";
const SIGN_IN_REFUSED: &str = "its server turned the sign-in down";
const GONE: &str = "its server no longer has it";
/// Larger than its host downloads whole: an Exchange server's at most 150 MB, a Microsoft
/// account's 160 MB (`mailcraft_model::sync::MAX_EWS_MESSAGE` and `MAX_GRAPH_MESSAGE` once #2997 is
/// in). No other kind of account says a message is too large.
const TOO_LARGE_EXCHANGE: &str = "it is larger than 150 MB, the most MailCraft downloads from an Exchange server";
const TOO_LARGE_MICROSOFT: &str = "it is larger than 160 MB, the most MailCraft downloads from a Microsoft account";
const TOO_LARGE: &str = "it is larger than MailCraft downloads";
const BUSY: &str = "its server asked for a wait before it sends more";
const REFUSED: &str = "its server wouldn't send it";
const NOT_SENT: &str = "its server didn't send it";
const NOT_TAKEN: &str = "what its server sent couldn't be taken in";

/// An agent's command waiting for its message.
pub(crate) struct AgentRead {
    message: Id,
    command: String,
    params: Value,
    allow: Vec<Class>,
    reply: Sender<Value>,
    /// The mailbox it was asked of (`Session::openings`): its ids are that mailbox's.
    opening: u64,
    deadline: f64,
    cancel: Arc<AtomicBool>,
    /// What its download signed in with, and the server, the user name and how many passwords had
    /// been typed then (several may be under way for one account: each answer is about its own).
    with: Option<Secret>,
    signed_in_as: SignedInAs,
    /// Who it signed in as then ([`MailApp::signer`]).
    signer: Option<String>,
    answer: Receiver<GraphFetchResult>,
}

impl AgentRead {
    /// Work Offline was turned on: the download is called off now, and the next frame answers the
    /// agent ([`MailApp::poll_agent_reads`]), whatever has come by then.
    pub(crate) fn call_off(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// MailCraft's data is removed: what its download signed in with isn't kept for its answer.
    pub(crate) fn forget_secret(&mut self) {
        self.with = None;
    }

    /// MailCraft closes: called off, and said to be. Its command never ran.
    pub(crate) fn close(self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.reply.send(json!({
            "ok": false,
            "error": format!("MailCraft closed before message {} was downloaded for `{}`: it was not carried out", self.message, self.command),
            "reason": Unanswered::NotTakenIn.as_str()
        }));
    }

    /// Another mailbox took the place of the one it was asked of: called off, and said to be. What
    /// its download's answer comes on, for it to be counted until it ends (`Fetching::agents_left`).
    pub(crate) fn forget(self) -> Receiver<GraphFetchResult> {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.reply.send(json!({
            "ok": false,
            "error": format!("another mailbox was opened before message {} was downloaded for `{}`: nothing was done", self.message, self.command)
        }));
        self.answer
    }
}

/// Of the downloads given up on, those still running: one under way when it was called off goes
/// on until its server answers or its host gives up, and is counted against [`MOST`] until then
/// (#3099 review). What it brings is let go of.
fn still_running(left: &mut Vec<Receiver<GraphFetchResult>>) {
    left.retain(|answer| matches!(answer.try_recv(), Err(TryRecvError::Empty)));
}

/// `params` of command `id` with the message it reads named by `id`, when they left it to the
/// selection: the command runs on that message once it is here, whatever is selected by then
/// (#3099 review). A message they name is left as they name it. (No parameters at all, `null`, as
/// a command asked for by its own name may be sent, leave it to the selection too: they become
/// ones that name it.)
fn bound(id: &str, params: &Value, message: Id) -> Value {
    // (These read only `id`; the others `id` or `ids`.)
    let by_id = matches!(id, "mail.viewSource" | "mail.details" | "mail.saveAllAttachments");
    let named = params.get("id").is_some() || (!by_id && params.get("ids").is_some());
    let mut params = if params.is_null() { json!({}) } else { params.clone() };
    if !named && let Some(params) = params.as_object_mut() {
        params.insert("id".into(), json!(message));
    }
    params
}

/// An agent's command `id` the gate let run: `None` when it reads no message that waits to be
/// downloaded (it runs now, as any other); else the download is asked for and the answer goes to
/// `reply` once it is here (`Pending`), or, when it can't be asked for, what the command says
/// without it.
pub(crate) fn wait(app: &mut MailApp, reply: &Sender<Value>, id: &str, params: &Value, allow: &[Class]) -> Option<Outcome> {
    let message = agent_read_needs_whole(&app.session, id, params)?;
    let account = app.session.mailbox.message(message)?.account;
    let params = bound(id, params, message);
    still_running(&mut app.fetching.agents_left);
    if app.fetching.agents.len().saturating_add(app.fetching.agents_left.len()) >= MOST {
        return Some(without(app, id, params, allow, message, TOO_MANY));
    }
    if app.offline() {
        return Some(without(app, id, params, allow, message, WORKING_OFFLINE));
    }
    // (An agent's read isn't the owner asking for a sign-in: it waits as one of a message that is only
    // selected does, after a server's no and until a password just typed has been tried, #2804.)
    let Some(way) = way(app, account, SignInFor::Opened) else {
        return Some(without(app, id, params, allow, message, NOT_SIGNED_IN));
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let (with, signed_in_as) = (way.secret(), app.session.signs_in_as(account));
    let signer = app.signer(app.ews_credential_account(account));
    let Some(answer) = app.hand_over(account, way, &[message], 1, cancel.clone()) else {
        return Some(without(app, id, params, allow, message, NOT_ASKED));
    };
    app.fetching.agents.push(AgentRead {
        message,
        command: id.to_string(),
        params,
        allow: allow.to_vec(),
        reply: reply.clone(),
        opening: app.session.openings(),
        deadline: now_ms() + WAIT_MS,
        cancel,
        with,
        signed_in_as,
        signer,
        answer,
    });
    Some(Outcome::Pending)
}

impl MailApp {
    /// What an agent's download says of its sign-in, when that is about what the account has now: an
    /// IMAP account's server and user name, and, but for a plain refusal (which costs only the password
    /// it was of), its password: none typed since, not even the same one again.
    fn agent_sign_in_answered(&mut self, with: Option<Secret>, signed_in_as: SignedInAs, signer: Option<String>, result: &GraphFetchResult) {
        let account = result.account;
        if self.session.mailbox.account(account).is_some_and(|a| a.kind == AccountKind::Imap) {
            let held = imap_secret(self, account, SignInFor::Owner);
            let [(server, typed), _] = self.session.signs_in_as(account);
            let same = with.as_deref().is_some_and(|with| held.as_deref() == Some(with)) && typed == signed_in_as[0].1;
            if server != signed_in_as[0].0 || !(same || result.auth_refused) {
                return;
            }
        }
        // (Only agents' downloads sign in for this: no other's is noted there.)
        self.session.signed_in_as(account, SignInFor::Opened, signed_in_as);
        if let Some(with) = with {
            self.fetching.with.insert(SignInFor::Opened, with);
            self.fetching.signers.insert(SignInFor::Opened, signer);
        }
        self.fetch_sign_in_refused(result, SignInFor::Opened);
    }

    /// Each frame (minimized too): take in what came for agents' reads, run the commands that
    /// waited for it, and answer those that waited too long.
    pub(crate) fn poll_agent_reads(&mut self) {
        self.poll_agent_reads_at(now_ms());
    }

    pub(crate) fn poll_agent_reads_at(&mut self, now: f64) {
        still_running(&mut self.fetching.agents_left);
        let mut i = 0;
        while let Some(a) = self.fetching.agents.get(i) {
            // (A download is called off while its agent still waits by Work Offline alone: what came
            // of it is let go of, though the owner may be back online by now.)
            let called_off = self.offline() || a.cancel.load(Ordering::Relaxed);
            let came = match a.answer.try_recv() {
                _ if called_off => Err(WORKING_OFFLINE),
                Ok(result) => Ok(result),
                Err(TryRecvError::Disconnected) => Err(STOPPED),
                Err(TryRecvError::Empty) if now >= a.deadline => Err(TOO_LONG),
                Err(TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
            };
            let a = self.fetching.agents.remove(i);
            self.agent_read_came(a, came);
        }
    }

    fn agent_read_came(&mut self, mut a: AgentRead, came: Result<GraphFetchResult, &'static str>) {
        if a.opening != self.session.openings() {
            let gave_up = matches!(came, Err(why) if why == TOO_LONG || why == WORKING_OFFLINE);
            let answer = a.forget();
            if gave_up {
                self.fetching.agents_left.push(answer);
            }
            return;
        }
        let why = match came {
            Ok(result) => {
                self.agent_sign_in_answered(a.with.take(), std::mem::take(&mut a.signed_in_as), a.signer.take(), &result);
                let kind = self.session.mailbox.account(result.account).map(|account| account.kind);
                let why = failure(&result, kind);
                match take_in(self, result) {
                    Ok(_) => why,
                    Err(e) => {
                        log::warn!("an agent's download of message {}: {e}", a.message);
                        Some(NOT_TAKEN)
                    }
                }
            }
            Err(why) => {
                a.cancel.store(true, Ordering::Relaxed);
                // (Called off, it may still be under way: counted until it ends.)
                if why == TOO_LONG || why == WORKING_OFFLINE {
                    self.fetching.agents_left.push(a.answer);
                }
                Some(why)
            }
        };
        // (What an agent asked for is still the agent's doing, run now as when it asked.)
        self.follow_zone();
        self.touch_control();
        let whole = self.session.mailbox.message(a.message).is_some_and(|m| !m.unfetched);
        let out = if whole {
            // (Nobody was asked about this one: it only reads.)
            crate::agent_gate::run(self, &a.command, a.params, &a.allow, None, false)
        } else {
            without(self, &a.command, a.params, &a.allow, a.message, why.unwrap_or(NOT_SENT))
        };
        if let Outcome::Done(v) = out {
            let _ = a.reply.send(v);
        }
    }
}

/// Why a download for an agent brought nothing, from what the host said of it, for an account of
/// `kind`.
fn failure(result: &GraphFetchResult, kind: Option<AccountKind>) -> Option<&'static str> {
    if result.auth_refused {
        Some(SIGN_IN_REFUSED)
    } else if result.offline {
        Some(UNREACHABLE)
    } else if !result.missing.is_empty() {
        Some(GONE)
    } else if !result.too_large.is_empty() {
        Some(match kind {
            Some(AccountKind::Exchange) => TOO_LARGE_EXCHANGE,
            Some(AccountKind::Microsoft) => TOO_LARGE_MICROSOFT,
            _ => TOO_LARGE,
        })
    } else if result.busy_for.is_some() {
        Some(BUSY)
    } else if !result.failed.is_empty() || !result.errors.is_empty() {
        Some(REFUSED)
    } else {
        None
    }
}

/// What command `id` says when its message couldn't be downloaded (`why`): `mail.get` answers with
/// the headers and preview that are here, `mail.details` with what the headers that are here say,
/// and both say why there is no more; the others do nothing.
fn without(app: &mut MailApp, id: &str, params: Value, allow: &[Class], message: Id, why: &str) -> Outcome {
    if !matches!(id, "mail.get" | "mail.details") {
        return Outcome::Done(json!({
            "ok": false,
            "error": format!("only the server's preview of message {message} is here, and the rest couldn't be downloaded: {why}. Nothing was done")
        }));
    }
    match crate::agent_gate::run(app, id, params, allow, None, false) {
        Outcome::Done(mut v) => {
            if let Some(answer) = v.get_mut("result").and_then(Value::as_object_mut) {
                answer.insert("notDownloaded".into(), json!(why));
            }
            Outcome::Done(v)
        }
        other => other,
    }
}

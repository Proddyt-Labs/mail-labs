// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A personal Microsoft account's Outbox over SMTP (#2603).
//!
//! Microsoft takes mail that a personal account (Outlook.com) submits through Graph with a `202`,
//! files it in Sent Items, and then bounces it (`550 5.7.501 … AS(130)`). The same account's mail
//! goes through over SMTP with OAuth. So such an account, still kept in step through Graph, sends
//! over SMTP: `smtp-mail.outlook.com:587`, STARTTLS (a server that doesn't offer it is an error,
//! never a reason to go on in the clear), XOAUTH2 with a token for `SMTP.Send` alone. The session
//! is the IMAP accounts' own ([`crate::send`]): the envelope has the Bcc recipients and the
//! message never names them, an Encrypted message's Bcc recipients each have a message of their
//! own first (remembered as they go), a delivery receipt is DSN's.
//!
//! Never twice, never through Graph: an answer lost once the message was handed over holds it,
//! "may have been sent"; a refusal for good (5xx), a sign-in the server refuses (SMTP AUTH turned
//! off for the account) and a message that can't go as it is hold it with why; a server that says
//! "later" (4xx) or can't be reached leaves it waiting for the next run. A draft the server has of
//! it (a reply or a forward made there) is taken away through Graph once the message has gone, and
//! only then. Outlook.com files what it sends in Sent Items itself: nothing is uploaded. No
//! subject, address or id goes into a log line; the token never does.

use mailcraft_model::sync::{MAX_SENDS, SMTP_SENDING_OFF, SendDone, SendOutcome, SendUp};
use mailcraft_model::{Account, Security, Server};
use mailcraft_proto::ProtoError;

use super::super::Graph;
use crate::NetError;
use crate::send::{LostInARow, connection_gone, deliver_all, may_have_gone, open_smtp_configured, refused_for_good};
use crate::transport::Patience;

/// Microsoft's SMTP server for personal accounts (Outlook.com, Hotmail, Live), and its port for
/// STARTTLS.
const OUTLOOK_SMTP: &str = "smtp-mail.outlook.com";
const OUTLOOK_SMTP_PORT: u16 = 587;

/// [`OUTLOOK_SMTP`], always. (Only a test may have a fake server on this machine answer in its
/// place, on its own thread: `standin::route_smtp`.)
fn outlook_server() -> Server {
    #[cfg(any(test, feature = "stand-in"))]
    if let Some(port) = super::super::standin::routed_smtp() {
        return Server { host: "127.0.0.1".into(), port, security: Security::None };
    }
    Server { host: OUTLOOK_SMTP.into(), port: OUTLOOK_SMTP_PORT, security: Security::StartTls }
}

/// How a run sends a personal Microsoft account's Outbox over SMTP: the account (whose address
/// the mail is from and whose name signs in) and a token for `SMTP.Send`. The token is never shown
/// in `Debug`, an error or a log line.
#[derive(Clone)]
pub struct SmtpRoute {
    account: Account,
    token: String,
}

impl std::fmt::Debug for SmtpRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpRoute").field("server", &self.account.outgoing).finish_non_exhaustive()
    }
}

impl SmtpRoute {
    /// Through Microsoft's own server for personal accounts, with `token` (for `SMTP.Send`).
    pub fn outlook(account: &Account, token: &str) -> SmtpRoute {
        SmtpRoute::at(account, token, outlook_server())
    }

    /// Through `server` (a test's own on this computer; a Microsoft sign-in's token goes nowhere
    /// else, [`crate::sync::token_may_go_to`]).
    pub(crate) fn at(account: &Account, token: &str, server: Server) -> SmtpRoute {
        SmtpRoute { account: Account { outgoing: Some(server), outgoing_own_sign_in: false, ..account.clone() }, token: token.to_string() }
    }
}

/// Send what waits over SMTP, putting what became of each into `out` (one that wasn't tried isn't
/// there, and waits). An error is why nothing (more) could be sent this run: it is said, and it
/// never stops the rest of the Graph run.
pub(super) fn sends(
    graph: &Graph<'_>,
    route: &SmtpRoute,
    sends: &[SendUp],
    out: &mut Vec<SendDone>,
    errors: &mut Vec<String>,
) -> Result<(), NetError> {
    let sends: Vec<&SendUp> = sends.iter().take(MAX_SENDS).collect();
    if sends.is_empty() {
        return Ok(());
    }
    let account = &route.account;
    let token = route.token.as_str();
    // (Only ever Microsoft's: a Microsoft sign-in's token is shown to no other server.)
    if account.oauth.as_ref().is_none_or(|o| o.provider != mailcraft_model::OAuthProvider::Microsoft) {
        return Err(NetError::Config(mailcraft_i18n::said!("only a Microsoft sign-in sends this way")));
    }
    let mut smtp = match open_smtp_configured(account, token, &Patience::default(), None, false) {
        Ok(smtp) => smtp,
        // The server refused the sign-in with a token just had for it: SMTP AUTH is turned off for
        // the account, or the account may not send. Held with the server's words (or, for SMTP AUTH
        // turned off, in plain ones; the run's error keeps the server's), never tried through
        // Graph; Send Again puts it back once that is mended.
        Err(e @ NetError::Proto(ProtoError::Auth(_) | ProtoError::Unsent(_))) => {
            let e = e.without(token);
            log::info!("graph sending over SMTP: the server refused the sign-in; what waits is held");
            let said = e.said().to_string();
            let why = if said.contains("SmtpClientAuthentication is disabled") { SMTP_SENDING_OFF.to_string() } else { said };
            for send in &sends {
                out.push(done(send.message, SendOutcome::Held { lost: false, why: why.clone() }));
            }
            return Err(e);
        }
        // Not reached, not encrypted, or "later": nothing was handed over, and it all waits.
        Err(e) => {
            log::info!("graph sending over SMTP: the server couldn't be used this run; what waits goes with the next");
            return Err(e.without(token));
        }
    };
    let mut stopped: Option<NetError> = None;
    let mut lost = LostInARow::default();
    let mut gone = false;
    let mut no_receipt = false;
    for (at, send) in sends.iter().enumerate() {
        // Only its own bytes go this way: one without them waits (never sent through Graph).
        let Some(message) = send.mime.as_deref() else {
            log::info!("graph sending over SMTP: a message came without its MIME; it waits");
            continue;
        };
        // What can't go as it is never goes (whatever host made the request): held, never sent
        // in part, unsigned or in the clear (#653, #30), as over IMAP's SMTP and through Graph.
        if let Some(why) = cant_go(message) {
            out.push(done(send.message, SendOutcome::Held { lost: false, why: why.to_string() }));
            continue;
        }
        // A draft the server made of it whose id never came back is found by its marker first:
        // the message never goes while that can't be known, so no draft is left behind it.
        let discard = match draft_to_take_away(graph, send) {
            Ok(discard) => discard,
            Err(e) => {
                log::info!("graph sending over SMTP: the draft of a message couldn't be looked for; it waits");
                errors.push(format!("{}: {e}", mailcraft_i18n::said!("Mail waits to be sent: its draft on the server couldn't be found")));
                continue;
            }
        };
        let message = crate::send::dated(message);
        let mut went = Vec::new();
        let mut receipt = false;
        // (`deliver_all` may have nobody left to send to: the Message-ID given to the message before
        // is never taken for this one's, #2964 review.)
        smtp.forget_queued_as();
        let result = deliver_all(&mut smtp, account, &message, &mut went, &mut receipt);
        // A delivery receipt the server can't give is said, and is not a failure of the send.
        if message.delivery_receipt && !receipt && (result.is_ok() || !went.is_empty()) {
            no_receipt = true;
        }
        let mut done = done(send.message, SendOutcome::Waits);
        // Those Bcc recipients who had their message are remembered, and a retry gives them no more.
        done.blind_sent = went;
        match result {
            Ok(_) => {
                lost.answered();
                done.outcome = SendOutcome::Sent;
                // The Message-ID Outlook.com gave it, which its copy in Sent Items has (#2952 review).
                done.filed_as = smtp.queued_as().unwrap_or_default().to_string();
                // The draft it was saved as goes now that the message has: one that can't be taken
                // away is named, and goes with the next run as any other delete.
                if !discard.is_empty() {
                    match super::send::discard(graph, &discard) {
                        Ok(true) => {}
                        Ok(false) => done.draft_left = discard.clone(),
                        Err(e) => {
                            log::info!("graph sending over SMTP: the draft of a message sent couldn't be taken away ({e}); it goes next run");
                            done.draft_left = discard.clone();
                        }
                    }
                }
                out.push(done);
            }
            Err(e) => {
                let e = e.without(token);
                gone = connection_gone(&smtp, &e);
                // The connection is gone: the messages after this one get another, and wait for the
                // next run when that fails too.
                let again = (gone && lost.connect_again(&smtp, &e, sends.len().saturating_sub(at + 1)))
                    .then(|| open_smtp_configured(account, token, &Patience::default(), None, false).ok())
                    .flatten();
                let ends_the_run = gone && again.is_none() && e.is_fatal();
                done.outcome = outcome_of(&smtp, account, &e);
                log::info!("graph sending over SMTP: a message didn't go ({})", kind_of(&done.outcome));
                // "Later" (a 4xx, a sign-in wanted in the middle of a session): it waits for the
                // next run, and the run says why, as an IMAP account's does (#2855). A connection
                // that is gone for good is said once, by the run's own line.
                if done.outcome == SendOutcome::Waits && !ends_the_run {
                    let subject = crate::sync::subject_said(&message);
                    let why = mailcraft_i18n::said!("Couldn't send \"{subject}\": {error}", subject, error = mailcraft_i18n::Arg::said(e.said()));
                    errors.push(why.to_string());
                }
                if done.outcome != SendOutcome::Waits || !done.blind_sent.is_empty() {
                    out.push(done);
                }
                match again {
                    Some(again) => {
                        smtp = again;
                        gone = false;
                    }
                    None if gone => {
                        stopped = ends_the_run.then_some(e);
                        break;
                    }
                    None => lost.answered(),
                }
            }
        }
    }
    if !gone {
        smtp.get_mut().leave();
        let _ = smtp.quit();
    }
    if no_receipt {
        errors.push(mailcraft_i18n::said!("Mail went without a delivery receipt: Outlook.com's mail server doesn't offer them").to_string());
    }
    let sent = out.iter().filter(|d| d.outcome == SendOutcome::Sent).count();
    log::info!("graph sending over SMTP: {sent} of {} messages sent", sends.len());
    stopped.map_or(Ok(()), Err)
}

/// What a message that didn't go comes to: held for good (a 5xx, or one that can't go as it is),
/// held as one that may have gone (cut off once it was handed over), or waiting for the next run.
fn outcome_of(smtp: &mailcraft_proto::smtp::Smtp<crate::transport::Stream<'_>>, account: &Account, e: &NetError) -> SendOutcome {
    match e {
        // Never handed over: it can't go as it is (to be signed or Encrypted and not, an address
        // that isn't one, nobody to send it to).
        NetError::Config(_) => SendOutcome::Held { lost: false, why: e.said().to_string() },
        _ if refused_for_good(smtp, account, e) => SendOutcome::Held { lost: false, why: e.said().to_string() },
        // Handed over and no answer that refused it (cut off, or an answer that makes no sense):
        // whether it went is not known (AU3-26). Never sent again by itself.
        _ if may_have_gone(smtp, e) => SendOutcome::Held { lost: true, why: String::new() },
        // Nothing of it reached the server (cut off before DATA), "later" (4xx), or a sign-in
        // wanted in the middle of a session: tried again next run.
        _ => SendOutcome::Waits,
    }
}

/// What the log says of an outcome: never why in the server's words (which may name an address).
fn kind_of(outcome: &SendOutcome) -> &'static str {
    match outcome {
        SendOutcome::Sent => "sent",
        SendOutcome::Held { lost: true, .. } => "held, may have been sent",
        SendOutcome::Held { .. } => "held, refused",
        SendOutcome::Waits => "waits",
    }
}

fn done(message: mailcraft_model::Id, outcome: SendOutcome) -> SendDone {
    SendDone { message, outcome, draft: None, draft_left: String::new(), blind_sent: Vec::new(), filed_as: String::new() }
}

/// Why `message` can't go as it is, when it can't: only part of it here, or to be Digitally signed
/// or Encrypted and not (an Encrypt asked for with no key decided included).
fn cant_go(message: &mailcraft_model::Message) -> Option<&'static str> {
    if message.only_a_part_here() {
        Some("it isn't downloaded yet")
    } else if mailcraft_mime_model::signature_missing(message) {
        Some(mailcraft_mime::NOT_SIGNED)
    } else if mailcraft_mime_model::encryption_missing(message) || (message.encrypt == Some(true) && message.encrypt_with.is_none()) {
        Some(mailcraft_mime::NOT_ENCRYPTED)
    } else {
        None
    }
}

/// The id of the draft to take away once `send` has gone: the one named, else the one in Drafts
/// that carries its marker (a make whose answer was lost), else none.
fn draft_to_take_away(graph: &Graph<'_>, send: &SendUp) -> Result<String, NetError> {
    if !send.discard.is_empty() || !super::drafts::marker_ok(&send.discard_marker) {
        return Ok(send.discard.clone());
    }
    Ok(super::drafts::look(graph, &send.discard_marker)?.map(|(id, _)| id).unwrap_or_default())
}

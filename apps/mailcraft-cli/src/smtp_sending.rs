// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How `sync` sends a personal Microsoft account's Outbox (#2856): over SMTP with a token for
//! `SMTP.Send`, as the desktop app does (#2603), since Microsoft bounces what such an account
//! submits through Graph. A sign-in that doesn't cover it puts Microsoft's page to the owner once;
//! without a token the mail waits in the Outbox, with why, and never goes through Graph.

use mailcraft_engine::sync_driver::signed_in_as_other;
use mailcraft_model::secret::Secret;
use mailcraft_model::sync::{GraphMailRequest, Tokens};
use mailcraft_model::{Account, OAuth};
use mailcraft_net::graph::SmtpRoute;
use mailcraft_net::oauth::{FavoritesRefusal, SmtpTokens};

/// Why a personal account's mail waits when the token was handed in.
pub(crate) const GIVEN_TOKEN: &str = "Mail waits to be sent: MAILCRAFT_ACCESS_TOKEN is for Microsoft Graph, and an Outlook.com account's mail goes through Outlook.com's mail server; run sync without it and sign in, or send from the MailCraft app";

/// How a token for sending is had from the sign-in settings and a refresh token.
pub(crate) type Renew<'a> = &'a dyn Fn(&OAuth, &str) -> SmtpTokens;

/// How the owner is asked for the permission on Microsoft's page: the tokens of that sign-in, or
/// why there are none.
pub(crate) type Ask<'a> = &'a dyn Fn(&OAuth) -> Result<Tokens, String>;

/// Whether `request` has mail that goes over SMTP.
pub(crate) fn goes_by_smtp(request: &GraphMailRequest) -> bool {
    request.send_by_smtp && !request.sends.is_empty()
}

/// The way `account`'s mail goes this run, with a token from the newest refresh token, `refresh`
/// (a newer one that comes back is left in it); or why its mail waits. The owner is asked once,
/// when the sign-in doesn't cover sending. Nothing of somebody else's sign-in is used or kept.
pub(crate) fn route(account: &Account, oauth: &OAuth, refresh: &mut Secret, renew: Renew<'_>, ask: Ask<'_>) -> Result<SmtpRoute, String> {
    let mut token = renewed(account, oauth, refresh, renew);
    if token.as_ref().is_err_and(mailcraft_net::NetError::is_consent_needed) {
        let asked = ask(oauth).map_err(|why| format!("Mail waits to be sent: no permission to send it was given ({why})"))?;
        if signed_in_as_other(account, &asked) {
            return Err(SOMEONE_ELSE.to_string());
        }
        keep(refresh, &asked);
        token = renewed(account, oauth, refresh, renew);
    }
    let tokens = token.map_err(|e| format!("Mail waits to be sent: couldn't get permission to send it from Microsoft: {e}"))?;
    if signed_in_as_other(account, &tokens) {
        return Err(SOMEONE_ELSE.to_string());
    }
    keep(refresh, &tokens);
    Ok(SmtpRoute::outlook(account, &tokens.access))
}

/// Why the mail waits when the sign-in for sending names somebody else.
const SOMEONE_ELSE: &str = "Mail waits to be sent: the sign-in for sending is another account's; sign in again with the account's own address";

/// One go at a token for sending. (A refresh token given on the way to a no is the account's
/// newest, and kept.)
fn renewed(account: &Account, oauth: &OAuth, refresh: &mut Secret, renew: Renew<'_>) -> Result<Tokens, mailcraft_net::NetError> {
    let SmtpTokens { token, newest } = renew(oauth, refresh);
    if let Some(newest) = newest.filter(|t| !signed_in_as_other(account, t)) {
        keep(refresh, &newest);
    }
    token
}

fn keep(refresh: &mut Secret, tokens: &Tokens) {
    if !tokens.refresh.is_empty() {
        *refresh = tokens.refresh.clone();
    }
}

/// A no on the page for the permission, in words.
pub(crate) fn refusal(refusal: FavoritesRefusal) -> String {
    match refusal {
        FavoritesRefusal::Approval => "an administrator has to approve it".into(),
        FavoritesRefusal::Organisation => "the organisation doesn't allow it".into(),
        FavoritesRefusal::Account => "Microsoft doesn't offer it for this account".into(),
        FavoritesRefusal::Other(e) => e.to_string(),
    }
}

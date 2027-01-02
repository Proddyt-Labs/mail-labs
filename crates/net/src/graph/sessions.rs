// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ending every sign-in a Microsoft account has: `POST /me/revokeSignInSessions` (Microsoft Graph
//! v1.0). Microsoft has nothing that ends one program's sign-in alone, so this is asked only on the
//! owner's own yes, once the account is removed from MailCraft (G1): the refresh tokens of every
//! program, this one's too, and the browsers' sessions stop working, after a few minutes. Work and
//! school accounts only; Microsoft offers it to no personal account.

use super::{ASK_TIMEOUT, Doing, Graph};
use crate::NetError;

/// The largest answer that is read: `{"value": true}` and its context.
const MAX_ANSWER: usize = 16 * 1024;

/// End every sign-in of the owner of `token`, an access token that covers `User.RevokeSessions.All`
/// ([`crate::oauth::sign_in_to_end_sessions`]).
pub fn end_sessions(token: &str) -> Result<(), NetError> {
    end_sessions_at(&super::graph_base(), token)
}

/// [`end_sessions`] at Graph at `base`.
pub(super) fn end_sessions_at(base: &str, token: &str) -> Result<(), NetError> {
    let graph = Graph::at(base, token)?;
    let reply = graph.ask(&graph.url("/v1.0/me/revokeSignInSessions"), "POST", &[], None, ASK_TIMEOUT, MAX_ANSWER)?;
    // `{"value": false}` would be a no in a yes's clothes.
    let said_no = serde_json::from_slice::<serde_json::Value>(&reply.body).is_ok_and(|v| v.get("value") == Some(&serde_json::Value::Bool(false)));
    match reply.status {
        200..=299 if !said_no => Ok(()),
        200..=299 => Err(super::nonsense("Microsoft didn't end the sign-ins")),
        _ => Err(graph.refusal(Doing::Sessions, &reply, "")),
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Google Desktop OAuth for Gmail IMAP/SMTP (issue #232).
//! Reuses the parent's hardened PKCE, state, loopback listener and token parsing.
//! No web Gmail API, calendar, contacts, or account persistence is introduced here.
//!
//! Proddyt Labs fork: the same registration also asks, by itself and never with a mail sign-in,
//! for the owner's Google Tasks ([`sign_in_google_tasks_at`], [`refresh_google_tasks_at`]): a
//! consent of its own for `https://www.googleapis.com/auth/tasks`, so that an account that signs
//! in to Gmail with an app password can still have its to-dos kept in step.

use super::*;

const GOOGLE_DESKTOP_ID: &str = match option_env!("MAILCRAFT_GOOGLE_CLIENT_ID") {
    Some(id) => id,
    None => "",
};

/// The Desktop registration comes from the host's build or process environment, not UI
/// preferences. It is not a user's credential and is passed explicitly in synthetic tests too.
fn registration<'a>(oauth: &'a OAuth, secret: &'a str) -> Result<(&'a str, &'a str), NetError> {
    if oauth.provider != OAuthProvider::Google {
        return Err(NetError::Config("this isn't a Google account".into()));
    }
    // The maintainer's desktop client ID comes from .cargo/config.toml unless this
    // installation explicitly supplied an override (e.g. File > Options).
    let id = if oauth.client_id.trim().is_empty() && !GOOGLE_DESKTOP_ID.is_empty() { GOOGLE_DESKTOP_ID } else { client_id(oauth)? };
    if id.len() > 200 || !id.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(NetError::Config("MailCraft's Google Desktop OAuth client ID is invalid".into()));
    }
    if secret.is_empty() {
        return Err(NetError::Config("MailCraft's Google Desktop OAuth client secret is not configured".into()));
    }
    if secret.len() > 512 || !secret.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(NetError::Config("MailCraft's Google Desktop OAuth client secret is invalid".into()));
    }
    Ok((id, secret))
}

/// The authorization page: Google needs both an offline request and a fresh consent in order
/// to issue a refresh token; neither is sent to Microsoft's page.
fn authorization_page(endpoints: &Endpoints, id: &str, redirect: &str, state: &str, verifier: &str, login_hint: &str) -> String {
    let mut fields = vec![
        ("client_id", id),
        ("response_type", "code"),
        ("redirect_uri", redirect),
        ("scope", endpoints.scope.as_str()),
        ("state", state),
        ("code_challenge", verifier),
        ("code_challenge_method", "S256"),
        ("access_type", "offline"),
        ("prompt", "consent select_account"),
    ];
    let hint = login_hint.trim();
    if !hint.is_empty() && hint.len() <= 320 && !hint.chars().any(char::is_control) {
        fields.push(("login_hint", hint));
    }
    let address = endpoints.authorize.trim();
    format!("{address}{}{}", if address.contains('?') { '&' } else { '?' }, http::form(&fields))
}

/// Google on explicit endpoints. In tests the token server is an in-process stand-in and
/// open simulates the system browser. The client registration never comes from another app.
pub fn sign_in_google_at(
    endpoints: &Endpoints,
    oauth: &OAuth,
    client_secret: &str,
    login_hint: &str,
    open: &dyn Fn(&str),
    cancel: &AtomicBool,
) -> Result<Tokens, NetError> {
    sign_in_google_refused(endpoints, oauth, client_secret, login_hint, open, cancel, SIGN_IN_TIMEOUT).map_err(|refused| refused.error)
}

pub(super) fn sign_in_google_refused(
    endpoints: &Endpoints,
    oauth: &OAuth,
    client_secret: &str,
    login_hint: &str,
    open: &dyn Fn(&str),
    cancel: &AtomicBool,
    patience: Duration,
) -> Result<Tokens, Refused> {
    let (id, secret) = registration(oauth, client_secret)?;
    Url::parse(&endpoints.authorize)?;
    let endpoint = Url::parse(&endpoints.token)?;
    let needed = needed_scope(endpoints);
    if !endpoints.scope.split_ascii_whitespace().any(|s| s == needed) {
        return Err(NetError::Config("Google sign-in needs the Gmail IMAP/SMTP scope".into()).into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(NetError::SignInCancelled.into());
    }
    let redirect = Redirect::listen()?;
    // RFC 8252: Google's native client redirects directly to the IPv4 loopback address.
    let redirect_uri = format!("http://127.0.0.1:{}", redirect.port);
    let verifier = random(32)?;
    let state = random(24)?;
    open(&authorization_page(endpoints, id, &redirect_uri, &state, &challenge(&verifier), login_hint));
    let code = redirect.wait(&state, cancel, patience)?;
    drop(redirect);
    let fields = [
        ("grant_type", "authorization_code"),
        ("client_id", id),
        ("client_secret", secret),
        ("code", code.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
<<<<<<< HEAD
    exchange(&endpoint, &fields, "", &[code.as_str(), verifier.as_str(), secret], true, needed)
}

/// What a sign-in on `endpoints` must be granted to be of any use: Google Tasks' permission when
/// that is what is asked for (Proddyt Labs fork), else Gmail's.
fn needed_scope(endpoints: &Endpoints) -> &'static str {
    if endpoints.scope.split_ascii_whitespace().any(|s| s == GOOGLE_TASKS) { GOOGLE_TASKS } else { GOOGLE_MAIL }
}

/// Proddyt Labs fork: Google's page for the owner's Google Tasks alone (reading and changing the
/// lists and tasks, and who it is that signed in), at `endpoints` with their scope set to
/// [`GOOGLE_TASKS_SCOPE`]. Nothing of mail is asked for or granted with it.
pub fn sign_in_google_tasks_at(
    endpoints: &Endpoints,
    oauth: &OAuth,
    client_secret: &str,
    login_hint: &str,
    open: &dyn Fn(&str),
    cancel: &AtomicBool,
) -> Result<Tokens, SignInEnd> {
    let endpoints = Endpoints { scope: GOOGLE_TASKS_SCOPE.into(), ..endpoints.clone() };
    sign_in_google_refused(&endpoints, oauth, client_secret, login_hint, open, cancel, SIGN_IN_TIMEOUT).map_err(SignInEnd::from)
}

/// Proddyt Labs fork: [`sign_in_google_tasks_at`] on Google's own page.
pub fn sign_in_google_tasks(
    oauth: &OAuth,
    client_secret: &str,
    login_hint: &str,
    open: &dyn Fn(&str),
    cancel: &AtomicBool,
) -> Result<Tokens, SignInEnd> {
    sign_in_google_tasks_at(&Endpoints::of(oauth), oauth, client_secret, login_hint, open, cancel)
}

/// Proddyt Labs fork: renew the access token for the owner's Google Tasks with the refresh token
/// [`sign_in_google_tasks_at`] brought. A token without the Tasks permission is no success.
pub fn refresh_google_tasks_at(endpoints: &Endpoints, oauth: &OAuth, client_secret: &str, refresh_token: &str) -> Result<Tokens, NetError> {
    let (id, secret) = registration(oauth, client_secret)?;
    let endpoint = Url::parse(&endpoints.token)?;
    if refresh_token.is_empty() || !usable(refresh_token) {
        return Err(NetError::Proto(ProtoError::Auth("there is no earlier sign-in to renew".into())));
    }
    let fields = [("grant_type", "refresh_token"), ("client_id", id), ("client_secret", secret), ("refresh_token", refresh_token)];
    exchange(&endpoint, &fields, refresh_token, &[refresh_token, secret], false, GOOGLE_TASKS).map_err(|refused| refused.error)
}

/// Proddyt Labs fork: [`refresh_google_tasks_at`] at Google's own token endpoint.
pub fn refresh_google_tasks(oauth: &OAuth, client_secret: &str, refresh_token: &str) -> Result<Tokens, NetError> {
    refresh_google_tasks_at(&Endpoints::of(oauth), oauth, client_secret, refresh_token)
=======
    exchange(&endpoint, &fields, "", id, &[code.as_str(), verifier.as_str(), secret], true)
>>>>>>> upstream/main
}

/// Renew a Google mail access token; the refresh grant stays scoped to the same account.
/// No refresh token, old or new, is written to disk by this module.
pub fn refresh_google_at(endpoints: &Endpoints, oauth: &OAuth, client_secret: &str, refresh_token: &str) -> Result<Tokens, NetError> {
    let (id, secret) = registration(oauth, client_secret)?;
    let endpoint = Url::parse(&endpoints.token)?;
    if refresh_token.is_empty() || !usable(refresh_token) {
        return Err(NetError::Proto(ProtoError::Auth("there is no earlier sign-in to renew".into())));
    }
    let fields = [("grant_type", "refresh_token"), ("client_id", id), ("client_secret", secret), ("refresh_token", refresh_token)];
<<<<<<< HEAD
    exchange(&endpoint, &fields, refresh_token, &[refresh_token, secret], false, GOOGLE_MAIL).map_err(|refused| refused.error)
=======
    exchange(&endpoint, &fields, refresh_token, id, &[refresh_token, secret], false).map_err(|refused| refused.error)
}

/// Revoke a Google refresh token or access token at Google (RFC 7009; an access token's refresh
/// token goes with it), over TLS, at Google's one revocation address (no other can be given).
/// Only the token is sent, as the form field `token`.
///
/// Done: HTTP 200, or 400 `invalid_token` (the grant is already gone, which is what was wanted).
/// Everything else is an error that says nothing of what the server wrote, and nothing of the
/// token: a hostile answer is never shown, and the token is never in an error or a log.
pub fn revoke_google(token: &str) -> Result<(), NetError> {
    revoke_within(GOOGLE_REVOKE, token, TOKEN_TIMEOUT)
}

/// [`revoke_google`] at `endpoint` (a stand-in on this machine, in tests; a plain address that
/// is not this machine is refused unsent), waiting no longer than `patience`.
pub(super) fn revoke_within(endpoint: &str, token: &str, patience: Duration) -> Result<(), NetError> {
    let endpoint = Url::parse(endpoint)?;
    if token.is_empty() || !usable(token) {
        return Err(NetError::Config("there is no sign-in to revoke".into()));
    }
    let answer = http::post_form(&endpoint, &[("token", token)], patience).map_err(|e| e.without(token))?;
    let code = || serde_json::from_slice::<Value>(&answer.body).ok().and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned));
    match answer.status {
        200 => Ok(()),
        400 if code().as_deref() == Some("invalid_token") => Ok(()),
        _ => Err(NetError::Proto(ProtoError::Rejected("Google did not revoke the sign-in".into()))),
    }
>>>>>>> upstream/main
}

/// Token responses are hostile. An access token without the mail scope is useless, not success.
/// On initial sign-in we require the identity token's email so that a browser choosing a
<<<<<<< HEAD
/// different account cannot be silently treated as the requested one.
fn exchange(endpoint: &Url, fields: &[(&str, &str)], previous: &str, secrets: &[&str], identify: bool, needed: &str) -> Result<Tokens, Refused> {
    let answer =
        http::post_form(endpoint, fields, TOKEN_TIMEOUT).map_err(|error| secrets.iter().fold(error, |error, secret| error.without(secret)))?;
=======
/// different account cannot be silently treated as the requested one. An identity token must be
/// Google's and for the client `id` ([`super::vouched`]).
fn exchange(endpoint: &Url, fields: &[(&str, &str)], previous: &str, id: &str, secrets: &[&str], identify: bool) -> Result<Tokens, Refused> {
    let answer = http::post_form(endpoint, fields, TOKEN_TIMEOUT).map_err(|error| error.without_all(secrets))?;
>>>>>>> upstream/main
    let parsed = serde_json::from_slice::<Value>(&answer.body).ok();
    // An OAuth invalid_grant on refresh means the old credential is no longer usable.
    // Identify it from the machine-readable error code, not the untrusted provider
    // description, which could echo an old token, code or client registration value.
    if !identify && parsed.as_ref().and_then(|data| data.get("error")).and_then(Value::as_str) == Some("invalid_grant") {
        return Err(NetError::Proto(ProtoError::Auth(GOOGLE_REFRESH_REVOKED.into())).into());
    }
    let tokens =
        tokens_from(&answer, previous, Expected { provider: OAuthProvider::Google, client_id: id, issuer: "" }, mailcraft_time::now(), secrets)?;
    let scopes = parsed.as_ref().and_then(|data| data.get("scope")).and_then(Value::as_str);
    // OAuth 2.0 permits scope omission when the grant matches what was requested (RFC 6749
    // section 5.1). A returned narrower scope must explicitly include Gmail access.
    if scopes.is_some_and(|scope| !scope.split_ascii_whitespace().any(|part| part == needed)) {
        let said = if needed == GOOGLE_TASKS { "Google did not grant access to Google Tasks" } else { "Google did not grant Gmail IMAP/SMTP access" };
        return Err(NetError::Proto(ProtoError::Auth(said.into())).into());
    }
    if identify && tokens.email.is_empty() {
        return Err(NetError::Proto(ProtoError::Auth("Google did not identify the signed-in email address".into())).into());
    }
    Ok(tokens)
}

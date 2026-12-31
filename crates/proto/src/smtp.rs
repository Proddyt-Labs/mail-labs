// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An SMTP client (RFC 5321) with STARTTLS (RFC 3207), AUTH PLAIN / LOGIN / XOAUTH2 /
//! OAUTHBEARER (RFC 4954, RFC 7628) and delivery status notifications when the server offers them
//! (RFC 3461).

use std::io::{Read, Write};

use mailcraft_charset::base64::STANDARD;

use crate::line::Wire;
use crate::{FAILURE_ANSWER, ProtoError, SaslFailure, Secrets, for_trace, oauthbearer, tidy, xoauth2};
use mailcraft_i18n::{Arg, Text, said};

/// Most lines one reply may have.
const MAX_REPLY_LINES: usize = 256;
/// Longest command line without its line ending (RFC 5321 §4.5.3.1.4).
const MAX_COMMAND: usize = 510;
/// Longest address (RFC 5321 §4.5.3.1.3 allows 256; some servers take more).
const MAX_ADDRESS: usize = 320;
/// Most recipients one message may have.
const MAX_RECIPIENTS: usize = 10_000;
/// The longest Message-ID taken from a server's reply ([`Smtp::queued_as`]): RFC 5322's line.
const MAX_QUEUED_ID: usize = 998;

/// An SMTP session on a stream.
pub struct Smtp<S> {
    wire: Wire<S>,
    ext: Extensions,
    secrets: Secrets,
    /// Why the last token sign-in was refused, when the server said: a refusal for want of a
    /// scope is said as one.
    sasl_failure: Option<SaslFailure>,
    /// The code of the reply that refused the last [`send`](Smtp::send), if one did.
    refusal: Option<u16>,
    /// The last [`send`](Smtp::send) got as far as writing the message after `DATA`: from then on
    /// the server may have it, whatever comes back (or doesn't).
    handed_over: bool,
    /// The greeting or sign-in command in progress, and whether the server refused the last line
    /// sent with a 4xx or 5xx ([`Smtp::refused_command`]).
    verb: Option<&'static str>,
    refused: bool,
    /// The last [`auth`](Smtp::auth) put the password on the wire.
    password_sent: bool,
    /// The Message-ID the server said it gave the message the last [`send`](Smtp::send) handed it
    /// ([`Smtp::queued_as`]).
    queued_as: Option<String>,
}

/// What the server offered in its answer to EHLO.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extensions {
    pub starttls: bool,
    pub auth_plain: bool,
    pub auth_login: bool,
    /// The server takes an OAuth access token instead of a password (SASL XOAUTH2).
    pub auth_xoauth2: bool,
    /// The server takes an OAuth access token the standard way (SASL OAUTHBEARER, RFC 7628).
    pub auth_oauthbearer: bool,
    /// The largest message the server takes; `Some(0)` when it names no limit.
    pub size: Option<u64>,
    pub eight_bit_mime: bool,
    /// The server offers delivery status notifications (`DSN`, RFC 3461).
    pub dsn: bool,
}

/// Neither the stream nor anything secret is shown.
impl<S> std::fmt::Debug for Smtp<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Smtp").field("extensions", &self.ext).finish_non_exhaustive()
    }
}

/// One reply: `250-first`, `250 last`.
struct Reply {
    code: u16,
    lines: Vec<String>,
}

impl Reply {
    fn class(&self) -> u16 {
        self.code / 100
    }

    /// `550 5.1.1 No such user`, as the server wrote it.
    fn text(&self) -> String {
        format!("{} {}", self.code, self.lines.join(" "))
    }
}

impl<S: Read + Write> Smtp<S> {
    /// Read the 220 greeting.
    pub fn connect(stream: S) -> Result<Self, ProtoError> {
        let mut smtp = Self::resume(stream);
        let greeting = smtp.reply()?;
        if greeting.code == 220 { Ok(smtp) } else { Err(smtp.refused(&greeting)) }
    }

    /// Continue on a stream that already greeted (after the caller wrapped it in TLS).
    pub fn resume(stream: S) -> Self {
        Smtp {
            wire: Wire::new(stream),
            ext: Extensions::default(),
            secrets: Secrets::default(),
            sasl_failure: None,
            refusal: None,
            handed_over: false,
            verb: None,
            refused: false,
            password_sent: false,
            queued_as: None,
        }
    }

    /// The name of the greeting or sign-in command (`EHLO`, `HELO`, `AUTH`) the server refused
    /// last with a 4xx or a 5xx; a fixed name, never what the command carried. Read it right after
    /// that step: it doesn't cover `STARTTLS`, which takes the session, or sending.
    pub fn refused_command(&self) -> Option<&'static str> {
        self.verb.filter(|_| self.refused)
    }

    /// What the last [`hello`](Self::hello) learned.
    pub fn extensions(&self) -> &Extensions {
        &self.ext
    }

    /// The stream the session runs on, for its owner to set up between commands (how long a
    /// socket waits, say). Reading from it or writing to it would take the session apart.
    pub fn get_mut(&mut self) -> &mut S {
        self.wire.get_mut()
    }

    /// EHLO (falling back to HELO); remembers and returns what the server offers.
    pub fn hello(&mut self, client_name: &str) -> Result<Extensions, ProtoError> {
        self.refusal = None;
        self.verb = Some("EHLO");
        // A name that could break the command line is not sent.
        let name = if is_word(client_name) { client_name } else { "localhost" };
        let reply = self.command(&format!("EHLO {name}"))?;
        if reply.code == 250 {
            self.ext = extensions(&reply.lines);
            return Ok(self.ext.clone());
        }
        if reply.class() != 5 {
            self.refusal = Some(reply.code);
            return Err(self.refused(&reply));
        }
        // A server from before 1995 (or one hiding its extensions).
        self.verb = Some("HELO");
        let reply = self.command(&format!("HELO {name}"))?;
        if reply.code != 250 {
            self.refusal = Some(reply.code);
            return Err(self.refused(&reply));
        }
        self.ext = Extensions::default();
        Ok(self.ext.clone())
    }

    /// Send STARTTLS and hand the stream back for the caller to wrap; call `resume` + `hello` afterwards.
    pub fn starttls(mut self) -> Result<S, ProtoError> {
        let reply = self.command("STARTTLS")?;
        if reply.code != 220 {
            return Err(self.refused(&reply));
        }
        // Anything after the go-ahead was slipped in before encryption started (RFC 3207 §6).
        if self.wire.has_pending() {
            return Err(ProtoError::Protocol(said!("the server sent data before the secure connection started")));
        }
        Ok(self.wire.into_inner())
    }

    /// AUTH PLAIN when offered, else AUTH LOGIN. 535 (the credentials are invalid, RFC 4954 §6) →
    /// `ProtoError::Auth`; a temporary 4xx, a server that takes no password or wants encryption →
    /// `ProtoError::SignInBusy`; any other 5xx → `ProtoError::NotSignedIn`.
    pub fn auth(&mut self, user: &str, password: &str) -> Result<(), ProtoError> {
        self.password_sent = false;
        if user.contains('\0') || password.contains('\0') {
            return Err(ProtoError::Unsent(said!("the user name or password has a character that can't be sent")));
        }
        self.secrets.add(password);
        self.verb = Some("AUTH");
        if self.ext.auth_plain {
            let payload = STANDARD.encode(format!("\0{user}\0{password}"));
            self.secrets.add(&payload);
            let line = format!("AUTH PLAIN {payload}");
            let reply = if line.len() <= MAX_COMMAND {
                self.password_sent = true;
                self.secret_command(&line, "AUTH PLAIN ***")?
            } else {
                // Too long for one line: wait for the server to ask (RFC 4954 §4).
                let ask = self.command("AUTH PLAIN")?;
                if ask.code != 334 {
                    return Err(self.password_refused(&ask));
                }
                self.password_sent = true;
                self.secret_command(&payload, "***")?
            };
            return self.password_verdict(&reply);
        }
        if self.ext.auth_login {
            let ask = self.command("AUTH LOGIN")?;
            if ask.code != 334 {
                return Err(self.password_refused(&ask));
            }
            let ask = self.secret_command(&STANDARD.encode(user), "***")?;
            if ask.code != 334 {
                return Err(self.password_refused(&ask));
            }
            let encoded = STANDARD.encode(password);
            self.secrets.add(&encoded);
            self.password_sent = true;
            let reply = self.secret_command(&encoded, "***")?;
            return self.password_verdict(&reply);
        }
        Err(ProtoError::SignInBusy(said!("the server offers no way to sign in with a password")))
    }

    /// Whether the last [`auth`](Self::auth) put the password on the wire, whatever came back.
    pub fn password_was_sent(&self) -> bool {
        self.password_sent
    }

    /// AUTH XOAUTH2: an OAuth access token in place of a password. A server that doesn't offer
    /// it isn't shown the token. 535 and friends → `ProtoError::Auth`; a temporary 4xx →
    /// `ProtoError::Rejected`.
    pub fn auth_xoauth2(&mut self, user: &str, token: &str) -> Result<(), ProtoError> {
        let payload = xoauth2(user, token)?;
        let offered = self.ext.auth_xoauth2;
        self.auth_token("XOAUTH2", offered, token, &payload, "")
    }

    /// AUTH OAUTHBEARER (RFC 7628): an OAuth access token in place of a password, the standard
    /// way. `host` and `port` are the server's, as connected to. A server that doesn't offer it
    /// isn't shown the token. 535 and friends → `ProtoError::Auth`; when the server's reasons
    /// say the token doesn't cover mail, one that says so ([`ProtoError::is_scope_missing`]).
    pub fn auth_oauthbearer(&mut self, user: &str, host: &str, port: u16, token: &str) -> Result<(), ProtoError> {
        let payload = oauthbearer(user, host, port, token)?;
        let offered = self.ext.auth_oauthbearer;
        self.auth_token("OAUTHBEARER", offered, token, &payload, FAILURE_ANSWER)
    }

    /// Why the server refused the last token sign-in, when it said in the way RFC 7628 has it.
    /// (What the sign-in does with it: a refusal for want of a scope is said as one,
    /// [`ProtoError::is_scope_missing`].)
    #[cfg(test)]
    pub(crate) fn sasl_failure(&self) -> Option<&SaslFailure> {
        self.sasl_failure.as_ref()
    }

    /// A token sign-in with SASL `mechanism`: `payload` (base64) as the client's message, and
    /// `failure_answer` for the server's reasons when it refuses.
    fn auth_token(&mut self, mechanism: &str, offered: bool, token: &str, payload: &str, failure_answer: &str) -> Result<(), ProtoError> {
        self.sasl_failure = None;
        if !offered {
            return Err(ProtoError::Unsent(said!("the server offers no way to sign in with an access token")));
        }
        self.secrets.add(token);
        self.secrets.add(payload);
        self.verb = Some("AUTH");
        let line = format!("AUTH {mechanism} {payload}");
        let reply = if line.len() <= MAX_COMMAND {
            self.secret_command(&line, &format!("AUTH {mechanism} ***"))?
        } else {
            // Too long for one line, as tokens mostly are: wait for the server to ask (RFC 4954 §4).
            let ask = self.command(&format!("AUTH {mechanism}"))?;
            if ask.code != 334 {
                return Err(self.sign_in_failed(&ask));
            }
            self.secret_command(payload, "***")?
        };
        match reply.code {
            235 => Ok(()),
            334 => {
                // A refusal comes in two parts: the reasons (JSON in base64), and, once they
                // have been answered as the mechanism has it, the verdict.
                self.sasl_failure = reply.lines.first().and_then(|reasons| SaslFailure::read(reasons.as_bytes()));
                let verdict = self.command(failure_answer)?;
                match verdict.code {
                    235 => {
                        self.sasl_failure = None;
                        Ok(())
                    }
                    334 => {
                        let _ = self.command("*");
                        Err(ProtoError::Auth(said!("the server asked for more than a user name and access token")))
                    }
                    _ => {
                        let refused = self.sign_in_failed(&verdict);
                        Err(crate::oauthbearer::refusal(self.sasl_failure.as_ref(), refused))
                    }
                }
            }
            _ => Err(self.sign_in_failed(&reply)),
        }
    }

    /// MAIL FROM, RCPT TO (every recipient must be accepted), DATA with CRLF normalisation and dot-stuffing.
    pub fn send(&mut self, from: &str, recipients: &[&str], message: &[u8]) -> Result<(), ProtoError> {
        self.send_with(from, recipients, message, false).map(|_| ())
    }

    /// Like [`send`]. When `delivery_receipt` is set and the server offered `DSN` (RFC 3461),
    /// `MAIL FROM` carries `RET=HDRS` and each `RCPT TO` carries `NOTIFY=SUCCESS,FAILURE`.
    /// Returns whether that request went with the message. A server that did not offer `DSN`
    /// still takes the message, and the return is false.
    pub fn send_with(&mut self, from: &str, recipients: &[&str], message: &[u8], delivery_receipt: bool) -> Result<bool, ProtoError> {
        self.refusal = None;
        self.handed_over = false;
        self.queued_as = None;
        // Nothing is sent unless every address is safe to put on a command line.
        if !from.is_empty() && !is_address(from) {
            return Err(bad_address(from));
        }
        if recipients.is_empty() {
            return Err(ProtoError::Protocol(said!("the message has no recipients")));
        }
        if recipients.len() > MAX_RECIPIENTS {
            return Err(ProtoError::Protocol(said!("the message has too many recipients")));
        }
        if let Some(bad) = recipients.iter().find(|r| !is_address(r)) {
            return Err(bad_address(bad));
        }
        let (data, size) = data_block(message);
        let mut mail = format!("MAIL FROM:<{from}>");
        if self.ext.size.is_some() {
            mail.push_str(&format!(" SIZE={size}"));
        }
        if self.ext.eight_bit_mime && !message.is_ascii() {
            mail.push_str(" BODY=8BITMIME");
        }
        // RET=HDRS and NOTIFY=SUCCESS,FAILURE only when EHLO named DSN, and only when the lines
        // still fit (RFC 5321's command limit). Otherwise the message goes without the request.
        let notify = " NOTIFY=SUCCESS,FAILURE";
        let asked = delivery_receipt
            && self.ext.dsn
            && mail.len().saturating_add(" RET=HDRS".len()) <= MAX_COMMAND
            && recipients.iter().all(|rcpt| "RCPT TO:<>".len().saturating_add(rcpt.len()).saturating_add(notify.len()) <= MAX_COMMAND);
        if asked {
            mail.push_str(" RET=HDRS");
        }
        let reply = self.command(&mail)?;
        if reply.class() != 2 {
            self.refusal = Some(reply.code);
            return Err(self.refused(&reply));
        }
        for rcpt in recipients {
            let line = if asked { format!("RCPT TO:<{rcpt}>{notify}") } else { format!("RCPT TO:<{rcpt}>") };
            let reply = self.command(&line)?;
            if reply.class() != 2 {
                self.refusal = Some(reply.code);
                let refused = match self.refused(&reply) {
                    // (The address, then what the server said of it: no words of MailCraft's to say.)
                    ProtoError::Rejected(text) => {
                        ProtoError::Rejected(Text::new("{rcpt}: {text}", vec![("rcpt", Arg::Plain(rcpt.to_string())), ("text", Arg::said(text))]))
                    }
                    other => other,
                };
                return Err(self.give_up(refused));
            }
        }
        let reply = self.command("DATA")?;
        if reply.code != 354 {
            self.refusal = Some(reply.code);
            let refused = self.refused(&reply);
            return Err(self.give_up(refused));
        }
        log::trace!("C: ({size} bytes)");
        self.handed_over = true;
        if let Err(cut_off) = self.wire.write(&data).and_then(|()| self.wire.flush()) {
            // A server that turns a message down while it is being written says so and hangs up: what
            // it said may still be there to read, and only a refusal of it is taken from there.
            if cut_off == crate::line::closed()
                && let Ok(reply) = self.reply()
                && matches!(reply.class(), 4 | 5)
            {
                self.refusal = Some(reply.code);
                return Err(self.refused(&reply));
            }
            return Err(cut_off);
        }
        let reply = self.reply()?;
        if reply.class() != 2 {
            // Only a 4xx or a 5xx refuses it. Another answer (a 1xx, a 3xx, a 6xx) leaves it unknown
            // whether the server took it, so `may_have_gone` stays true and it isn't sent again.
            if matches!(reply.class(), 4 | 5) {
                self.refusal = Some(reply.code);
            }
            return Err(self.refused(&reply));
        }
        self.queued_as = queued_id(&reply);
        Ok(asked)
    }

    /// Whether the server refused the last [`hello`](Self::hello) or [`send`](Self::send) for good:
    /// a 5xx reply to the greeting, MAIL, RCPT, DATA or the message itself (RFC 5321 §4.2.1), which the same message sent again
    /// gets again. Not a 4xx (try again later), nor a 530 (RFC 4954 §6: a sign-in is wanted,
    /// the account's to put right, not the message's), nor a send cut off without a refusal.
    pub fn refused_for_good(&self) -> bool {
        self.refusal.is_some_and(|code| code / 100 == 5 && code != 530)
    }

    /// Whether the last [`send`](Self::send) handed the message over (began writing it after the
    /// server's 354) and no reply refused it: an error from then on leaves it unknown whether the
    /// server took it. Before that, nothing of the message reached the server.
    pub fn may_have_gone(&self) -> bool {
        self.handed_over && self.refusal.is_none()
    }

    /// Whether the last [`send`](Self::send) was answered with a 421: the server is closing the
    /// connection (RFC 5321 §3.8), and nothing more can be sent on it.
    pub fn is_closing(&self) -> bool {
        self.refusal == Some(421)
    }

    /// The Message-ID the server gave the message the last [`send`](Self::send) handed it, when its
    /// reply named one: Microsoft's servers write one of their own in place of the message's
    /// (keeping the first in `X-Microsoft-Original-Message-ID`) and say it as they take it
    /// (`250 2.0.0 OK <id> [Hostname=…]`). Without the angle brackets; `None` when the reply named
    /// none, or one that isn't plainly a Message-ID.
    pub fn queued_as(&self) -> Option<&str> {
        self.queued_as.as_deref()
    }

    /// Forget what [`queued_as`](Self::queued_as) answers, before what may send nothing: the
    /// message before keeps its Message-ID to itself.
    pub fn forget_queued_as(&mut self) {
        self.queued_as = None;
    }

    /// QUIT. A server that hangs up without answering has quit all the same.
    pub fn quit(mut self) -> Result<(), ProtoError> {
        match self.command("QUIT") {
            Ok(reply) if reply.class() == 2 => Ok(()),
            Ok(reply) => Err(self.refused(&reply)),
            // A server that hangs up instead of saying goodbye has quit all the same.
            Err(ProtoError::Io(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Forget the message being composed, so the session can go on; hands the error back.
    fn give_up(&mut self, error: ProtoError) -> ProtoError {
        let _ = self.command("RSET");
        error
    }

    fn command(&mut self, line: &str) -> Result<Reply, ProtoError> {
        self.secret_command(line, line)
    }

    /// Send `line`; the log gets `shown` instead.
    fn secret_command(&mut self, line: &str, shown: &str) -> Result<Reply, ProtoError> {
        log::trace!("C: {}", for_trace(&self.secrets.hide(shown)));
        self.refused = false;
        let mut out = Vec::with_capacity(line.len() + 2);
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
        self.wire.write(&out)?;
        self.wire.flush()?;
        let reply = self.reply()?;
        self.refused = matches!(reply.class(), 4 | 5);
        Ok(reply)
    }

    fn reply(&mut self) -> Result<Reply, ProtoError> {
        let mut reply = Reply { code: 0, lines: Vec::new() };
        for n in 0..MAX_REPLY_LINES {
            let raw = self.wire.read_line()?;
            let line = String::from_utf8_lossy(&raw);
            log::trace!("S: {}", for_trace(&self.secrets.hide(&line)));
            // Three digits, then `-` (more lines follow), a space or nothing (the last line).
            let code = line.get(..3).filter(|d| d.bytes().all(|b| b.is_ascii_digit())).and_then(|d| d.parse::<u16>().ok());
            let rest = line.get(3..).unwrap_or("");
            let more = match (code, rest.chars().next()) {
                (Some(code), Some('-')) if n == 0 || code == reply.code => true,
                (Some(code), Some(' ') | None) if n == 0 || code == reply.code => false,
                _ => return Err(ProtoError::Protocol(said!("\"{line}\" is not an SMTP reply", line = tidy(&self.secrets.hide(&line))))),
            };
            reply.code = code.unwrap_or(0);
            reply.lines.push(rest.get(1..).unwrap_or("").to_string());
            if !more {
                return Ok(reply);
            }
        }
        Err(ProtoError::Protocol(said!("the server's reply has too many lines")))
    }

    /// The error for a reply that isn't the one hoped for.
    fn refused(&self, reply: &Reply) -> ProtoError {
        // Hidden before it is shortened: a secret cut in half would no longer be recognised.
        let text = tidy(&self.secrets.hide(&reply.text()));
        if matches!(reply.class(), 4 | 5) { ProtoError::Rejected(text.into()) } else { ProtoError::Protocol(text.into()) }
    }

    /// A refused password. Only 535 says that the credentials are invalid (RFC 4954 §6). What else
    /// a server says no with (a mechanism it doesn't take, encryption it wants, a policy, too many
    /// tries) may be said of a good password, which is not to be forgotten over it (#2804).
    fn password_refused(&mut self, reply: &Reply) -> ProtoError {
        match self.refused(reply) {
            // (Said before the password went out, it is about something else.)
            ProtoError::Rejected(text) if reply.code == 535 && self.password_sent => ProtoError::Auth(text),
            // (A mechanism it doesn't know, 504, or encryption it wants, 530 and 538: not the password.)
            ProtoError::Rejected(text) if reply.class() == 4 || matches!(reply.code, 500..=504 | 530 | 538) => ProtoError::SignInBusy(text),
            ProtoError::Rejected(text) => {
                // A 5xx other than the named ones above (535, and the 500-504/530/538 the server
                // itself says are about the command, not the password) may be said of a good
                // password (#2804), so the account check must not name a command with it (#1289).
                self.refused = false;
                ProtoError::NotSignedIn(text)
            }
            other => other,
        }
    }

    /// The answer to a password that was sent.
    fn password_verdict(&mut self, reply: &Reply) -> Result<(), ProtoError> {
        match reply.code {
            235 => Ok(()),
            334 => {
                // Another question we have no answer to: cancel the exchange (RFC 4954 §4).
                let _ = self.command("*");
                // The server didn't refuse a command; we gave up. These are our own words, so no
                // command is named with them (#1289).
                self.refused = false;
                Err(ProtoError::SignInBusy(said!("the server asked for more than a user name and password")))
            }
            _ => Err(self.password_refused(reply)),
        }
    }

    /// A refused token. Only a permanent refusal (5xx) is `Auth`, a sign-in to ask for again;
    /// a 4xx ("454 4.7.0 Temporary authentication failure") is temporary and stays `Rejected`,
    /// so that a good saved password isn't forgotten over it (RFC 4954 §6).
    fn sign_in_failed(&mut self, reply: &Reply) -> ProtoError {
        match self.refused(reply) {
            ProtoError::Rejected(text) if reply.class() == 5 => ProtoError::Auth(text),
            other => other,
        }
    }
}

/// The extensions named in an EHLO reply (its first line is the server's name).
fn extensions(lines: &[String]) -> Extensions {
    let mut ext = Extensions::default();
    for line in lines.iter().skip(1) {
        let upper = line.to_ascii_uppercase();
        // `AUTH=PLAIN LOGIN` is how some old servers spell `AUTH PLAIN LOGIN`.
        let mut words = upper.split([' ', '\t', '=']).filter(|w| !w.is_empty());
        match words.next() {
            Some("STARTTLS") => ext.starttls = true,
            Some("8BITMIME") => ext.eight_bit_mime = true,
            Some("DSN") => ext.dsn = true,
            Some("SIZE") => ext.size = Some(words.next().and_then(|n| n.parse().ok()).unwrap_or(0)),
            Some("AUTH") => {
                for mechanism in words {
                    match mechanism {
                        "PLAIN" => ext.auth_plain = true,
                        "LOGIN" => ext.auth_login = true,
                        "XOAUTH2" => ext.auth_xoauth2 = true,
                        "OAUTHBEARER" => ext.auth_oauthbearer = true,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    ext
}

/// Visible ASCII without spaces: safe as one word of a command line.
fn is_word(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && s.bytes().all(|b| b.is_ascii_graphic())
}

/// An address that can go between `<` and `>` as it is.
fn is_address(s: &str) -> bool {
    is_word(s) && s.len() <= MAX_ADDRESS && !s.contains(['<', '>'])
}

fn bad_address(address: &str) -> ProtoError {
    ProtoError::Protocol(said!("\"{address}\" can't be used as an address", address = tidy(address)))
}

/// The Message-ID a reply to the message names (`250 2.0.0 OK <id> [Hostname=…]`): the first word
/// that is wholly `<…@…>`, of visible ASCII, at most [`MAX_QUEUED_ID`] long. A reply is the
/// server's to write: anything else names none.
fn queued_id(reply: &Reply) -> Option<String> {
    reply.lines.iter().flat_map(|line| line.split_ascii_whitespace()).find_map(|word| {
        let id = word.strip_prefix('<')?.strip_suffix('>')?;
        let (local, domain) = id.split_once('@')?;
        let plain = id.len() <= MAX_QUEUED_ID && id.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'));
        (plain && !local.is_empty() && !domain.is_empty() && !domain.contains('@')).then(|| id.to_string())
    })
}

/// The message as DATA wants it: every line ending CRLF, a leading dot doubled, the closing
/// `.` line added. Also returns the size without the added dots and closing line (RFC 1870).
fn data_block(message: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::with_capacity(message.len().saturating_add(message.len() / 32).saturating_add(8));
    let mut dots = 0usize;
    let mut line_start = true;
    let mut bytes = message.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        match b {
            b'\r' => {
                bytes.next_if_eq(&b'\n');
                out.extend_from_slice(b"\r\n");
                line_start = true;
            }
            b'\n' => {
                out.extend_from_slice(b"\r\n");
                line_start = true;
            }
            b'.' if line_start => {
                out.extend_from_slice(b"..");
                dots += 1;
                line_start = false;
            }
            _ => {
                out.push(b);
                line_start = false;
            }
        }
    }
    if !line_start {
        out.extend_from_slice(b"\r\n");
    }
    let size = out.len().saturating_sub(dots);
    out.extend_from_slice(b".\r\n");
    (out, size)
}

#[cfg(test)]
mod cut_off_tests;
#[cfg(test)]
mod dsn_tests;
#[cfg(test)]
mod tests;

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending through the account's outgoing (SMTP) server.

use std::borrow::Cow;
use std::sync::atomic::AtomicBool;

use mailcraft_mime_model::WriteOptions;
use mailcraft_model::{Account, Message, Security};
use mailcraft_proto::ProtoError;
use mailcraft_proto::smtp::Smtp;

use crate::transport::{self, Patience, Service, Stream};
use crate::{NetError, not_signed_in};
use mailcraft_i18n::{Arg, said};

/// What the client calls itself in EHLO: an address literal that says nothing about this machine.
const CLIENT_NAME: &str = "[127.0.0.1]";
/// Longest address sent in an envelope.
const MAX_ADDRESS: usize = 254;

/// Who a message goes from and to, as SMTP is told (not as the message's headers say).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Envelope {
    pub(crate) from: String,
    pub(crate) recipients: Vec<String>,
}

impl Envelope {
    /// The address the message is from when that is the account's own or one of its sender
    /// addresses (#797), else the account's own; and To + Cc + Bcc, each address once.
    pub(crate) fn of(account: &Account, message: &Message) -> Result<Envelope, NetError> {
        // A message to be Digitally signed that isn't goes nowhere (#30 R19).
        if mailcraft_mime_model::signature_missing(message) {
            return Err(NetError::Config(said!("it was to be Digitally signed and wasn't, so it wasn't sent")));
        }
        // And one to be Encrypted that isn't goes nowhere either (#30 part 7).
        if mailcraft_mime_model::encryption_missing(message) {
            return Err(NetError::Config(said!("it was to be Encrypted and wasn't, so it wasn't sent")));
        }
        let from = match account.sender_address(&message.from.email) {
            Some(sender) => sender.email.trim(),
            None => account.email.trim(),
        };
        if !is_address(from) {
            return Err(NetError::Config(said!("the account has no usable e-mail address to send from")));
        }
        // (An Encrypted message whose Bcc recipients are each given a message of their own goes to
        // the others alone: theirs are sent by themselves, see `deliver_all`.)
        let main = message.for_main();
        let mut recipients: Vec<String> = Vec::new();
        for address in main.recipients() {
            let email = address.email.trim();
            if email.is_empty() {
                continue;
            }
            // Leaving someone out silently would be worse than not sending.
            if !is_address(email) {
                return Err(NetError::Config(said!("\"{address}\" isn't an address mail can be sent to", address = shown(email))));
            }
            if !recipients.iter().any(|r| r.eq_ignore_ascii_case(email)) {
                recipients.push(email.to_string());
            }
        }
        // (A message to Bcc recipients alone has no message but theirs: nobody is left for this one,
        // and `deliver_all` sends none.)
        let theirs_alone = !message.blind_copies.is_empty() || !message.blind_sent.is_empty();
        if recipients.is_empty() && !theirs_alone {
            return Err(NetError::Config(said!("the message has no recipients")));
        }
        Ok(Envelope { from: from.to_string(), recipients })
    }

    /// The same sender, and this one address (a Bcc recipient's message of their own).
    fn to_one(&self, address: &str) -> Result<Envelope, NetError> {
        let to = address.trim();
        if !is_address(to) {
            return Err(NetError::Config(said!("\"{address}\" isn't an address mail can be sent to", address = shown(to))));
        }
        Ok(Envelope { from: self.from.clone(), recipients: vec![to.to_string()] })
    }
}

/// `local@domain` in visible ASCII, safe to put on an SMTP command line.
fn is_address(email: &str) -> bool {
    let plain = email.len() <= MAX_ADDRESS && email.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>' | b',' | b';' | b'"'));
    plain && email.split_once('@').is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty() && !domain.contains('@'))
}

/// An address for an error message: short, and without control characters.
fn shown(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// Connect to the account's outgoing server, encrypt as it asks, and sign in when there is a
/// user name, a password, and a server that offers a way, unless the owner said the server takes
/// mail without one ([`Account::outgoing_without_sign_in`], a relay): it is then never shown the
/// password. An account that signs in with OAuth always does, with `secret` as its access token
/// (XOAUTH2).
pub(crate) fn open_smtp<'a>(account: &Account, secret: &str) -> Result<Smtp<Stream<'a>>, NetError> {
    open_smtp_with(account, secret, &Patience::default(), None)
}

/// [`open_smtp`], waiting as `patience` says, and giving up at once when `cancel` is set while
/// it is under way.
pub(crate) fn open_smtp_with<'a>(
    account: &Account,
    secret: &str,
    patience: &Patience,
    cancel: Option<&'a AtomicBool>,
) -> Result<Smtp<Stream<'a>>, NetError> {
    open_smtp_configured(account, secret, patience, cancel, false)
}

/// GOA's authenticated SMTP configuration must not fall back to anonymous delivery.
pub(crate) fn open_smtp_configured<'a>(
    account: &Account,
    secret: &str,
    patience: &Patience,
    cancel: Option<&'a AtomicBool>,
    require_password: bool,
) -> Result<Smtp<Stream<'a>>, NetError> {
    let server = account.outgoing.as_ref().ok_or_else(|| NetError::Config(said!("the account has no outgoing server")))?;
    crate::sync::token_may_go_to(account, server, "smtp.gmail.com")?;
    let user = account.login();
    if account.oauth.is_some() {
        if user.is_empty() {
            return Err(NetError::Config(said!("the account has no user name or e-mail address to sign in with")));
        }
        // Without a token there is nothing to show the server: no connection is made.
        if secret.is_empty() {
            return Err(not_signed_in(account));
        }
    }
    let (mut stream, host) = transport::open(server, Service::Smtp, patience)?;
    stream.watch(cancel);
    let mut smtp = Smtp::connect(stream)?;
    let mut offered = smtp.hello(CLIENT_NAME)?;
    if server.security == Security::StartTls {
        // Never carry on in the clear when encryption was asked for.
        if !offered.starttls {
            return Err(NetError::Tls { host, reason: said!("the server doesn't offer STARTTLS") });
        }
        let plain = smtp.starttls()?;
        smtp = Smtp::resume(transport::upgrade(plain, &host)?);
        offered = smtp.hello(CLIENT_NAME)?;
    }
    if require_password && (!offered.auth_plain && !offered.auth_login || secret.is_empty() || user.is_empty()) {
        return Err(NetError::Config(said!("GNOME requires SMTP authentication, but this server does not offer a supported sign-in.")));
    }
    if account.oauth.is_some() {
        // A server that doesn't take tokens is an error, not a reason to go on unsigned.
        smtp.auth_xoauth2(user, secret)?;
    } else if !account.outgoing_without_sign_in && !user.is_empty() && !secret.is_empty() && (offered.auth_plain || offered.auth_login) {
        smtp.auth(user, secret)?;
    }
    Ok(smtp)
}

/// The message as it goes out: one that was never dated is dated now.
pub(crate) fn dated(message: &Message) -> Cow<'_, Message> {
    if message.date == 0 { Cow::Owned(Message { date: mailcraft_time::now(), ..message.clone() }) } else { Cow::Borrowed(message) }
}

/// Whether the server's words ask for a sign-in: a 530, or an enhanced status code of class 7
/// ("security or policy", `5.7.x`; `4.7.x` for a refusal that may be tried again), which is how a relay
/// refuses at MAIL or at RCPT ("554 5.7.1 Relay access denied", the address in front of it).
/// Not when it asks for STARTTLS, which a 530 says too.
fn wants_sign_in(said: &str) -> bool {
    if said.to_ascii_lowercase().contains("starttls") {
        return false;
    }
    said.split_whitespace().any(|word| word == "530" || is_security_status(word))
}

/// `4.7.1`, `5.7.0`, `5.7.26`: an enhanced status code (RFC 3463) of class 7.
fn is_security_status(word: &str) -> bool {
    let mut parts = word.split('.');
    let (class, subject, detail) = (parts.next(), parts.next(), parts.next());
    matches!(class, Some("4" | "5"))
        && subject == Some("7")
        && detail.is_some_and(|d| (1..=3).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_none()
}

/// What a relay that was told "no sign-in" says when it turns out to want one (530, or 5.7.x:
/// "authentication required", "relay access denied"): what the server said, with a hint to untick the choice (#836). Anything else is
/// left as it is.
pub(crate) fn relay_hint(account: &Account, e: NetError) -> NetError {
    match e {
        NetError::Proto(ProtoError::Rejected(why)) if account.outgoing_without_sign_in && wants_sign_in(&why.to_string()) => {
            NetError::Proto(ProtoError::Rejected(said!(
                "{server} (This server wants a sign-in: untick \"My outgoing server needs no sign-in\" in the account's settings.)",
                server = Arg::said(why)
            )))
        }
        other => other,
    }
}

/// Whether `e`, from handing a message to `smtp`, says the server will never take that message
/// as it is (#2347): it refused it with a 5xx ([`Smtp::refused_for_good`]). Not when a relay told
/// "no sign-in" asks for one after all (#836): that is the account's to put right, and the message
/// goes once it is. Any other refusal of class 7 ("550 5.7.1 rejected by policy") is for good.
pub(crate) fn refused_for_good(smtp: &Smtp<Stream<'_>>, account: &Account, e: &NetError) -> bool {
    match e {
        NetError::Proto(ProtoError::Rejected(why)) => {
            smtp.refused_for_good() && !(account.outgoing_without_sign_in && asks_for_sign_in(&why.to_string()))
        }
        _ => false,
    }
}

/// Whether a refusal asks for a sign-in in so many words: a 530, or one that names
/// authentication or relaying ("554 5.7.1 Relay access denied"). Not when it asks for STARTTLS.
/// Only the server's reply is read, from its code on: never the address put in front of it.
pub(crate) fn asks_for_sign_in(said: &str) -> bool {
    let reply: Vec<&str> = said.split_whitespace().skip_while(|word| !(word.len() == 3 && word.bytes().all(|b| b.is_ascii_digit()))).collect();
    let lower = reply.join(" ").to_ascii_lowercase();
    !lower.contains("starttls") && (reply.first() == Some(&"530") || lower.contains("authenticat") || lower.contains("relay"))
}

/// Hand one message to an open session.
pub(crate) fn deliver(smtp: &mut Smtp<Stream<'_>>, envelope: &Envelope, message: &Message) -> Result<(), NetError> {
    let message = dated(message);
    // Bcc recipients are in the envelope only.
    let options = WriteOptions { include_bcc: false, offset_minutes: mailcraft_time::local_offset_minutes(message.date) };
    let bytes = mailcraft_mime_model::write_to_send(&message, &options);
    let recipients: Vec<&str> = envelope.recipients.iter().map(String::as_str).collect();
    smtp.send(&envelope.from, &recipients, &bytes)?;
    Ok(())
}

/// Hand a message to an open session, and the message each of its Bcc recipients is given of
/// their own first when it is Encrypted (#30 part 7: one message for everybody would name their
/// keys), each to them alone. The Bcc recipients whose message went are put in `went` as it goes,
/// also when a later one fails: a message cut off part way is sent again to the rest alone, never
/// to them twice. A message to Bcc recipients alone has none but theirs.
pub(crate) fn deliver_all(smtp: &mut Smtp<Stream<'_>>, account: &Account, message: &Message, went: &mut Vec<String>) -> Result<(), NetError> {
    let envelope = Envelope::of(account, message)?;
    for (address, copy) in message.blind_messages(false) {
        if mailcraft_mime_model::body_not_encrypted(&copy) {
            return Err(NetError::Config(said!("it was to be Encrypted and wasn't, so it wasn't sent")));
        }
        deliver(smtp, &envelope.to_one(&address)?, &copy)?;
        went.push(address);
    }
    if envelope.recipients.is_empty() {
        return Ok(());
    }
    deliver(smtp, &envelope, message)
}

/// Send one message through the account's outgoing server.
///
/// `secret` is the account's password, or the access token of an account that signs in with
/// OAuth ([`Account::oauth`]).
pub fn send(account: &Account, secret: &str, message: &Message) -> Result<(), NetError> {
    // A message that can't be sent is found out before any connection is made.
    Envelope::of(account, message)?;
    // (One with messages of their own for Bcc recipients goes only by a run, which keeps who had
    // theirs should a later one fail: here that would be lost, and a try again give them a second,
    // CodeRabbit on #1116.)
    if !message.blind_copies.is_empty() {
        return Err(NetError::Config(said!("a message Encrypted for Bcc recipients is sent by Send/Receive, which keeps track of who has theirs")));
    }
    let mut smtp = open_smtp(account, secret).map_err(|e| e.without(secret))?;
    let sent = deliver_all(&mut smtp, account, message, &mut Vec::new()).map_err(|e| relay_hint(account, e).without(secret));
    let _ = smtp.quit();
    sent
}

#[cfg(test)]
mod tests {
    use mailcraft_model::Address;

    use super::*;

    fn account() -> Account {
        Account { email: " ada@example.org ".into(), ..Default::default() }
    }

    fn to(addresses: &[&str]) -> Vec<Address> {
        addresses.iter().map(|a| Address::new("Someone", *a)).collect()
    }

    #[test]
    fn the_envelope_has_every_recipient_once() {
        let message = Message {
            to: to(&["bob@example.org", "carol@example.org"]),
            cc: to(&["BOB@example.org", "dave@example.org", ""]),
            bcc: to(&["erin@example.org", "carol@example.org"]),
            ..Default::default()
        };
        let envelope = Envelope::of(&account(), &message).unwrap();
        assert_eq!(envelope.from, "ada@example.org");
        assert_eq!(envelope.recipients, ["bob@example.org", "carol@example.org", "dave@example.org", "erin@example.org"]);
    }

    #[test]
    fn messages_that_cannot_be_sent_are_config_errors() {
        let config = |account: &Account, message: &Message| match Envelope::of(account, message) {
            Err(NetError::Config(why)) => why.to_string(),
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert_eq!(config(&account(), &Message::default()), "the message has no recipients");
        assert_eq!(config(&account(), &Message { to: to(&["", "  "]), ..Default::default() }), "the message has no recipients");
        for bad in
            ["bob", "bob@", "@example.org", "bob smith@example.org", "bob@example.org>\r\nRCPT TO:<eve@example.org", "bøb@example.org", "a@b@c"]
        {
            let why = config(&account(), &Message { to: to(&["carol@example.org", bad]), ..Default::default() });
            assert!(why.contains("isn't an address"), "{bad:?}: {why}");
            assert!(!why.contains('\r') && !why.contains('\n'));
        }
        let nobody = Account::default();
        assert!(config(&nobody, &Message { to: to(&["bob@example.org"]), ..Default::default() }).contains("send from"));
        // An intranet address without a dot is fine.
        assert!(Envelope::of(&account(), &Message { to: to(&["root@localhost"]), ..Default::default() }).is_ok());
    }
}

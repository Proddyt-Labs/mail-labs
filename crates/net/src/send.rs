// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending through the account's outgoing (SMTP) server.

use std::borrow::Cow;
use std::sync::atomic::AtomicBool;

use mailcraft_mime_model::WriteOptions;
use mailcraft_model::{Account, Message, Security, Server};
use mailcraft_proto::ProtoError;
use mailcraft_proto::smtp::Smtp;

use crate::transport::{self, Patience, Service, Stream};
use crate::{NetError, not_signed_in};
use mailcraft_i18n::{Arg, Text, said};

/// What the client calls itself in EHLO on a connection that isn't encrypted yet, and when the
/// account's address gives no name to use: an address literal that says nothing about the owner
/// or this machine.
const CLIENT_LITERAL: &str = "[127.0.0.1]";
/// Longest domain name given in EHLO (RFC 1035 §2.3.4).
const MAX_CLIENT_NAME: usize = 253;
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
        // Before the account's own trouble: what is wrong with the message is wrong whoever sends it.
        if let Some(why) = unsendable(message) {
            return Err(NetError::Config(why));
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
            if !recipients.iter().any(|r| r.eq_ignore_ascii_case(email)) {
                recipients.push(email.to_string());
            }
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

/// Why `message` can't go however often it is tried: a recipient, on any line, that isn't an
/// address MailCraft can give an SMTP server, or nobody to send it to. Only changing the message
/// puts that right, so a run holds it in the Outbox (#1686).
pub(crate) fn unsendable(message: &Message) -> Option<Text> {
    // (A message to Bcc recipients alone has no message but theirs: nobody is left for this one,
    // and `deliver_all` sends none.)
    let mut anyone = !message.blind_copies.is_empty() || !message.blind_sent.is_empty();
    for address in message.recipients() {
        let email = address.email.trim();
        if email.is_empty() {
            continue;
        }
        // Leaving someone out silently would be worse than not sending.
        if !is_address(email) {
            return Some(said!("\"{address}\" isn't an address mail can be sent to", address = shown(email)));
        }
        anyone = true;
    }
    (!anyone).then(|| said!("the message has no recipients"))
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
    open_smtp_noting(account, secret, patience, cancel, require_password, &mut None)
}

/// [`open_smtp_configured`], noting in `refused` the command the server refused; meaningful only
/// with a [`ProtoError::Rejected`].
pub(crate) fn open_smtp_noting<'a>(
    account: &Account,
    secret: &str,
    patience: &Patience,
    cancel: Option<&'a AtomicBool>,
    require_password: bool,
    refused: &mut Option<&'static str>,
) -> Result<Smtp<Stream<'a>>, NetError> {
    let server = account.outgoing.as_ref().ok_or_else(|| NetError::Config(said!("the account has no outgoing server")))?;
    crate::sync::token_may_go_to(account, server, "smtp.gmail.com")?;
    // An account that signs in on the provider's page shows the token under the account's name;
    // any other may give the outgoing server a name of its own (#1089).
    let user = if account.oauth.is_some() { account.login() } else { account.outgoing_login() };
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
    let mut smtp = Smtp::connect(stream).map_err(|e| crate::port_hint::no_greeting(server, Service::Smtp, e))?;
    // The account's domain goes only inside TLS (#1885). A connection that isn't encrypted yet
    // (before STARTTLS, or a plain one, which goes only to this machine) is greeted with the
    // literal, so the greeting itself names nothing of the owner's in the clear; RFC 3207 has the
    // client greet again after STARTTLS.
    let name = client_name(account);
    let mut offered = greet(&mut smtp, if server.security == Security::Tls { name.as_str() } else { CLIENT_LITERAL }, refused)?;
    if server.security == Security::StartTls {
        // Never carry on in the clear when encryption was asked for.
        if !offered.starttls {
            return Err(NetError::Tls { host, reason: said!("the server doesn't offer STARTTLS") });
        }
        // (`starttls` takes the session with it, so its refusal is named here.)
        let plain = smtp.starttls().inspect_err(|_| *refused = Some("STARTTLS"))?;
        smtp = Smtp::resume(transport::upgrade(plain, &host)?);
        offered = greet(&mut smtp, &name, refused)?;
    }
    if require_password {
        if secret.is_empty() || user.is_empty() {
            return Err(NetError::Config(said!("Type the outgoing server's password")));
        }
        if !offered.auth_plain && !offered.auth_login {
            return Err(NetError::Config(said!(
                "This account signs in to its outgoing server, but the server offers no sign-in MailCraft supports."
            )));
        }
    }
    let signed_in = sign_in_smtp(&mut smtp, account, server, user, secret, &offered);
    *refused = smtp.refused_command();
    signed_in?;
    Ok(smtp)
}

/// Sign `smtp` in as `account`, the way `offered` and the settings say.
fn sign_in_smtp(
    smtp: &mut Smtp<Stream<'_>>,
    account: &Account,
    server: &Server,
    user: &str,
    secret: &str,
    offered: &mailcraft_proto::smtp::Extensions,
) -> Result<(), NetError> {
    if let Some(oauth) = account.oauth.as_ref().filter(|o| o.provider == mailcraft_model::OAuthProvider::Custom) {
        // An own identity provider's token, the way the server and the settings say.
        match crate::sync::token_mechanism(oauth.mechanism, offered.auth_oauthbearer, offered.auth_xoauth2)? {
            mailcraft_model::SaslChoice::XOAuth2 => smtp.auth_xoauth2(user, secret)?,
            _ => smtp.auth_oauthbearer(user, server.host.trim(), server.port, secret)?,
        }
    } else if account.oauth.is_some() {
        // A server that doesn't take tokens is an error, not a reason to go on unsigned.
        smtp.auth_xoauth2(user, secret)?;
    } else if !account.outgoing_without_sign_in && !user.is_empty() && !secret.is_empty() && (offered.auth_plain || offered.auth_login) {
        smtp.auth(user, secret).map_err(|e| crate::sync::after_password(e, smtp.password_was_sent()))?;
    }
    Ok(())
}

/// Greet the server as `name`. A server that refuses a name for the account's own domain
/// ("550 Bad HELO - Host impersonating domain name", #2632) is greeted with [`CLIENT_LITERAL`]
/// instead, which names nothing; the refusal it gave first is what the owner sees if that fails too.
/// Only a refusal for good (5xx): after a "later" (4xx) the mail waits, since a server that takes
/// the literal may throw away what comes after it (#1885).
pub(crate) fn greet<S: std::io::Read + std::io::Write>(
    smtp: &mut Smtp<S>,
    name: &str,
    refused: &mut Option<&'static str>,
) -> Result<mailcraft_proto::smtp::Extensions, ProtoError> {
    let greeted = smtp.hello(name);
    // Noted before any second try: it is the first refusal that is told.
    *refused = smtp.refused_command();
    match greeted {
        Err(first @ ProtoError::Rejected(_)) if name != CLIENT_LITERAL && smtp.refused_for_good() => smtp.hello(CLIENT_LITERAL).map_err(|_| first),
        other => other,
    }
}

/// What the client calls itself in EHLO once the connection is encrypted: the domain of the
/// account's address (`example.org`), and nothing about this machine. Some hosts' filters throw
/// away mail from a client that greets with `[127.0.0.1]` after taking it (the `fightspamHG`
/// router on HostGator's servers, #1885). The domain is the account's own: the server mostly
/// learns it from the sign-in or `MAIL FROM` as well, but not from a relay account sending from
/// an address on another domain, so it goes only inside TLS, to the server the owner chose. An
/// address whose domain isn't a plain host name of two labels or more (`localhost`, a number,
/// non-ASCII, too long) gives [`CLIENT_LITERAL`] instead, and so does a server that refuses the
/// domain as a name for this client ([`greet`]).
pub(crate) fn client_name(account: &Account) -> String {
    let domain = account.email.trim().rsplit_once('@').map_or("", |(_, domain)| domain);
    // One final dot is the root (`example.org.`); more than one is no host name.
    let domain = domain.strip_suffix('.').unwrap_or(domain).to_ascii_lowercase();
    let label = |l: &str| {
        (1..=63).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !l.starts_with('-') && !l.ends_with('-')
    };
    let labels: Vec<&str> = domain.split('.').collect();
    let named = domain.len() <= MAX_CLIENT_NAME
        && labels.len() >= 2
        && labels.iter().all(|l| label(l))
        && labels.last().is_some_and(|top| !top.bytes().all(|b| b.is_ascii_digit()) && *top != "localhost");
    if named { domain } else { CLIENT_LITERAL.to_string() }
}

/// The message as it goes out: one that was never dated is dated now.
pub(crate) fn dated(message: &Message) -> Cow<'_, Message> {
    if message.date == 0 { Cow::Owned(Message { date: mailcraft_time::now(), ..message.clone() }) } else { Cow::Borrowed(message) }
}

/// What a relay that was told "no sign-in" says when it turns out to want one ([`asks_for_sign_in`]:
/// "authentication required", "relay access denied"): what the server said, with a hint to untick
/// the choice (#836). Anything else is left as it is, as a refusal by policy that is held in the
/// Outbox ([`refused_for_good`]), which the same words tell apart (#2426).
pub(crate) fn relay_hint(account: &Account, e: NetError) -> NetError {
    match e {
        NetError::Proto(ProtoError::Rejected(why)) if account.outgoing_without_sign_in && asks_for_sign_in(&why.to_string()) => {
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

/// Whether `e`, from handing a message to `smtp`, leaves it unknown whether the message went
/// (AU3-26): it was being written, or was, when the connection went, or the answer to it was none
/// that makes sense ([`Smtp::may_have_gone`]). Nothing else does: a refusal, a "later" (4xx: too
/// many messages just now), a connection gone before any of the message was asked for, or a
/// message found not to be one that can go, and so never offered.
pub(crate) fn may_have_gone(smtp: &Smtp<Stream<'_>>, e: &NetError) -> bool {
    !matches!(e, NetError::Config(_)) && smtp.may_have_gone()
}

/// The connections a run lost while it was sending, one after another.
///
/// A server may hang up, or not answer in time, at one message whenever it is offered. The run
/// connects once more and goes on with the messages after it, or that one would keep them from
/// ever being tried: every run starts with it. A second one lost straight after is the server's
/// trouble, not a message's, and the rest waits for the next run.
#[derive(Default)]
pub(crate) struct LostInARow(u8);

impl LostInARow {
    /// The server answered about a message, and the connection is still there.
    pub(crate) fn answered(&mut self) {
        self.0 = 0;
    }

    /// `e`, from handing a message to `smtp`, lost the connection: whether to connect again for
    /// the `left` messages after it. Not when the message itself may have gone.
    pub(crate) fn connect_again(&mut self, smtp: &Smtp<Stream<'_>>, e: &NetError, left: usize) -> bool {
        self.0 = self.0.saturating_add(1);
        left > 0 && self.0 < 2 && !may_have_gone(smtp, e)
    }
}

/// Whether the connection is gone after `e`: it was cut off, or the server said it is closing it.
pub(crate) fn connection_gone(smtp: &Smtp<Stream<'_>>, e: &NetError) -> bool {
    e.is_fatal() || (!matches!(e, NetError::Config(_)) && smtp.is_closing())
}

/// Whether a refusal asks for a sign-in in so many words: a 530, or one with a word of its own
/// that names authentication or relaying ("554 5.7.1 Relay access denied"). Not when it asks for
/// STARTTLS. Only the server's reply is read, from its code on: never the address put in front of
/// it, nor one it repeats ("<relay-desk@example.org>: Recipient address rejected", #2426).
pub(crate) fn asks_for_sign_in(said: &str) -> bool {
    let reply: Vec<&str> = said.split_whitespace().skip_while(|word| !(word.len() == 3 && word.bytes().all(|b| b.is_ascii_digit()))).collect();
    let lower = reply.join(" ").to_ascii_lowercase();
    // Words of its own: never an address, and split at any punctuation ("Authentication/Authorization").
    let words = || {
        lower
            .split_whitespace()
            .filter(|word| !word.contains('@'))
            .flat_map(|word| word.split(|c: char| !c.is_alphanumeric()))
            .filter(|word| !word.is_empty() && word.chars().all(char::is_alphabetic))
    };
    let names = |part: &str| words().any(|word| word.contains(part));
    !lower.contains("starttls") && (reply.first() == Some(&"530") || names("authenticat") || names("relay") || words().any(|word| word == "auth"))
}

/// Hand one message to an open session. When the message asks for a delivery receipt and the
/// server offered DSN, the request goes with it (RFC 3461). Returns whether it did.
pub(crate) fn deliver(smtp: &mut Smtp<Stream<'_>>, envelope: &Envelope, message: &Message) -> Result<bool, NetError> {
    let message = dated(message);
    // Bcc recipients are in the envelope only.
    let options = WriteOptions { include_bcc: false, offset_minutes: mailcraft_time::local_offset_minutes(message.date) };
    let bytes = mailcraft_mime_model::write_to_send(&message, &options);
    let recipients: Vec<&str> = envelope.recipients.iter().map(String::as_str).collect();
    Ok(smtp.send_with(&envelope.from, &recipients, &bytes, message.delivery_receipt)?)
}

/// Hand a message to an open session, and the message each of its Bcc recipients is given of
/// their own first when it is Encrypted (#30 part 7: one message for everybody would name their
/// keys), each to them alone. The Bcc recipients whose message went are put in `went` as it goes,
/// also when a later one fails: a message cut off part way is sent again to the rest alone, never
/// to them twice. A message to Bcc recipients alone has none but theirs.
///
/// `receipt` is whether a delivery receipt went with what was accepted. On success that is the
/// message; on failure it is the copies that did go, or false when none did. The same server
/// answers for every copy.
pub(crate) fn deliver_all(
    smtp: &mut Smtp<Stream<'_>>,
    account: &Account,
    message: &Message,
    went: &mut Vec<String>,
    receipt: &mut bool,
) -> Result<bool, NetError> {
    let envelope = Envelope::of(account, message)?;
    *receipt = false;
    for (address, copy) in message.blind_messages(false) {
        if mailcraft_mime_model::body_not_encrypted(&copy) {
            return Err(NetError::Config(said!("it was to be Encrypted and wasn't, so it wasn't sent")));
        }
        *receipt = deliver(smtp, &envelope.to_one(&address)?, &copy)?;
        went.push(address);
    }
    if envelope.recipients.is_empty() {
        return Ok(*receipt);
    }
    *receipt = deliver(smtp, &envelope, message)?;
    Ok(*receipt)
}

/// Send one message through the account's outgoing server.
///
/// `secret` is the account's password (the outgoing server's own when it has one,
/// [`Account::outgoing_own_sign_in`], #1089), or the access token of an account that signs in with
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
    let sent = deliver_all(&mut smtp, account, message, &mut Vec::new(), &mut false).map(|_| ()).map_err(|e| relay_hint(account, e).without(secret));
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

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the client calls itself in EHLO (#1885): the domain of the account's address, and only
//! inside TLS; `[127.0.0.1]` on a connection that isn't encrypted yet, and when that address gives
//! no host name to use. Never anything about this machine.

use std::sync::Arc;

use rustls::ServerConfig;

use super::*;
use crate::fake::MailIo;
use crate::send::client_name;
use crate::tls_test_support::with_tls;

/// The account of the other tests, under `email`.
fn at(email: &str) -> Account {
    Account { email: email.into(), ..account(None, None) }
}

/// The account of the other tests on `smtp`, encrypted as `security` says.
fn over(security: Security, smtp: &FakeSmtp) -> Account {
    let mut account = account(None, Some(smtp));
    account.outgoing.as_mut().unwrap().security = security;
    account
}

/// A TLS server's side of the fake's connection, with `config`.
fn handshake(config: Arc<ServerConfig>) -> Option<Arc<dyn Fn(Box<dyn MailIo>) -> Box<dyn MailIo> + Send + Sync>> {
    Some(Arc::new(move |stream| -> Box<dyn MailIo> {
        let connection = rustls::ServerConnection::new(config.clone()).unwrap();
        Box::new(rustls::StreamOwned::new(connection, stream))
    }))
}

#[test]
fn over_tls_the_client_greets_the_server_with_the_account_domain() {
    with_tls(|config| {
        let smtp = Fake::smtp(SmtpWorld { tls: handshake(config), ..smtp_world() });
        assert_eq!(send(&over(Security::Tls, &smtp), PASSWORD, &hello()), Ok(()));
        {
            let world = smtp.world();
            assert_eq!(world.log.first().map(String::as_str), Some("EHLO example.org"));
            assert_eq!(world.delivered.len(), 1);
        }
        // Testing the account greets the same way.
        smtp.world().log.clear();
        assert_eq!(test_account(&over(Security::Tls, &smtp), PASSWORD), Ok(()));
        assert_eq!(smtp.world().log.first().map(String::as_str), Some("EHLO example.org"));
    });
}

#[test]
fn with_starttls_the_domain_goes_only_after_the_upgrade() {
    // Before STARTTLS anyone on the way reads the greeting: it says nothing of the owner's.
    with_tls(|config| {
        let smtp = Fake::smtp(SmtpWorld { offer_starttls: true, starttls_upgrade: handshake(config), ..smtp_world() });
        assert_eq!(send(&over(Security::StartTls, &smtp), PASSWORD, &hello()), Ok(()));
        {
            let world = smtp.world();
            assert_eq!(world.log[..3], ["EHLO [127.0.0.1]", "STARTTLS", "EHLO example.org"]);
            assert_eq!(world.delivered.len(), 1);
        }
        smtp.world().log.clear();
        assert_eq!(test_account(&over(Security::StartTls, &smtp), PASSWORD), Ok(()));
        assert_eq!(smtp.world().log[..3], ["EHLO [127.0.0.1]", "STARTTLS", "EHLO example.org"]);
    });
}

#[test]
fn on_a_plain_connection_the_client_greets_with_the_address_literal() {
    // Only to a server on this machine, but the greeting still names nothing of the owner's.
    let smtp = Fake::smtp(smtp_world());
    assert_eq!(send(&over(Security::None, &smtp), PASSWORD, &hello()), Ok(()));
    let world = smtp.world();
    assert_eq!(world.log.first().map(String::as_str), Some("EHLO [127.0.0.1]"));
    assert!(!world.log.iter().any(|line| line.starts_with("EHLO") && line.contains("example.org")), "{:?}", world.log);
}

#[test]
fn the_domain_is_given_in_lower_case_without_its_final_dot() {
    assert_eq!(client_name(&at("Ada@Mail.Example.ORG.")), "mail.example.org");
    assert_eq!(client_name(&at("  ada@example.org  ")), "example.org");
    assert_eq!(client_name(&at("ada@xn--bcher-kva.example")), "xn--bcher-kva.example");
    // The longest label and the longest name still go.
    let long_label = format!("{}.example", "a".repeat(63));
    assert_eq!(client_name(&at(&format!("ada@{long_label}"))), long_label);
    let longest = format!("{}abcde.example", "abcdefghi.".repeat(24));
    assert_eq!(longest.len(), 253);
    assert_eq!(client_name(&at(&format!("ada@{longest}"))), longest);
}

#[test]
fn an_address_without_a_usable_host_name_greets_with_the_address_literal() {
    let long_label = format!("ada@{}.example", "a".repeat(64));
    let long_name = format!("ada@{}example", "abcdefghi.".repeat(26));
    // One over the longest name (253).
    let just_too_long = format!("ada@{}abcdef.example", "abcdefghi.".repeat(24));
    for email in [
        "",
        "ada",
        "ada@",
        "ada@localhost",
        "ada@mail.localhost",
        "ada@example",
        "ada@192.0.2.1",
        "ada@[192.0.2.1]",
        "ada@[IPv6:2001:db8::1]",
        "ada@bücher.example",
        "ada@-example.org",
        "ada@example-.org",
        "ada@example..org",
        "ada@example.org..",
        "ada@.example.org",
        "ada@exa_mple.org",
        "ada@example.org\r\nRCPT TO:<eve@example.net>",
        "ada@exa\r\nmple.org",
        "ada@example.org evil",
        long_label.as_str(),
        long_name.as_str(),
        just_too_long.as_str(),
    ] {
        assert_eq!(client_name(&at(email)), "[127.0.0.1]", "{email:?}");
    }
}

#[test]
fn a_message_from_another_sender_address_greets_with_the_account_own_domain() {
    // EHLO comes before any message: one connection may carry mail from several addresses.
    with_tls(|config| {
        let smtp = Fake::smtp(SmtpWorld { tls: handshake(config), ..smtp_world() });
        let alias = mailcraft_model::SenderAddress { email: "support@product.example".into(), display_name: String::new(), signature: String::new() };
        let account = Account { sender_addresses: vec![alias], ..over(Security::Tls, &smtp) };
        let message = Message { from: Address::new("Support", "support@product.example"), ..hello() };
        assert_eq!(send(&account, PASSWORD, &message), Ok(()));
        let world = smtp.world();
        assert_eq!(world.log.first().map(String::as_str), Some("EHLO example.org"));
        assert_eq!(world.delivered[0].from, "support@product.example");
    });
}

const BAD_HELO: &str = "550 Bad HELO - Host impersonating domain name";

#[test]
fn a_server_that_refuses_the_domain_as_a_greeting_is_greeted_with_the_literal() {
    // #2632.
    with_tls(|config| {
        let smtp = Fake::smtp(SmtpWorld { tls: handshake(config.clone()), refuse_named_hello: BAD_HELO.into(), ..smtp_world() });
        assert_eq!(send(&over(Security::Tls, &smtp), PASSWORD, &hello()), Ok(()));
        {
            let world = smtp.world();
            assert_eq!(world.log[..3], ["EHLO example.org", "HELO example.org", "EHLO [127.0.0.1]"]);
            assert_eq!(world.delivered.len(), 1);
        }
        // The greeting after STARTTLS too.
        let upgrade = handshake(config);
        let smtp = Fake::smtp(SmtpWorld { offer_starttls: true, starttls_upgrade: upgrade, refuse_named_hello: BAD_HELO.into(), ..smtp_world() });
        assert_eq!(send(&over(Security::StartTls, &smtp), PASSWORD, &hello()), Ok(()));
        let world = smtp.world();
        assert_eq!(world.log[..5], ["EHLO [127.0.0.1]", "STARTTLS", "EHLO example.org", "HELO example.org", "EHLO [127.0.0.1]"]);
        assert_eq!(world.delivered.len(), 1);
    });
    let smtp = Fake::smtp(SmtpWorld { refuse_named_hello: BAD_HELO.into(), ..smtp_world() });
    assert_eq!(test_account(&over(Security::None, &smtp), PASSWORD), Ok(()));
}

#[test]
fn a_server_that_says_later_to_the_domain_is_not_greeted_with_the_literal() {
    // It may take the literal and throw the mail away (#1885): the mail waits instead.
    with_tls(|config| {
        let smtp = Fake::smtp(SmtpWorld { tls: handshake(config), refuse_named_hello: "451 4.3.2 try again later".into(), ..smtp_world() });
        let said = send(&over(Security::Tls, &smtp), PASSWORD, &hello()).unwrap_err().to_string();
        assert!(said.contains("451 4.3.2"), "{said}");
        let world = smtp.world();
        assert!(world.log.contains(&"EHLO example.org".to_string()) && !world.log.iter().any(|l| l.contains("[127.0.0.1]")), "{:?}", world.log);
        assert!(world.delivered.is_empty());
    });
}

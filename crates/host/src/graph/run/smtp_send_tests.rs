// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A personal Microsoft account's run with mail to send (#2603), played against the stand-in for
//! Microsoft Graph with renewals that ask nobody: nothing of its mail ever goes through Graph; when
//! its sign-in doesn't cover sending over SMTP the mail waits and the answer says the owner is to
//! be asked; a work account's mail goes through Graph as before. (No renewal here hands out a token
//! for SMTP: the run would then speak to Microsoft's own server, and nothing here leaves this
//! machine. The sending itself is `mailcraft_net`'s, tested against its fake SMTP server.) Every
//! address is invented.

use std::cell::Cell;

use mailcraft_model::sync::{GraphMailRequest, SendUp, Tokens};
use mailcraft_model::{Account, AccountKind, Address, Directory, Message, OAuth, OAuthProvider};
use mailcraft_net::NetError;
use mailcraft_net::graph::standin::{StandIn, TOKEN};
use mailcraft_net::oauth::GraphTokens;
use mailcraft_net::oauth::SmtpTokens;

use crate::graph::{GraphRequest, GraphResult, graph_sending_smtp_with};

const OWNER: &str = "ada@example.org";

fn granted() -> Result<GraphTokens, NetError> {
    let tokens = Tokens {
        access: TOKEN.into(),
        refresh: "ref-2".into(),
        expires_at: mailcraft_time::now() + 3_600,
        email: OWNER.into(),
        ..Default::default()
    };
    Ok(GraphTokens { tokens, extras_missing: false, covers_favorites: false })
}

fn stand_in() -> StandIn {
    let server = StandIn::start().unwrap();
    server.state().owner = OWNER.into();
    server
}

fn oauth(directory: Directory) -> OAuth {
    OAuth { provider: OAuthProvider::Microsoft, client_id: "app".into(), directory, ..Default::default() }
}

fn account(directory: Directory) -> Account {
    Account { id: 4, kind: AccountKind::Microsoft, email: OWNER.into(), oauth: Some(oauth(directory)), ..Default::default() }
}

fn hello() -> Message {
    Message {
        id: 9,
        from: Address::new("Ada", OWNER),
        to: vec![Address::new("Bob", "bob@example.org")],
        subject: "Hello".into(),
        ..Default::default()
    }
}

fn run(directory: Directory, outbox: Vec<Message>, mail: Option<GraphMailRequest>, smtp: &dyn Fn() -> Result<Tokens, NetError>) -> GraphResult {
    run_giving(directory, outbox, mail, smtp, None)
}

/// [`run`], the provider giving `newest` tokens on the way.
fn run_giving(
    directory: Directory,
    outbox: Vec<Message>,
    mail: Option<GraphMailRequest>,
    smtp: &dyn Fn() -> Result<Tokens, NetError>,
    newest: Option<Tokens>,
) -> GraphResult {
    let request = GraphRequest {
        account: account(directory),
        oauth: oauth(directory),
        refresh: "refresh".into(),
        access: String::new(),
        outbox,
        directory: false,
        calendar: None,
        changes: None,
        asks: Vec::new(),
        settings: false,
        favorites: false,
        favorites_scopes: false,
        mail,
        mail_pieces: None,
        cancel: Default::default(),
        signer: Some(account(directory)),
        contacts: None,
    };
    graph_sending_smtp_with(request, "UTC", &|_, _, _| granted(), &|_, _| granted(), &|_, _| SmtpTokens { token: smtp(), newest: newest.clone() })
}

fn sends(by_smtp: bool) -> GraphMailRequest {
    let send = SendUp { message: 9, draft: None, mime: Some(Box::new(hello())), discard: String::new(), ..Default::default() };
    GraphMailRequest { account: 4, email: OWNER.into(), sends: vec![send], send_by_smtp: by_smtp, ..Default::default() }
}

/// I3: no token for sending over SMTP: the mail waits (not held), the owner is to be asked, and
/// nothing goes through Graph.
#[test]
fn without_permission_to_send_over_smtp_the_mail_waits_and_the_owner_is_asked() {
    let server = stand_in();
    let _route = server.route();
    let asked = Cell::new(0);
    let out = run(Directory::Personal, Vec::new(), Some(sends(true)), &|| {
        asked.set(asked.get() + 1);
        Err(NetError::ConsentNeeded("the sign-in doesn't cover sending over SMTP".into()))
    });
    assert_eq!(asked.get(), 1, "a token for SMTP was asked for once");
    assert!(out.smtp_consent_needed);
    assert!(server.state().sent.is_empty(), "nothing sent through Graph");
    let mail = out.mail.unwrap_or_default();
    assert!(mail.sent.is_empty(), "not held, not sent: it waits {:?}", mail.sent);
    // The rest of the run went on: the folders were listed.
    assert!(mail.listing.is_some());
    // Nothing else says it: the window asks the owner.
    assert!(out.errors.is_empty() && mail.errors.is_empty(), "{:?} {:?}", out.errors, mail.errors);
}

/// A refresh token the provider rotated on the way to a no goes back with the run: never lost.
#[test]
fn a_refresh_token_given_on_the_way_to_a_no_goes_back() {
    let server = stand_in();
    let _route = server.route();
    let newest = Tokens { access: "graph".into(), refresh: "refresh-2".into(), email: OWNER.into(), ..Default::default() };
    let no = || Err(NetError::ConsentNeeded("the sign-in doesn't cover sending over SMTP".into()));
    let out = run_giving(Directory::Personal, Vec::new(), Some(sends(true)), &no, Some(newest));
    assert!(out.smtp_consent_needed);
    assert_eq!(out.tokens.map(|t| t.refresh), Some("refresh-2".into()));
    // Somebody else's is never kept.
    let server = stand_in();
    let _route = server.route();
    let stranger = Tokens { access: "graph".into(), refresh: "theirs".into(), email: "mallory@example.net".into(), ..Default::default() };
    let out = run_giving(Directory::Personal, Vec::new(), Some(sends(true)), &no, Some(stranger));
    assert!(out.tokens.is_none_or(|t| t.refresh != "theirs"));
}

/// I1, I4: a token that can't be had this run (Microsoft didn't answer) leaves the mail waiting,
/// said; nothing goes through Graph.
#[test]
fn a_token_that_cant_be_had_now_leaves_the_mail_waiting() {
    let server = stand_in();
    let _route = server.route();
    let out = run(Directory::Personal, Vec::new(), Some(sends(true)), &|| Err(NetError::Busy { text: "busy".into(), retry_after: None }));
    assert!(!out.smtp_consent_needed);
    assert!(out.errors.iter().any(|e| e.starts_with("Mail waits to be sent")), "{:?}", out.errors);
    assert!(server.state().sent.is_empty());
    assert!(out.mail.unwrap_or_default().sent.is_empty());
}

/// A token for SMTP that names somebody else is never used.
#[test]
fn a_token_for_smtp_of_somebody_else_sends_nothing() {
    let server = stand_in();
    let _route = server.route();
    let stranger = || Ok(Tokens { access: "smtp".into(), refresh: "r".into(), email: "mallory@example.net".into(), ..Default::default() });
    let out = run(Directory::Personal, Vec::new(), Some(sends(true)), &stranger);
    assert!(out.errors.iter().any(|e| e.contains("another account's")), "{:?}", out.errors);
    assert!(out.tokens.is_none_or(|t| t.refresh != "r"));
    assert!(server.state().sent.is_empty());
    assert!(out.mail.unwrap_or_default().sent.is_empty());
}

/// I1: what a personal account's IMAP leg has to send never goes through Graph first.
#[test]
fn a_personal_accounts_outbox_is_left_to_its_smtp_leg() {
    let server = stand_in();
    let _route = server.route();
    let asked = std::cell::Cell::new(false);
    let out = run(Directory::Personal, vec![hello()], None, &|| {
        asked.set(true);
        Err(NetError::Config("no SMTP token for the IMAP leg's outbox".into()))
    });
    assert!(!asked.get(), "no SMTP token asked for the IMAP leg's outbox");
    assert!(server.state().sent.is_empty(), "nothing sent through Graph");
    assert!(out.sent.is_empty() && out.held.is_empty() && out.unsure.is_empty(), "left to the mail server: {:?}", out.errors);
}

/// I2: a work account's mail goes through Graph as before, and no token for SMTP is asked for.
#[test]
fn a_work_accounts_mail_still_goes_through_graph() {
    let server = stand_in();
    let _route = server.route();
    let never = || -> Result<Tokens, NetError> { panic!("a work account never asks for a token for SMTP") };
    let out = run(Directory::Organisation, Vec::new(), Some(sends(false)), &never);
    assert_eq!(server.state().sent.iter().map(|s| s.how.as_str()).collect::<Vec<_>>(), ["sendMail"]);
    assert!(!out.smtp_consent_needed);
    // And its IMAP leg's outbox goes through Graph first, as ever.
    let server = stand_in();
    let _route = server.route();
    let out = run(Directory::Organisation, vec![hello()], None, &never);
    assert_eq!(out.sent, [9], "{:?}", out.errors);
    assert_eq!(server.state().sent.len(), 1);
}

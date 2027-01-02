// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `sync` sends a personal Microsoft account's Outbox (#2856): through the command line's own run,
//! against the strict Graph stand-in and the fake SMTP server. It goes over SMTP once and never
//! through Graph; without a token for it, it waits with why; the owner is asked once for a missing
//! permission. Nothing here leaves this machine; every name, token and message is invented.
#![allow(dead_code)]

#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use std::cell::{Cell, RefCell};

use fake::{Fake, FakeSmtp, SmtpWorld};
use mailcraft_engine::Session;
use mailcraft_model::secret::Secret;
use mailcraft_model::sync::{SendDone, SendOutcome, Tokens};
use mailcraft_model::{Account, Directory, FolderKind, Id, Mailbox, Message, OAuth, OAuthProvider};
use mailcraft_net::NetError;
use mailcraft_net::graph::standin::{StandIn, TOKEN, allow_loopback_tokens, route_smtp};
use mailcraft_net::oauth::SmtpTokens;
use serde_json::json;

use super::smtp_sending::{GIVEN_TOKEN, route};
use super::{Failure, GraphTokens, given_token, graph_request, held_line, open_as, run_graph};

/// The file at `path`, the owner's own (`--mine`).
fn open(path: &str) -> Result<Session, String> {
    open_as(path, true).map(|(s, _)| s)
}

const OWNER: &str = "ada@example.org";
const SMTP_TOKEN: &str = "smtp-tok.en_1";

/// A mailbox file with one Microsoft account, and one message for Kit (and Bea, blind) in its Outbox.
struct Rig {
    graph: StandIn,
    smtp: FakeSmtp,
    dir: std::path::PathBuf,
    path: String,
    account: Id,
}

impl Rig {
    fn new(name: &str, directory: Directory, smtp: SmtpWorld) -> Rig {
        let dir = std::env::temp_dir().join(format!("mailcraft-cli-smtp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ada.mailcraft").to_string_lossy().to_string();
        let mut s = Session::new(Mailbox::with_local_account("", ""));
        let account = s.run("account.add", &json!({"email": OWNER, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        s.mailbox.account_mut(account).unwrap().oauth = Some(oauth(directory));
        s.run("mail.new", &json!({"account": account, "to": "kit@example.net", "bcc": "bea@example.net", "subject": "Rota", "body": "Hello."}))
            .unwrap();
        s.run("compose.send", &json!({})).unwrap();
        s.run("file.save", &json!({"path": path})).unwrap();
        let graph = StandIn::start().unwrap();
        graph.state().owner = OWNER.into();
        Rig { graph, smtp: Fake::smtp(SmtpWorld { user: OWNER.into(), token: SMTP_TOKEN.into(), ..smtp }), dir, path, account }
    }

    /// `sync` of the file as it is on disk, from after its sign-in; `email`, whom the answer is for.
    fn sync_for(&self, email: &str, tokens: impl FnOnce(&Session, &mailcraft_model::sync::GraphMailRequest) -> GraphTokens) -> Result<(), Failure> {
        let _graph = self.graph.route();
        let _smtp = (route_smtp(self.smtp.port), allow_loopback_tokens());
        let mut s = open(&self.path).unwrap();
        let mut request = graph_request(&mut s, self.account).unwrap();
        request.email = email.into();
        let tokens = tokens(&s, &request);
        run_graph(&mut s, self.account, &self.path, request, tokens)
    }

    fn sync(&self, tokens: impl FnOnce(&Session, &mailcraft_model::sync::GraphMailRequest) -> GraphTokens) -> Result<(), Failure> {
        self.sync_for(OWNER, tokens)
    }

    /// The tokens of a sign-in that covers sending.
    fn signed_in(&self, s: &Session, request: &mailcraft_model::sync::GraphMailRequest) -> GraphTokens {
        let account = s.mailbox.account(self.account).unwrap();
        let smtp = if super::smtp_sending::goes_by_smtp(request) {
            let renew = |_: &OAuth, _: &str| given(Ok(tokens(SMTP_TOKEN, "refresh-2", OWNER)));
            route(account, account.oauth.as_ref().unwrap(), &mut "refresh-1".into(), &renew, &|_| panic!("nothing to ask")).map(Some)
        } else {
            Ok(None)
        };
        GraphTokens { mail: TOKEN.into(), contacts: Some(TOKEN.into()), contacts_consent: false, smtp }
    }

    /// The Outbox as the file has it.
    fn outbox(&self) -> Vec<Message> {
        let s = open(&self.path).unwrap();
        let outbox = s.mailbox.folder_of_kind(self.account, FolderKind::Outbox).unwrap();
        s.mailbox.messages_in(outbox).map(|m| m.as_ref().clone()).collect()
    }

    fn sent_through_graph(&self) -> usize {
        self.graph.state().sent.len()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn oauth(directory: Directory) -> OAuth {
    OAuth { provider: OAuthProvider::Microsoft, client_id: "app".into(), directory, ..Default::default() }
}

fn tokens(access: &str, refresh: &str, email: &str) -> Tokens {
    Tokens { access: access.into(), refresh: refresh.into(), email: email.into(), ..Default::default() }
}

fn given(token: Result<Tokens, NetError>) -> SmtpTokens {
    SmtpTokens { token, newest: None }
}

fn no_permission() -> NetError {
    NetError::ConsentNeeded("the sign-in doesn't cover sending over SMTP".into())
}

#[test]
fn a_personal_accounts_outbox_goes_over_smtp_once_and_never_through_graph() {
    let rig = Rig::new("goes", Directory::Personal, SmtpWorld::default());
    assert_eq!(rig.outbox().len(), 1);
    rig.sync(|s, r| rig.signed_in(s, r)).unwrap();
    assert!(rig.outbox().is_empty(), "gone from the Outbox, in the file too");
    rig.sync(|s, r| rig.signed_in(s, r)).unwrap();
    let world = rig.smtp.world();
    assert_eq!(world.delivered.len(), 1, "once");
    assert_eq!(world.delivered[0].recipients, ["kit@example.net", "bea@example.net"]);
    assert!(!world.delivered[0].data.contains("bea@example.net"), "the blind copy is named to nobody");
    assert_eq!(rig.sent_through_graph(), 0);
}

/// #2952: what went over SMTP is kept in Sent Items, in the file too, until Outlook.com's copy is listed.
#[test]
fn a_message_that_went_over_smtp_is_kept_in_sent_items() {
    let rig = Rig::new("kept", Directory::Personal, SmtpWorld { queued_as: "<filed@outlook.example>".into(), ..Default::default() });
    let id = rig.outbox()[0].id;
    rig.sync(|s, r| rig.signed_in(s, r)).unwrap();
    let s = open(&rig.path).unwrap();
    let kept = s.mailbox.message(id).expect("kept");
    assert_eq!(Some(kept.folder), s.mailbox.folder_of_kind(rig.account, FolderKind::Sent));
    assert!(!kept.draft && kept.message_id == "filed@outlook.example", "{kept:?}");
}

/// The message is there once, the same one, while the server hasn't listed its copy and once it has;
/// nothing of it is put on the server, and it goes no second time. (`sync` brings no messages down:
/// that run is the window's.)
#[test]
fn a_message_that_went_over_smtp_is_there_once_when_the_servers_copy_is_listed() {
    let rig = Rig::new("once", Directory::Personal, SmtpWorld { queued_as: "<filed@outlook.example>".into(), ..Default::default() });
    let id = rig.outbox()[0].id;
    // A run as the window has it, and what is in Sent Items after it: whether the server has it.
    let window = |rig: &Rig| {
        let _graph = rig.graph.route();
        let mut s = open(&rig.path).unwrap();
        let request = graph_request(&mut s, rig.account).unwrap();
        assert!(request.sends.is_empty() && request.messages.is_empty() && request.places.is_empty(), "nothing goes up: {request:?}");
        let mut pieces = Vec::new();
        mailcraft_net::graph::sync_mail(TOKEN, &request, &std::sync::atomic::AtomicBool::new(false), &mut |piece| pieces.push(piece));
        for piece in pieces {
            mailcraft_engine::cmd::graph_mail::apply_graph_mail(&mut s, piece).unwrap();
        }
        s.run("file.save", &json!({"path": rig.path})).unwrap();
        let sent = s.mailbox.folder_of_kind(rig.account, FolderKind::Sent).unwrap();
        s.mailbox.messages_in(sent).map(|m| (m.id, m.server.is_some())).collect::<Vec<_>>()
    };
    rig.sync(|s, r| rig.signed_in(s, r)).unwrap();
    for _ in 0..2 {
        assert_eq!(window(&rig), [(id, false)], "kept, until it is listed");
    }
    let sent = {
        let mut state = rig.graph.state();
        let sent = state.well_known("sentitems");
        let copy = state.mailbox.add(&sent, "Rota", mailcraft_time::now());
        assert!(state.mailbox.update(&copy, |m| m.internet_id = "<filed@outlook.example>".into()));
        sent
    };
    for _ in 0..2 {
        assert_eq!(window(&rig), [(id, true)], "the server's copy is taken for it");
        rig.sync(|s, r| rig.signed_in(s, r)).unwrap();
    }
    let copies = rig.graph.state().mailbox.counts(&sent).0;
    assert_eq!((copies, rig.sent_through_graph()), (1, 0));
    assert_eq!(rig.smtp.world().delivered.len(), 1);
}

#[test]
fn a_work_accounts_outbox_still_goes_through_graph() {
    let rig = Rig::new("work", Directory::Organisation, SmtpWorld::default());
    rig.sync(|s, r| rig.signed_in(s, r)).unwrap();
    assert!(rig.outbox().is_empty());
    assert_eq!((rig.sent_through_graph(), rig.smtp.world().connections), (1, 0));
}

/// A token handed in is for Graph: the mail waits, as it was, and the reason says what to do.
#[test]
fn with_a_token_handed_in_the_mail_waits_and_goes_with_the_next_sign_in() {
    let rig = Rig::new("given", Directory::Personal, SmtpWorld::default());
    let said = RefCell::new(String::new());
    let run = rig.sync(|_, r| {
        let tokens = given_token(r, TOKEN.into());
        *said.borrow_mut() = tokens.smtp.as_ref().unwrap_err().clone();
        tokens
    });
    assert!(run.is_err(), "the run says something waits");
    assert_eq!(*said.borrow(), GIVEN_TOKEN);
    let outbox = rig.outbox();
    assert!(outbox.len() == 1 && outbox[0].held.is_empty() && !outbox[0].sending, "{outbox:?}");
    assert_eq!((rig.sent_through_graph(), rig.smtp.world().connections), (0, 0));
    rig.sync(|s, r| rig.signed_in(s, r)).unwrap();
    assert!(rig.outbox().is_empty() && rig.smtp.world().delivered.len() == 1);
}

/// AU3-26: the message is marked, on disk, before it leaves. A run that stopped before its answer
/// was saved (here, one whose answer isn't taken in) leaves it held, not sent a second time.
#[test]
fn a_run_that_stops_after_sending_never_sends_twice() {
    let rig = Rig::new("stops", Directory::Personal, SmtpWorld::default());
    assert!(rig.sync_for("mallory@example.org", |s, r| rig.signed_in(s, r)).is_err());
    assert_eq!(rig.smtp.world().delivered.len(), 1, "it went");
    assert!(rig.outbox()[0].sending, "and the file says it was on its way");
    let _ = rig.sync(|s, r| rig.signed_in(s, r));
    assert_eq!(rig.smtp.world().delivered.len(), 1, "not again");
    assert!(rig.outbox()[0].held.contains("may have been sent"), "{}", rig.outbox()[0].held);
}

#[test]
fn a_server_that_says_later_leaves_it_waiting_and_a_refusal_holds_it() {
    let rig = Rig::new("later", Directory::Personal, SmtpWorld { after_data: "451 4.3.0 try again later".into(), ..Default::default() });
    assert!(rig.sync(|s, r| rig.signed_in(s, r)).is_err());
    let outbox = rig.outbox();
    assert!(outbox.len() == 1 && outbox[0].held.is_empty() && !outbox[0].sending, "{outbox:?}");
    rig.smtp.world().after_data = "550 5.7.501 Service unavailable".into();
    assert!(rig.sync(|s, r| rig.signed_in(s, r)).is_err(), "a refusal is no success");
    let outbox = rig.outbox();
    assert!(outbox.len() == 1 && outbox[0].held.contains("5.7.501") && !outbox[0].sending, "{outbox:?}");
    assert_eq!(rig.sent_through_graph(), 0);
}

/// The same for what Graph refuses of a work account's.
#[test]
fn a_refusal_through_graph_fails_the_run_too() {
    let rig = Rig::new("refused", Directory::Organisation, SmtpWorld::default());
    rig.graph.state().fail_next.push(("POST /v1.0/me/sendMail".into(), 400, "ErrorInvalidRequest".into()));
    assert!(rig.sync(|s, r| rig.signed_in(s, r)).is_err());
    let outbox = rig.outbox();
    assert!(outbox.len() == 1 && outbox[0].held.starts_with("It wasn't sent"), "{outbox:?}");
}

#[test]
fn mail_left_held_is_counted_and_what_waits_or_went_isnt() {
    let done = |outcome| SendDone { message: 1, outcome, ..Default::default() };
    let held = |lost| done(SendOutcome::Held { lost, why: "550 no".into() });
    assert_eq!(held_line(&[done(SendOutcome::Sent), done(SendOutcome::Waits)]), None);
    assert!(held_line(&[done(SendOutcome::Sent), held(false)]).unwrap().starts_with("1 message wasn't sent"));
    assert!(held_line(&[held(true), held(false)]).unwrap().starts_with("2 messages weren't sent"));
}

fn account() -> Account {
    Account { id: 3, email: OWNER.into(), oauth: Some(oauth(Directory::Personal)), ..Default::default() }
}

/// [`route`] for a sign-in without the permission: how often the owner was asked, the refresh
/// token kept, and what came of it, when the page gives `page` and a renewal of its tokens `after`.
fn asking(page: Result<Tokens, String>, after: Result<Tokens, NetError>) -> (u32, Secret, Result<(), String>) {
    let (asked, mut refresh, after) = (Cell::new(0), Secret::from("refresh-1"), Cell::new(Some(after)));
    let ask = |_: &OAuth| {
        asked.set(asked.get() + 1);
        page.clone()
    };
    let renew = |_: &OAuth, refresh: &str| if refresh == "refresh-1" { given(Err(no_permission())) } else { given(after.take().unwrap()) };
    let got = route(&account(), &oauth(Directory::Personal), &mut refresh, &renew, &ask).map(|_| ());
    (asked.get(), refresh, got)
}

#[test]
fn a_missing_permission_is_asked_for_once() {
    let page = || Ok(tokens("graph", "refresh-2", OWNER));
    let (asked, refresh, got) = asking(page(), Ok(tokens(SMTP_TOKEN, "refresh-3", OWNER)));
    assert_eq!((asked, got), (1, Ok(())));
    assert!(refresh == "refresh-3", "the newest is kept");
    // The page came back without it: not asked again, and the mail waits.
    let (asked, refresh, got) = asking(page(), Err(no_permission()));
    assert!(asked == 1 && refresh == "refresh-2" && got.unwrap_err().starts_with("Mail waits to be sent"));
    // A no on the page, with why.
    let (asked, refresh, got) = asking(Err("the owner said no".into()), Err(no_permission()));
    assert!(asked == 1 && refresh == "refresh-1");
    assert!(got.unwrap_err().contains("the owner said no"));
}

#[test]
fn nothing_of_somebody_elses_sign_in_is_used() {
    let theirs = |refresh: &str| tokens(SMTP_TOKEN, refresh, "mallory@example.net");
    let (_, refresh, got) = asking(Ok(theirs("theirs")), Ok(tokens(SMTP_TOKEN, "refresh-3", OWNER)));
    assert!(refresh == "refresh-1" && got.unwrap_err().contains("another account's"));
    let (_, refresh, got) = asking(Ok(tokens("graph", "refresh-2", OWNER)), Ok(theirs("theirs")));
    assert!(refresh == "refresh-2" && got.unwrap_err().contains("another account's"));
}

/// Microsoft couldn't be asked, or the sign-in is over: no page for a permission, and it waits.
#[test]
fn a_token_that_cant_be_had_for_another_reason_asks_nothing() {
    let renew = |_: &OAuth, _: &str| SmtpTokens {
        token: Err(NetError::Busy { text: "busy".into(), retry_after: None }),
        newest: Some(tokens("graph", "refresh-2", OWNER)),
    };
    let mut refresh = Secret::from("refresh-1");
    let got = route(&account(), &oauth(Directory::Personal), &mut refresh, &renew, &|_| panic!("nothing to ask"));
    assert!(got.unwrap_err().starts_with("Mail waits to be sent"));
    assert!(refresh == "refresh-2", "a refresh token given on the way to a no is kept");
}

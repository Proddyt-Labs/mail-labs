// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A personal Microsoft account's Outbox over SMTP (#2603), against the strict Graph stand-in and
//! the fake SMTP server: nothing goes through Graph, the Bcc recipients are in the envelope only,
//! a server draft is taken away only once the message has gone, and a message is never sent
//! twice. Nothing here leaves this machine; every name and message is invented.

use std::sync::Arc;

use mailcraft_model::sync::{GraphMailRequest, GraphMailResult, SMTP_SENDING_OFF, SendDone, SendOutcome, SendUp};
use mailcraft_model::{Account, AccountKind, Address, Directory, Message, OAuth, OAuthProvider, Security, Server};

use super::{SmtpRoute, whole_run_smtp};
use crate::fake::{Fake, FakeSmtp, SmtpWorld};
use crate::graph::pace::Gate;
use crate::graph::standin::{StandIn, TOKEN};

const SMTP_TOKEN: &str = "smtp-tok.en_1";
const NOW: i64 = 1_790_000_000;

fn account() -> Account {
    Account {
        id: 3,
        email: "ada@example.org".into(),
        display_name: "Ada".into(),
        kind: AccountKind::Microsoft,
        oauth: Some(OAuth { provider: OAuthProvider::Microsoft, directory: Directory::Personal, ..Default::default() }),
        ..Default::default()
    }
}

fn world() -> SmtpWorld {
    SmtpWorld { user: "ada@example.org".into(), token: SMTP_TOKEN.into(), ..Default::default() }
}

fn route(smtp: &FakeSmtp) -> SmtpRoute {
    SmtpRoute::at(&account(), SMTP_TOKEN, Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None })
}

fn message(id: u64) -> Message {
    Message {
        id,
        from: Address::new("Ada", "ada@example.org"),
        to: vec![Address::new("Kit", "kit@example.net")],
        bcc: vec![Address::new("Bea", "bea@example.net")],
        subject: "Rota".into(),
        date: NOW,
        message_id: format!("rota.{id}@example.org"),
        in_reply_to: "first@example.net".into(),
        references: vec!["first@example.net".into()],
        ..Message::default()
    }
}

fn up(m: Message, discard: &str) -> SendUp {
    SendUp { message: m.id, draft: None, mime: Some(Box::new(m)), discard: discard.into(), ..Default::default() }
}

fn run(server: &StandIn, smtp: Option<&SmtpRoute>, sends: Vec<SendUp>) -> GraphMailResult {
    let request = GraphMailRequest { account: 3, email: "ada@example.org".into(), sends, send_by_smtp: true, ..Default::default() };
    whole_run_smtp(&server.url(), TOKEN, smtp, &request, Arc::new(Gate::new())).into_iter().fold(GraphMailResult::default(), |mut all, piece| {
        all.absorb(piece);
        all
    })
}

fn only(all: &GraphMailResult) -> SendDone {
    assert_eq!(all.sent.len(), 1, "{:?} {:?}", all.sent, all.errors);
    all.sent.first().cloned().unwrap_or_default()
}

/// I1, I6, I7: it goes over SMTP with the Bcc recipient in the envelope alone, never through
/// Graph, and the server's draft of it goes once it has.
#[test]
fn a_personal_accounts_outbox_goes_over_smtp_and_never_through_graph() {
    let server = StandIn::start().unwrap();
    let drafts = server.state().well_known("drafts");
    let draft = server.state().mailbox.add(&drafts, "Rota", NOW);
    server.state().mailbox.update(&draft, |d| d.draft = true);
    let smtp = Fake::smtp(world());
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), &draft)]);
    let done = only(&all);
    assert_eq!(done.outcome, SendOutcome::Sent, "{:?}", all.errors);
    assert!(done.draft_left.is_empty());
    assert!(done.filed_as.is_empty(), "the server named no Message-ID");
    let state = server.state();
    assert!(state.sent.is_empty(), "nothing sent through Graph");
    assert!(!state.mailbox.messages.contains_key(&draft), "the server's draft is gone");
    drop(state);
    let world = smtp.world();
    assert_eq!(world.sign_ins, 1, "signed in with the token");
    assert_eq!(world.delivered.len(), 1);
    let delivered = &world.delivered[0];
    assert_eq!(delivered.from, "ada@example.org");
    assert_eq!(delivered.recipients, ["kit@example.net", "bea@example.net"]);
    let header = delivered.data.split("\r\n\r\n").next().unwrap_or_default().to_ascii_lowercase();
    assert!(!header.contains("bcc") && !delivered.data.contains("bea@example.net"), "{}", delivered.data);
    // A reply threads: what it answers goes with it.
    assert!(header.contains("in-reply-to: <first@example.net>") && header.contains("references: <first@example.net>"), "{header}");
}

/// I1: without a way to send over SMTP, it waits: nothing goes through Graph.
#[test]
fn without_a_token_for_smtp_the_outbox_waits_and_nothing_goes_through_graph() {
    let server = StandIn::start().unwrap();
    let all = run(&server, None, vec![up(message(5), "")]);
    assert!(all.sent.is_empty(), "{:?}", all.sent);
    assert!(server.state().sent.is_empty(), "nothing sent through Graph");
    // And the run says why it waits.
    assert!(all.errors.iter().any(|e| e.starts_with("Mail waits to be sent")), "{:?}", all.errors);
}

/// I7: a message that didn't go keeps its server draft.
#[test]
fn a_refused_message_is_held_with_why_and_its_draft_stays() {
    let server = StandIn::start().unwrap();
    let drafts = server.state().well_known("drafts");
    let draft = server.state().mailbox.add(&drafts, "Rota", NOW);
    server.state().mailbox.update(&draft, |d| d.draft = true);
    let smtp = Fake::smtp(SmtpWorld { after_data: "550 5.7.501 Service unavailable. Spam abuse detected".into(), ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), &draft)]);
    let done = only(&all);
    assert!(matches!(&done.outcome, SendOutcome::Held { lost: false, why } if why.contains("5.7.501")), "{done:?}");
    assert!(server.state().mailbox.messages.contains_key(&draft), "the draft stays");
    assert!(server.state().sent.is_empty(), "never tried through Graph");
}

/// I4: an answer lost once it was handed over holds it as one that may have gone.
#[test]
fn an_answer_lost_after_the_message_is_held_as_may_have_gone() {
    let server = StandIn::start().unwrap();
    let drafts = server.state().well_known("drafts");
    let draft = server.state().mailbox.add(&drafts, "Rota", NOW);
    let smtp = Fake::smtp(SmtpWorld { hang_up_after_data: true, ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), &draft), up(message(6), "")]);
    let done = only(&all);
    assert_eq!(done.message, 5);
    assert_eq!(done.outcome, SendOutcome::Held { lost: true, why: String::new() });
    assert!(server.state().mailbox.messages.contains_key(&draft), "the draft stays");
    // The connection is gone: the next waits, untried.
    assert_eq!(smtp.world().delivered.len(), 1);
    assert!(server.state().sent.is_empty());
}

/// I4: "later" (4xx) waits; a server that can't be reached leaves everything waiting.
#[test]
fn a_server_that_says_later_or_cant_be_reached_leaves_it_waiting() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { after_data: "451 4.3.0 try again later".into(), ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
    assert!(all.sent.is_empty(), "{:?}", all.sent);
    // And the run says why, once, with its subject and the server's words, as over IMAP (#2855).
    let why = all.errors.iter().filter(|e| e.contains("Couldn't send \"Rota\"") && e.contains("451 4.3.0 try again later"));
    assert_eq!(why.count(), 1, "{:?}", all.errors);
    // Nobody listening.
    let (port, _held) = crate::fake::refusing_port();
    let gone = SmtpRoute::at(&account(), SMTP_TOKEN, Server { host: "127.0.0.1".into(), port, security: Security::None });
    let all = run(&server, Some(&gone), vec![up(message(5), "")]);
    assert!(all.sent.is_empty(), "{:?}", all.sent);
    assert!(!all.errors.is_empty());
    // A sign-in refused for a while.
    let smtp = Fake::smtp(SmtpWorld { busy_sign_in: true, ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
    assert!(all.sent.is_empty(), "{:?}", all.sent);
    assert!(server.state().sent.is_empty());
}

/// I4: a sign-in the server refuses (SMTP AUTH turned off for the account) holds what waits with
/// the server's words, and the token never shows.
#[test]
fn a_sign_in_the_server_refuses_holds_what_waits_with_why() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { token: "another-token".into(), ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), ""), up(message(6), "")]);
    assert_eq!(all.sent.len(), 2, "{:?}", all.sent);
    for done in &all.sent {
        assert!(matches!(&done.outcome, SendOutcome::Held { lost: false, why } if !why.contains(SMTP_TOKEN)), "{done:?}");
    }
    assert!(all.errors.iter().all(|e| !e.contains(SMTP_TOKEN)), "{:?}", all.errors);
    assert!(smtp.world().delivered.is_empty());
    assert!(server.state().sent.is_empty());
}

/// A server that offers no way to take a token was never shown it, and holds what waits all the
/// same: the next run would meet the same server (#1556).
#[test]
fn a_server_that_takes_no_token_holds_what_waits_and_never_sees_it() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { no_xoauth2: true, ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
    assert!(matches!(only(&all).outcome, SendOutcome::Held { lost: false, .. }), "{:?}", all.sent);
    assert!(smtp.world().delivered.is_empty() && smtp.world().sign_ins == 0);
    assert!(server.state().sent.is_empty(), "nothing sent through Graph");
}

/// Microsoft turns SMTP off for many newer accounts: said in plain words on the message, and the
/// server's own stay in the run's error. Never through Graph instead.
#[test]
fn an_account_microsoft_turned_smtp_off_for_is_said_so() {
    let server = StandIn::start().unwrap();
    let refused_sign_in =
        "535 5.7.139 Authentication unsuccessful, SmtpClientAuthentication is disabled for the Mailbox. Visit https://aka.ms/smtp_auth_disabled"
            .to_string();
    let smtp = Fake::smtp(SmtpWorld { token: "another-token".into(), refused_sign_in, ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Held { lost: false, why: SMTP_SENDING_OFF.into() }), "{:?}", all.sent);
    assert!(all.errors.iter().any(|e| e.contains("5.7.139")), "{:?}", all.errors);
    assert!(smtp.world().delivered.is_empty() && server.state().sent.is_empty());
}

/// I5: encrypted or nothing (a missing STARTTLS is an error), and only Microsoft's servers.
#[test]
fn the_token_goes_only_to_microsoft_over_an_encrypted_connection() {
    let outlook = SmtpRoute::outlook(&account(), SMTP_TOKEN);
    assert!(format!("{outlook:?}").contains("smtp-mail.outlook.com") && !format!("{outlook:?}").contains(SMTP_TOKEN));
    assert!(format!("{outlook:?}").contains("StartTls"));
    let server = StandIn::start().unwrap();
    // STARTTLS asked for, and the server doesn't offer it: no sign-in, nothing sent, it waits.
    let smtp = Fake::smtp(world());
    let plain = SmtpRoute::at(&account(), SMTP_TOKEN, Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::StartTls });
    let all = run(&server, Some(&plain), vec![up(message(5), "")]);
    assert!(all.sent.is_empty(), "{:?}", all.sent);
    let world = smtp.world();
    assert!(world.log.iter().all(|line| !line.to_ascii_uppercase().starts_with("AUTH")), "{:?}", world.log);
    assert!(world.delivered.is_empty());
    drop(world);
    // Another server: never connected to.
    let elsewhere = SmtpRoute::at(&account(), SMTP_TOKEN, Server { host: "mail.example.org".into(), port: 587, security: Security::StartTls });
    let all = run(&server, Some(&elsewhere), vec![up(message(5), "")]);
    assert!(all.sent.is_empty() && !all.errors.is_empty(), "{:?}", all.errors);
}

/// I6: an Encrypted message's Bcc recipients who had theirs are remembered when the rest is cut
/// off, and a send again gives them nothing more.
#[test]
fn bcc_copies_that_went_are_kept_across_a_cut_off() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { refuse: vec!["bob@example.org".into(), "carol@example.org".into()], ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(crate::tests::encrypted_for_bcc(), "")]);
    let done = only(&all);
    assert!(matches!(done.outcome, SendOutcome::Held { lost: false, .. }), "{done:?}");
    assert_eq!(done.blind_sent, ["erin@example.org"]);
    assert_eq!(smtp.world().delivered.len(), 1, "Erin's went");
    // Sent again with that remembered: only the message for the rest.
    let smtp = Fake::smtp(world());
    let mut m = crate::tests::encrypted_for_bcc();
    (m.blind_copies, m.blind_sent) = (Vec::new(), vec!["erin@example.org".into()]);
    let all = run(&server, Some(&route(&smtp)), vec![up(m, "")]);
    assert_eq!(only(&all).outcome, SendOutcome::Sent, "{:?}", all.errors);
    let world = smtp.world();
    assert_eq!(world.delivered.len(), 1);
    assert_eq!(world.delivered[0].recipients, ["bob@example.org", "carol@example.org"]);
    assert!(server.state().sent.is_empty());
}

/// I2: an account that doesn't send over SMTP sends through Graph as ever, whatever route is
/// handed in.
#[test]
fn a_work_accounts_outbox_still_goes_through_graph() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(world());
    let request = GraphMailRequest { account: 3, email: "ada@example.org".into(), sends: vec![up(message(5), "")], ..Default::default() };
    let all = whole_run_smtp(&server.url(), TOKEN, Some(&route(&smtp)), &request, Arc::new(Gate::new())).into_iter().fold(
        GraphMailResult::default(),
        |mut all, piece| {
            all.absorb(piece);
            all
        },
    );
    assert_eq!(only(&all).outcome, SendOutcome::Sent, "{:?}", all.errors);
    assert_eq!(server.state().sent.iter().map(|s| s.how.as_str()).collect::<Vec<_>>(), ["sendMail"]);
    assert_eq!(smtp.world().connections, 0, "nothing over SMTP");
}

/// What can't go as it is never goes this way either, whatever host made the request: only part of
/// it here, to be Digitally signed and not signed, to be Encrypted and not (with no key decided
/// too). Held with why; nothing reaches the server.
#[test]
fn what_cant_go_as_it_is_is_held_and_never_handed_over() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(world());
    let key = mailcraft_model::signing::SigningKey::new(mailcraft_model::digital_signature::SignatureFormat::Smime, &"AB".repeat(32), "Ada").unwrap();
    let partial = Message { unfetched: true, ..message(5) };
    let unsigned = Message { sign_with: Some(key), ..message(6) };
    let clear = Message { encrypt: Some(true), encrypt_with: None, ..message(7) };
    let draft = Message { draft: true, id: 8, ..clear.clone() };
    let all = run(&server, Some(&route(&smtp)), vec![up(partial, ""), up(unsigned, ""), up(clear, ""), up(draft, "")]);
    let why = |id: u64| match all.sent.iter().find(|d| d.message == id).map(|d| d.outcome.clone()) {
        Some(SendOutcome::Held { lost: false, why }) => why,
        other => panic!("{id}: {other:?}"),
    };
    assert!(why(5).contains("downloaded"));
    assert_eq!(why(6), mailcraft_mime::NOT_SIGNED);
    assert_eq!(why(7), mailcraft_mime::NOT_ENCRYPTED);
    assert_eq!(why(8), mailcraft_mime::NOT_ENCRYPTED, "a draft put in the Outbox too");
    assert!(smtp.world().delivered.is_empty(), "nothing handed over");
    assert!(server.state().sent.is_empty());
}

/// I7: a draft the server made whose id never came back is found by its marker before the message
/// goes, and taken away after.
#[test]
fn a_server_draft_whose_id_never_came_back_is_found_by_its_marker_and_taken_away() {
    const MARKER: &str = "mailcraft-draft-t-5-1";
    let server = StandIn::start().unwrap();
    let drafts = server.state().well_known("drafts");
    let draft = server.state().mailbox.add(&drafts, "Rota", NOW);
    server.state().mailbox.update(&draft, |d| {
        d.draft = true;
        d.extended = vec![(super::up::MARKER.into(), MARKER.into())];
    });
    let smtp = Fake::smtp(world());
    let send = SendUp { discard_marker: MARKER.into(), ..up(message(5), "") };
    let all = run(&server, Some(&route(&smtp)), vec![send.clone()]);
    assert_eq!(only(&all).outcome, SendOutcome::Sent, "{:?}", all.errors);
    assert!(!server.state().mailbox.messages.contains_key(&draft), "the draft is gone");
    // None there (the make never landed): it goes, nothing to take away.
    let smtp = Fake::smtp(world());
    let all = run(&server, Some(&route(&smtp)), vec![send.clone()]);
    assert_eq!(only(&all).outcome, SendOutcome::Sent, "{:?}", all.errors);
    // A marker of no shape is never put in a request: it goes, nothing looked for.
    let smtp = Fake::smtp(world());
    let odd = SendUp { discard_marker: "x' or 1 eq 1".into(), ..up(message(6), "") };
    let all = run(&server, Some(&route(&smtp)), vec![odd]);
    assert_eq!(only(&all).outcome, SendOutcome::Sent, "{:?}", all.errors);
}

/// A delivery receipt Outlook.com's server can't give is said, and the message still goes.
#[test]
fn a_delivery_receipt_that_cant_be_asked_for_is_said() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(world());
    let all = run(&server, Some(&route(&smtp)), vec![up(Message { delivery_receipt: true, ..message(5) }, "")]);
    assert_eq!(only(&all).outcome, SendOutcome::Sent);
    assert!(all.errors.iter().any(|e| e.contains("without a delivery receipt")), "{:?}", all.errors);
    // Offered: nothing said.
    let smtp = Fake::smtp(SmtpWorld { offer_dsn: true, ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(Message { delivery_receipt: true, ..message(6) }, "")]);
    assert_eq!(only(&all).outcome, SendOutcome::Sent);
    assert!(all.errors.is_empty(), "{:?}", all.errors);
}

/// I4: cut off before any of the message was handed over (on MAIL FROM): nothing reached the
/// server, and it waits for the next run, never held as one that may have gone.
#[test]
fn cut_off_before_the_message_was_handed_over_it_waits() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { hang_up_on_mail: true, ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
    assert!(all.sent.is_empty(), "it waits: {:?}", all.sent);
    // The connection is gone: the run says so, and the message has no line of its own besides (#2855).
    assert!(all.errors.iter().any(|e| e.starts_with("Couldn't send through Outlook.com's mail server")), "{:?}", all.errors);
    assert!(all.errors.iter().all(|e| !e.contains("\"Rota\"")), "{:?}", all.errors);
    assert!(smtp.world().delivered.is_empty());
    assert!(server.state().sent.is_empty());
}

/// I4: an answer after the message that makes no sense: whether it went is not known, so it is held
/// as one that may have gone, never sent again by itself.
#[test]
fn an_answer_after_the_message_that_makes_no_sense_holds_it_as_may_have_gone() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { after_data: "xyz".into(), ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
    assert_eq!(only(&all).outcome, SendOutcome::Held { lost: true, why: String::new() }, "{:?}", all.errors);
    // One that reads as a reply and refuses nothing (a 3xx, a 1xx, a 6xx) is no better.
    for odd in ["354 go on", "150 wait", "650 unexpected"] {
        let smtp = Fake::smtp(SmtpWorld { after_data: odd.into(), ..world() });
        let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
        assert_eq!(only(&all).outcome, SendOutcome::Held { lost: true, why: String::new() }, "{odd}: {:?}", all.errors);
    }
    // A 4xx after it: refused, known not to have gone, and tried again next run.
    let smtp = Fake::smtp(SmtpWorld { after_data: "451 4.3.0 try again later".into(), ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(6), "")]);
    assert!(all.sent.is_empty(), "{:?}", all.sent);
    // Said with its subject and the server's words (#2855).
    let why = all.errors.iter().filter(|e| e.contains("Couldn't send \"Rota\"") && e.contains("451 4.3.0 try again later"));
    assert_eq!(why.count(), 1, "{:?}", all.errors);
}

/// I7: Drafts answering with something that can't be read is no "not there": the message whose
/// draft was to be found waits, and nothing is handed over. An empty list is "not there".
#[test]
fn a_draft_lookup_that_cant_be_read_leaves_the_message_waiting() {
    for (answer, goes) in [("{}", false), (r#"{"value":[{"parentFolderId":"d"}]}"#, false), ("not json", false), (r#"{"value":[]}"#, true)] {
        let fake = crate::fake::FakeHttp::answering(crate::fake::json_answer("200 OK", answer));
        let graph = crate::graph::Graph::at(&fake.url(""), TOKEN).unwrap();
        let smtp = Fake::smtp(world());
        let send = SendUp { discard_marker: "mailcraft-draft-t-5-1".into(), ..up(message(5), "") };
        let (mut out, mut errors) = (Vec::new(), Vec::new());
        super::smtp_send::sends(&graph, &route(&smtp), &[send], &mut out, &mut errors).unwrap();
        if goes {
            assert_eq!(out.len(), 1, "{answer}: {errors:?}");
            assert_eq!(out[0].outcome, SendOutcome::Sent);
        } else {
            assert!(out.is_empty(), "{answer}: it waits {out:?}");
            assert!(smtp.world().delivered.is_empty(), "{answer}: nothing handed over");
            assert!(errors.iter().any(|e| e.contains("its draft on the server couldn't be found")), "{answer}: {errors:?}");
        }
    }
}

/// #2952 review: the Message-ID Outlook.com's server gave the message, which its copy in Sent
/// Items has, comes back with what became of it.
#[test]
fn the_message_id_outlook_com_gave_comes_back_with_the_send() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld {
        queued_as: "<AM0PR01MB1234ABCD@AM0PR01MB1234.eurprd01.prod.outlook.example> [Hostname=AM0PR01MB1234.eurprd01.prod.outlook.example]".into(),
        ..world()
    });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), "")]);
    let done = only(&all);
    assert_eq!(done.outcome, SendOutcome::Sent, "{:?}", all.errors);
    assert_eq!(done.filed_as, "AM0PR01MB1234ABCD@AM0PR01MB1234.eurprd01.prod.outlook.example");
}

/// #2964 review: a message nobody is left to be sent (its Bcc recipients all had theirs) isn't
/// given the Message-ID of the one that went before it on the same connection.
#[test]
fn a_message_with_nobody_left_to_send_to_does_not_take_the_message_id_of_the_one_before() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { queued_as: "<first@outlook.example>".into(), ..world() });
    let nobody_left = Message { to: Vec::new(), blind_sent: vec!["bea@example.net".into()], ..message(6) };
    let all = run(&server, Some(&route(&smtp)), vec![up(message(5), ""), up(nobody_left, "")]);
    let filed: Vec<_> = all.sent.iter().map(|d| (d.message, d.outcome.clone(), d.filed_as.as_str())).collect();
    assert_eq!(filed, [(5, SendOutcome::Sent, "first@outlook.example"), (6, SendOutcome::Sent, "")], "{:?}", all.errors);
    assert_eq!(smtp.world().delivered.len(), 1, "nothing was sent for the second");
}

/// A message the server hangs up on every time waits, says so, and doesn't hold up the rest; a
/// server that hangs up on them all is asked once more and no further.
#[test]
fn a_message_the_server_hangs_up_on_does_not_hold_up_the_rest() {
    let server = StandIn::start().unwrap();
    let smtp = Fake::smtp(SmtpWorld { hang_up_on_recipient: "eve@example.net".into(), ..world() });
    let mut eve = message(1);
    eve.to = vec![Address::new("Eve", "eve@example.net")];
    let all = run(&server, Some(&route(&smtp)), vec![up(eve, ""), up(message(2), ""), up(message(3), "")]);
    assert_eq!(all.sent.iter().map(|d| (d.message, &d.outcome)).collect::<Vec<_>>(), [(2, &SendOutcome::Sent), (3, &SendOutcome::Sent)]);
    assert_eq!(all.errors.len(), 1, "{:?}", all.errors);
    assert_eq!(smtp.world().connections, 2);
    let smtp = Fake::smtp(SmtpWorld { hang_up_on_mail: true, ..world() });
    let all = run(&server, Some(&route(&smtp)), vec![up(message(1), ""), up(message(2), ""), up(message(3), "")]);
    assert!(all.sent.is_empty(), "{:?}", all.sent);
    assert_eq!(smtp.world().connections, 2);
}

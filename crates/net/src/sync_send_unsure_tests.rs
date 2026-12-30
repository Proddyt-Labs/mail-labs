// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What is said of a message that didn't go: it "may have been sent" (`SyncResult::unsure`) only
//! when the connection went, or no answer that makes sense came, once the message was handed over.
//! A server that says "too many" (a 4xx or a 5xx) turned it away, and one that hangs up before it
//! asks for the message never had it.

use mailcraft_model::sync::SyncRequest;
use mailcraft_model::{Account, AccountKind, Address, Message, Security, Server};

use crate::fake::{Fake, FakeSmtp, SmtpWorld};
use crate::sync;

fn waiting(smtp: &FakeSmtp) -> SyncRequest {
    let account = Account {
        id: 7,
        email: "ada@example.org".into(),
        kind: AccountKind::Imap,
        outgoing: Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None }),
        username: "ada".into(),
        ..Default::default()
    };
    let message = |id| Message { id, to: vec![Address::new("Bob", "bob@example.org")], subject: format!("Hello {id}"), ..Default::default() };
    SyncRequest { account, password: "hunter2".into(), outbox: vec![message(9), message(10), message(11)], ..Default::default() }
}

/// A server with a limit answers 421 and hangs up: the message it said it to was turned away, and
/// the next one, which finds the connection gone, was never asked for.
#[test]
fn a_server_that_says_too_many_and_hangs_up_leaves_nothing_in_doubt() {
    let smtp = Fake::smtp(SmtpWorld { turn_down_on_mail: "421 4.7.0 Too many messages, try again later".into(), ..Default::default() });
    let mut request = waiting(&smtp);
    let result = sync(&request);
    assert!(result.sent.is_empty() && result.refused.is_empty());
    assert_eq!(result.unsure, [0; 0], "nothing was handed over: {:?}", result.errors);
    assert!(result.errors[0].contains("421 4.7.0 Too many messages"), "{:?}", result.errors);
    assert!(smtp.world().delivered.is_empty());
    // The limit has passed: all of it goes, once.
    smtp.world().turn_down_on_mail.clear();
    assert_eq!(sync(&request).sent, [9, 10, 11]);
    // The same with a server that only hangs up.
    smtp.world().hang_up_on_mail = true;
    request.outbox.truncate(1);
    let result = sync(&request);
    assert!(result.sent.is_empty() && result.unsure.is_empty(), "{:?}", result.unsure);
    assert_eq!(smtp.world().delivered.len(), 3);
}

/// Refused once it was all there, "too many" is still a refusal: a 4xx waits, a 5xx is held as
/// refused.
#[test]
fn a_limit_said_after_the_message_is_a_refusal() {
    let smtp = Fake::smtp(SmtpWorld { after_data: "452 4.4.5 Rate limit exceeded, try again later".into(), ..Default::default() });
    let result = sync(&waiting(&smtp));
    assert!(result.sent.is_empty() && result.refused.is_empty() && result.unsure.is_empty(), "{:?}", result.unsure);
    smtp.world().after_data = "550 5.7.0 Daily sending limit exceeded".into();
    let result = sync(&waiting(&smtp));
    assert!(result.unsure.is_empty());
    assert_eq!(result.refused.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [9, 10, 11]);
}

/// Handed over, and the connection went, or what came back is no answer to it: that is in doubt,
/// and the rest waits.
#[test]
fn only_a_message_that_was_handed_over_is_in_doubt() {
    let smtp = Fake::smtp(SmtpWorld { hang_up_after_data: true, ..Default::default() });
    let result = sync(&waiting(&smtp));
    assert_eq!(result.unsure, [9]);
    assert_eq!(smtp.world().delivered.len(), 1);
    let smtp = Fake::smtp(SmtpWorld { after_data: "what was that".into(), ..Default::default() });
    let result = sync(&waiting(&smtp));
    assert_eq!(result.unsure, [9], "never sent again by itself");
}

/// A server that hangs up on one message every time doesn't keep the ones behind it from going:
/// the run connects once more and goes on after it.
#[test]
fn a_message_the_server_hangs_up_on_does_not_hold_up_the_rest() {
    let smtp = Fake::smtp(SmtpWorld { hang_up_on_recipient: "eve@example.org".into(), ..Default::default() });
    let mut request = waiting(&smtp);
    request.outbox[0].to = vec![Address::new("Eve", "eve@example.org")];
    let result = sync(&request);
    assert_eq!(result.sent, [10, 11], "{:?}", result.errors);
    assert!(result.unsure.is_empty() && result.refused.is_empty());
    assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
    assert!(result.errors[0].contains("Hello 9"), "{:?}", result.errors);
    assert_eq!(smtp.world().connections, 2);
    assert_eq!(smtp.world().delivered.len(), 2);
    // One further on, after a message that went.
    request.outbox.swap(0, 1);
    assert_eq!(sync(&request).sent, [10, 11]);
    assert_eq!(smtp.world().connections, 4);
}

/// One that hangs up on every message is asked once more, not once for each.
#[test]
fn a_server_that_hangs_up_on_everything_is_tried_twice() {
    for turned_down in ["", "421 4.7.0 Too many messages, try again later"] {
        let smtp = Fake::smtp(SmtpWorld { hang_up_on_mail: turned_down.is_empty(), turn_down_on_mail: turned_down.into(), ..Default::default() });
        let result = sync(&waiting(&smtp));
        assert!(result.sent.is_empty() && result.unsure.is_empty(), "{:?}", result.unsure);
        assert_eq!(smtp.world().connections, 2, "{turned_down}");
    }
}

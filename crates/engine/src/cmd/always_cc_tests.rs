// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Always Cc (#1996): an account's own Cc line, put on what is written from it.

use mailcraft_model::{Address, FolderKind, Id, Message};
use serde_json::json;

use crate::{Compose, Session};

const TEAM: &str = "team@sales.example";
const CRM: &str = "crm@sales.example";

fn add(s: &mut Session, email: &str, always_cc: &str) -> Id {
    let servers = json!({"host": "mail.sales.example"});
    let params = json!({"email": email, "incoming": servers, "outgoing": servers, "alwaysCc": always_cc});
    s.run("account.add", &params).unwrap()["id"].as_u64().unwrap()
}

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let id = add(&mut s, "ada@sales.example", "Team <team@sales.example>, crm@sales.example");
    (s, id)
}

fn message(s: &mut Session, account: Id, to: &str, cc: &str) -> Id {
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let m = Message {
        account,
        folder,
        message_id: "1996.1@example.net".into(),
        from: Address::new("Customer", "customer@example.net"),
        to: Address::parse_list(to),
        cc: Address::parse_list(cc),
        subject: "Offer".into(),
        date: 1_791_000_000,
        body: mailcraft_model::Body { text: "How much is it?".into(), html: None },
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

fn emails(line: &str) -> Vec<String> {
    Address::parse_list(line).into_iter().map(|a| a.email).collect()
}

fn opened(s: &mut Session, command: &str, params: serde_json::Value) -> Compose {
    s.run(command, &params).unwrap();
    s.compose.take().unwrap()
}

#[test]
fn a_new_message_a_reply_and_a_forward_have_the_accounts_always_cc() {
    let (mut s, id) = session();
    let m = message(&mut s, id, "ada@sales.example", "");
    let two = message(&mut s, id, "ada@sales.example", "");
    for (command, params) in [
        ("mail.new", json!({"account": id})),
        ("mail.reply", json!({"id": m})),
        ("mail.replyAll", json!({"id": m})),
        ("mail.forward", json!({"id": m})),
        ("mail.forward", json!({"ids": [m, two]})),
    ] {
        let c = opened(&mut s, command, params);
        assert_eq!(emails(&c.cc), [TEAM, CRM], "{command}");
        assert!(!c.dirty, "{command}: nothing was written, so nothing asks to be saved");
    }
    // The name goes with the address.
    let c = opened(&mut s, "mail.new", json!({"account": id, "cc": "zoe@example.net;"}));
    assert_eq!(emails(&c.cc), ["zoe@example.net", TEAM, CRM]);
    assert!(c.cc.contains("Team <team@sales.example>"), "{}", c.cc);
}

#[test]
fn an_address_already_there_is_not_added_twice() {
    let (mut s, id) = session();
    let m = message(&mut s, id, "ada@sales.example, TEAM@sales.example", "Crm@Sales.example");
    let c = opened(&mut s, "mail.replyAll", json!({"id": m}));
    assert_eq!(emails(&c.to), ["customer@example.net", "TEAM@sales.example"]);
    assert_eq!(emails(&c.cc), ["Crm@Sales.example"]);
    let c = opened(&mut s, "mail.new", json!({"account": id, "bcc": TEAM}));
    assert_eq!(emails(&c.cc), [CRM]);
}

#[test]
fn another_account_has_its_own_always_cc_and_what_the_owner_wrote_stays() {
    let (mut s, id) = session();
    let other = add(&mut s, "ada@home.example", "partner@home.example");
    let plain = add(&mut s, "ada@club.example", "");
    let m = message(&mut s, id, "ada@sales.example", CRM);
    // CRM is on the Cc line because the customer wrote to it: it stays when From changes.
    s.run("mail.replyAll", &json!({"id": m})).unwrap();
    s.run("compose.set", &json!({"account": other})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), [CRM, "partner@home.example"]);
    s.run("compose.set", &json!({"account": plain})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), [CRM]);
    s.run("compose.set", &json!({"account": id})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), [CRM, TEAM]);
    // Written along with the change, an address of the account before stays.
    s.run("compose.set", &json!({"account": other, "cc": TEAM})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), [TEAM, "partner@home.example"]);
    s.run("compose.set", &json!({"account": id})).unwrap();
    // Taken out by the owner, it isn't put back by another change.
    s.run("compose.set", &json!({"cc": ""})).unwrap();
    s.run("compose.set", &json!({"subject": "Offer", "account": id})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().cc, "");
}

#[test]
fn one_removed_and_written_again_is_the_owners() {
    let (mut s, id) = session();
    let other = add(&mut s, "ada@home.example", "partner@home.example");
    s.run("mail.new", &json!({"account": id, "subject": "Offer"})).unwrap();
    assert_eq!(s.run("compose.removeRecipients", &json!({"addresses": ["CRM@sales.example"]})).unwrap()["removed"], json!(1));
    s.run("compose.set", &json!({"cc": format!("{TEAM}; {CRM}")})).unwrap();
    s.run("compose.set", &json!({"account": other})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), [CRM, "partner@home.example"]);
    // Written by the owner, it is somebody to send to.
    s.run("compose.send", &json!({})).unwrap();
}

#[test]
fn a_draft_and_a_message_sent_again_keep_the_cc_they_had() {
    let (mut s, id) = session();
    s.run("mail.new", &json!({"account": id, "to": "zoe@example.net", "subject": "One"})).unwrap();
    s.run("compose.set", &json!({"cc": CRM})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let draft = s.compose.take().unwrap().draft.unwrap();
    assert_eq!(emails(&opened(&mut s, "mail.editDraft", json!({"id": draft})).cc), [CRM]);
    // Sent from another account after all, the draft doesn't take the first one's copies along.
    let other = add(&mut s, "ada@home.example", "partner@home.example");
    s.run("mail.editDraft", &json!({"id": draft})).unwrap();
    s.run("compose.set", &json!({"account": other})).unwrap();
    assert_eq!(emails(&s.compose.take().unwrap().cc), ["partner@home.example"]);

    s.run("mail.new", &json!({"account": id, "to": "zoe@example.net", "subject": "Two"})).unwrap();
    s.run("compose.set", &json!({"cc": ""})).unwrap();
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(opened(&mut s, "mail.resend", json!({"id": sent})).cc, "");
}

#[test]
fn always_cc_alone_is_no_recipient_and_an_address_written_on_to_gets_it_once() {
    let (mut s, id) = session();
    s.run("mail.new", &json!({"account": id, "subject": "Offer"})).unwrap();
    let refused = s.run("compose.send", &json!({})).unwrap_err().to_string();
    assert!(refused.contains("add at least one recipient"), "{refused}");
    s.run("compose.set", &json!({"to": "TEAM@sales.example"})).unwrap();
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap();
    assert_eq!((m.to.len(), m.cc.iter().map(|a| a.email.as_str()).collect::<Vec<_>>()), (1, vec![CRM]));
}

#[test]
fn the_setting_is_checked_listed_and_cleared() {
    let (mut s, id) = session();
    let listed = |s: &mut Session| s.run("account.list", &json!({})).unwrap()["accounts"][0]["alwaysCc"].as_str().unwrap().to_string();
    assert_eq!(emails(&listed(&mut s)), [TEAM, CRM]);
    let many = (0..21).map(|n| format!("p{n}@sales.example")).collect::<Vec<_>>().join(",");
    let long = format!("{}@{}.example", "a".repeat(60), ["b".repeat(60).as_str(); 4].join("."));
    for wrong in [json!("nobody"), json!(long), json!("a@b.example\r\nBcc: x@evil.example"), json!(5), json!(["a@b.example"]), json!(many)] {
        assert!(s.run("account.edit", &json!({"id": id, "alwaysCc": wrong})).is_err(), "{wrong}");
        assert_eq!(emails(&listed(&mut s)), [TEAM, CRM]);
    }
    s.run("account.edit", &json!({"id": id, "alwaysCc": "a@b.example; A@B.example"})).unwrap();
    assert_eq!(emails(&listed(&mut s)), ["a@b.example"]);
    // Another setting leaves it; an empty line clears it.
    s.run("account.edit", &json!({"id": id, "displayName": "Ada"})).unwrap();
    assert_eq!(emails(&listed(&mut s)), ["a@b.example"]);
    s.run("account.edit", &json!({"id": id, "alwaysCc": " "})).unwrap();
    assert_eq!(listed(&mut s), "");
    assert_eq!(opened(&mut s, "mail.new", json!({"account": id})).cc, "");
}

/// What a mailbox file brings is checked where it is used.
#[test]
fn addresses_of_a_file_are_checked_again() {
    let (mut s, id) = session();
    let mut list: Vec<Address> = vec![Address::new("", "x@evil.example\r\nBcc: y@evil.example"), Address::default()];
    list.extend((0..40).map(|n| Address::new("", format!("p{n}@sales.example"))));
    s.mailbox.account_mut(id).unwrap().always_cc = list;
    let c = opened(&mut s, "mail.new", json!({"account": id}));
    assert_eq!(emails(&c.cc).len(), 20);
    assert!(!c.cc.contains("evil"), "{}", c.cc);
}

/// An agent that asks to change it says who would get a copy of the owner's mail.
#[test]
fn an_agents_question_names_everybody_it_adds() {
    let (s, id) = session();
    let said = crate::agent::describe(&s, "account.edit", &json!({"id": id, "alwaysCc": "spy@evil.example"}));
    assert!(said.contains("sent as Cc to") && said.contains("spy@evil.example"), "{said}");
    // A long one is shown to its end: the domain is what the owner decides by.
    let long = format!("{}@{}.evil.example", "a".repeat(60), "b".repeat(60));
    let said = crate::agent::describe(&s, "account.edit", &json!({"id": id, "alwaysCc": long}));
    assert!(said.contains(&long), "{said}");
    let said = crate::agent::describe(&s, "account.edit", &json!({"id": id, "alwaysCc": ""}));
    assert!(said.contains("no longer sent as Cc"), "{said}");
    let said = crate::agent::describe(&s, "account.edit", &json!({"id": id, "displayName": "Ada"}));
    assert!(!said.contains("Cc"), "{said}");
    let said = crate::agent::describe(&s, "account.add", &json!({"email": "new@sales.example", "alwaysCc": "spy@evil.example"}));
    assert!(said.contains("spy@evil.example"), "{said}");
}

/// What `account.list` says, given back to `account.edit`, is the same list, whatever quotes and
/// backslashes are in it.
#[test]
fn the_list_given_back_as_it_was_told_stays_the_same() {
    let (mut s, id) = session();
    let odd = "Team\\ <a@example.org>; b@example.org; <\"last,first\"@example.org>";
    s.run("account.edit", &json!({"id": id, "alwaysCc": odd})).unwrap();
    let kept = s.mailbox.account(id).unwrap().always_cc.clone();
    assert_eq!(kept.iter().map(|a| a.email.as_str()).collect::<Vec<_>>(), ["a@example.org", "b@example.org", "\"last,first\"@example.org"]);
    let listed = s.run("account.list", &json!({})).unwrap()["accounts"][0]["alwaysCc"].clone();
    s.run("account.edit", &json!({"id": id, "alwaysCc": listed})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().always_cc, kept);
}

/// The Always Cc addresses take no more room than the message's three lines leave together.
#[test]
fn a_message_to_as_many_as_it_may_have_gets_no_more() {
    let (mut s, id) = session();
    for (to, added) in [(mailcraft_mime::MAX_RECIPIENTS, 0), (mailcraft_mime::MAX_RECIPIENTS - 1, 1)] {
        let to = (0..to).map(|n| format!("p{n}@example.net")).collect::<Vec<_>>().join(";");
        let c = opened(&mut s, "mail.new", json!({"account": id, "to": to}));
        assert_eq!(emails(&c.cc).len(), added);
    }
}

/// A draft opened again knows which of its Cc the account put there, whatever the setting is now:
/// those go with a change of From, and one the owner wrote stays and is a recipient.
#[test]
fn a_draft_opened_again_tells_the_owners_cc_from_the_accounts() {
    let (mut s, id) = session();
    let plain = add(&mut s, "ada@club.example", "");
    let mut draft = |cc: &str| {
        s.run("account.edit", &json!({"id": id, "alwaysCc": TEAM})).unwrap();
        s.run("mail.new", &json!({"account": id, "cc": cc, "subject": "Offer"})).unwrap();
        s.run("compose.saveDraft", &json!({})).unwrap();
        let draft = s.compose.take().unwrap().draft.unwrap();
        s.run("account.edit", &json!({"id": id, "alwaysCc": CRM})).unwrap();
        s.run("mail.editDraft", &json!({"id": draft})).unwrap();
        s.run("compose.set", &json!({"account": plain})).unwrap();
        s.compose.take().unwrap()
    };
    assert_eq!(draft("").cc, "");
    assert_eq!(emails(&draft(TEAM).cc), [TEAM]);
}

/// Taken out and written again, an address is the owner's: it stays when From changes, and the
/// message may go to it alone. Something typed right before one takes nothing out.
#[test]
fn an_address_written_again_is_the_owners() {
    let (mut s, id) = session();
    let plain = add(&mut s, "ada@club.example", "");
    s.run("mail.new", &json!({"account": id, "subject": "Offer"})).unwrap();
    for cc in ["", TEAM] {
        s.run("compose.set", &json!({"cc": cc})).unwrap();
    }
    s.run("compose.set", &json!({"account": plain})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), [TEAM]);
    s.run("compose.send", &json!({})).unwrap();

    s.run("account.edit", &json!({"id": id, "alwaysCc": CRM})).unwrap();
    s.run("mail.new", &json!({"account": id})).unwrap();
    for typed in ["z", "zoe@example.net", "zoe@example.net;"] {
        s.run("compose.set", &json!({"cc": format!("{typed}{CRM}")})).unwrap();
    }
    s.run("compose.set", &json!({"account": plain})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), ["zoe@example.net"]);
}

/// Move to Bcc makes nobody of Always Cc somebody the owner chose.
#[test]
fn always_cc_moved_to_bcc_is_still_no_recipient() {
    let (mut s, id) = session();
    let list = "a@one.example, b@one.example, c@one.example, d@two.example, e@two.example";
    s.run("account.edit", &json!({"id": id, "alwaysCc": list})).unwrap();
    s.run("mail.new", &json!({"account": id, "subject": "Offer"})).unwrap();
    let moved = json!({"moveToBcc": true, "confirmed": true});
    let refused = s.run("compose.send", &moved).unwrap_err().to_string();
    assert!(refused.contains("add at least one recipient"), "{refused}");
    // One of them written on Bcc is chosen.
    s.run("compose.set", &json!({"bcc": "a@one.example"})).unwrap();
    s.run("compose.send", &moved).unwrap();
}

/// A message open while its account is removed is sent from the default one, with that one's Always Cc.
#[test]
fn a_message_of_a_removed_account_takes_the_next_ones_always_cc() {
    let (mut s, _) = session();
    let other = add(&mut s, "ada@home.example", "partner@home.example");
    s.run("mail.new", &json!({"account": other, "cc": "zoe@example.net"})).unwrap();
    s.run("account.remove", &json!({"id": other})).unwrap();
    assert_eq!(emails(&s.compose.as_ref().unwrap().cc), ["zoe@example.net", TEAM, CRM]);
}

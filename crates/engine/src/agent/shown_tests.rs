// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A question says what the yes does in the owner's words: which mail, from which account, whom it
//! reaches; and the yes is for that, as it was then.

use mailcraft_model::{FolderKind, Message};
use serde_json::json;

use super::bind::{Reach, Shown};
use super::*;

/// Ada's own account and the one of her work, each with a server.
fn two_accounts() -> (Session, Id, Id) {
    let mut s = Session::empty();
    let mut add = |email: &str| {
        let params = json!({"email": email, "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
        s.run("account.add", &params).unwrap()["id"].as_u64().unwrap()
    };
    let (own, work) = (add("ada@example.org"), add("ada@work.example"));
    (s, own, work)
}

fn folder(s: &Session, account: Id, kind: FolderKind) -> Id {
    s.mailbox.folder_of_kind(account, kind).unwrap()
}

fn mail(s: &mut Session, account: Id, subject: &str) -> Id {
    let folder = folder(s, account, FolderKind::Inbox);
    s.mailbox.add_message(Message { account, folder, subject: subject.into(), ..Default::default() }).unwrap()
}

#[test]
fn every_message_that_goes_to_another_server_is_named() {
    let (mut s, own, work) = two_accounts();
    let long = |n: usize| format!("{n} {}", "quarterly figures ".repeat(4));
    let mut ids: Vec<Id> = (0..3).map(|n| mail(&mut s, own, &long(n))).collect();
    ids.push(mail(&mut s, own, "Salaries 2027"));
    let to = folder(&s, work, FolderKind::Inbox);
    for id in ["mail.move", "mail.copy"] {
        let Verdict::Ask(_, what) = check(&s, id, &json!({"ids": ids, "folder": to}), &[]) else { panic!("{id} isn't asked about") };
        assert!(what.contains("Salaries 2027") && !what.contains(" more)"), "{what}");
    }
    // Too many to read: refused, never cut.
    ids.extend((0..40).map(|n| mail(&mut s, own, &long(n))));
    assert!(matches!(check(&s, "mail.move", &json!({"ids": ids, "folder": to}), &[]), Verdict::Refuse(_)));
}

#[test]
fn a_draft_written_to_while_the_owner_is_asked_isnt_moved() {
    for id in ["mail.move", "mail.copy"] {
        let (mut s, own, work) = two_accounts();
        s.run("mail.new", &json!({"subject": "Lunch", "text": "At noon?", "account": own})).unwrap();
        s.run("compose.saveDraft", &json!({})).unwrap();
        s.run("compose.close", &json!({})).unwrap();
        let drafts = folder(&s, own, FolderKind::Drafts);
        let draft = s.mailbox.messages_in(drafts).next().unwrap().id;
        let params = json!({"ids": [draft], "folder": folder(&s, work, FolderKind::Inbox)});
        let shown = |s: &Session| Shown::new(s, id, &params, &describe(s, id, &params)).unwrap();
        let asked = shown(&s);
        assert_eq!(asked.check(&s, id, &params), Ok(Reach::All));
        // Only what its server says of it: the same message.
        s.mailbox.message_mut(draft).unwrap().read = true;
        assert_eq!(asked.check(&s, id, &params), Ok(Reach::All));
        for change in [
            (|m| m.body = mailcraft_model::Body { text: "The figures for 2027".into(), ..Default::default() }) as fn(&mut Message),
            |m| m.subject = "Salaries".into(),
            |m| m.to = mailcraft_model::Address::parse_list("eve@elsewhere.example"),
            |m| m.attachments.push(mailcraft_model::Attachment::new("pay.xls".to_string(), "application/x", b"1".to_vec())),
        ] {
            let asked = shown(&s);
            change(s.mailbox.message_mut(draft).unwrap());
            assert!(asked.check(&s, id, &params).is_err(), "{id}");
        }
    }
}

#[test]
fn a_send_says_which_account_it_goes_from() {
    let (mut s, own, work) = two_accounts();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Offer", "account": own})).unwrap();
    for (account, email) in [(own, "ada@example.org"), (work, "ada@work.example")] {
        s.run("compose.set", &json!({"account": account})).unwrap();
        for (id, params) in [("compose.send", json!({})), ("compose.sendLater", json!({"at": 1_900_000_000i64}))] {
            let what = describe(&s, id, &params);
            assert!(what.contains(&format!(" from {email}")), "{what}");
        }
    }
    let m = mail(&mut s, work, "Offer");
    s.mailbox.message_mut(m).unwrap().from = mailcraft_model::Address::new("", "ada@work.example");
    assert!(describe(&s, "mail.sendAgain", &json!({"ids": [m]})).contains(" from ada@work.example"));
}

#[test]
fn a_new_meeting_says_whose_calendar_it_goes_into() {
    let mut s = Session::new(crate::sample::mailbox(1_791_993_600, 0));
    let account = s.mailbox.accounts[0].id;
    let email = s.mailbox.accounts[0].email.clone();
    s.mailbox.calendars[0].origin.account = account;
    s.mailbox.calendars[0].name = "Team".into();
    let calendar = s.mailbox.calendars[0].id;
    let params = json!({"title": "Review", "start": "2026-11-02T10:00", "attendees": "bo@example.org", "send": true, "calendar": calendar});
    let what = describe(&s, "calendar.newMeeting", &params);
    assert!(what.contains("\u{201c}Team\u{201d}") && what.contains(&email), "{what}");
}

#[test]
fn an_edit_says_whom_it_invites_and_whom_it_takes_off() {
    let mut s = Session::new(crate::sample::mailbox(1_791_993_600, 0));
    let new = json!({"title": "Review", "start": "2026-11-02T10:00", "attendees": "bo@example.org; cy@example.org", "send": false});
    let id = s.run("calendar.newMeeting", &new).unwrap()["id"].as_u64().unwrap();
    let what = describe(&s, "calendar.edit", &json!({"id": id, "attendees": "eve@example.com; BO@example.org", "send": true}));
    assert!(what.contains("it adds eve@example.com") && what.contains("it takes off cy@example.org"), "{what}");
    assert!(!what.contains("takes off bo"), "{what}");
}

#[test]
fn automatic_replies_name_the_account_they_are_for() {
    let mut s = Session::empty();
    s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft", "auth": "oauth2"})).unwrap();
    let what = describe(&s, "account.setAutomaticReplies", &json!({"status": "disabled"}));
    assert!(what.contains("ada@example.org"), "{what}");
}

/// What the servers' sentence doesn't say of a change is in the question all the same.
#[test]
fn a_change_of_an_accounts_sign_in_is_said() {
    let (s, own, _) = two_accounts();
    for (change, said) in [
        (json!({"incoming": {"host": "imap.example.org", "security": "starttls", "username": "mallory"}}), vec!["starttls", "mallory"]),
        (json!({"ews": {"url": "https://mail.example.org/ews", "username": "CORP\\mallory"}}), vec!["CORP\\\\mallory"]),
        (json!({"jmap": {"session": "https://jmap.example.org/other/path", "bearer": true}}), vec!["/other/path", "\"bearer\":true"]),
        (json!({"clientId": "another-client"}), vec!["another-client"]),
        (json!({"outgoing": {"host": "smtp.example.org", "password": "hunter2"}}), vec!["(not shown)"]),
    ] {
        for id in ["account.edit", "account.add"] {
            let mut params = change.clone();
            (params["id"], params["email"]) = (json!(own), json!("ada@example.org"));
            let what = describe(&s, id, &params);
            assert!(said.iter().all(|words| what.contains(words)) && !what.contains("hunter2"), "{id} {change}: {what}");
        }
    }
}

#[test]
fn a_secret_in_a_call_shown_as_it_came_isnt_shown() {
    let (s, own, _) = two_accounts();
    let what = describe(&s, "ui.sync", &json!({"account": own, "password": "hunter2"}));
    assert!(what.contains("(not shown)") && !what.contains("hunter2") && what.contains("ada@example.org"), "{what}");
}

#[test]
fn a_calendar_and_a_file_that_go_are_named() {
    let mut s = Session::new(crate::sample::mailbox(1_791_993_600, 0));
    s.mailbox.calendars[0].name = "Team".into();
    let calendar = s.mailbox.calendars[0].id;
    let n = s.mailbox.events.values().filter(|e| e.calendar == calendar).count();
    let what = describe(&s, "calendar.removeCalendar", &json!({"id": calendar}));
    assert!(what.contains("\u{201c}Team\u{201d}") && what.contains(&format!("{n} event")), "{what}");
    let account = s.mailbox.accounts[0].id;
    let m = mail(&mut s, account, "Contract");
    let file = mailcraft_model::Attachment::new("signed.pdf".to_string(), "application/pdf", b"1".to_vec());
    s.mailbox.message_mut(m).unwrap().attachments.push(file);
    let what = describe(&s, "mail.removeAttachment", &json!({"id": m, "index": 0}));
    assert!(what.contains("signed.pdf") && what.contains("Contract"), "{what}");
}

#[test]
fn a_subscription_says_when_its_address_changes() {
    let s = Session::new(crate::sample::mailbox(1_791_993_600, 0));
    let id = s.mailbox.calendars[0].id;
    let with = describe(&s, "calendar.subscriptionSettings", &json!({"id": id, "address": "https://cal.example.org/s3cret.ics"}));
    assert!(with.contains("a new address") && !with.contains("s3cret"), "{with}");
    assert!(!describe(&s, "calendar.subscriptionSettings", &json!({"id": id, "every": 60})).contains("new address"));
}

#[test]
fn a_snooze_says_when_as_a_time() {
    let mut s = Session::new(crate::sample::mailbox(1_791_993_600, 0));
    let account = s.mailbox.accounts[0].id;
    let m = mail(&mut s, account, "Contract");
    let what = describe(&s, "mail.snooze", &json!({"ids": [m], "until": 1_900_000_000i64}));
    assert!(what.contains("2030-03-17 17:46") && !what.contains("1900000000"), "{what}");
}

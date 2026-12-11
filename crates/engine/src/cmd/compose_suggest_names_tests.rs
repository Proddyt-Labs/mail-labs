// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An address is suggested under one name, the one it is used with most often (#2352), and an
//! address nobody writes to by hand is not suggested.

use mailcraft_model::{Address, FolderKind, Message};
use mailcraft_time::{Date, DateTime};

use crate::Session;

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn session() -> Session {
    Session::at(mailcraft_model::Mailbox::with_local_account("Avery Quinn", "avery@lumen.example"), now(), 0)
}

/// Mail that arrived in the Inbox from `name <email>`.
fn from(s: &mut Session, name: &str, email: &str, date: i64) {
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let m = Message {
        account,
        folder,
        from: Address::new(name, email),
        to: vec![Address::new("Avery Quinn", "avery@lumen.example")],
        date,
        subject: "x".into(),
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap();
}

/// Mail the owner sent to `name <email>`.
fn sent_to(s: &mut Session, name: &str, email: &str, date: i64) {
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    let m = Message {
        account,
        folder,
        from: Address::new("Avery Quinn", "avery@lumen.example"),
        to: vec![Address::new(name, email)],
        date,
        subject: "x".into(),
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap();
}

fn found(s: &Session, q: &str) -> Vec<(String, String)> {
    super::compose::suggest(s, q, 20).into_iter().map(|x| (x.name, x.email)).collect()
}

/// A shared mailbox that technicians write from, each under their own name.
fn shared() -> Session {
    let mut s = session();
    for d in 1..=3 {
        from(&mut s, "Assistenza Controllo", "assistenza@lumen.example", now() - 1_000 * d);
    }
    from(&mut s, "VASILE VASILE", "assistenza@lumen.example", now() - 10);
    from(&mut s, "Andrea Obinu", "assistenza@lumen.example", now() - 20);
    s
}

#[test]
fn a_shared_address_is_not_found_under_the_names_it_is_used_with_less() {
    let s = shared();
    assert_eq!(found(&s, "vasile"), []);
    assert_eq!(found(&s, "andrea"), []);
}

#[test]
fn a_shared_address_is_shown_with_its_most_used_name() {
    let s = shared();
    let want = vec![("Assistenza Controllo".to_string(), "assistenza@lumen.example".to_string())];
    assert_eq!(found(&s, "assistenza"), want);
    assert_eq!(found(&s, "controllo"), want);
}

#[test]
fn equal_use_goes_to_the_latest_name() {
    let mut s = session();
    from(&mut s, "Old Name", "team@lumen.example", now() - 5_000);
    from(&mut s, "New Name", "team@lumen.example", now() - 50);
    assert_eq!(found(&s, "new"), [("New Name".to_string(), "team@lumen.example".to_string())]);
    assert_eq!(found(&s, "old"), []);
}

#[test]
fn names_that_differ_in_case_count_as_one() {
    let mut s = session();
    from(&mut s, "Rae Moss", "rae@example.org", now() - 300);
    from(&mut s, "RAE MOSS", "rae@example.org", now() - 200);
    from(&mut s, "Other Rae", "rae@example.org", now() - 100);
    assert_eq!(found(&s, "rae m").len(), 1);
    assert_eq!(found(&s, "other"), []);
}

#[test]
fn sent_mail_counts_like_incoming_mail_for_the_name() {
    let mut s = session();
    sent_to(&mut s, "Rae Moss", "rae@example.org", now() - 300);
    sent_to(&mut s, "Rae Moss", "rae@example.org", now() - 200);
    from(&mut s, "Other Rae", "rae@example.org", now() - 100);
    assert_eq!(found(&s, "rae"), [("Rae Moss".to_string(), "rae@example.org".to_string())]);
}

#[test]
fn exchange_legacy_addresses_are_not_suggested() {
    let mut s = session();
    let legacy = "IMCEAEX-_O=APEIRON_ou=Exchange+20Administrative+20Group_cn=Recipients_cn=Vasile+20Dogot542@lumen.example";
    from(&mut s, "Vasile Dogot", legacy, now() - 10);
    sent_to(&mut s, "Vasile Dogot", &legacy.to_lowercase(), now() - 10);
    from(&mut s, "Vasile Dogot", "vasile.dogot@lumen.example", now() - 20);
    let all = found(&s, "vasile");
    assert_eq!(all, [("Vasile Dogot".to_string(), "vasile.dogot@lumen.example".to_string())]);
    assert_eq!(found(&s, "imceaex"), []);
}

#[test]
fn an_absurdly_long_local_part_is_not_suggested() {
    let mut s = session();
    let long = format!("{}@clients.example", "98de5480".repeat(9));
    let limit = format!("{}@clients.example", "a".repeat(64));
    let over = format!("{}@clients.example", "a".repeat(65));
    from(&mut s, "", &long, now() - 10);
    from(&mut s, "Limit", &limit, now() - 10);
    from(&mut s, "Over", &over, now() - 10);
    assert_eq!(found(&s, "98de"), []);
    assert_eq!(found(&s, "limit"), [("Limit".to_string(), limit)]);
    assert_eq!(found(&s, "over"), []);
}

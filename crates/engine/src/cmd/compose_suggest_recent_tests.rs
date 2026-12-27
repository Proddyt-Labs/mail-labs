// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Recipient suggestions are ranked by recent use (#3178): a send counts 1, halved for every 90
//! days since it, so an address no longer written to goes down however often it once was.

use mailcraft_model::{Address, Contact, FolderKind, Labeled, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::json;

use crate::Session;

const DAY: i64 = 86_400;

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn session() -> Session {
    Session::at(mailcraft_model::Mailbox::with_local_account("Avery Quinn", "avery@lumen.example"), now(), 0)
}

/// A message to `email` in Sent Items, sent at `date`.
fn sent(s: &mut Session, email: &str, date: i64) {
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    let m = Message {
        account,
        folder,
        from: Address::new("Avery Quinn", "avery@lumen.example"),
        to: vec![Address::new("", email)],
        date,
        subject: "x".into(),
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap();
}

fn favourite(s: &mut Session, name: &str, email: &str) {
    s.mailbox.add_contact(Contact { display_name: name.into(), emails: vec![Labeled::new("work", email)], favorite: true, ..Default::default() });
}

fn found(s: &Session, q: &str) -> Vec<String> {
    super::compose::suggest(s, q, 20).into_iter().map(|x| x.email).collect()
}

#[test]
fn an_address_written_to_years_ago_goes_below_one_in_use_now() {
    let mut s = session();
    // Pat: two hundred sends, the last six years ago. Pam: three this month.
    for n in 0..200 {
        sent(&mut s, "pat@example.org", now() - 6 * 365 * DAY - n * DAY);
    }
    for n in 1..=3 {
        sent(&mut s, "pam@example.org", now() - n * 7 * DAY);
    }
    assert_eq!(found(&s, "pa"), ["pam@example.org", "pat@example.org"]);
}

#[test]
fn a_retired_address_goes_below_the_one_the_same_person_uses_now() {
    let mut s = session();
    // Forty sends to the old address until 200 days ago, twelve to the new one since.
    for n in 0..40 {
        sent(&mut s, "robin@old.example.org", now() - (200 + n * 5) * DAY);
    }
    for n in 0..12 {
        sent(&mut s, "robin@example.org", now() - n * 2 * DAY);
    }
    assert_eq!(found(&s, "robin"), ["robin@example.org", "robin@old.example.org"]);
    // The command (the phone apps and agents) says the same, and so does the search box.
    let said = s.run("compose.suggest", &json!({"query": "robin"})).unwrap();
    assert_eq!(said["suggestions"][0]["email"], "robin@example.org");
    let people: Vec<_> = crate::cmd::view::search_suggestions(&s, "to:robin", 8).into_iter().filter_map(|p| p.address).collect();
    assert_eq!(people, ["robin@example.org", "robin@old.example.org"]);
}

#[test]
fn how_often_still_counts() {
    let mut s = session();
    // Nine sends a quarter ago are worth four and a half now: more than three today.
    for _ in 0..9 {
        sent(&mut s, "kim@example.org", now() - 90 * DAY);
    }
    for _ in 0..3 {
        sent(&mut s, "kit@example.org", now());
    }
    assert_eq!(found(&s, "ki"), ["kim@example.org", "kit@example.org"]);
}

#[test]
fn a_send_counts_half_after_ninety_days_and_the_latest_send_breaks_a_tie() {
    let mut s = session();
    // Two of 90 days ago are worth one now, exactly: the latest send decides.
    sent(&mut s, "lea@example.org", now() - 90 * DAY);
    sent(&mut s, "lea@example.org", now() - 90 * DAY);
    sent(&mut s, "leo@example.org", now());
    assert_eq!(found(&s, "le"), ["leo@example.org", "lea@example.org"]);
    // One second younger, and they are worth more.
    sent(&mut s, "len@example.org", now() - 90 * DAY + 1);
    sent(&mut s, "len@example.org", now() - 90 * DAY);
    s.mailbox_changed();
    assert_eq!(found(&s, "le"), ["len@example.org", "leo@example.org", "lea@example.org"]);
}

/// Mail dated ahead of the clock (a message in the Outbox for later) counts as sent now, so what it
/// weighs beside older mail changes with the clock: it is weighed again within the hour. Counts with
/// nothing ahead stand, whatever the clock says.
#[test]
fn mail_dated_ahead_is_weighed_again_as_time_passes() {
    let mut s = session();
    sent(&mut s, "ann@example.org", now() - 90 * DAY + 1);
    sent(&mut s, "ann@example.org", now() - 90 * DAY + 1);
    sent(&mut s, "ana@example.org", now() - DAY);
    s.mailbox_changed();
    assert_eq!(found(&s, "an"), ["ann@example.org", "ana@example.org"]);
    let kept = |s: &Session| s.send_counts.lock().unwrap().as_ref().map(|(_, counts)| counts.clone()).unwrap();
    let first = kept(&s);
    s.clock.now = Some(now() + 30 * DAY);
    assert_eq!(found(&s, "an"), ["ann@example.org", "ana@example.org"]);
    assert!(std::sync::Arc::ptr_eq(&first, &kept(&s)), "nothing is counted again for the time alone");
    s.clock.now = Some(now());
    sent(&mut s, "ani@example.org", now() + DAY);
    s.mailbox_changed();
    assert_eq!(found(&s, "an"), ["ann@example.org", "ani@example.org", "ana@example.org"]);
    s.clock.now = Some(now() + 3_600);
    assert_eq!(found(&s, "an"), ["ani@example.org", "ann@example.org", "ana@example.org"]);
}

/// The same dates give the same sum in whatever order they are added up, so the next tie-break
/// (a favourite first) is reached.
#[test]
fn the_same_sends_in_another_order_are_a_tie() {
    let mut s = session();
    favourite(&mut s, "Moss Zed", "moss.zed@example.org");
    let dates: Vec<i64> = (0..40).map(|n| now() - n * 11 * DAY - n * 977).collect();
    for d in &dates {
        sent(&mut s, "moss.amy@example.org", *d);
    }
    for d in dates.iter().rev() {
        sent(&mut s, "moss.zed@example.org", *d);
    }
    assert_eq!(found(&s, "moss"), ["moss.zed@example.org", "moss.amy@example.org"]);
}

/// Dates of any size: no panic, the sums of the ancient ones are nothing at all and the latest
/// send decides among them, and each still comes before a favourite never written to.
#[test]
fn ancient_and_impossible_dates_keep_a_sensible_order() {
    let mut s = session();
    favourite(&mut s, "Nel Never", "nel.never@example.org");
    for _ in 0..5 {
        sent(&mut s, "nel.first@example.org", i64::MIN);
    }
    sent(&mut s, "nel.older@example.org", -4_000_000_000_000);
    sent(&mut s, "nel.old@example.org", now() - 400 * 365 * DAY);
    sent(&mut s, "nel.epoch@example.org", 0);
    sent(&mut s, "nel.future@example.org", i64::MAX);
    sent(&mut s, "nel.now@example.org", now());
    sent(&mut s, "nel.now@example.org", now() - DAY);
    let want = ["nel.now", "nel.future", "nel.epoch", "nel.old", "nel.older", "nel.first", "nel.never"];
    assert_eq!(found(&s, "nel"), want.map(|n| format!("{n}@example.org")));
}

/// Addresses first sent to after the table of counts is full are counted apart, by the same rule.
#[test]
fn addresses_past_the_table_are_ranked_by_recent_use_too() {
    let mut s = session();
    let n = super::compose::MAX_SUGGEST_TRACKED.saturating_add(10);
    for i in 0..n {
        sent(&mut s, &format!("s{i}@lists.example"), 1_500);
    }
    for n in 0..30 {
        sent(&mut s, "vic.old@example.org", now() - (900 + n) * DAY);
    }
    sent(&mut s, "vic.new@example.org", now() - DAY);
    sent(&mut s, "vic.new@example.org", now() - 2 * DAY);
    assert_eq!(found(&s, "vic"), ["vic.new@example.org", "vic.old@example.org"]);
}

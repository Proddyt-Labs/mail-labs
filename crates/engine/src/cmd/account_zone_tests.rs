// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1903: an account can have a time zone of its own, which the times of its mail are shown in.
//! `account.edit` gives it one or takes it away, `account.list` says it, and every other account
//! goes on following the zone in File › Options, which is this computer's unless another is chosen.

use mailcraft_model::{Account, Id, Mailbox};
use mailcraft_time::{Date, DateTime, Timestamp, Zone};
use serde_json::{Value, json};

use crate::Session;

fn add(s: &mut Session, params: Value) -> Id {
    s.run("account.add", &params).unwrap()["id"].as_u64().unwrap()
}

fn listed_zone(s: &mut Session, id: Id) -> Value {
    let list = s.run("account.list", &json!({})).unwrap();
    list["accounts"].as_array().unwrap().iter().find(|a| a["id"] == json!(id)).unwrap()["timeZone"].clone()
}

/// An instant, by the clock in UTC.
fn at(y: i32, m: u8, d: u8, h: u8) -> Timestamp {
    DateTime::new(Date::new(y, m, d).unwrap(), h, 0, 0).unwrap().to_timestamp(0)
}

/// A session on a computer in Riyadh (UTC+03:00 all year).
fn in_riyadh() -> Session {
    let mut s = Session::empty();
    s.clock.zone = Zone::named("Asia/Riyadh");
    s.clock.now = Some(at(2026, 12, 14, 12));
    s
}

/// A new account has no zone of its own; `account.edit` gives it one by the zone's own name,
/// whatever it was called by, and takes it away with null or an empty name.
#[test]
fn edit_gives_and_takes_away_a_zone_of_its_own() {
    let mut s = in_riyadh();
    let a = add(&mut s, json!({"email": "me@dal.example", "displayName": "Me"}));
    assert_eq!(s.mailbox.account(a).unwrap().time_zone, "");
    assert_eq!(listed_zone(&mut s, a), Value::Null);
    s.run("account.edit", &json!({"id": a, "timeZone": "america/halifax"})).unwrap();
    assert_eq!(s.mailbox.account(a).unwrap().time_zone, "America/Halifax");
    assert_eq!(listed_zone(&mut s, a), json!("America/Halifax"));
    // The rest of the account is left alone, and saying nothing of the zone keeps it.
    assert_eq!(s.mailbox.account(a).unwrap().display_name, "Me");
    s.run("account.edit", &json!({"id": a, "displayName": "Me again"})).unwrap();
    assert_eq!(s.mailbox.account(a).unwrap().time_zone, "America/Halifax");
    // A name Windows and Microsoft 365 use is the same zone.
    s.run("account.edit", &json!({"id": a, "timeZone": "Tokyo Standard Time"})).unwrap();
    assert_eq!(s.mailbox.account(a).unwrap().time_zone, "Asia/Tokyo");
    s.run("account.edit", &json!({"id": a, "timeZone": null})).unwrap();
    assert_eq!(s.mailbox.account(a).unwrap().time_zone, "");
    s.run("account.edit", &json!({"id": a, "timeZone": "Europe/Paris"})).unwrap();
    s.run("account.edit", &json!({"id": a, "timeZone": "  "})).unwrap();
    assert_eq!(listed_zone(&mut s, a), Value::Null);
}

/// What is no zone is refused and changes nothing.
#[test]
fn what_is_no_zone_is_refused() {
    let mut s = in_riyadh();
    let a = add(&mut s, json!({"email": "me@dal.example"}));
    s.run("account.edit", &json!({"id": a, "timeZone": "America/Halifax"})).unwrap();
    let long = "x".repeat(10_000);
    for bad in [json!("Atlantis/Lost"), json!(long), json!("\u{0}\r\n"), json!(42), json!(true), json!(["America/Halifax"]), json!({})] {
        let before = s.mailbox.account(a).cloned();
        assert!(s.run("account.edit", &json!({"id": a, "timeZone": bad})).is_err(), "{bad}");
        assert_eq!(s.mailbox.account(a).cloned(), before);
    }
}

/// The times of an account's mail are by its own zone's clock, daylight saving included; every
/// other account's go on being by the zone the calendar is shown in, here the computer's.
#[test]
fn its_mail_is_shown_by_its_own_clock_and_the_others_by_the_computers() {
    let mut s = in_riyadh();
    let dal = add(&mut s, json!({"email": "me@dal.example"}));
    let other = add(&mut s, json!({"email": "me@home.example"}));
    let (winter, summer) = (at(2026, 12, 14, 12), at(2026, 7, 14, 12));
    // Before any account has a zone of its own, each is shown as the calendar is.
    assert_eq!(s.mail_offset_at(dal, winter), 180);
    assert_eq!(s.mail_offset_at(other, winter), s.offset_at(winter));
    s.run("account.edit", &json!({"id": dal, "timeZone": "America/Halifax"})).unwrap();
    // Halifax is four hours behind UTC in winter, three in summer.
    assert_eq!(s.mail_offset_at(dal, winter), -240);
    assert_eq!(s.mail_offset_at(dal, summer), -180);
    assert_eq!(s.mail_offset_at(other, winter), 180);
    assert_eq!(s.mail_offset_at(other, summer), 180);
    // An id that names no account is shown as the calendar is.
    assert_eq!(s.mail_offset_at(9_999, winter), 180);
    // The calendar's zone is not changed by it.
    assert_eq!(s.offset_at(winter), 180);
    assert_eq!(s.zone(), Zone::named("Asia/Riyadh").unwrap());
    // Another zone chosen in File › Options moves the other accounts' mail, not this one's.
    s.run("view.timeZone", &json!({"zone": "Europe/London"})).unwrap();
    assert_eq!(s.mail_offset_at(other, winter), 0);
    assert_eq!(s.mail_offset_at(dal, winter), -240);
}

/// A mailbox file keeps the zone, and one from before there were zones of their own reads with
/// none; a name this version doesn't know is kept as it was and shows the mail as the calendar is.
#[test]
fn the_zone_is_kept_in_the_file() {
    let mut s = in_riyadh();
    let a = add(&mut s, json!({"email": "me@dal.example"}));
    s.run("account.edit", &json!({"id": a, "timeZone": "America/Halifax"})).unwrap();
    let text = serde_json::to_string(&s.mailbox).unwrap();
    let back: Mailbox = serde_json::from_str(&text).unwrap();
    assert_eq!(back.account(a).unwrap().time_zone, "America/Halifax");
    let mut older = serde_json::to_value(Account { email: "me@dal.example".into(), ..Default::default() }).unwrap();
    assert!(older.get("timeZone").is_none(), "no zone, nothing written");
    older["timeZone"] = json!(7);
    let read: Account = serde_json::from_value(older).unwrap();
    assert_eq!(read.time_zone, "");
    let unknown = Account { time_zone: "Atlantis/Lost".into(), ..Default::default() };
    assert_eq!(unknown.own_zone(), None);
    let id = s.mailbox.add_account(unknown);
    assert_eq!(s.mail_offset_at(id, at(2026, 12, 14, 12)), 180);
}

/// The account on this computer that holds imported mail has no address; it can be given a
/// zone all the same, as it can be given a colour.
#[test]
fn the_account_on_this_computer_takes_a_zone() {
    let mut s = in_riyadh();
    add(&mut s, json!({"email": "a@example.org"}));
    let here = s.mailbox.add_account(Account { name: "On this computer".into(), ..Default::default() });
    s.run("account.edit", &json!({"id": here, "timeZone": "America/Halifax"})).unwrap();
    assert_eq!(s.mailbox.account(here).unwrap().time_zone, "America/Halifax");
}

/// A reply to, or forward of, a Halifax account's mail says in its quoted header the time the
/// list shows, by Halifax's clock; the other accounts' mail keeps the computer's (#1903).
#[test]
fn a_reply_says_when_the_original_was_sent_by_its_accounts_clock() {
    let now = at(2026, 12, 14, 12);
    let mut s = Session::in_zone(crate::sample::mailbox(now, 0), now, Zone::named("Asia/Riyadh").unwrap());
    s.prefs.twelve_hour = false;
    let inbox = s.mailbox.inbox().unwrap();
    let account = s.mailbox.accounts[0].id;
    // 13:00 in UTC: 09:00 in Halifax in winter, 16:00 in Riyadh.
    let id = s
        .mailbox
        .add_message(mailcraft_model::Message {
            account,
            folder: inbox,
            message_id: "zone.1@dal.example".into(),
            from: mailcraft_model::Address::new("Dal", "office@dal.example"),
            subject: "Rota".into(),
            date: at(2026, 12, 14, 13),
            body: mailcraft_model::Body { text: "Rota".into(), html: Some("<p>Rota</p>".into()) },
            ..Default::default()
        })
        .unwrap();
    let sent_line = |s: &mut Session, command: &str| {
        s.run(command, &json!({"id": id})).unwrap();
        let text = s.compose.as_ref().unwrap().quote.clone().unwrap().text;
        s.run("compose.close", &json!({"discard": true})).unwrap();
        text.lines().find(|l| l.starts_with("Sent:")).unwrap().to_string()
    };
    let first = sent_line(&mut s, "mail.reply");
    assert!(first.ends_with(" 16:00"), "{first}");
    s.run("account.edit", &json!({"id": account, "timeZone": "America/Halifax"})).unwrap();
    assert!(sent_line(&mut s, "mail.reply").ends_with(" 09:00"));
    assert!(sent_line(&mut s, "mail.forward").ends_with(" 09:00"));
}

/// A reply to mail in an online archive is sent from its owner's account, but the quoted date is
/// still by the archive's own clock, the one its list shows (CodeRabbit on #2830).
#[test]
fn a_reply_to_archived_mail_says_the_time_by_the_archives_clock() {
    let now = at(2026, 12, 14, 12);
    let mut s = Session::in_zone(Mailbox::default(), now, Zone::named("Asia/Riyadh").unwrap());
    s.prefs.twelve_hour = false;
    let owner = add(&mut s, json!({"email": "ada@corp.example", "kind": "exchange", "ews": {"url": "https://mail.corp.example/EWS/Exchange.asmx"}}));
    let archive = s.mailbox.add_archive(owner).unwrap();
    let old = s.mailbox.add_folder(archive, None, "2019").unwrap();
    // (The archive shares its owner's address, so it is given its zone here, not by account.edit.)
    s.mailbox.accounts.iter_mut().find(|a| a.id == archive).unwrap().time_zone = "America/Halifax".into();
    // 13:00 in UTC: 09:00 in Halifax in winter, 16:00 in Riyadh.
    let id = s
        .mailbox
        .add_message(mailcraft_model::Message {
            account: archive,
            folder: old,
            message_id: "old.1@corp.example".into(),
            from: mailcraft_model::Address::new("Dal", "office@dal.example"),
            subject: "Rota".into(),
            date: at(2026, 12, 14, 13),
            body: mailcraft_model::Body { text: "Rota".into(), html: Some("<p>Rota</p>".into()) },
            ..Default::default()
        })
        .unwrap();
    s.run("mail.reply", &json!({"id": id})).unwrap();
    let quote = s.compose.as_ref().unwrap().quote.clone().unwrap();
    let line = quote.text.lines().find(|l| l.starts_with("Sent:")).unwrap().to_string();
    assert!(line.ends_with(" 09:00"), "{line}");
    assert!(quote.html.contains(" 09:00<br>"), "{}", quote.html);
}

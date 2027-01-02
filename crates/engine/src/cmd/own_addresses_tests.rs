// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's other addresses by the word of the account's calendar server: when they are asked
//! for, what is taken in, and what they change (a reply to all) and don't (anything else).

use mailcraft_model::{Address, DavAsk, DavDownload, DavProblem, FolderKind, Id, Message};
use serde_json::{Value, json};

use crate::{CmdError, Session};

const ADA: &str = "ada@example.org";
const LANE: &str = "ada.lane@example.org";
const DAY: i64 = 86_400;

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    s.clock.now = Some(1_791_000_000);
    let id = add(&mut s, ADA);
    s.run("account.davSet", &json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]})).unwrap();
    (s, id)
}

fn add(s: &mut Session, email: &str) -> Id {
    let account = json!({"email": email, "displayName": "Ada", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    s.run("account.add", &account).unwrap()["id"].as_u64().unwrap()
}

/// What the next read of the account's calendars asks.
fn ask(s: &mut Session, id: Id) -> DavAsk {
    serde_json::from_value(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap()
}

/// The answer to `ask`, with what the server said of the owner's addresses.
fn answer(s: &mut Session, ask: &DavAsk, said: Option<&[&str]>, problem: DavProblem) -> Result<Value, CmdError> {
    let own_addresses = said.map(|all| all.iter().map(|a| a.to_string()).collect());
    let (account, email, server, generation) = (ask.account, ask.email.clone(), ask.server.clone(), ask.generation);
    let download = DavDownload { account, email, server, generation, own_addresses, problem, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download}))
}

fn told(s: &Session, id: Id) -> Vec<String> {
    s.mailbox.account(id).unwrap().told_addresses().map(str::to_string).collect()
}

/// A session whose server said that `others` are the owner's too.
fn knowing(others: &[&str]) -> (Session, Id) {
    let (mut s, id) = session();
    let first = ask(&mut s, id);
    let all: Vec<&str> = std::iter::once(ADA).chain(others.iter().copied()).collect();
    answer(&mut s, &first, Some(&all), DavProblem::None).unwrap();
    (s, id)
}

fn later(s: &mut Session, seconds: i64) {
    s.clock.now = Some(s.now() + seconds);
}

struct Mail<'a> {
    from: &'a str,
    to: &'a [&'a str],
    cc: &'a [&'a str],
    folder: FolderKind,
    headers: &'a [(&'a str, &'a str)],
    reply_to: &'a [&'a str],
}

const PLAIN: Mail =
    Mail { from: "bob@example.net", to: &[LANE, "cy@example.net"], cc: &["dee@example.net"], folder: FolderKind::Inbox, headers: &[], reply_to: &[] };

/// What `command` on that message opens: its From, To and Cc.
fn respond(s: &mut Session, account: Id, command: &str, mail: &Mail) -> (String, String, String) {
    let list = |all: &[&str]| all.iter().map(|a| Address::new("", *a)).collect::<Vec<_>>();
    let m = Message {
        account,
        folder: s.mailbox.folder_of_kind(account, mail.folder).unwrap(),
        from: Address::new("", mail.from),
        to: list(mail.to),
        cc: list(mail.cc),
        reply_to: list(mail.reply_to),
        headers: mail.headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect(),
        subject: "Lunch".into(),
        date: 1_791_000_000,
        body: mailcraft_model::Body { text: "Tuesday?".into(), html: None },
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    s.run(command, &json!({"id": id})).unwrap();
    let c = s.compose.take().unwrap();
    let plain = |line: &str| line.trim_end_matches([';', ' ', ',']).to_string();
    (c.from.clone(), plain(&c.to), plain(&c.cc))
}

#[test]
fn a_reply_to_all_leaves_out_the_address_the_mail_came_to() {
    let (mut s, id) = session();
    let before = respond(&mut s, id, "mail.replyAll", &PLAIN);
    assert!(before.1.contains(LANE), "nothing is known yet: {before:?}");
    let (mut s, id) = knowing(&[LANE]);
    for mail in [&PLAIN, &Mail { to: &[ADA, "Ada.Lane@Example.org", "cy@example.net"], ..PLAIN }] {
        let (from, to, cc) = respond(&mut s, id, "mail.replyAll", mail);
        assert_eq!((from.as_str(), to.as_str(), cc.as_str()), ("", "bob@example.net; cy@example.net", "dee@example.net"));
    }
    // In Cc, and to a mail the owner wrote.
    let copied = Mail { to: &["cy@example.net"], cc: &[LANE, "dee@example.net"], ..PLAIN };
    assert_eq!(respond(&mut s, id, "mail.replyAll", &copied).2, "dee@example.net");
    let sent = Mail { from: ADA, folder: FolderKind::Sent, to: &["cy@example.net"], cc: &[LANE], ..PLAIN };
    assert_eq!(respond(&mut s, id, "mail.replyAll", &sent), (String::new(), "cy@example.net".into(), String::new()));
    let sent = Mail { to: &[LANE, "cy@example.net"], cc: &[], ..sent };
    assert_eq!(respond(&mut s, id, "mail.replyAll", &sent).1, "cy@example.net");
    // (To nobody else: it still goes where that mail went.)
    assert_eq!(respond(&mut s, id, "mail.replyAll", &Mail { to: &[LANE], ..sent }).1, LANE);
    // One that its writer names in Reply-To: who wrote is answered, or whom he names beside it.
    let named = Mail { to: &[ADA], cc: &[], reply_to: &[LANE], ..PLAIN };
    assert_eq!(respond(&mut s, id, "mail.replyAll", &named).1, "bob@example.net");
    assert_eq!(respond(&mut s, id, "mail.replyAll", &Mail { reply_to: &[LANE, "eve@example.net"], ..named }).1, "eve@example.net");
}

#[test]
fn nothing_else_goes_by_the_servers_word() {
    let (mut s, id) = knowing(&[LANE]);
    // Not From, nor what a reply goes out from; and who wrote is always answered.
    assert!(s.run("mail.new", &json!({"account": id, "from": LANE, "to": "bob@example.net"})).is_err());
    assert_eq!(respond(&mut s, id, "mail.reply", &PLAIN), (String::new(), "bob@example.net".into(), String::new()));
    assert_eq!(respond(&mut s, id, "mail.replyAll", &Mail { from: LANE, to: &[ADA], cc: &[], ..PLAIN }).1, LANE);
    // Not who the owner is.
    assert!(!s.mailbox.is_owners(LANE) && !s.mailbox.owners_addresses().any(|a| a == LANE));
    let shown = s.run("account.senderAddresses", &json!({"id": id})).unwrap();
    assert_eq!((shown["addresses"].clone(), shown["told"].clone()), (json!([]), json!([LANE])));
    // What the owner typed stays the owner's, whatever the server says.
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": "typed@example.org"}]})).unwrap();
    later(&mut s, DAY);
    let next = ask(&mut s, id);
    answer(&mut s, &next, Some(&[ADA]), DavProblem::None).unwrap();
    assert!(told(&s, id).is_empty() && s.mailbox.is_owners("typed@example.org"));
}

#[test]
fn mail_sent_from_one_with_another_program_is_the_owners_in_sent_items_alone() {
    let (mut s, id) = knowing(&[LANE]);
    let sent = Mail { from: LANE, to: &["cy@example.net"], cc: &["dee@example.net"], folder: FolderKind::Sent, ..PLAIN };
    assert_eq!(respond(&mut s, id, "mail.replyAll", &sent), (String::new(), "cy@example.net".into(), "dee@example.net".into()));
    // (Anybody may write to the Inbox in its name.)
    let received = Mail { folder: FolderKind::Inbox, ..sent };
    assert_eq!(respond(&mut s, id, "mail.replyAll", &received).1, format!("{LANE}; cy@example.net"));
}

#[test]
fn an_address_that_is_somebody_elses_stays_a_recipient() {
    // Another account of the owner's here, as ever (#1874).
    let (mut s, id) = knowing(&[LANE]);
    add(&mut s, LANE);
    assert!(respond(&mut s, id, "mail.replyAll", &PLAIN).1.contains(LANE));
    // Somebody the owner knows by it.
    let (mut s, id) = knowing(&[LANE]);
    s.run("people.new", &json!({"first": "Lane", "last": "Moss", "email": LANE})).unwrap();
    assert!(respond(&mut s, id, "mail.replyAll", &PLAIN).1.contains(LANE));
    // The list the message came through.
    let (mut s, id) = knowing(&[LANE]);
    let post = format!("<mailto:{}>", LANE.to_uppercase());
    let lane = LANE.replace('.', "%2E");
    for post in [
        post.clone(),
        format!("<mailto:list@example.org>, {post}"),
        format!("<mailto:list@example.org,{LANE}?subject=post>"),
        format!("<https://example.org/post>, <mailto:{lane}>"),
        format!("<mailto:?subject=post&to={lane}>"),
        format!("<mailto:?to=The%20List%20%3C{lane}%3E>"),
        format!("<mailto:list@example.org?cc={lane}>"),
        format!("<mailto:list@example.org?bcc={lane}>"),
        format!("<mailto:?subject=mailto:post&to={lane}>"),
        format!("<mailto:?subject=post\t&to={lane}>"),
        format!("mailto:{LANE}"),
    ] {
        let headers = [("List-Post", post.as_str())];
        assert!(respond(&mut s, id, "mail.replyAll", &Mail { headers: &headers, ..PLAIN }).1.contains(LANE), "{post}");
    }
    // An address nobody said anything of.
    assert!(respond(&mut s, id, "mail.replyAll", &PLAIN).1.contains("cy@example.net"));
}

#[test]
fn it_is_asked_once_a_day_and_an_hour_after_no_answer() {
    let (mut s, id) = session();
    let first = ask(&mut s, id);
    assert!(first.own_addresses);
    // No answer: silently as it was, and not again at once.
    let said = answer(&mut s, &first, None, DavProblem::None).unwrap();
    assert_eq!((said["problem"].clone(), said["messages"].clone()), (json!("none"), json!([])));
    assert!(!ask(&mut s, id).own_addresses);
    later(&mut s, 3_600);
    let next = ask(&mut s, id);
    assert!(next.own_addresses);
    answer(&mut s, &next, Some(&[ADA, LANE]), DavProblem::None).unwrap();
    assert_eq!(told(&s, id), [LANE]);
    later(&mut s, DAY - 1);
    assert!(!ask(&mut s, id).own_addresses);
    later(&mut s, 1);
    // A failure keeps the last answer; one that is gone there is gone here.
    let next = ask(&mut s, id);
    assert!(next.own_addresses);
    answer(&mut s, &next, None, DavProblem::Unreachable).unwrap();
    assert_eq!(told(&s, id), [LANE]);
    later(&mut s, 3_600);
    let next = ask(&mut s, id);
    answer(&mut s, &next, Some(&[ADA, "ada.new@example.org"]), DavProblem::None).unwrap();
    assert_eq!(told(&s, id), ["ada.new@example.org"]);
    // A run that ended at its limits before it came to it: the next one asks.
    later(&mut s, DAY);
    let next = ask(&mut s, id);
    answer(&mut s, &next, None, DavProblem::Limits).unwrap();
    assert!(ask(&mut s, id).own_addresses);
}

#[test]
fn another_server_or_address_knows_nothing_of_them() {
    let (mut s, id) = knowing(&[LANE]);
    let old = ask(&mut s, id);
    s.run("account.davSet", &json!({"id": id, "calendarHomes": ["https://dav.example.net/cal/ada/"]})).unwrap();
    assert!(told(&s, id).is_empty() && ask(&mut s, id).own_addresses);
    assert!(answer(&mut s, &old, Some(&[ADA, LANE]), DavProblem::None).is_err(), "read under the earlier settings");
    assert!(told(&s, id).is_empty());
    let (mut s, id) = knowing(&[LANE]);
    s.run("account.edit", &json!({"id": id, "email": "ada@example.net"})).unwrap();
    assert!(told(&s, id).is_empty() && ask(&mut s, id).own_addresses);
    // Nor is the new address kept waiting for what was asked for the one before, unanswered.
    s.run("account.edit", &json!({"id": id, "email": "ada@example.com"})).unwrap();
    // An answer about somebody else, whoever's name signs in there.
    let next = ask(&mut s, id);
    assert!(next.own_addresses);
    answer(&mut s, &next, Some(&["bob@example.org", LANE]), DavProblem::None).unwrap();
    assert!(told(&s, id).is_empty());
}

#[test]
fn they_outlast_a_restart_and_an_undo() {
    let (mut s, id) = session();
    let first = ask(&mut s, id);
    s.run("people.new", &json!({"first": "Cy", "email": "cy@example.net"})).unwrap();
    answer(&mut s, &first, Some(&[ADA, LANE]), DavProblem::None).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.contacts.is_empty(), "the contact is undone");
    assert_eq!(told(&s, id), [LANE]);
    // But what was said of an address goes with it: the one that is back has its own again.
    let (mut t, id_t) = knowing(&[LANE]);
    let (homes, user) = (["https://dav.example.org/cal/ada/"], "ada");
    t.run("account.davSet", &json!({"id": id_t, "calendarHomes": homes, "username": user})).unwrap();
    let next = ask(&mut t, id_t);
    answer(&mut t, &next, Some(&[ADA, LANE]), DavProblem::None).unwrap();
    t.run("account.edit", &json!({"id": id_t, "email": "ada@example.net"})).unwrap();
    let next = ask(&mut t, id_t);
    answer(&mut t, &next, Some(&["ada@example.net", "a.q@example.net"]), DavProblem::None).unwrap();
    assert_eq!(told(&t, id_t), ["a.q@example.net"]);
    t.run("edit.undo", &json!({})).unwrap();
    assert_eq!((t.mailbox.account(id_t).unwrap().email.as_str(), told(&t, id_t)), (ADA, vec![LANE.to_string()]));
    let file = serde_json::to_string(&s.mailbox).unwrap();
    let mut back: mailcraft_model::Mailbox = serde_json::from_str(&file).unwrap();
    back.repair();
    assert!(back.is_told_own(id, LANE));
}

/// #3517: a refused change of address leaves the "last asked" time, so the server isn't asked early.
#[test]
fn a_refused_address_change_leaves_when_it_was_last_asked() {
    let (mut s, id) = session();
    add(&mut s, "bea@example.org");
    s.dav_own_asked.insert(id, 1);

    s.run("account.edit", &json!({"id": id, "email": "bea@example.org"})).unwrap_err();

    assert_eq!(s.dav_own_asked.get(&id), Some(&1));
}

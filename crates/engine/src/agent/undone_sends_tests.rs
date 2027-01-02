// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a command sends, its undo or redo doesn't send for an agent without the owner's yes. Every command
//! of the registry that is asked about as a send is in [`STEPS`], done and undone here, or says why it
//! can't be: one added later fails here until it is listed.

use mailcraft_model::{Address, Attendee, Calendar, Event, FolderKind, Message, Origin};
use serde_json::{Value, json};

use super::*;

const NOW: i64 = 1_791_993_600;
const DAY: i64 = 86_400;

/// How a command of the registry is held to it.
enum Step {
    /// Made ready and called with these params, by the owner.
    Run(fn(&mut Session) -> Value),
    /// Nothing for an undo to send: why.
    Not(&'static str),
}
use Step::{Not, Run};

const STEPS: &[(&str, Step)] = &[
    ("compose.send", Run(written)),
    ("compose.sendLater", Run(|s| with(written(s), "at", json!(NOW + DAY)))),
    // Sooner, and later: the one goes sooner by the redo, the other by the undo.
    ("mail.setSendTime", Run(|s| json!({"id": waiting(s, Some(NOW + 10 * DAY), ""), "at": NOW + 60}))),
    ("mail.setSendTime", Run(|s| json!({"id": waiting(s, Some(NOW + 60), ""), "at": NOW + 10 * DAY}))),
    ("mail.setSendTime", Run(|s| json!({"id": waiting(s, Some(NOW + DAY), ""), "at": null}))),
    ("mail.sendAgain", Run(|s| json!({"id": waiting(s, None, "Held: not sent")}))),
    ("mail.react", Run(|s| json!({"id": letter(s), "emoji": "👍"}))),
    ("mail.move", Not("a message moved into an Outbox is held there until Send Again, which is above")),
    // The other way: the undo of taking a message out of the line puts it back in it.
    ("mail.cancelSend", Run(|s| json!({"id": waiting(s, None, "")}))),
    ("mail.delete", Run(|s| json!({"id": waiting(s, None, "")}))),
    // It goes either way, and at the same time, with the file or without.
    ("mail.removeAttachment", Run(|s| json!({"id": with_a_file(s, account(s)), "index": 0}))),
    ("calendar.forward", Run(|s| json!({"id": meeting(s), "to": "cy@example.net", "send": true}))),
    ("calendar.respond", Run(|s| json!({"id": meeting(s), "response": "accept", "send": true}))),
    (
        "calendar.propose",
        Run(|s| json!({"id": meeting(s), "start": "2026-11-02T12:00", "end": "2026-11-02T13:00", "response": "tentative", "send": true})),
    ),
    ("account.setAutomaticReplies", Not("a request of its own to the server, which is no step of the history")),
    ("category.addToOutlook", Not("sends no mail; its undo and redo are asked about by `Session::undo_sends_categories` (category tests)")),
];

fn with(mut params: Value, key: &str, value: Value) -> Value {
    params[key] = value;
    params
}

fn account(s: &Session) -> Id {
    s.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id
}

fn folder(s: &Session, kind: FolderKind) -> Id {
    s.mailbox.folder_of_kind(account(s), kind).unwrap()
}

fn written(s: &mut Session) -> Value {
    s.run("mail.new", &json!({"account": account(s), "to": "bo@example.net", "subject": "Hello", "body": "Hello"})).unwrap();
    json!({})
}

/// A message in the Outbox, to go at `at`, or held.
fn waiting(s: &mut Session, at: Option<i64>, held: &str) -> Id {
    put(s, FolderKind::Outbox, |m| (m.send_at, m.held) = (at, held.to_string()))
}

/// A message of `of` in its Outbox, to go tomorrow with a file.
fn with_a_file(s: &mut Session, of: Id) -> Id {
    let id = waiting(s, Some(NOW + DAY), "");
    let folder = s.mailbox.folder_of_kind(of, FolderKind::Outbox).unwrap();
    let m = s.mailbox.message_mut(id).unwrap();
    (m.account, m.folder) = (of, folder);
    m.attachments.push(mailcraft_model::Attachment::new("wrong.pdf", "application/pdf", b"%PDF".to_vec()));
    id
}

fn letter(s: &mut Session) -> Id {
    put(s, FolderKind::Inbox, |m| (m.from, m.to) = (Address::new("Bo", "bo@example.net"), vec![Address::new("", "ada@example.org")]))
}

fn put(s: &mut Session, kind: FolderKind, as_it_is: impl FnOnce(&mut Message)) -> Id {
    let mut m = Message {
        account: account(s),
        folder: folder(s, kind),
        subject: "Hello".into(),
        from: Address::new("", "ada@example.org"),
        to: vec![Address::new("", "bo@example.net")],
        message_id: "one@example.net".into(),
        date: NOW,
        ..Default::default()
    };
    as_it_is(&mut m);
    s.mailbox.add_message(m).unwrap()
}

/// A meeting Bo asked Eve to, which the server of her account keeps.
fn meeting(s: &mut Session) -> Id {
    let account = s.run("account.add", &json!({"email": "eve@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let mb = &mut s.mailbox;
    let calendar = mb.alloc_id();
    let origin = |id: &str| Origin { account, id: id.into(), ..Default::default() };
    mb.calendars.push(Calendar { id: calendar, name: "Calendar".into(), visible: true, origin: origin("c-1"), ..Default::default() });
    let at = |hour| mailcraft_time::DateTime::new(mailcraft_time::Date::new(2026, 11, 2).unwrap(), hour, 0, 0).unwrap();
    let invited = ["eve@example.org", "di@example.net"].map(|a| Attendee { address: Address::new("", a), ..Default::default() });
    let asked = Event {
        calendar,
        title: "Review".into(),
        start: at(10),
        end: at(11),
        organizer: Some(Address::new("Bo", "bo@example.net")),
        attendees: invited.to_vec(),
        origin: Origin { guest: true, change_key: "k".into(), ..origin("e-1") },
        ..Default::default()
    };
    mb.add_event(asked).unwrap()
}

fn session() -> Session {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let add = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    s.run("account.add", &add).unwrap();
    s
}

/// Whether anything goes in `after` that didn't in `before`, by mail or by a calendar's server.
fn sent(before: &Mailbox, after: &Mailbox) -> bool {
    !put_on_their_way(before, after).is_empty() || sends_events(before, after)
}

/// `id` run in the session `made` as an agent sends nothing, whatever but Send it is allowed; what is wrong
/// goes into `wrong`. Whether the owner's own sends something.
fn kept_from_an_agent(made: &dyn Fn() -> Session, id: &str, wrong: &mut Vec<String>) -> bool {
    let mut owners = made();
    let before = owners.mailbox.clone();
    if let Err(e) = owners.run(id, &json!({})) {
        wrong.push(format!("{id} by the owner: {e}"));
    }
    let goes = sent(&before, &owners.mailbox);
    for allow in [vec![], vec![Class::Delete], Class::ALL.into_iter().filter(|c| *c != Class::Send).collect::<Vec<_>>()] {
        let mut agents = made();
        let verdict = check(&agents, id, &json!({}), &allow);
        if goes && !matches!(verdict, Verdict::Ask(Class::Send, _)) {
            wrong.push(format!("{id}, {allow:?}: {verdict:?}"));
        }
        // (And whatever the gate says: the command itself, run.)
        let before = agents.mailbox.clone();
        agents.agent = Some(allow.clone());
        let _ = agents.run(id, &json!({}));
        if sent(&before, &agents.mailbox) {
            wrong.push(format!("{id}, {allow:?}: sent"));
        }
    }
    goes
}

#[test]
fn what_a_command_sends_its_undo_and_redo_do_not_send_for_an_agent() {
    let mut all = Vec::new();
    for (id, step) in STEPS {
        let Run(ready) = step else { continue };
        let mut wrong = Vec::new();
        let tried = {
            let mut s = session();
            let params = ready(&mut s);
            s.run(id, &params).map(|_| ()).and_then(|()| s.run("edit.undo", &json!({})).map(|_| ()))
        };
        if let Err(e) = tried {
            all.push(format!("{id}: {e}"));
            continue;
        }
        let done = || {
            let mut s = session();
            let params = ready(&mut s);
            s.run(id, &params).unwrap();
            s
        };
        let undone = || {
            let mut s = done();
            s.run("edit.undo", &json!({})).unwrap();
            s
        };
        let (by_undo, by_redo) = (kept_from_an_agent(&done, "edit.undo", &mut wrong), kept_from_an_agent(&undone, "edit.redo", &mut wrong));
        if !by_undo && !by_redo {
            wrong.push("neither its undo nor its redo sends anything, so this shows nothing".into());
        }
        all.extend(wrong.into_iter().map(|w| format!("{id}: {w}")));
    }
    assert!(all.is_empty(), "{all:#?}");
}

#[test]
fn every_command_that_sends_is_listed() {
    let listed = |id: &str| STEPS.iter().any(|(l, _)| *l == id);
    let missing: Vec<&str> =
        crate::cmd::registry().all().iter().map(|c| c.id).filter(|id| access(id) == Some(Access::Owner(Class::Send)) && !listed(id)).collect();
    assert!(missing.is_empty(), "not in STEPS: {missing:?}");
    for (id, step) in STEPS {
        assert!(crate::cmd::registry().get(id).is_some(), "{id} is no command");
        assert!(!matches!(step, Not(why) if why.is_empty()), "{id}");
    }
}

/// The two steps the review found, and what is asked: everyone the message goes to, and when.
#[test]
fn the_question_names_the_message_everyone_it_goes_to_and_its_time() {
    let asked = |s: &Session, id: &str| match check(s, id, &json!({}), &[]) {
        Verdict::Ask(Class::Send, text) => text,
        other => panic!("{id}: {other:?}"),
    };
    let mut s = session();
    let id = put(&mut s, FolderKind::Outbox, |m| (m.held, m.bcc) = ("Held: not sent".into(), vec![Address::new("", "hidden@example.net")]));
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    let text = asked(&s, "edit.redo");
    assert!(text.contains("sends “Hello”, To: bo@example.net, Bcc: hidden@example.net") && !text.contains("not before"), "{text}");

    let mut s = session();
    let id = waiting(&mut s, Some(NOW + 60), "");
    s.run("mail.setSendTime", &json!({"id": id, "at": NOW + 10 * DAY})).unwrap();
    let text = asked(&s, "edit.undo");
    assert!(text.contains(&format!("sends “Hello” to bo@example.net, not before {}", clock::send_time(&s, NOW + 60))), "{text}");
}

/// A file the owner took out of a message that waits isn't put back in it unasked, whoever's server sends it;
/// and an agent's own removal there needs Send besides Delete, as one question.
#[test]
fn what_waits_is_not_changed_for_an_agent_unasked() {
    for kind in ["imap", "microsoft"] {
        let mut s = session();
        let of = match kind {
            "imap" => account(&s),
            _ => s.run("account.add", &json!({"email": "eve@example.org", "kind": kind})).unwrap()["id"].as_u64().unwrap(),
        };
        let id = with_a_file(&mut s, of);
        let remove = json!({"id": id, "index": 0});
        assert!(matches!(check(&s, "mail.removeAttachment", &remove, &[Class::Delete]), Verdict::Ask(Class::Send, _)), "{kind}");
        assert_eq!(check(&s, "mail.removeAttachment", &remove, &[Class::Delete, Class::Send]), Verdict::Run, "{kind}");
        s.run("mail.removeAttachment", &remove).unwrap();
        for step in ["edit.undo", "edit.redo"] {
            let Verdict::Ask(Class::Send, text) = check(&s, step, &json!({}), &[Class::Delete]) else { panic!("{kind}: {step} runs") };
            assert!(text.contains("Hello"), "{text}");
            s.agent = Some(vec![Class::Delete]);
            assert!(s.run(step, &json!({})).is_err(), "{kind}: {step}");
            s.agent = None;
            s.run(step, &json!({})).unwrap();
        }
    }
}

/// What is kept outside memory is told by its hash: brought in it is the same message, and anything else, of
/// whatever length, is another.
#[test]
fn what_waits_is_the_same_only_when_that_can_be_told() {
    let kept = |of: &str| mailcraft_model::ContentRef { sha256: crate::words::sha256(of.as_bytes()), len: of.len() as u64 };
    let asked = |was: &dyn Fn(&mut Message), now: &dyn Fn(&mut Message)| {
        let mut s = session();
        let id = waiting(&mut s, None, "");
        was(s.mailbox.message_mut(id).unwrap());
        let before = s.mailbox.clone();
        now(s.mailbox.message_mut(id).unwrap());
        let (there, back) = (put_on_their_way(&before, &s.mailbox).len(), put_on_their_way(&s.mailbox, &before).len());
        assert_eq!(there, back, "one way as the other");
        there == 1
    };
    let text = |m: &mut Message, of: &str| (m.kept, m.body.text) = (None, of.into());
    let text_kept = |m: &mut Message, of: &str| {
        m.body.text.clear();
        m.kept = Some(Box::new(mailcraft_model::KeptBody { text: Some(kept(of)), ..Default::default() }));
    };
    let html_kept = |m: &mut Message, of: &str| {
        m.body.html = None;
        m.kept = Some(Box::new(mailcraft_model::KeptBody { html: Some(kept(of)), ..Default::default() }));
    };
    assert!(!asked(&|m| text_kept(m, "Hello"), &|m| text(m, "Hello")));
    assert!(asked(&|m| text_kept(m, "Jello"), &|m| text(m, "Hello")));
    assert!(asked(&|m| text_kept(m, "Jello"), &|m| text_kept(m, "Hello")));
    assert!(asked(&|m| text(m, "Jello"), &|m| text(m, "Hello")));
    assert!(!asked(&|m| html_kept(m, "<p>"), &|m| m.body.html = Some("<p>".into())));
    assert!(asked(&|m| html_kept(m, "<b>"), &|m| m.body.html = Some("<p>".into())));
    let file = |m: &mut Message, of: &str, here: bool| {
        let bytes = if here { of.as_bytes().to_vec() } else { Vec::new() };
        let mut a = mailcraft_model::Attachment::new("a.txt", "text/plain", bytes);
        a.kept = (!here).then(|| kept(of));
        m.attachments = vec![a];
    };
    assert!(!asked(&|m| file(m, "Hello", false), &|m| file(m, "Hello", true)));
    assert!(asked(&|m| file(m, "Jello", false), &|m| file(m, "Hello", true)), "of the same size");
    assert!(asked(&|m| file(m, "Jello", false), &|m| file(m, "Hello", false)));
}

/// How it is sent counts as what is sent, Sign and Encrypt above all; the owner's marks don't. (No command
/// changes Sign or Encrypt of a message that waits.)
#[test]
fn how_what_waits_is_sent_is_not_changed_unasked() {
    type Change = (&'static str, fn(&mut Message));
    let sent: [Change; 15] = [
        ("sign", |m| m.sign = Some(true)),
        ("sign_with", |m| m.sign_with = serde_json::from_value(json!({"format": "smime", "fingerprint": "AB".repeat(32), "label": "Ada"})).unwrap()),
        ("unsigned_at_send", |m| m.unsigned_at_send = true),
        ("encrypt", |m| m.encrypt = Some(true)),
        ("encrypt_with", |m| {
            m.encrypt_with = Some(mailcraft_model::encrypting::Encryption {
                format: mailcraft_model::digital_signature::SignatureFormat::Smime,
                recipients: Vec::new(),
                own_address: String::new(),
            })
        }),
        ("blind_sent", |m| m.blind_sent = vec!["di@example.net".into()]),
        ("bcc", |m| m.bcc = vec![Address::new("", "di@example.net")]),
        ("reply_to", |m| m.reply_to = vec![Address::new("", "di@example.net")]),
        ("importance", |m| m.importance = mailcraft_model::Importance::High),
        ("read_receipt", |m| m.read_receipt = true),
        ("delivery_receipt", |m| m.delivery_receipt = true),
        ("in_reply_to", |m| m.in_reply_to = "two@example.net".into()),
        ("references", |m| m.references = vec!["two@example.net".into()]),
        ("headers", |m| m.headers = vec![("X-Note".into(), "1".into())]),
        ("original", |m| m.original = mailcraft_model::Original::new(b"Subject: x".to_vec())),
    ];
    let marks: [Change; 4] = [
        ("read", |m| m.read = true),
        ("flag", |m| m.flag = mailcraft_model::FlagStatus::Flagged),
        ("categories", |m| m.categories = vec!["Work".into()]),
        ("pinned", |m| m.pinned = true),
    ];
    for (changes, asked) in [(&sent[..], 1), (&marks[..], 0)] {
        for (what, change) in changes {
            let mut s = session();
            let id = waiting(&mut s, None, "");
            let before = s.mailbox.clone();
            change(s.mailbox.message_mut(id).unwrap());
            // (As an undo takes it off, and as a redo puts it on.)
            assert_eq!(put_on_their_way(&s.mailbox, &before).len(), asked, "{what} taken off");
            assert_eq!(put_on_their_way(&before, &s.mailbox).len(), asked, "{what} put on");
        }
    }
}

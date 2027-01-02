// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whatever was done with a message, in whatever folder, and whatever came of sending it in between:
//! undone step by step it says what it said at first, and redone what it said at last; what the
//! sending made of it stays, and it never goes by itself (#3632).

use mailcraft_model::sync::{SendDone, SendOutcome, SyncResult};
use mailcraft_model::{AccountKind, Address, Attachment, FolderKind, Id, Importance, Message};
use proptest::prelude::*;
use serde_json::{Value, json};

use crate::Session;
use crate::undo::outbox::changed;

#[derive(Clone, Copy, Debug)]
enum Edit {
    AddFile,
    RemoveFile,
    Text,
    Recipients,
    Importance,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// A command of the owner's.
    Run(&'static str),
    /// Into the Outbox, the Inbox or a folder, of the account or of the other one.
    Move(FolderKind, bool),
    /// An edit, in a step that pins it too, or moves it.
    Edit(Edit, Option<FolderKind>),
    /// Sent, when it waits to be: what came of it.
    Sent(Came),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Came {
    Unsure,
    Refused,
    Done,
}

fn step() -> impl Strategy<Value = Step> {
    let edit = prop_oneof![Just(Edit::AddFile), Just(Edit::RemoveFile), Just(Edit::Text), Just(Edit::Recipients), Just(Edit::Importance)];
    let place = prop_oneof![3 => Just(FolderKind::Outbox), 1 => Just(FolderKind::Inbox), 1 => Just(FolderKind::Archive)];
    let command = prop::sample::select(vec![
        "mail.removeAttachment",
        "mail.pin",
        "mail.flag",
        "mail.markUnread",
        "mail.markRead",
        "mail.categorize",
        "mail.reminder",
        "mail.setSendTime",
        "mail.dismissWarnings",
    ]);
    prop_oneof![
        4 => command.prop_map(Step::Run),
        3 => Just(Step::Run("mail.sendAgain")),
        3 => (place.clone(), prop::bool::weighted(0.2)).prop_map(|(place, other)| Step::Move(place, other)),
        4 => (edit, prop::option::weighted(0.3, place)).prop_map(|(edit, place)| Step::Edit(edit, place)),
        4 => prop_oneof![3 => Just(Came::Unsure), 3 => Just(Came::Refused), 1 => Just(Came::Done)].prop_map(Step::Sent),
    ]
}

/// The account of `kind` with a message in its Inbox, or one that waits in its Outbox; another
/// account; and the message.
fn desk(kind: usize, waits: bool) -> (Session, Id, Id, Id) {
    let mut s = Session::empty();
    let imap = json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}});
    let account = match kind {
        0 => imap,
        1 => json!({"email": "ada@mail.example", "kind": "microsoft"}),
        _ => json!({"email": "ada@mail.example", "kind": "exchange", "ews": {"url": "https://mail.example/EWS/Exchange.asmx"}}),
    };
    let a = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    let other = json!({"email": "ada@other.example", "incoming": {"host": "imap.other.example"}});
    let other = s.run("account.add", &other).unwrap()["id"].as_u64().unwrap();
    let folder = s.mailbox.folder_of_kind(a, if waits { FolderKind::Outbox } else { FolderKind::Inbox }).unwrap();
    let m = Message {
        account: a,
        folder,
        message_id: "q@mail.example".into(),
        from: Address::new("Ada", "ada@mail.example"),
        to: vec![Address::new("", "maya@lumen.example")],
        subject: "Hi".into(),
        body: mailcraft_model::Body { text: "The plan.".into(), html: None },
        attachments: vec![Attachment::new("plan.txt", "text/plain", b"The plan".to_vec())],
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    s.mailbox_changed();
    s.forget_history();
    (s, a, other, id)
}

/// Whether the run of its account would send it.
fn goes(s: &Session, id: Id) -> bool {
    let Some(m) = s.mailbox.message(id) else { return false };
    let out = s.mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Outbox);
    out && !m.sending && m.held.is_empty() && !m.draft
}

fn edit(m: &mut Message, what: Edit, n: usize) {
    match what {
        Edit::AddFile => m.attachments.push(Attachment::new(format!("{n}.txt"), "text/plain", vec![b'x'; n + 1])),
        Edit::RemoveFile => {
            m.attachments.pop();
        }
        Edit::Text => (m.body.text, m.body.html) = (format!("Words {n}"), Some(format!("<p>Words {n}</p>"))),
        Edit::Recipients => {
            m.to = vec![Address::new("", format!("{n}@lumen.example"))];
            m.bcc = vec![Address::new("", format!("b{n}@lumen.example"))];
        }
        Edit::Importance => m.importance = if m.importance == Importance::High { Importance::Low } else { Importance::High },
    }
}

fn came(s: &mut Session, id: Id, what: Came) {
    let account = s.mailbox.message(id).unwrap().account;
    if s.mailbox.account(account).unwrap().kind != AccountKind::Imap {
        let outcome = match what {
            Came::Unsure => SendOutcome::Held { lost: true, why: String::new() },
            Came::Refused => SendOutcome::Held { lost: false, why: "mailbox unavailable".into() },
            Came::Done => SendOutcome::Sent,
        };
        super::graph_send::send_done(
            &mut s.mailbox,
            account,
            &SendDone { message: id, outcome, ..Default::default() },
            Default::default(),
            &mut vec![],
        );
        s.mailbox_changed();
        return;
    }
    let result = match what {
        Came::Unsure => SyncResult { account, unsure: vec![id], ..Default::default() },
        Came::Refused => SyncResult { account, refused: vec![(id, "550 mailbox unavailable".into())], ..Default::default() },
        Came::Done => SyncResult { account, sent: vec![id], ..Default::default() },
    };
    s.run("sync.apply", &json!({"result": result})).unwrap();
}

/// Takes the step; whether it was one the owner can undo.
fn take(s: &mut Session, other: Id, home: Id, id: Id, step: Step, n: usize) -> Result<Value, crate::CmdError> {
    let to = |s: &Session, kind, elsewhere| s.mailbox.folder_of_kind(if elsewhere { other } else { home }, kind);
    match step {
        Step::Run(command) => {
            let at = 2_000_000_000 + i64::try_from(n).unwrap();
            let name = s.mailbox.categories.first().map(|c| c.name.clone());
            let one = ["mail.sendAgain", "mail.setSendTime"].contains(&command);
            let params = match command {
                _ if one && command == "mail.sendAgain" => json!({"id": id}),
                _ if one => json!({"id": id, "at": at}),
                "mail.removeAttachment" => json!({"id": id, "index": 0}),
                "mail.reminder" => json!({"ids": [id], "days": n % 9 + 1}),
                "mail.categorize" => json!({"ids": [id], "category": name}),
                _ => json!({"ids": [id]}),
            };
            s.run(command, &params)
        }
        Step::Move(kind, elsewhere) => {
            let folder = to(s, kind, elsewhere);
            s.run("mail.move", &json!({"ids": [id], "folder": folder}))
        }
        Step::Edit(what, place) => {
            let folder = place.and_then(|kind| to(s, kind, false));
            let steps = s.history.len();
            if let Some(folder) = folder {
                s.run("mail.move", &json!({"ids": [id], "folder": folder}))?;
            }
            // (It is there already: no step was made.)
            if s.history.len() == steps {
                s.run("mail.pin", &json!({"ids": [id]}))?;
            }
            if let Ok(m) = s.mailbox.message_mut(id) {
                edit(m, what, n);
            }
            if let Some(last) = s.history.last_mut() {
                last.touched = crate::undo::touched(&last.mailbox, &s.mailbox);
            }
            Ok(Value::Null)
        }
        Step::Sent(what) => {
            if goes(s, id) {
                came(s, id, what);
            }
            Ok(Value::Null)
        }
    }
}

/// The fields that two differ in, for a failure to say.
fn differ(a: &Message, b: &Message) -> String {
    let (a, b) = (json!(a), json!(b));
    let keys: std::collections::BTreeSet<&String> = a.as_object().into_iter().chain(b.as_object()).flat_map(|o| o.keys()).collect();
    keys.into_iter().filter(|k| a[*k] != b[*k]).map(|k| format!("{k}: {} -> {}\n", a[k], b[k])).collect()
}

fn play(kind: usize, waits: bool, steps: &[Step]) {
    let (mut s, home, other, id) = desk(kind, waits);
    let first = s.mailbox.message(id).unwrap().clone();
    let (mut tried, mut done) = (false, false);
    for (n, step) in steps.iter().enumerate() {
        let went = goes(&s, id);
        let _ = take(&mut s, other, home, id, *step, n);
        if let (true, Step::Sent(what)) = (went, step) {
            (tried, done) = (true, *what == Came::Done);
        }
        // (Whatever went is the owner's no more to do anything with.)
        if done {
            break;
        }
    }
    let (last, taken, may_go) = (s.mailbox.message(id).cloned(), s.history.len(), goes(&s, id));
    for _ in 0..taken {
        s.run("edit.undo", &json!({})).unwrap();
        assert!(!done || !goes(&s, id), "goes again though it went");
    }
    assert!(!tried || !goes(&s, id), "goes by itself");
    if done {
        return;
    }
    let (last, m) = (last.unwrap(), s.mailbox.message(id).expect("still here").clone());
    let same = |a: &Message, b: &Message| changed(a, b) == 0;
    assert!(same(&first, &m), "undone: {}", differ(&first, &m));
    for _ in 0..taken {
        s.run("edit.redo", &json!({})).unwrap();
    }
    let m = s.mailbox.message(id).expect("still here");
    assert!(same(&last, m), "redone: {}", differ(&last, m));
    // (A move to another account may end elsewhere, which the owner is told; and one held again by an
    // undo may stay so.)
    if m.folder == last.folder {
        assert!(m.held == last.held || last.held.is_empty(), "redone: {:?}", m.held);
    }
    assert!(!goes(&s, id) || may_go, "goes by itself once redone");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn undone_an_imap_message_is_as_it_was_and_redone_as_it_became(waits in any::<bool>(), steps in prop::collection::vec(step(), 1..10)) {
        play(0, waits, &steps);
    }

    #[test]
    fn undone_a_microsoft_message_is_as_it_was_and_redone_as_it_became(waits in any::<bool>(), steps in prop::collection::vec(step(), 1..10)) {
        play(1, waits, &steps);
    }

    #[test]
    fn undone_an_exchange_message_is_as_it_was_and_redone_as_it_became(waits in any::<bool>(), steps in prop::collection::vec(step(), 1..10)) {
        play(2, waits, &steps);
    }
}

/// Of a message's categories only what the step changed goes back: one that its server gave it since
/// stays, and so does one that its server took off.
#[test]
fn a_category_the_server_gave_since_stays() {
    for kind in 0..3 {
        for held in [false, true] {
            let (mut s, _, _, id) = desk(kind, true);
            let names: Vec<String> = s.mailbox.categories.iter().take(4).map(|c| c.name.clone()).collect();
            let [first, step, server, gone] = names.as_slice() else { panic!("four categories") };
            s.mailbox.message_mut(id).unwrap().categories = vec![first.clone(), gone.clone()];
            s.run("mail.categorize", &json!({"ids": [id], "category": step})).unwrap();
            s.run("mail.categorize", &json!({"ids": [id], "category": first})).unwrap();
            if held {
                came(&mut s, id, Came::Unsure);
            }
            let m = s.mailbox.message_mut(id).unwrap();
            m.categories.retain(|c| c != gone);
            m.categories.push(server.clone());
            let now = |s: &Session| s.mailbox.message(id).unwrap().categories.iter().cloned().collect::<std::collections::BTreeSet<_>>();
            let set = |names: &[&String]| names.iter().map(|n| (*n).clone()).collect();
            let what = format!("kind {kind}, held: {held}");
            assert_eq!(now(&s), set(&[step, server]), "{what}");
            s.run("edit.undo", &json!({})).unwrap();
            assert_eq!(now(&s), set(&[first, step, server]), "{what}");
            s.run("edit.undo", &json!({})).unwrap();
            assert_eq!(now(&s), set(&[first, server]), "{what}");
            s.run("edit.redo", &json!({})).unwrap();
            s.run("edit.redo", &json!({})).unwrap();
            assert_eq!(now(&s), set(&[step, server]), "{what}, redone");
        }
    }
}

/// A category that the step only wrote another way is written as it was, in the Outbox and elsewhere.
#[test]
fn a_category_written_another_way_is_written_as_it_was() {
    for (kind, waits) in (0..3).flat_map(|kind| [(kind, false), (kind, true)]) {
        let (mut s, _, _, id) = desk(kind, waits);
        s.mailbox.message_mut(id).unwrap().categories = vec!["Work".into()];
        s.run("mail.pin", &json!({"ids": [id]})).unwrap();
        s.mailbox.message_mut(id).unwrap().categories = vec!["WORK".into()];
        let last = s.history.last_mut().unwrap();
        last.touched = crate::undo::touched(&last.mailbox, &s.mailbox);
        s.mailbox.message_mut(id).unwrap().categories.push("Given since".into());
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(s.mailbox.message(id).unwrap().categories, ["Work", "Given since"], "kind {kind}, waits: {waits}");
    }
}

/// Two categories whose names differ only by a tab against a space, which are two on a server: a step
/// that took off one of them or both is undone to both, in the Outbox and elsewhere.
#[test]
fn two_categories_a_tab_apart_both_come_back() {
    let both = vec!["Team\tC".to_string(), "Team C".to_string()];
    for (kind, waits) in (0..3).flat_map(|kind| [(kind, false), (kind, true)]) {
        for left in [&both[..0], &both[..1], &both[1..]] {
            let (mut s, _, _, id) = desk(kind, waits);
            s.mailbox.message_mut(id).unwrap().categories = both.clone();
            s.run("mail.pin", &json!({"ids": [id]})).unwrap();
            s.mailbox.message_mut(id).unwrap().categories = left.to_vec();
            let last = s.history.last_mut().unwrap();
            last.touched = crate::undo::touched(&last.mailbox, &s.mailbox);
            s.run("edit.undo", &json!({})).unwrap();
            let mut now = s.mailbox.message(id).unwrap().categories.clone();
            now.sort();
            assert_eq!(now, both, "kind {kind}, waits: {waits}, left: {left:?}");
            s.run("edit.redo", &json!({})).unwrap();
            assert_eq!(s.mailbox.message(id).unwrap().categories, left, "kind {kind}, waits: {waits}, redone");
        }
    }
}

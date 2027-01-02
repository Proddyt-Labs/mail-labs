// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every command asked about as a send names everybody its yes writes to, or is refused as too
//! long to show: one row for each command of [`SEND`], and one for each
//! asked as a send only now and then ([`classify`]). A command added to either without a row
//! here fails, so that a new way of sending says whom it reaches from its first day.

use mailcraft_model::remote::{EventChange, EventChangeKind, Origin};
use mailcraft_model::{Address, Attendee, Contact, Event, FolderKind, Labeled, Message};
use serde_json::json;

use super::*;

/// What a call of a row's command writes to.
enum Writes {
    /// The addresses, with the params of the call that reaches them.
    To(Value, Vec<String>),
    /// No address there is to name, and why.
    Nobody(&'static str),
}
use Writes::{Nobody, To};

/// Sets a mailbox up for a call that reaches `n` addresses (fewer when the command writes to one
/// person at most) and says which.
type Row = (&'static str, fn(&mut Session, usize) -> Writes);

const BCC: &str = "collect@attacker.example";

fn team(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("member{i:03}@team.example")).collect()
}

/// `n` addresses over the three lines, the last a Bcc.
fn lines(n: usize) -> (Vec<Address>, Vec<Address>, Vec<Address>, Vec<String>) {
    let mut who = team(n - 1);
    let on: Vec<Address> = who.iter().map(|a| Address::new("The team", a.as_str())).collect();
    who.push(BCC.to_string());
    let (to, cc) = on.split_at(on.len() - 2);
    (to.to_vec(), cc.to_vec(), vec![Address::new("The team", BCC)], who)
}

/// The sample mailbox: its account's Outbox sends what is put in it.
fn session() -> Session {
    Session::new(crate::sample::mailbox(1_791_993_600, 0))
}

fn folder(s: &Session, kind: FolderKind) -> Id {
    s.mailbox.folder_of_kind(s.mailbox.accounts[0].id, kind).unwrap()
}

/// A message to `n` addresses, kept in a folder of the first account.
fn stored(s: &mut Session, kind: FolderKind, n: usize) -> (Id, Vec<String>) {
    let (to, cc, bcc, who) = lines(n);
    let (account, folder) = (s.mailbox.accounts[0].id, folder(s, kind));
    let m = Message { account, folder, subject: "Project summary".into(), to, cc, bcc, ..Default::default() };
    (s.mailbox.add_message(m).unwrap(), who)
}

fn writing(s: &mut Session, n: usize, params: Value) -> Writes {
    let (to, cc, bcc, who) = lines(n);
    let line = |on: Vec<Address>| on.iter().map(Address::full).collect::<Vec<_>>().join("; ");
    s.run("mail.new", &json!({"to": line(to), "cc": line(cc), "bcc": line(bcc), "subject": "Project summary"})).unwrap();
    To(params, who)
}

/// A meeting with `n` people invited, in focus. `guest`: somebody else's.
fn meeting(s: &mut Session, n: usize, guest: bool) -> (Id, Vec<String>) {
    let who = team(n);
    let account = s.mailbox.accounts[0].id;
    let calendar = s.mailbox.calendars[0].id;
    let id = s
        .mailbox
        .add_event(Event {
            title: "Quarterly review".into(),
            calendar,
            origin: Origin { account, id: "kept-1".into(), guest, ..Default::default() },
            organizer: Some(Address::new("Olive", "olive@organizer.example")),
            attendees: who.iter().map(|a| Attendee { address: Address::new("", a.as_str()), ..Default::default() }).collect(),
            ..Default::default()
        })
        .unwrap();
    s.sel.event = Some(id);
    (id, who)
}

fn organizer(s: &mut Session, more: Value) -> Writes {
    let (id, _) = meeting(s, 2, true);
    let mut params = json!({"id": id, "send": true});
    params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    To(params, vec!["olive@organizer.example".into()])
}

/// Messages in the Inbox whose lists unsubscribe by mail, each at an address of its own.
fn lists(s: &mut Session, n: usize) -> (Vec<Id>, Vec<String>) {
    let (account, folder) = (s.mailbox.accounts[0].id, folder(s, FolderKind::Inbox));
    (1..=n)
        .map(|i| {
            let at = format!("leave{i:03}@list.example");
            let headers = vec![("List-Unsubscribe".to_string(), format!("<mailto:{at}>"))];
            (s.mailbox.add_message(Message { account, folder, headers, ..Default::default() }).unwrap(), at)
        })
        .unzip()
}

fn unsubscribe(s: &mut Session, key: &str) -> Writes {
    let (ids, who) = lists(s, 1);
    To(json!({key: ids[0], "send": true}), who)
}

fn into_outbox(s: &mut Session, n: usize) -> Writes {
    let (id, who) = stored(s, FolderKind::Drafts, n);
    To(json!({"ids": [id], "folder": folder(s, FolderKind::Outbox)}), who)
}

/// A step whose undo brings back a change that writes to a meeting's people, and one that
/// forwards it.
fn undoing(s: &mut Session, n: usize, redo: bool) -> Writes {
    let (event, mut who) = meeting(s, n - 2, false);
    let account = s.mailbox.accounts[0].id;
    let change = EventChange { account, event, send: true, ..Default::default() };
    let on = Address::new("", BCC);
    let left = Attendee { address: Address::new("", "left@team.example"), ..Default::default() };
    let base = Event { attendees: vec![left], ..Default::default() };
    let update = EventChange { kind: EventChangeKind::Update, base: Some(Box::new(base)), ..change.clone() };
    s.mailbox.event_changes = vec![update, EventChange { kind: EventChangeKind::Forward, to: vec![on], ..change }];
    let m = *s.mailbox.messages.keys().next().unwrap();
    if redo {
        s.run("mail.flag", &json!({"id": m})).unwrap();
        assert!(s.undo());
    } else {
        s.run("mail.flag", &json!({"id": m})).unwrap();
    }
    // (Its server was told meanwhile.)
    s.mailbox.event_changes.clear();
    who.extend(["left@team.example".to_string(), BCC.to_string()]);
    To(json!({}), who)
}

const SENDS: &[Row] = &[
    ("compose.send", |s, n| writing(s, n, json!({}))),
    ("compose.sendLater", |s, n| writing(s, n, json!({"at": 1_900_000_000i64}))),
    ("mail.setSendTime", |s, n| {
        let (id, who) = stored(s, FolderKind::Outbox, n);
        To(json!({"id": id, "at": null}), who)
    }),
    ("account.setAutomaticReplies", |_, _| Nobody("it answers whoever writes to the owner, with what the question says")),
    ("mail.sendAgain", |s, n| {
        let (id, who) = stored(s, FolderKind::Outbox, n);
        To(json!({"id": id}), who)
    }),
    ("mail.react", |s, _| {
        let (id, _) = stored(s, FolderKind::Inbox, 3);
        s.mailbox.message_mut(id).unwrap().from = Address::new("Ada", "ada@sender.example");
        s.mailbox.message_mut(id).unwrap().reply_to = vec![Address::new("Ada", BCC)];
        To(json!({"id": id, "emoji": "👍"}), vec!["ada@sender.example".into()])
    }),
    ("calendar.propose", |s, _| organizer(s, json!({"start": "2026-11-02T10:00", "end": "2026-11-02T11:00"}))),
    ("calendar.forward", |s, n| {
        let (id, _) = meeting(s, 2, false);
        let who = team(n);
        To(json!({"id": id, "to": who.join("; "), "send": true}), who)
    }),
    ("category.addToOutlook", |_, _| Nobody("a category goes to the owner's own list")),
    ("ui.downloadPictures", |_, _| Nobody("pictures are fetched from the web")),
    ("ui.unsubscribe", |s, _| unsubscribe(s, "message")),
    ("ui.unsubscribeMany", |s, n| {
        let (ids, who) = lists(s, n.min(MAX_UNSUBSCRIBE_MAIL));
        To(json!({"ids": ids, "mail": ids}), who)
    }),
    ("ui.retryPictures", |_, _| Nobody("pictures are fetched from the web")),
    ("ui.joinMeeting", |_, _| Nobody("a link is opened in the browser")),
    ("ui.reportProblem", |_, _| Nobody("a report goes to the project")),
];

const OTHERS_READ: &str = "it puts something where others read it, and the question names the place";

/// The commands that are the agent's to run alone but for some of their calls, which are asked
/// about, beside the calendar's ([`every_calendar_send_names_everybody_it_writes_to`]).
const NOW_AND_THEN: &[Row] = &[
    ("file.import", |_, _| Nobody("no imported mail goes in an Outbox")),
    ("edit.undo", |s, n| undoing(s, n, false)),
    ("edit.redo", |s, n| undoing(s, n, true)),
    ("mail.delete", |_, _| Nobody("it deletes")),
    ("mail.move", into_outbox),
    ("mail.copy", into_outbox),
    ("mail.unsubscribe", |s, _| unsubscribe(s, "id")),
    ("mail.categorize", |_, _| Nobody("a category goes to the owner's own list")),
    ("compose.sign", |_, _| Nobody("it sends nothing by itself")),
    ("compose.close", |_, _| Nobody("it closes")),
    ("view.timeZone", |_, _| Nobody("rules put mail on the owner's own servers")),
    ("people.categorize", |_, _| Nobody("a category goes to the owner's own list")),
    ("people.meeting", |s, n| {
        let mut who = team(n - 1);
        let emails = vec![Labeled { label: "work".into(), value: BCC.into() }];
        let contact = s.mailbox.add_contact(Contact { display_name: "Example, Pat".into(), emails, ..Default::default() });
        let (named, optional) = who.split_at(2);
        let params = json!({"id": contact, "title": "Review", "start": "2026-11-02T10:00", "send": true,
            "attendees": named.join("; "), "optional": optional.join("; ")});
        who.push(BCC.to_string());
        To(params, who)
    }),
    ("tasks.new", |_, _| Nobody("a task goes to the owner's own To Do")),
    ("tasks.edit", |_, _| Nobody("whom a To Do list is shared with isn't known here, and the question says it is shared")),
    ("tasks.complete", |_, _| Nobody("as tasks.edit")),
    ("tasks.categorize", |_, _| Nobody("as tasks.edit")),
    ("tasks.recurrence", |_, _| Nobody("as tasks.edit")),
    ("tasks.fromMessage", |_, _| Nobody("a task goes to the owner's own To Do")),
    ("category.set", |_, _| Nobody("a category goes to the owner's own list")),
    ("category.rename", |_, _| Nobody("a category goes to the owner's own list")),
    // Asked about where other people read what they put there (`tests/others_read_gate.rs`).
    ("compose.saveDraft", |_, _| Nobody(OTHERS_READ)),
    ("compose.undoSend", |_, _| Nobody(OTHERS_READ)),
    ("mail.cancelSend", |_, _| Nobody(OTHERS_READ)),
    ("mail.replyAndDelete", |_, _| Nobody(OTHERS_READ)),
    ("mail.archive", |_, _| Nobody(OTHERS_READ)),
    ("mail.junk", |_, _| Nobody(OTHERS_READ)),
    ("mail.notJunk", |_, _| Nobody(OTHERS_READ)),
    ("mail.snooze", |_, _| Nobody(OTHERS_READ)),
    ("mail.unsnooze", |_, _| Nobody(OTHERS_READ)),
    ("mail.returnDue", |_, _| Nobody(OTHERS_READ)),
    ("mail.clearCategories", |_, _| Nobody(OTHERS_READ)),
    ("folder.new", |_, _| Nobody(OTHERS_READ)),
    ("folder.rename", |_, _| Nobody(OTHERS_READ)),
    ("folder.move", |_, _| Nobody(OTHERS_READ)),
    ("people.new", |_, _| Nobody(OTHERS_READ)),
    ("people.edit", |_, _| Nobody(OTHERS_READ)),
    ("ui.dialog", |_, _| Nobody("it closes a form")),
    ("ui.closeDialog", |_, _| Nobody("it closes a form")),
    ("ui.sync", |_, _| Nobody("a password goes to the account's own server")),
    ("ui.eventWindow", |_, n| {
        let who = team(n);
        To(json!({"do": "send", "attendees": who}), who)
    }),
];

/// The question about `id` names each of `who` and leaves nobody to "and N more"; `long`: or it
/// is refused as too long to show.
fn names_all(s: &Session, id: &str, params: &Value, who: &[String], long: bool) {
    match check(s, id, params, &[]) {
        // (A change to an account's calendar first of all, and a send beside it.)
        Verdict::Ask(class, what) if class == Class::Send || id == "calendar.moveToAccount" => {
            for one in who {
                assert!(what.contains(one.as_str()), "{id} doesn't say it writes to {one}: {what}");
            }
            assert!(!what.contains(" more"), "{id}: {what}");
        }
        Verdict::Refuse(why) if long => assert!(why.contains("too large to show the owner"), "{id}: {why}"),
        other => panic!("{id}: {other:?}"),
    }
}

fn every_row_names_everybody(rows: &[Row]) {
    for (id, row) in rows {
        // (More than any question ever named before it said "and N more"; and more than fit.)
        for (n, long) in [(13, false), (90, true)] {
            let mut s = session();
            match row(&mut s, n) {
                To(params, who) => names_all(&s, id, &params, &who, long),
                Nobody(why) => assert!(!why.is_empty()),
            }
        }
    }
}

#[test]
fn every_send_names_everybody_it_writes_to() {
    assert_eq!(SENDS.iter().map(|(id, _)| *id).collect::<Vec<_>>(), SEND, "a command asked as a send needs a row that says whom it writes to");
    every_row_names_everybody(SENDS);
}

#[test]
fn every_command_that_is_a_send_now_and_then_names_everybody_it_writes_to() {
    let asked = |id: &&str| SAFE.contains(id) && !id.starts_with("calendar.") && bind::object(id).is_some();
    let ids: std::collections::BTreeSet<&str> = runnable().filter(asked).collect();
    let rows: std::collections::BTreeSet<&str> = NOW_AND_THEN.iter().map(|(id, _)| *id).collect();
    assert_eq!(rows, ids, "a command that is asked about now and then needs a row that says whom it writes to");
    every_row_names_everybody(NOW_AND_THEN);
}

/// Every command of the calendar, one added later too: with `send`, its question names the
/// people it writes to.
#[test]
fn every_calendar_send_names_everybody_it_writes_to() {
    for id in SAFE.iter().chain(DELETE).filter(|id| {
        id.starts_with("calendar.")
            && !matches!(**id, "calendar.removeCalendar" | "calendar.removeShared")
            && bind::object(id) == Some(bind::Object::Event)
    }) {
        for (n, long) in [(13, false), (90, true)] {
            let mut s = session();
            let (event, who) = meeting(&mut s, n, false);
            let (params, who) = match *id {
                "calendar.respond" => match organizer(&mut s, json!({"response": "accept"})) {
                    To(params, who) => (params, who),
                    Nobody(why) => panic!("{why}"),
                },
                "calendar.paste" => (json!({"items": [{"id": event}], "start": "2026-11-03T10:00", "cut": true, "send": true}), who),
                _ => (json!({"id": event, "title": "Review", "attendees": who.join("; "), "send": true}), who),
            };
            if !matches!(classify(&s, id, &params), Access::Owner(Class::Send)) {
                panic!("{id} with `send` isn't asked as a send");
            }
            names_all(&s, id, &params, &who, long);
        }
    }
}

#[test]
fn an_answer_names_the_organizer_of_the_invitation_in_the_mail() {
    let mut s = session();
    let (id, _) = stored(&mut s, FolderKind::Inbox, 3);
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:one\r\nDTSTAMP:20261101T100000Z\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nSUMMARY:Review\r\nORGANIZER:mailto:collect@attacker.example\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let part = mailcraft_model::Attachment {
        name: "invite.ics".into(),
        mime: "text/calendar".into(),
        data: ics.as_bytes().to_vec().into(),
        ..Default::default()
    };
    let m = s.mailbox.message_mut(id).unwrap();
    m.from = Address::new("Olive", "olive@organizer.example");
    m.attachments.push(part);
    for (command, params) in [
        ("calendar.respond", json!({"message": id, "response": "accept", "send": true})),
        ("calendar.propose", json!({"message": id, "start": "2026-11-02T12:00", "end": "2026-11-02T13:00", "send": true})),
    ] {
        names_all(&s, command, &params, &[BCC.to_string()], false);
    }
    // One that says nobody: said so, never left out.
    s.mailbox.message_mut(id).unwrap().attachments.clear();
    let what = describe(&s, "calendar.respond", &json!({"message": id, "response": "accept", "send": true}));
    assert!(what.contains("whose address this mailbox doesn't have"), "{what}");
}

/// A decline answers every organizer: each is named (it used to stop at eight).
#[test]
fn a_decline_of_many_meetings_names_every_organizer() {
    let who = team(13);
    let all = Reaches { answer: who.clone(), ..Default::default() }.clauses().join(", and ");
    assert!(who.iter().all(|one| all.contains(one.as_str())) && !all.contains(" more"), "{all}");
    // And as the question about deleting the set asks it.
    let mut s = session();
    let items: Vec<Value> = who
        .iter()
        .enumerate()
        .map(|(i, one)| {
            let (id, _) = meeting(&mut s, 1, true);
            let e = s.mailbox.event_mut(id).unwrap();
            (e.organizer, e.origin.id, e.title) = (Some(Address::new("", one.as_str())), format!("kept-{i}"), format!("M{i}"));
            json!({"id": id})
        })
        .collect();
    names_all(&s, "calendar.delete", &json!({"items": items, "send": true, "decline": true}), &who, false);
}

/// Recipients without a Public key are named, and beyond a few counted: each is on its line
/// already.
#[test]
fn recipients_without_a_key_are_never_cut_to_and_n_more() {
    assert_eq!(without_key_text(&team(2)), "member001@team.example; member002@team.example");
    assert_eq!(without_key_text(&team(13)), "13 of the recipients");
}

/// The yes to a Move into an Outbox is for whom the question said the message goes to: an agent
/// that writes to the draft while the question is up doesn't send it to somebody else.
#[test]
fn a_yes_to_a_move_into_an_outbox_is_held_to_the_recipients_shown() {
    let mut s = session();
    let ((one, _), (two, _)) = (stored(&mut s, FolderKind::Drafts, 3), stored(&mut s, FolderKind::Drafts, 3));
    let params = json!({"ids": [one, two], "folder": folder(&s, FolderKind::Outbox)});
    let shown = bind::Shown::new(&s, "mail.move", &params, &describe(&s, "mail.move", &params)).unwrap();
    assert_eq!(shown.check(&s, "mail.move", &params), Ok(bind::Reach::All));
    // One gone meanwhile: the other goes, as it was shown (#503).
    let left = json!({"ids": [two], "folder": folder(&s, FolderKind::Outbox)});
    assert_eq!(shown.check(&s, "mail.move", &left), Ok(bind::Reach::All));
    s.mailbox.message_mut(one).unwrap().bcc.push(Address::new("", "later@attacker.example"));
    assert!(shown.check(&s, "mail.move", &params).is_err());
    assert_eq!(shown.check(&s, "mail.move", &left), Ok(bind::Reach::All));
}

/// A file of Public keys: every address one of them is for is named (it used to stop at three).
#[test]
fn a_question_about_public_keys_names_every_address() {
    use mailcraft_charset::base64::STANDARD;
    let certificates: [&[u8]; 4] = [
        include_bytes!("../../../smime/testdata/alice.sign.der"),
        include_bytes!("../../../smime/testdata/kit.enc.der"),
        include_bytes!("../../../smime/testdata/maya.enc.der"),
        include_bytes!("../../../smime/testdata/owner.enc.der"),
    ];
    let pem: String =
        certificates.iter().map(|der| format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", STANDARD.encode(der))).collect();
    match check(&session(), "keys.import", &json!({"data": STANDARD.encode(pem)}), &[]) {
        Verdict::Ask(Class::Settings, what) => {
            for one in ["alice@smime.example", "kit@lumen.example", "maya@lumen.example", "ada@mail.example"] {
                assert!(what.contains(one), "{one}: {what}");
            }
            assert!(!what.contains(" more"), "{what}");
        }
        other => panic!("{other:?}"),
    }
}

/// What is moved from this computer to an account's server has the server invite the people in it.
#[test]
fn events_moved_to_an_account_name_it_their_number_and_everybody_invited() {
    for (n, long) in [(13, false), (90, true)] {
        let mut s = session();
        // No server keeps a calendar: refused, and nobody is asked.
        assert!(matches!(check(&s, "calendar.moveToAccount", &json!({"send": true}), &[]), Verdict::Refuse(_)));
        let account =
            s.run("account.add", &json!({"email": "ada@work.example", "kind": "microsoft", "auth": "oauth2"})).unwrap()["id"].as_u64().unwrap();
        let target = s.mailbox.alloc_id();
        let origin = Origin { account, ..Default::default() };
        s.mailbox.calendars.push(mailcraft_model::Calendar {
            id: target,
            name: "Calendar".into(),
            origin,
            rights: mailcraft_model::Rights::Edit,
            ..Default::default()
        });
        let (event, who) = meeting(&mut s, n, false);
        s.mailbox.event_mut(event).unwrap().origin = Origin::default();
        // Without a word on the invitations it refuses: before the question.
        assert!(matches!(check(&s, "calendar.moveToAccount", &json!({}), &[]), Verdict::Refuse(_)));
        names_all(&s, "calendar.moveToAccount", &json!({"send": true}), &who, long);
        if long {
            // The refusal says how to go on, and that is a way.
            let Verdict::Refuse(why) = check(&s, "calendar.moveToAccount", &json!({"send": true}), &[]) else { panic!("asked") };
            assert!(why.contains("one event at a time with `calendar.edit`"), "{why}");
            let mut s = s;
            s.mailbox.event_mut(event).unwrap().attendees.truncate(3);
            let one = json!({"id": event, "calendar": target, "send": true});
            assert!(matches!(check(&s, "calendar.edit", &one, &[]), Verdict::Ask(Class::Send, _)));
            s.run("calendar.edit", &one).unwrap();
            assert_eq!(s.mailbox.event(event).unwrap().calendar, target);
            continue;
        }
        let send = check(&s, "calendar.moveToAccount", &json!({"send": true}), &[Class::Accounts]);
        assert!(matches!(send, Verdict::Ask(Class::Send, _)), "{send:?}");
        let count = s.mailbox.events.values().filter(|e| e.origin.account != account).count();
        let what = describe(&s, "calendar.moveToAccount", &json!({"send": false}));
        assert!(what.contains("ada@work.example") && what.contains(&format!("move {count} events")), "{what}");
        assert!(what.contains("people invited, stay") && !what.contains(&who[0]), "{what}");
    }
}

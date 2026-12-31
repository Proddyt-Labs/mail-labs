// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whether changes go to an account's calendar and contacts servers is the owner's word for that
//! account (#209), and what a server without versions of its events is changed with: nothing.

use mailcraft_model::Id;
use serde_json::json;

use super::dav_sync_tests::{COLLECTION, apply, change, listing, read};
use crate::Session;

const HOME: &str = "https://dav.example.org/cal/ada/";

/// With a server the owner said yes to, or (`agent`) one nobody answered for.
fn session(agent: bool) -> (Session, Id) {
    let mut s = Session::empty();
    s.switch_dav(None);
    s.clock.offset = Some(0);
    let account = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    s.agent = agent.then(Vec::new);
    s.run("account.davSet", &json!({"id": id, "calendarHomes": [HOME]})).unwrap();
    s.agent = None;
    if !agent {
        yes(&mut s, id);
    }
    (s, id)
}

fn yes(s: &mut Session, id: Id) {
    crate::cmd::dav_account::answer_sending(s, id, Some(true), Some(true)).unwrap();
}

fn said(s: &Session, id: Id) -> (Option<bool>, Option<bool>) {
    let d = s.mailbox.account(id).unwrap().dav.as_ref().unwrap();
    (d.send_calendars, d.send_contacts)
}

fn event(title: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261122T100000Z\r\nDTEND:20261122T110000Z\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// No command gives a yes, whoever runs it; and one is of the kinds that have a server.
#[test]
fn no_command_turns_sending_on() {
    let (mut s, id) = session(true);
    assert_eq!(said(&s, id), (None, None));
    assert!(!s.sends_calendar_changes(id) && !s.sends_contact_changes(id));
    s.run("account.davSet", &json!({"id": id, "separatePassword": true})).unwrap();
    assert_eq!(said(&s, id), (None, None), "the owner's own hand on the command turns nothing on either");
    assert!(s.run("account.davSend", &json!({"id": id, "calendars": true})).is_err(), "there is no such command");
    yes(&mut s, id);
    assert_eq!(said(&s, id), (Some(true), None), "it has no contacts server to say yes to");
    assert!(s.sends_calendar_changes(id) && !s.sends_contact_changes(id));
    // As an earlier version's file has it, or one with something else there.
    for file in [json!({"calendarHomes": [HOME]}), json!({"calendarHomes": [HOME], "sendCalendars": "yes", "sendContacts": 1})] {
        let d: mailcraft_model::DavServer = serde_json::from_value(file).unwrap();
        assert_eq!(d.sending_unasked(), (true, false));
    }
}

/// A yes is for the servers and the sign-in it was given for.
#[test]
fn a_yes_goes_with_its_server_and_its_sign_in() {
    const CARDS: &str = "https://dav.example.org/card/ada/";
    let elsewhere = [
        ("account.davSet", json!({"calendarHomes": ["https://other.example.org/cal/"]})),
        ("account.davSet", json!({"calendarHomes": [HOME, "https://other.example.org/cal/"]})),
        ("account.davSet", json!({"contactHomes": ["https://other.example.org/card/"]})),
        ("account.davSet", json!({"username": "grace"})),
        ("account.davSet", json!({"trusted": "ab".repeat(32)})),
        ("account.edit", json!({"email": "eve@example.org"})),
    ];
    for (command, mut params) in elsewhere {
        for agent in [false, true] {
            let (mut s, id) = session(false);
            params["id"] = json!(id);
            s.agent = agent.then(Vec::new);
            s.run(command, &params).unwrap();
            assert_eq!(said(&s, id), (None, None), "{command} {params}");
        }
    }
    // The same place under another name of the account's, and one more kind of the same server's.
    let (mut s, id) = session(false);
    s.run("account.edit", &json!({"id": id, "name": "Ada's"})).unwrap();
    s.run("account.davSet", &json!({"id": id, "contactHomes": [CARDS]})).unwrap();
    assert_eq!(said(&s, id), (Some(true), None), "the contacts are still to be asked about");
    yes(&mut s, id);
    s.run("account.davSet", &json!({"id": id, "contactHomes": []})).unwrap();
    s.run("account.davSet", &json!({"id": id, "contactHomes": [CARDS]})).unwrap();
    assert_eq!(said(&s, id), (Some(true), None), "and again once they went and came back");
    // One said of calendars isn't one of contacts, though both servers were named before.
    let (mut s, id) = session(false);
    s.run("account.davSet", &json!({"id": id, "contactHomes": ["https://other.example.org/card/"]})).unwrap();
    crate::cmd::dav_account::answer_sending(&mut s, id, Some(true), Some(false)).unwrap();
    s.run("account.davSet", &json!({"id": id, "calendarHomes": ["https://other.example.org/cal/"]})).unwrap();
    assert_eq!(said(&s, id), (None, Some(false)));
}

/// An undo to another address, user name or server brings no yes there; to the same it keeps the answer.
#[test]
fn an_undo_brings_no_yes_to_another_place() {
    let (mut s, id) = session(false);
    yes(&mut s, id);
    let now = s.mailbox.clone();
    let undone = |change: &dyn Fn(&mut mailcraft_model::Account)| {
        let mut accounts = vec![now.account(id).unwrap().clone()];
        change(&mut accounts[0]);
        crate::undo::dav_sending_stays(&mut accounts, &now);
        accounts[0].dav.as_ref().unwrap().send_calendars
    };
    assert_eq!(undone(&|a| a.name = "Ada's".into()), Some(true));
    assert_eq!(undone(&|a| a.email = "eve@example.org".into()), None);
    assert_eq!(undone(&|a| a.dav.as_mut().unwrap().username = "grace".into()), None);
    assert_eq!(undone(&|a| a.dav.as_mut().unwrap().calendar_homes = vec!["https://other.example.org/cal/".into()]), None);
}

#[test]
fn undo_turns_nothing_on_or_off() {
    let (mut s, id) = session(false);
    s.run("account.edit", &json!({"id": id, "name": "Ada's"})).unwrap();
    crate::cmd::dav_account::answer_sending(&mut s, id, Some(false), None).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(said(&s, id), (Some(false), None));
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(said(&s, id), (Some(false), None));
}

/// An event whose version the server doesn't name can't be changed safely: refused before the owner
/// types a word, not after.
#[test]
fn an_event_without_a_strong_etag_is_refused_before_it_is_changed() {
    for etag in ["", "W/\"7\""] {
        let (mut s, id) = session(false);
        apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", etag, &event("Theirs"))], true, true, "t")]);
        let e = s.mailbox.events.values().find(|e| e.title == "Theirs").unwrap().id;
        for (command, params) in [("calendar.edit", json!({"id": e, "title": "Mine"})), ("calendar.delete", json!({"id": e}))] {
            let why = s.run(command, &params).unwrap_err().to_string();
            assert!(why.contains("which version") && why.contains("on the server"), "{etag}: {why}");
        }
        assert!(s.mailbox.event_changes.is_empty() && s.mailbox.event(e).unwrap().title == "Theirs");
        // One made here goes, and may be changed before it was read back.
        let calendar = s.mailbox.event(e).unwrap().calendar;
        let mine =
            s.run("calendar.new", &json!({"title": "New", "start": "2026-11-23T12:00", "calendar": calendar})).unwrap()["id"].as_u64().unwrap();
        s.run("calendar.edit", &json!({"id": mine, "title": "Newer"})).unwrap();
    }
}

/// What an earlier version let wait on such an event is given up with a copy, not left for ever.
#[test]
fn a_change_that_waits_on_a_weak_etag_ends_with_a_copy() {
    let (mut s, id) = session(false);
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("Theirs"))], true, true, "t")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Theirs").unwrap().id;
    let mut base = (**s.mailbox.events.get(&e).unwrap()).clone();
    base.origin.change_key = "W/\"7\"".into();
    *s.mailbox.event_mut(e).unwrap() = mailcraft_model::Event { title: "Mine".into(), ..base.clone() };
    s.mailbox.event_changes.push(mailcraft_model::remote::EventChange {
        account: id,
        kind: mailcraft_model::remote::EventChangeKind::Update,
        event: e,
        remote: format!("{COLLECTION}a.ics"),
        base: Some(Box::new(base)),
        ..Default::default()
    });
    let answer = apply(&mut s, id, None, vec![read(vec![], false, true, "t2")]);
    assert_eq!(answer["kept"], json!(["Theirs"]));
    assert!(answer["copies"][0].is_string(), "{answer}");
    assert!(s.mailbox.event_changes.is_empty());
    assert!(s.mailbox.events.values().any(|e| e.title == "Mine" && e.origin.id.is_empty()));
}

#[test]
fn the_copy_has_room_where_every_calendar_is_a_servers() {
    let (mut s, id) = session(false);
    let dir = std::env::temp_dir().join(format!("mc-dav-room-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    s.path = Some(dir.join("box.mailcraft"));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("Theirs"))], true, true, "t")]);
    s.mailbox.calendars.retain(|c| !c.origin.id.is_empty());
    let e = s.mailbox.events.values().find(|e| e.title == "Theirs").unwrap().id;
    s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
    s.run("account.davOff", &json!({"id": id, "discard": true})).unwrap();
    assert!(s.mailbox.events.values().any(|e| e.title == "Mine" && e.origin.id.is_empty() && s.mailbox.calendar(e.calendar).is_some()));
    let _ = std::fs::remove_dir_all(dir);
}

/// A mailbox in a file of its own, with `Theirs` read into it from the server, as it came with
/// `etag`: the documents are kept beside it. Taken away again with the value.
struct Filed(std::path::PathBuf);

impl Drop for Filed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn filed(name: &str, etag: &str) -> (Filed, Session, Id, Id) {
    let (mut s, id) = session(false);
    let dir = std::env::temp_dir().join(format!("mc-dav-two-way-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    s.path = Some(dir.join("box.mailcraft"));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", etag, &event("Theirs"))], true, true, "t")]);
    crate::dav_raw::settle();
    let e = s.mailbox.events.values().find(|e| e.title == "Theirs").unwrap().id;
    (Filed(dir), s, id, e)
}

/// What the next request asks of the collection: its token, and the resources it says are here.
fn asked(s: &mut Session, id: Id) -> (String, Vec<String>) {
    s.clock.now = Some(s.now() + 3_600);
    let answer = s.run("sync.davRequest", &json!({"account": id})).unwrap();
    let ask: mailcraft_model::DavAsk = serde_json::from_value(answer["ask"].clone()).unwrap();
    let c = ask.collections.iter().find(|c| c.href == COLLECTION).unwrap();
    (c.sync_token.clone(), c.known.iter().map(|k| k.href.clone()).collect())
}

/// The owner's `title` is an event of this computer's, once, and the server's is shown as it is.
fn copied(s: &Session, title: &str, theirs: &str) {
    let of = |t: &str, here: bool| s.mailbox.events.values().filter(|e| e.title == t && e.origin.id.is_empty() == here).count();
    let all: Vec<_> = s.mailbox.events.values().map(|e| (e.title.clone(), e.origin.id.clone())).collect();
    assert_eq!((of(title, true), of(theirs, false), s.mailbox.event_changes.len()), (1, 1, 0), "{all:?}");
}

/// What the server gives no version of is known after a restart too, by its document.
#[test]
fn an_event_without_an_etag_is_refused_after_a_restart() {
    let (_dir, mut s, _, e) = filed("restart", "");
    s.dav_seen.clear();
    for (command, params) in [("calendar.edit", json!({"id": e, "title": "Mine"})), ("calendar.delete", json!({"id": e}))] {
        let why = s.run(command, &params).map(|_| ()).unwrap_err().to_string();
        assert!(why.contains("which version"), "{why}");
    }
    assert!(s.mailbox.event_changes.is_empty());
}

/// And where nothing here says so (its document was let go of), the change is taken, its event is
/// read again though the server's collection didn't move, and it ends with a copy.
#[test]
fn a_change_of_an_event_without_an_etag_never_waits_for_good() {
    for deleted in [false, true] {
        let (_dir, mut s, id, e) = filed(if deleted { "evicted-gone" } else { "evicted" }, "");
        s.dav_seen.clear();
        crate::dav_raw::drop_all(&s.path.clone().unwrap(), id);
        crate::dav_raw::settle();
        if deleted {
            s.run("calendar.delete", &json!({"id": e})).unwrap();
        } else {
            s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
        }
        let (token, known) = asked(&mut s, id);
        assert!(token.is_empty() && known.is_empty(), "{deleted}: it is read whatever the token says: {token:?} {known:?}");
        let answer = apply(&mut s, id, None, vec![read(vec![change("a.ics", "", &event("Theirs"))], true, true, "t")]);
        assert_eq!(answer["kept"], json!(["Theirs"]), "{deleted}");
        assert_eq!(answer["copies"][0].is_string(), !deleted);
        if !deleted {
            copied(&s, "Mine", "Theirs");
        }
        assert!(s.mailbox.event_changes.is_empty() && s.mailbox.events.values().any(|e| e.title == "Theirs"));
    }
}

/// An event made here and changed after the server took it, before the read that shows that it gives no ETag.
#[test]
fn a_change_between_the_put_and_the_read_ends_with_a_copy_where_there_is_no_etag() {
    let (_dir, mut s, id, e) = filed("between", "\"1\"");
    s.run("calendar.edit", &json!({"id": e, "title": "First"})).unwrap();
    asked(&mut s, id);
    let done = json!({"href": format!("{COLLECTION}a.ics"), "outcome": "done"});
    answered(&mut s, id, json!({"updated": [done]}));
    assert!(s.mailbox.event_changes.is_empty());
    s.run("calendar.edit", &json!({"id": e, "title": "Second"})).unwrap();
    asked(&mut s, id);
    let answer = apply(&mut s, id, None, vec![read(vec![change("a.ics", "", &event("First"))], true, true, "t2")]);
    assert_eq!(answer["kept"].as_array().unwrap().len(), 1, "{answer}");
    copied(&s, "Second", "First");
}

/// A document that can't be read any more settles nothing: the change doesn't wait for another.
#[test]
fn a_change_whose_event_can_not_be_read_any_more_ends_with_a_copy() {
    let (_dir, mut s, id, e) = filed("unreadable", "");
    s.dav_seen.clear();
    crate::dav_raw::drop_all(&s.path.clone().unwrap(), id);
    crate::dav_raw::settle();
    s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
    asked(&mut s, id);
    let answer = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", "no calendar")], true, true, "t2")]);
    assert_eq!(answer["kept"], json!(["Theirs"]));
    copied(&s, "Mine", "Theirs");
}

/// An answer to what was sent, with nothing read.
fn answered(s: &mut Session, id: Id, more: serde_json::Value) -> serde_json::Value {
    let a = s.mailbox.account(id).unwrap();
    let server = a.dav.as_ref().unwrap().identity(&a.email);
    let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
    let mut result = json!({"account": id, "email": "ada@example.org", "server": server, "generation": generation});
    result.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    s.run("sync.applyDav", &json!({"result": result})).unwrap()
}

/// A server that has nothing at an address it had may be out of order: the collection is read whole.
#[test]
fn a_deletion_that_found_nothing_has_the_calendar_read_whole() {
    let (_dir, mut s, id, e) = filed("missing", "\"1\"");
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(asked(&mut s, id).0, "t");
    answered(&mut s, id, json!({"deleted": [{"href": format!("{COLLECTION}a.ics"), "outcome": "missing"}]}));
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(asked(&mut s, id).0, "", "the next read is whole");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("Theirs"))], true, true, "t")]);
    assert!(s.mailbox.events.values().any(|e| e.title == "Theirs"), "it is there after all");
}

/// A deletion an earlier version let wait on a weak ETag can't be sent: given up, with a word.
#[test]
fn a_deletion_that_waits_on_a_weak_etag_is_given_up_and_said() {
    let (_dir, mut s, id, e) = filed("weak-deletion", "\"1\"");
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    s.mailbox.event_changes[0].base.as_mut().unwrap().origin.change_key = "W/\"1\"".into();
    let answer = apply(&mut s, id, None, Vec::new());
    assert_eq!((answer["kept"].clone(), answer["copies"].clone()), (json!(["Theirs"]), json!([null])));
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(asked(&mut s, id).0, "");
}

/// Of a deletion there is nothing to keep, and the answer says which those are.
#[test]
fn stopping_tells_what_is_kept_from_what_was_only_deleted() {
    let (_dir, mut s, id, e) = filed("stop", "\"1\"");
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    let said = s.run("account.davOff", &json!({"id": id, "discard": true})).unwrap();
    assert_eq!((said["lost"].clone(), said["notDeleted"].clone()), (json!([]), json!(["Theirs"])));
}

/// A calendar that got another address on the server: what was deleted in it wasn't there, which is said.
#[test]
fn a_deletion_in_a_calendar_that_moved_is_said() {
    let (_dir, mut s, id, e) = filed("moved", "\"1\"");
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    let mut moved = listing();
    moved.calendars[0].href = "https://dav.example.org/cal/ada/office/".into();
    let answer = apply(&mut s, id, Some(moved), Vec::new());
    let lines: Vec<&str> = answer["messages"].as_array().unwrap().iter().filter_map(|m| m.as_str()).collect();
    assert!(lines.iter().any(|l| l.contains("Theirs") && l.contains("Work")), "{lines:?}");
}

/// What the owner was told stays with the mailbox until cleared, whatever is undone, and goes with
/// its account; what a file brings is bounded.
#[test]
fn what_was_said_is_kept_with_the_mailbox() {
    use crate::cmd::dav_account::{forget_said, keep_said, said_before};
    let (mut s, id) = session(false);
    s.run("account.edit", &json!({"id": id, "name": "Ada's"})).unwrap();
    s.dirty = false;
    for n in 0..70 {
        keep_said(&mut s, id, &[format!("line {n}"), "x".repeat(5_000)]);
    }
    assert!(s.dirty);
    s.run("edit.undo", &json!({})).unwrap();
    let kept = said_before(&s);
    assert_eq!((kept.len(), kept[0].1.len(), kept[0].1[58].as_str(), kept[0].1[59].len()), (1, 60, "line 69", 1_000));
    let read: mailcraft_model::Mailbox = serde_json::from_value(serde_json::to_value(&s.mailbox).unwrap()).unwrap();
    assert_eq!(read.dav_said, s.mailbox.dav_said);
    s.mailbox.dav_said[0].lines = vec!["y".repeat(9_000); 500];
    assert_eq!((said_before(&s)[0].1.len(), said_before(&s)[0].1[0].len()), (60, 1_000));
    let mut without = s.mailbox.clone();
    assert!(without.remove_account(id).is_ok() && without.dav_said.is_empty());
    forget_said(&mut s);
    assert!(said_before(&s).is_empty());
}

/// The server's event can't be read any more, which is known from a read before: a change of it that
/// is refused has it read again all the same, and ends.
#[test]
fn a_change_of_an_event_known_to_be_unreadable_is_settled_by_the_next_read() {
    let (_dir, mut s, id, e) = filed("known-unreadable", "\"1\"");
    // (An answer without new tokens, so that nothing else says the mailbox changed.)
    let broken = || vec![read(vec![change("a.ics", "\"2\"", "no calendar")], false, false, "")];
    apply(&mut s, id, None, broken());
    assert_eq!(asked(&mut s, id).1, [format!("{COLLECTION}a.ics")], "not read again for nothing");
    s.run("calendar.edit", &json!({"id": e, "title": "Mine"})).unwrap();
    asked(&mut s, id);
    answered(&mut s, id, json!({"updated": [{"href": format!("{COLLECTION}a.ics"), "outcome": "conflict"}]}));
    assert_eq!(asked(&mut s, id), (String::new(), Vec::new()), "read, whatever is known of it");
    s.dirty = false;
    let answer = apply(&mut s, id, None, broken());
    assert!(s.dirty, "there is something to save");
    assert_eq!(answer["kept"], json!(["Theirs"]));
    copied(&s, "Mine", "Theirs");
}

/// A deletion given up because what the server has can't be read: the event is here again, as the
/// owner is told.
#[test]
fn a_deletion_given_up_brings_the_event_back() {
    let (_dir, mut s, id, e) = filed("deleted-unreadable", "");
    s.dav_seen.clear();
    crate::dav_raw::drop_all(&s.path.clone().unwrap(), id);
    crate::dav_raw::settle();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    asked(&mut s, id);
    let answer = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", "no calendar")], true, true, "t2")]);
    assert_eq!((answer["kept"].clone(), answer["copies"].clone()), (json!(["Theirs"]), json!([null])));
    let back: Vec<_> = s.mailbox.events.values().filter(|e| e.title == "Theirs").map(|e| e.origin.id.clone()).collect();
    assert_eq!((back, s.mailbox.event_changes.len()), (vec![format!("{COLLECTION}a.ics")], 0));
}

/// What the owner clears is saved by the next save, which looks at the mailbox's revision.
#[test]
fn clearing_what_was_said_is_a_change_of_the_mailbox() {
    let (mut s, id) = session(false);
    let before = s.rev();
    crate::cmd::dav_account::keep_said(&mut s, id, &["A line".to_string()]);
    let kept = s.rev();
    crate::cmd::dav_account::forget_said(&mut s);
    assert!(before < kept && kept < s.rev());
}

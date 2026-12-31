// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars both ways (#209 D5, D6) with the real parts together: the engine's jobs, the runner
//! and the strict stand-in server. What the owner changed never disappears without a copy, nothing goes
//! up without the account's own yes, and nothing on the server that was not seen is written over.

use std::path::PathBuf;

use mailcraft_dav::standin::StandIn;
use mailcraft_engine::Session;
use mailcraft_model::{DavAsk, Event, Id};
use mailcraft_net::dav::{Limits, run};
use serde_json::{Value, json};

const ORIGIN: &str = "https://dav.example.org";
const USER: &str = "owner@example.org";
const PASSWORD: &str = "test-only-not-a-secret";

struct Desk {
    s: Session,
    id: Id,
    server: StandIn,
    dir: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn dentist(title: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\nBEGIN:VEVENT\r\nUID:uid-a\r\nDTSTAMP:20261101T000000Z\r\nDTSTART:20261122T100000Z\r\nDTEND:20261122T110000Z\r\nSUMMARY:{title}\r\nX-KEPT:yes\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn desk(name: &str) -> Desk {
    let dir = std::env::temp_dir().join(format!("mailcraft-dav-calendars-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server = StandIn::new(ORIGIN, USER, PASSWORD).unwrap();
    server.add_calendar("work", "Work", false);
    server.put_directly("work", "a.ics", &dentist("Dentist")).unwrap();
    let mut s = Session::empty();
    s.switch_dav(None);
    s.clock.offset = Some(0);
    s.path = Some(dir.join("box.mailcraft"));
    let account = json!({"email": USER, "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    s.run("account.davSet", &json!({"id": id, "calendarHomes": [format!("{ORIGIN}/dav/cal/owner/")]})).unwrap();
    mailcraft_engine::cmd::dav_account::answer_sending(&mut s, id, Some(true), Some(true)).unwrap();
    let mut d = Desk { s, id, server, dir };
    d.sync();
    d
}

impl Desk {
    /// A few jobs, as the window runs them one after another; what they said.
    fn sync(&mut self) -> Vec<Value> {
        let mut said = Vec::new();
        for _ in 0..5 {
            self.s.clock.now = Some(self.s.now() + 3_600);
            let answer = self.s.run("sync.davRequest", &json!({"account": self.id, "relist": true})).unwrap();
            let ask: DavAsk = serde_json::from_value(answer["ask"].clone()).unwrap();
            let download = run(&ask, &|_| Some(PASSWORD.to_string()), &self.server, self.s.now(), &Limits::default());
            said.push(self.s.run("sync.applyDav", &json!({"result": download})).unwrap());
            assert!(self.server.violations().is_empty(), "{:?}", self.server.violations());
        }
        said
    }

    fn named(&self, title: &str) -> Vec<Event> {
        self.s.mailbox.events.values().filter(|e| e.title == title).map(|e| (**e).clone()).collect()
    }

    fn body(&self) -> String {
        self.server.body_of("work", "a.ics").unwrap_or_default()
    }

    fn edit(&mut self, title: &str) {
        let id = self.named("Dentist")[0].id;
        self.s.run("calendar.edit", &json!({"id": id, "title": title})).unwrap();
    }

    /// The owner's version is an event of its own, on no server, in a calendar of this computer.
    fn copy(&self, title: &str) {
        let found = self.named(title);
        assert_eq!(found.len(), 1, "{found:?}");
        let calendar = self.s.mailbox.calendar(found[0].calendar).unwrap();
        assert!(found[0].origin.id.is_empty() && calendar.origin.id.is_empty() && calendar.can_edit(), "{found:?}");
    }
}

fn kept(said: &[Value]) -> Vec<(String, Option<String>)> {
    let one = |v: &Value| -> Vec<(String, Option<String>)> {
        let copies = v["copies"].as_array().unwrap();
        let kept = v["kept"].as_array().unwrap();
        assert_eq!(copies.len(), kept.len());
        kept.iter().zip(copies).map(|(k, c)| (k.as_str().unwrap().to_string(), c.as_str().map(str::to_string))).collect()
    };
    said.iter().flat_map(one).collect()
}

#[test]
fn a_server_newly_set_up_takes_what_is_made_changed_and_deleted_here() {
    let mut d = desk("fine");
    d.edit("Dentist, moved");
    d.sync();
    assert!(d.body().contains("SUMMARY:Dentist\\, moved") && d.body().contains("X-KEPT:yes"), "{}", d.body());
    let calendar = d.named("Dentist, moved")[0].calendar;
    d.s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-11-23T12:00", "calendar": calendar})).unwrap();
    assert_eq!(mailcraft_engine::cmd::dav_sync::waiting(&d.s, d.id, None), (1, 0));
    // Changed twice before the server has answered once.
    let lunch = d.named("Lunch")[0].id;
    d.s.run("calendar.edit", &json!({"id": lunch, "title": "Late lunch"})).unwrap();
    d.sync();
    assert_eq!((d.server.count("work"), d.named("Late lunch").len()), (2, 1));
    d.s.run("calendar.edit", &json!({"id": lunch, "title": "Lunch"})).unwrap();
    d.sync();
    d.s.run("calendar.delete", &json!({"id": lunch})).unwrap();
    d.sync();
    assert_eq!(d.server.count("work"), 1);
    assert_eq!(mailcraft_engine::cmd::dav_sync::waiting(&d.s, d.id, None), (0, 0));
}

#[test]
fn a_change_the_server_does_not_take_is_kept_as_a_copy_and_theirs_is_not_written_over() {
    let mut d = desk("conflict");
    d.edit("Mine");
    d.server.put_directly("work", "a.ics", &dentist("Theirs")).unwrap();
    let said = d.sync();
    assert!(d.body().contains("SUMMARY:Theirs"), "{}", d.body());
    assert_eq!((d.server.count("work"), d.named("Theirs").len()), (1, 1));
    d.copy("Mine");
    let kept = kept(&said);
    assert!(kept.len() == 1 && kept[0].0 == "Dentist" && kept[0].1.is_some(), "{kept:?}");
    // And it stays so.
    d.sync();
    d.copy("Mine");
}

#[test]
fn a_change_of_an_event_deleted_there_is_kept_as_a_copy() {
    let mut d = desk("gone");
    d.edit("Mine");
    d.server.remove_directly("work", "a.ics");
    let said = d.sync();
    assert_eq!(d.server.count("work"), 0);
    d.copy("Mine");
    assert_eq!(kept(&said).len(), 1);
}

#[test]
fn nothing_goes_up_without_the_accounts_own_yes_and_what_waits_stays() {
    let mut d = desk("unticked");
    let before = d.server.writes();
    d.edit("Mine");
    mailcraft_engine::cmd::dav_account::answer_sending(&mut d.s, d.id, Some(false), None).unwrap();
    d.sync();
    assert_eq!((d.server.writes(), d.named("Mine").len()), (before, 1));
    assert_eq!(mailcraft_engine::cmd::dav_sync::waiting(&d.s, d.id, None), (1, 0));
    let mine = d.named("Mine")[0].id;
    let why = d.s.run("calendar.edit", &json!({"id": mine, "title": "Again"})).unwrap_err().to_string();
    assert!(why.contains("File › Info"), "{why}");
    // Read only, whatever the account says; and off.
    mailcraft_engine::cmd::dav_account::answer_sending(&mut d.s, d.id, Some(true), None).unwrap();
    for said in ["read", "0"] {
        d.s.switch_dav(Some(said));
        assert!(!d.s.sends_calendar_changes(d.id));
        assert!(d.s.run("calendar.edit", &json!({"id": mine, "title": "Again"})).is_err());
    }
    d.s.switch_dav(Some("read"));
    d.sync();
    assert_eq!(d.server.writes(), before);
    d.s.switch_dav(None);
    d.sync();
    assert!(d.body().contains("SUMMARY:Mine"));
}

#[test]
fn stopping_is_refused_while_a_change_waits_and_keeps_what_was_written() {
    let mut d = desk("stop");
    d.edit("Mine");
    for (command, params) in
        [("account.davOff", json!({"id": d.id})), ("account.davSet", json!({"id": d.id, "calendarHomes": ["https://other.example.org/cal/"]}))]
    {
        let why = d.s.run(command, &params).unwrap_err().to_string();
        assert!(why.contains("wait to be sent"), "{why}");
        assert!(d.s.mailbox.account(d.id).unwrap().dav.as_ref().unwrap().calendar_homes[0].starts_with(ORIGIN));
    }
    let said = d.s.run("account.davOff", &json!({"id": d.id, "discard": true})).unwrap();
    assert_eq!(said["lost"], json!(["Mine"]));
    d.copy("Mine");
    assert!(d.body().contains("SUMMARY:Dentist"));
}

/// The program stopped after the server took the change and before that it went was saved: what is
/// there is the owner's own change, no conflict.
#[test]
fn a_change_taken_before_a_crash_is_no_conflict() {
    let mut d = desk("crash");
    d.edit("Mine");
    let before = d.s.mailbox.event_changes.clone();
    let answer = d.s.run("sync.davRequest", &json!({"account": d.id})).unwrap();
    let ask: DavAsk = serde_json::from_value(answer["ask"].clone()).unwrap();
    run(&ask, &|_| Some(PASSWORD.to_string()), &d.server, d.s.now(), &Limits::default());
    assert!(d.body().contains("SUMMARY:Mine"));
    d.s.mailbox.event_changes = before;
    let said = d.sync();
    assert_eq!((kept(&said).len(), d.named("Mine").len(), d.s.mailbox.event_changes.len()), (0, 1, 0));
}

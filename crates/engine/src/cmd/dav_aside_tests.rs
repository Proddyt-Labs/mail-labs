// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A command that fails, or that is refused once it has run, leaves what is kept beside the mailbox
//! for calendar and contacts servers as it was (#3411): a change the owner made still goes up.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mailcraft_model::{
    Account, DavAsk, DavCalendar, DavChange, DavDownload, DavListing, DavPutOver, DavRead, DavReadState, DavUpdate, DavUpdated, FolderKind, Id,
    Mailbox, Message,
};
use serde_json::{Value, json};

use crate::agent::Class;
use crate::{CmdError, CommandSpec, Registry, Session};

/// Two calendars, each in a home of its own, and an address book.
const WORK: &str = "https://dav.example.org/cal/ada/work/";
const CLUB: &str = "https://dav.example.org/cal/club/shared/";
const BOOK: &str = "https://dav.example.org/card/ada/book/";

/// The home a collection is in.
fn home(collection: &str) -> &str {
    collection.trim_end_matches('/').rsplit_once('/').map(|(home, _)| home).unwrap()
}

fn event(title: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{title}\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

const CARD: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:a\r\nFN:Grace\r\nEND:VCARD\r\n";

/// A mailbox kept in a file, whose account has an event in each calendar and a contact.
struct Desk {
    s: Session,
    account: Id,
    dir: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn desk(name: &str) -> Desk {
    let dir = std::env::temp_dir().join(format!("mailcraft-dav-aside-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    s.path = Some(dir.join("mailbox.mailcraft"));
    let mut add = |email: &str| {
        let servers = json!({"email": email, "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
        s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap()
    };
    let account = add("ada@example.org");
    add("grace@example.org");
    let mut d = Desk { s, account, dir };
    let homes = json!({"id": account, "calendarHomes": [home(WORK), home(CLUB)], "contactHomes": [home(BOOK)]});
    d.s.run("account.davSet", &homes).unwrap();
    crate::cmd::dav_account::answer_sending(&mut d.s, account, Some(true), Some(true)).unwrap();
    d.read(&[(WORK, "\"1\"", &event("Work")), (CLUB, "\"1\"", &event("Club"))]);
    d.read(&[(BOOK, "\"1\"", CARD)]);
    d.s.dirty = false;
    assert!(d.has(WORK) && d.has(CLUB) && d.has(BOOK), "fixture: the documents are kept");
    assert!(d.s.mailbox.events.len() == 2 && d.s.mailbox.contacts.len() == 1);
    d
}

/// The one resource of each collection here.
fn one(collection: &str) -> String {
    format!("{collection}a")
}

impl Desk {
    /// The server's answer to what was asked last, whose other parts `with` fills in.
    fn answer(&mut self, contacts: bool, with: impl FnOnce(&mut DavDownload)) -> Result<Value, CmdError> {
        let a = self.s.mailbox.account(self.account).unwrap();
        let mut download = DavDownload {
            account: self.account,
            email: a.email.clone(),
            server: a.dav.as_ref().unwrap().identity(&a.email),
            generation: self.s.dav_generation.get(&self.account).copied().unwrap_or(0),
            contacts,
            ..Default::default()
        };
        with(&mut download);
        self.s.run("sync.applyDav", &json!({"result": download}))
    }

    /// Reads the one resource of each of these collections in: its ETag and its document.
    fn read(&mut self, of: &[(&str, &str, &str)]) {
        let contacts = of.iter().any(|(collection, ..)| *collection == BOOK);
        let calendars = of.iter().map(|(href, ..)| DavCalendar { href: (*href).into(), name: (*href).into(), ..Default::default() }).collect();
        let collections = of
            .iter()
            .map(|(collection, etag, raw)| DavRead {
                href: (*collection).into(),
                state: DavReadState::Read,
                complete: true,
                sync_token: "t".into(),
                ctag: "c".into(),
                changes: vec![DavChange { href: one(collection), etag: (*etag).into(), raw: Some((*raw).into()), gone: false }],
                members: None,
            })
            .collect();
        self.answer(contacts, |download| {
            download.listing = Some(DavListing { calendars, complete: false, capped: false });
            download.collections = collections;
        })
        .unwrap();
    }

    fn ask(&mut self) -> DavAsk {
        serde_json::from_value(self.s.run("sync.davRequest", &json!({"account": self.account})).unwrap()["ask"].clone()).unwrap()
    }

    /// The changes that go up now.
    fn updates(&mut self) -> Vec<DavUpdate> {
        self.ask().updates
    }

    /// The event of a calendar, by the title it was read in with.
    fn event(&self, collection: &str) -> Id {
        self.s.mailbox.events.values().find(|e| e.origin.id.starts_with(collection)).unwrap().id
    }

    fn retitle(&mut self, id: Id, title: &str) {
        self.s.run("calendar.edit", &json!({"id": id, "title": title})).unwrap();
    }

    /// Whether the collection's document is kept beside the mailbox.
    fn has(&self, collection: &str) -> bool {
        crate::dav_raw::settle();
        let file = self.dir.join("mailbox.mailcraft");
        if collection == BOOK {
            crate::dav_cards::Cards::open(&file, self.account).has(&one(collection))
        } else {
            crate::dav_raw::has(&file, self.account, &one(collection), "")
        }
    }

    /// Runs a command as an agent that may do all but send, while the owner changes `changing`:
    /// it is refused once it has run, and the mailbox is as it was.
    fn refused(&mut self, id: &str, params: &Value, changing: &[Id]) {
        let was = self.s.mailbox.clone();
        self.s.owner_changing = changing.to_vec();
        self.s.agent = Some(Class::ALL.iter().copied().filter(|c| *c != Class::Send).collect());
        let refused = self.s.run(id, params).unwrap_err().to_string();
        self.s.agent = None;
        self.s.owner_changing.clear();
        assert!(refused.contains("nothing was changed"), "{id}: {refused}");
        assert!(self.s.mailbox == was, "{id}");
    }
}

/// A mailbox an agent may not bring in: a message waits in its Outbox.
fn with_mail_waiting() -> Mailbox {
    let mut mailbox = Mailbox::default();
    let account = mailbox.add_account(Account { email: "eve@example.org".into(), ..Default::default() });
    let outbox = mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    mailbox.add_message(Message { account, folder: outbox, ..Default::default() }).unwrap();
    mailbox
}

/// `file.open` of that mailbox, handed over as bytes and from a file of its own.
fn opens(dir: &Path) -> [Value; 2] {
    let mailbox = with_mail_waiting();
    let other = dir.join("other.mailcraft");
    crate::store::save(&other, &mailbox).unwrap();
    let data = mailcraft_charset::base64::STANDARD.encode(crate::io::write_mailbox(&mailbox).unwrap());
    [json!({"name": "other.mailcraft", "data": data}), json!({"path": other})]
}

#[test]
fn a_change_made_while_the_last_one_was_out_goes_up_after_a_refused_file_open() {
    let mut d = desk("open");
    for open in opens(&d.dir) {
        let id = d.event(WORK);
        d.retitle(id, "First");
        let up = d.updates();
        assert!(up.len() == 1 && up[0].body.contains("SUMMARY:First"), "{up:?}");
        d.retitle(id, "Second");
        d.refused("file.open", &open, &[]);
        assert_eq!(d.s.path, Some(d.dir.join("mailbox.mailcraft")), "the mailbox is still kept in its own file");
        assert!(d.s.dirty, "which hasn't the second change yet");
        // The server took the first change; the second waits, and goes up over it.
        d.answer(false, |download| download.updated = vec![DavUpdated { href: one(WORK), outcome: DavPutOver::Done }]).unwrap();
        d.read(&[(WORK, "\"2\"", &up[0].body)]);
        assert_eq!(d.s.mailbox.event(id).unwrap().title, "Second", "the server's version isn't put over it");
        let next = d.updates();
        assert_eq!(next.len(), 1, "{next:?}");
        assert!(next[0].body.contains("SUMMARY:Second") && next[0].etag == "\"2\"", "{next:?}");
        // (Taken too: the next way starts from what the server has.)
        d.answer(false, |download| download.updated = vec![DavUpdated { href: one(WORK), outcome: DavPutOver::Done }]).unwrap();
        d.read(&[(WORK, "\"3\"", &next[0].body)]);
        assert!(d.s.mailbox.event_changes.is_empty());
    }
}

/// The same record says what a deletion made meanwhile is to go over (`taken_back`).
#[test]
fn an_event_deleted_while_its_change_was_out_is_deleted_there_after_a_refused_file_open() {
    let mut d = desk("open-deleted");
    let [open, _] = opens(&d.dir);
    let id = d.event(WORK);
    d.retitle(id, "First");
    let up = d.updates();
    d.s.run("calendar.delete", &json!({"id": id})).unwrap();
    d.refused("file.open", &open, &[]);
    d.answer(false, |download| download.updated = vec![DavUpdated { href: one(WORK), outcome: DavPutOver::Done }]).unwrap();
    // The server shows what it took: that is what was deleted here, so it goes there too.
    d.read(&[(WORK, "\"2\"", &up[0].body)]);
    assert!(d.s.mailbox.event(id).is_none() && d.s.mailbox.events.len() == 1, "it doesn't come back");
    let gone = d.ask().deletes;
    assert_eq!(gone.iter().map(|g| (g.href.as_str(), g.etag.as_str())).collect::<Vec<_>>(), [(one(WORK).as_str(), "\"2\"")]);
}

/// Every command that lets go of an account's servers, or of one of them, refused because the owner
/// is changing one of its events.
#[test]
fn a_refused_change_of_the_account_keeps_the_documents_a_waiting_change_goes_up_in() {
    let mut d = desk("account");
    let (work, club) = (d.event(WORK), d.event(CLUB));
    d.retitle(work, "First");
    d.retitle(club, "Third");
    let sent = d.updates();
    assert_eq!(sent.len(), 2);
    d.retitle(work, "Second");
    let generation = d.s.dav_generation.clone();
    for (id, params) in [
        ("account.remove", json!({"id": d.account})),
        ("account.davOff", json!({"id": d.account, "discard": true})),
        ("account.davSet", json!({"id": d.account, "calendarHomes": [home(WORK)], "contactHomes": [], "discard": true})),
    ] {
        d.refused(id, &params, &[club]);
        assert!(d.has(WORK) && d.has(CLUB) && d.has(BOOK), "{id}");
        assert_eq!(d.s.dav_generation, generation, "{id}: the answer to what is out is taken in");
    }
    let took = |collection: &str| DavUpdated { href: one(collection), outcome: DavPutOver::Done };
    let said = d.answer(false, |download| download.updated = vec![took(WORK), took(CLUB)]).unwrap();
    assert_eq!(said["kept"], json!([]), "none is given up: {said}");
    let body = |of: &str| sent.iter().find(|u| u.href == one(of)).unwrap().body.clone();
    d.read(&[(WORK, "\"2\"", &body(WORK)), (CLUB, "\"2\"", &body(CLUB))]);
    let next = d.updates();
    assert!(next.len() == 1 && next[0].href == one(WORK) && next[0].body.contains("SUMMARY:Second"), "{next:?}");
}

/// One that goes through lets go of what it always did.
#[test]
fn a_change_of_the_account_that_goes_through_lets_go_of_the_documents() {
    let mut d = desk("through");
    d.s.run("account.davSet", &json!({"id": d.account, "calendarHomes": [home(WORK)]})).unwrap();
    assert!(d.has(WORK) && !d.has(CLUB) && d.has(BOOK), "one calendar home less");
    d.s.run("account.davSet", &json!({"id": d.account, "contactHomes": []})).unwrap();
    assert!(d.has(WORK) && !d.has(BOOK), "no address books");
    d.s.run("account.remove", &json!({"id": d.account})).unwrap();
    assert!(!d.has(WORK));
    let mut d = desk("through-off");
    d.s.run("account.davOff", &json!({"id": d.account})).unwrap();
    assert!(!d.has(WORK) && !d.has(CLUB) && !d.has(BOOK));
}

/// What the owner is yet to hear of contacts that couldn't be sent, and a contact's own card kept
/// for making it again, aren't lost either.
#[test]
fn a_refused_file_open_keeps_what_is_remembered_of_the_contacts_server() {
    let mut d = desk("contacts");
    let [open, _] = opens(&d.dir);
    d.s.dav_contacts.say.push("A contact couldn't be sent.".into());
    d.s.dav_contacts.old.fill();
    let was = format!("{:?}", d.s.dav_contacts);
    d.refused("file.open", &open, &[]);
    assert_eq!(format!("{:?}", d.s.dav_contacts), was);
    // The owner's own, which stands, starts with none of it.
    d.s.run("file.open", &open).unwrap();
    assert!(d.s.dav_contacts.say.is_empty());
}

/// Runs `account.remove` inside itself, and then fails when it is told to.
fn removes_inside(s: &mut Session, v: &Value) -> crate::CmdResult {
    s.run("account.remove", v)?;
    if v["fails"] == json!(true) { Err(CmdError::Failed("asked to".into())) } else { Ok(json!({})) }
}

/// A command run inside another isn't done until the outer one is.
#[test]
fn what_an_inner_command_let_go_of_stays_when_the_outer_one_fails() {
    let mut d = desk("inside");
    let mut specs = crate::cmd::registry().all().to_vec();
    specs.push(CommandSpec::new("test.removesInside", "Removes Inside", "Test", removes_inside));
    d.s.registry = Arc::new(Registry::new(specs));
    let id = d.event(WORK);
    d.retitle(id, "First");
    let generation = d.s.dav_generation.clone();
    let outer = |fails: bool| json!({"id": d.account, "fails": fails});
    let (fails, goes) = (outer(true), outer(false));
    assert!(d.s.run("test.removesInside", &fails).is_err());
    assert!(d.has(WORK) && d.has(CLUB) && d.has(BOOK));
    assert_eq!(d.s.dav_generation, generation);
    assert_eq!(d.updates().len(), 1);
    d.s.run("test.removesInside", &goes).unwrap();
    assert!(!d.has(WORK) && !d.has(CLUB) && !d.has(BOOK));
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Items an earlier version read with a `\r` at the end of their lines are put right when the
//! mailbox is opened, and nothing goes to a server for it (#3439).

use mailcraft_model::{DavAsk, DavCalendar, DavChange, DavDownload, DavListing, DavRead, DavReadState, Id};
use serde_json::{Value, json};

use crate::Session;
use crate::cmd::file::after_opening;

const BOOK: &str = "https://dav.example.org/card/ada/people/";
const WORK: &str = "https://dav.example.org/cal/ada/work/";
const CARD: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:bea\r\nFN:Bea Lund\r\nTITLE:Head\\r\\nof stores\r\nADR;TYPE=WORK:;;1 Mill Lane\\r\\nYard;Riverton;;;\r\nTEL;TYPE=WORK:+1 555 010 0143\r\nNOTE:Rings twice\\r\\nKeys in C:\\reports\\r\\nAsk for Ada\\r\\n\r\nEND:VCARD\r\n";
const PLAN: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:p\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nSUMMARY:Plan\r\nLOCATION:Room 2\\r\\nMill Lane\r\nDESCRIPTION:Bring slides\\r\\nand tea\\r\\n\r\nCATEGORIES:Work\\r\\n\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

struct Desk {
    s: Session,
    id: Id,
    dir: std::path::PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A mailbox in a file with one contact and one event of a server, as an earlier version read them.
fn desk(name: &str) -> Desk {
    let dir = std::env::temp_dir().join(format!("mailcraft-line-marks-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    s.path = Some(dir.join("box.mailcraft"));
    let account = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    let homes = json!({"id": id, "contactHomes": ["https://dav.example.org/card/ada/"], "calendarHomes": ["https://dav.example.org/cal/ada/"]});
    s.run("account.davSet", &homes).unwrap();
    crate::cmd::dav_account::answer_sending(&mut s, id, Some(true), Some(true)).unwrap();
    let mut d = Desk { s, id, dir };
    d.read(true, "\"1\"", CARD);
    d.read(false, "\"1\"", PLAN);
    let (c, e) = (d.contact(), d.event());
    let c = d.s.mailbox.contact_mut(c).unwrap();
    assert_eq!(c.notes, "Rings twice\nKeys in C:\\reports\nAsk for Ada");
    c.notes = "Rings twice\\r\nKeys in C:\\reports\\r\nAsk for Ada\\r".into();
    c.title = "Head\\r of stores".into();
    c.addresses[0].street = "1 Mill Lane\\r\nYard".into();
    let e = d.s.mailbox.event_mut(e).unwrap();
    assert_eq!(e.description, "Bring slides\nand tea\n");
    e.description = "Bring slides\\r\nand tea\\r\n".into();
    e.location = "Room 2\\r Mill Lane".into();
    e.categories = vec!["Work\\r".into()];
    d
}

impl Desk {
    fn read(&mut self, contacts: bool, etag: &str, raw: &str) -> Value {
        let (href, name) = if contacts { (BOOK, "bea.vcf") } else { (WORK, "p.ics") };
        let change = DavChange { href: format!("{href}{name}"), etag: etag.into(), raw: Some(raw.into()), gone: false };
        let read = DavRead {
            href: href.into(),
            state: DavReadState::Read,
            complete: true,
            sync_token: format!("t{etag}").replace('"', ""),
            members: Some(vec![change.href.clone()]),
            changes: vec![change],
            ..Default::default()
        };
        let listed = DavCalendar { href: href.into(), name: "One".into(), ..Default::default() };
        let listing = Some(DavListing { calendars: vec![listed], complete: true, capped: false });
        self.take_in(DavDownload { contacts, listing, collections: vec![read], ..Default::default() })
    }

    fn take_in(&mut self, download: DavDownload) -> Value {
        let a = self.s.mailbox.account(self.id).unwrap();
        let server = a.dav.as_ref().unwrap().identity(&a.email);
        let generation = self.s.dav_generation.get(&self.id).copied().unwrap_or(0);
        let download = DavDownload { account: self.id, email: "ada@example.org".into(), server, generation, ..download };
        self.s.run("sync.applyDav", &json!({"result": download})).unwrap()
    }

    fn contact(&self) -> Id {
        self.s.mailbox.contacts.values().find(|c| c.last == "Lund" || c.display_name.starts_with("Bea")).unwrap().id
    }

    fn event(&self) -> Id {
        self.s.mailbox.events.values().find(|e| e.origin.id.starts_with(WORK)).unwrap().id
    }

    fn ask(&mut self, contacts: bool) -> DavAsk {
        self.s.clock.now = Some(self.s.now() + 3_600);
        let answer = self.s.run("sync.davRequest", &json!({"contacts": contacts, "account": self.id})).unwrap();
        serde_json::from_value(answer["ask"].clone()).unwrap()
    }

    /// The mailbox is opened again, as it was saved.
    fn open(&mut self) {
        let (mailbox, path) = (self.s.mailbox.clone(), self.s.path.clone());
        self.s.replace_mailbox(mailbox, path);
        after_opening(&mut self.s);
    }
}

#[test]
fn what_is_here_is_put_right_at_opening_and_nothing_is_sent_for_it() {
    let mut d = desk("open");
    let before = d.s.mailbox.account(d.id).unwrap().dav.clone();
    d.open();
    assert!(d.s.dirty, "saved, so that it is done once");
    let c = d.s.mailbox.contact(d.contact()).unwrap().clone();
    assert_eq!((c.notes.as_str(), c.title.as_str()), ("Rings twice\nKeys in C:\\reports\nAsk for Ada", "Head of stores"));
    assert_eq!((c.addresses[0].street.as_str(), c.origin.change_key.as_str()), ("1 Mill Lane\nYard", "\"1\""));
    let e = d.s.mailbox.event(d.event()).unwrap().clone();
    assert_eq!((e.description.as_str(), e.location.as_str()), ("Bring slides\nand tea\n", "Room 2 Mill Lane"));
    assert_eq!((e.categories.clone(), e.origin.change_key.as_str()), (vec!["Work".to_string()], "\"1\""));
    assert!(d.s.mailbox.contact_changes.is_empty() && d.s.mailbox.event_changes.is_empty());
    assert_eq!(d.s.mailbox.account(d.id).unwrap().dav, before, "nor is anything read again");
    assert!(d.ask(true).writes.is_empty() && d.ask(false).updates.is_empty());
    // It is what a read of the same gives, and a second opening finds nothing to do.
    let again = [d.read(true, "\"1\"", CARD), d.read(false, "\"1\"", PLAN)];
    assert!(again.iter().all(|a| a["updated"] == 0), "{again:?}");
    d.s.dirty = false;
    d.open();
    assert!(!d.s.dirty);
}

#[test]
fn a_change_not_sent_yet_stays_the_change_it_was() {
    let mut d = desk("waits");
    let (c, e) = (d.contact(), d.event());
    // As an earlier version would have noted them: the server's copy has the marks too.
    d.s.run("people.edit", &json!({"id": c, "company": "Lund & Co"})).unwrap();
    d.s.run("calendar.edit", &json!({"id": e, "title": "Plan B"})).unwrap();
    d.open();
    let note = &d.s.mailbox.contact_changes[0];
    let base = note.base.as_deref().unwrap();
    let here = d.s.mailbox.contact(c).unwrap();
    assert_eq!((here.company.as_str(), &here.notes, base.title.as_str()), ("Lund & Co", &base.notes, "Head of stores"));
    assert_eq!(mailcraft_model::contact_sync::ContactField::changed(base, here), note.fields);
    let sent = d.ask(true).writes[0].raw.clone();
    assert!(sent.contains("ORG:Lund & Co") && CARD.lines().all(|l| sent.contains(l)), "{sent}");
    let base = d.s.mailbox.event_changes[0].base.clone().unwrap();
    let here = d.s.mailbox.event(e).unwrap();
    assert_eq!((here.title.as_str(), &here.description, base.location.as_str()), ("Plan B", &base.description, "Room 2 Mill Lane"));
    let sent = d.ask(false).updates[0].body.clone();
    assert!(sent.contains("SUMMARY:Plan B") && sent.contains("DESCRIPTION:Bring slides\\r\\nand tea\\r\\n\r\n"), "{sent}");
}

#[test]
fn a_change_of_a_text_with_marks_keeps_the_owners_words_and_loses_the_marks() {
    let mut d = desk("words");
    let (c, e) = (d.contact(), d.event());
    let notes = "Rings twice\\r\nKeys in C:\\reports\\r\nAsk for Ada\\r\nBack door";
    // (Edited as it was shown, which this version doesn't show any more: put in by hand.)
    d.s.run("people.edit", &json!({"id": c, "notes": "x"})).unwrap();
    d.s.mailbox.contact_mut(c).unwrap().notes = notes.into();
    d.s.run("calendar.edit", &json!({"id": e, "description": "x"})).unwrap();
    d.s.mailbox.event_mut(e).unwrap().description = "Bring slides\\r\nand cake\\r\n".into();
    d.open();
    assert_eq!(d.s.mailbox.contact(c).unwrap().notes, "Rings twice\nKeys in C:\\reports\nAsk for Ada\nBack door");
    let sent = d.ask(true).writes[0].raw.replace("\r\n ", "");
    assert!(sent.contains("NOTE:Rings twice\\nKeys in C:\\\\reports\\nAsk for Ada\\nBack door\r\n"), "{sent}");
    let sent = d.ask(false).updates[0].body.clone();
    assert!(sent.contains("DESCRIPTION:Bring slides\\nand cake\\n\r\n"), "{sent}");
}

/// The server took an edited text, marks and all, and its answer was lost: what was sent stays as it
/// was sent, so that the next read finds it there and what was changed after it still goes.
#[test]
fn what_was_sent_before_is_still_known_when_it_arrived() {
    let mut d = desk("lost");
    let e = d.event();
    d.s.run("calendar.edit", &json!({"id": e, "description": "x"})).unwrap();
    d.s.mailbox.event_mut(e).unwrap().description = "Bring slides\\r\nand cake\\r\n".into();
    let sent = d.ask(false).updates[0].body.clone();
    assert!(sent.contains("DESCRIPTION:Bring slides\\\\r\\nand cake\\\\r\\n\r\n"), "{sent}");
    d.s.run("calendar.edit", &json!({"id": e, "title": "Plan B"})).unwrap();
    d.open();
    let said = d.read(false, "\"2\"", &sent);
    assert_eq!(said["kept"], json!([]), "{said}");
    assert_eq!(d.s.mailbox.event(e).unwrap().title, "Plan B");
    let sent = d.ask(false).updates[0].body.clone();
    assert!(sent.contains("SUMMARY:Plan B") && sent.contains("DESCRIPTION:Bring slides\\nand cake\\n\r\n"), "{sent}");
}

#[test]
fn a_card_sent_before_is_still_known_when_it_arrived() {
    let mut d = desk("card");
    let c = d.contact();
    d.s.run("people.edit", &json!({"id": c, "notes": "x"})).unwrap();
    d.s.mailbox.contact_mut(c).unwrap().notes = "Rings twice\\r\nBack door\\r".into();
    // The city of the address that has marks, whose street goes as it is, and one beside it that
    // was given the same street, which goes as new text.
    d.s.mailbox.contact_mut(c).unwrap().addresses[0].city = "Lakeside".into();
    let more =
        mailcraft_model::PostalAddress { label: "home".into(), street: "1 Mill Lane\\r\nYard".into(), city: "Eastham".into(), ..Default::default() };
    d.s.mailbox.contact_mut(c).unwrap().addresses.push(more);
    d.s.mailbox.contact_changes[0].fields.insert(mailcraft_model::contact_sync::ContactField::Addresses);
    assert_eq!(d.ask(true).writes.len(), 1);
    // As an earlier version sent it and read it back: only the lines that changed were written.
    let note = "NOTE:Rings twice\\\\r\\nBack door\\\\r\r\nADR;TYPE=HOME:;;1 Mill Lane\\\\r\\nYard;Eastham;;;\r\nEND:VCARD\r\n";
    let raw = format!("{}{note}", CARD[..CARD.find("NOTE:").unwrap()].replace("Riverton", "Lakeside"));
    let there = super::super::dav_contacts::person_of(&DavChange { raw: Some(raw), ..Default::default() }).unwrap().0;
    let card = d.s.mailbox.contact_changes[0].unsure.as_deref_mut().unwrap().card.as_deref_mut().unwrap();
    card.title = "Head\\r of stores".into();
    assert_eq!(card.addresses[0].street, "1 Mill Lane\\r\nYard");
    d.open();
    let unsure = d.s.mailbox.contact_changes[0].unsure.clone().unwrap();
    let card = unsure.card.as_deref().unwrap();
    assert_eq!((&card.notes, &card.title, &card.addresses), (&there.notes, &there.title, &there.addresses));
    assert_eq!(unsure.sent.unwrap().notes, d.s.mailbox.contact(c).unwrap().notes, "not changed since");
}

/// `\r` as the server itself has it, in words, isn't taken for a mark in what the owner changed.
#[test]
fn a_change_keeps_what_only_looks_like_a_mark() {
    let mut d = desk("words-own");
    let (c, e) = (d.contact(), d.event());
    let (card, plan) = (CARD.replace("Rings twice", "Use \\\\r here"), PLAN.replace("Bring slides", "Use \\\\r here"));
    d.read(true, "\"2\"", &card);
    d.read(false, "\"2\"", &plan);
    d.s.mailbox.contact_mut(c).unwrap().notes = "Use \\r here\\r\nKeys in C:\\reports\\r\nAsk for Ada\\r".into();
    d.s.mailbox.event_mut(e).unwrap().description = "Use \\r here\\r\nand tea\\r\n".into();
    d.s.run("people.edit", &json!({"id": c, "notes": "x"})).unwrap();
    d.s.run("calendar.edit", &json!({"id": e, "description": "x"})).unwrap();
    d.s.mailbox.contact_mut(c).unwrap().notes = "Use \\r here!\\r\nKeys in C:\\reports\\r\nAsk for Ada\\r".into();
    d.s.mailbox.event_mut(e).unwrap().description = "Use \\r here!\\r\nand tea\\r\n".into();
    d.open();
    assert_eq!(d.s.mailbox.contact(c).unwrap().notes, "Use \\r here!\nKeys in C:\\reports\nAsk for Ada");
    assert_eq!(d.s.mailbox.event(e).unwrap().description, "Use \\r here!\nand tea\n");
}

#[test]
fn categories_the_owner_added_to_keep_no_marks() {
    let mut d = desk("categories");
    let e = d.event();
    d.s.run("calendar.edit", &json!({"id": e, "title": "Plan B"})).unwrap();
    d.s.mailbox.event_mut(e).unwrap().categories = vec!["Work\\r".into(), "Personal".into()];
    d.open();
    assert_eq!(d.s.mailbox.event(e).unwrap().categories, ["Work", "Personal"]);
}

/// Whoever took the marks out by hand while they were shown wrote what is shown now.
#[test]
fn marks_taken_out_by_hand_leave_nothing_to_send() {
    let mut d = desk("hand");
    let (c, e) = (d.contact(), d.event());
    d.s.run("people.edit", &json!({"id": c, "notes": "Rings twice\nKeys in C:\\reports\nAsk for Ada"})).unwrap();
    d.s.run("calendar.edit", &json!({"id": e, "description": "Bring slides\nand tea\n"})).unwrap();
    assert!(d.s.mailbox.contact_changes.len() == 1 && d.s.mailbox.event_changes.len() == 1);
    d.open();
    assert!(d.s.mailbox.contact_changes.is_empty() && d.s.mailbox.event_changes.is_empty());
    assert_eq!(d.s.mailbox.contact(c).unwrap().title, "Head of stores");
}

/// Taken by the server, and changed again before the next read brought the new ETag: that read
/// must find what the change was made on.
#[test]
fn a_change_that_waits_for_an_etag_is_not_given_up() {
    let mut d = desk("etag");
    let e = d.event();
    d.s.run("calendar.edit", &json!({"id": e, "title": "Plan B"})).unwrap();
    d.s.mailbox.event_changes[0].base.as_deref_mut().unwrap().origin.change_key.clear();
    d.s.mailbox.event_mut(e).unwrap().origin.change_key.clear();
    d.open();
    let said = d.read(false, "\"2\"", PLAN);
    assert_eq!(said["kept"], json!([]), "{said}");
    assert!(d.ask(false).updates[0].body.contains("SUMMARY:Plan B"));
}

#[test]
fn an_event_without_its_document_is_asked_for_again_and_a_contact_without_its_card_too() {
    let mut d = desk("none");
    let file = d.s.path.clone().unwrap();
    crate::dav_raw::drop_one(&file, d.id, &format!("{WORK}p.ics"));
    crate::dav_cards::sweep(&file, d.id, &Default::default());
    d.open();
    for contacts in [true, false] {
        let ask = d.ask(contacts);
        assert!(ask.collections[0].sync_token.is_empty() && ask.collections[0].known.is_empty(), "{ask:?}");
    }
    d.read(true, "\"1\"", CARD);
    d.read(false, "\"1\"", PLAN);
    assert_eq!(d.s.mailbox.contact(d.contact()).unwrap().title, "Head of stores");
    assert_eq!(d.s.mailbox.event(d.event()).unwrap().description, "Bring slides\nand tea\n");
}

/// A change made before the update goes up after it, also when the server's own version changed
/// meanwhile, where the events aren't read anew. Where they are (an older reader, whose next run
/// takes every ETag off: [`mailcraft_ical::READER`]) and for a change that waits for its ETag, the
/// server's version it was made on gives it one.
#[test]
fn a_change_that_waits_is_never_given_up_for_marks() {
    for (name, reader) in [("tagged", mailcraft_ical::READER), ("bare", mailcraft_ical::READER), ("older", 1)] {
        let etag = if name == "tagged" { "\"1\"" } else { "" };
        let mut d = desk(name);
        let e = d.event();
        d.s.run("calendar.edit", &json!({"id": e, "title": "Plan B"})).unwrap();
        if name == "bare" {
            d.s.mailbox.event_changes[0].base.as_deref_mut().unwrap().origin.change_key.clear();
            d.s.mailbox.event_mut(e).unwrap().origin.change_key.clear();
            crate::dav_raw::drop_one(&d.s.path.clone().unwrap(), d.id, &format!("{WORK}p.ics"));
        }
        d.s.mailbox.account_mut(d.id).unwrap().dav.as_mut().unwrap().reader = reader;
        d.open();
        let base = |d: &Desk| d.s.mailbox.event_changes[0].base.clone().unwrap();
        // A run that brings nothing new.
        d.take_in(DavDownload::default());
        assert_eq!(base(&d).origin.change_key, etag, "{name}");
        if etag.is_empty() {
            let said = d.read(false, "\"1\"", PLAN);
            assert_eq!(said["kept"], json!([]), "{name}: {said}");
        }
        assert_eq!((base(&d).description.as_str(), base(&d).origin.change_key.as_str()), ("Bring slides\nand tea\n", "\"1\""), "{name}");
        assert!(d.ask(false).updates[0].body.contains("SUMMARY:Plan B"), "{name}");
        assert_eq!(d.s.mailbox.event(e).unwrap().description, "Bring slides\nand tea\n", "{name}");
        // Changed on the server as well: its answer decides, so the change goes with its ETag.
        let said = d.read(false, "\"2\"", &PLAN.replace("SUMMARY:Plan", "SUMMARY:Theirs"));
        assert_eq!((&said["kept"], d.s.mailbox.event(e).unwrap().title.as_str()), (&json!([]), "Plan B"), "{name}: {said}");
        assert_eq!(base(&d).origin.change_key, "\"1\"", "{name}");
    }
}

/// A line break the server's side took out or added is a change of theirs, not a mark: a change that
/// waits for its ETag wasn't made on that version, so the owner is told, and nothing goes over it.
#[test]
fn a_line_break_changed_on_the_server_is_no_mark() {
    let slides = "Bring slides\\r\nand tea\\r\n";
    let changed = [
        (slides, "Bring slides and tea\\r\\n"),
        (slides, "Bring slides\\r\\n\\r\\nand tea\\r\\n"),
        (slides, "Bring slidesand tea\\r\\n"),
        // An empty line at the start, and one at the end.
        ("\\r\nBring slides", "Bring slides"),
        ("Bring slides\\r\n\\r\n", "Bring slides\\r\\n"),
    ];
    for (n, (was, theirs)) in changed.into_iter().enumerate() {
        let mut d = desk(&format!("breaks-{n}"));
        let e = d.event();
        d.s.mailbox.event_mut(e).unwrap().description = was.into();
        d.s.run("calendar.edit", &json!({"id": e, "title": "Plan B"})).unwrap();
        d.s.mailbox.event_changes[0].base.as_deref_mut().unwrap().origin.change_key.clear();
        d.s.mailbox.event_mut(e).unwrap().origin.change_key.clear();
        crate::dav_raw::drop_one(&d.s.path.clone().unwrap(), d.id, &format!("{WORK}p.ics"));
        d.open();
        let from = PLAN.lines().find(|l| l.starts_with("DESCRIPTION:")).unwrap();
        let said = d.read(false, "\"2\"", &PLAN.replace(from, &format!("DESCRIPTION:{theirs}")));
        assert_eq!((&said["kept"], d.s.mailbox.event_changes.len()), (&json!(["Plan"]), 0), "{theirs}: {said}");
        assert_eq!(d.s.mailbox.event(e).unwrap().title, "Plan", "{theirs}");
    }
}

#[test]
fn a_mark_is_told_by_where_it_stands() {
    let marks = [
        ("a\\r\nb\\r\n", "a\nb\n"),
        ("a\\r\n\\r\nb", "a\n\nb"),
        // One line, its words parted by one space.
        ("a\\r \\r b\\r", "a b"),
        // An empty line between two of them leaves its space where the text keeps those (#3439).
        ("a\\r \\r b\\r", "a  b"),
        ("Head\\r \\r of stores", "Head  of stores"),
        ("in C:\\r\\r\nb", "in C:\\r\nb"),
    ];
    for (was, now) in marks {
        assert!(super::only_marks(was, now) && super::only_marks_in_card(was, now), "{was:?} {now:?}");
    }
    // White space at the ends of a contact's texts goes, which a mark there had kept; not of an event's.
    let ends = [
        ("a\\r\n\\r", "a"),
        ("\\r\na", "a"),
        ("\\r\n  a", "a"),
        ("\\r\n \n\\r\n a\\r\nb ", "a\nb "),
        ("a  \n\\r", "a"),
        ("\\r\n\\r", ""),
        ("a  \\r", "a"),
        ("\\r  Head of stores", "Head of stores"),
        ("\\r \\r Head\\r \\r of stores", "Head  of stores"),
        ("a\\r\nb  \\r", "a\nb"),
        // One of the card's own, at the end or the start of it, stays.
        ("Use \\r\\r\n\\r", "Use \\r"),
        ("\\r\n\\r b", "\\r b"),
    ];
    for (was, now) in ends {
        assert!(super::only_marks_in_card(was, now) && !super::only_marks(was, now), "{was:?} {now:?}");
    }
    let others = [
        ("a\\r\nb", "ab"),
        ("a\\r\nb", "a b"),
        ("a\\r\nb", "a\n\nb"),
        ("a\\r\nb\\r\n", "a\nb"),
        ("a\\r b", "ab"),
        ("a\\rb\nc", "ab\nc"),
        ("a\\r\nb", "a\\r\nb"),
        ("a\nb", "a b"),
        ("a\\r\nb", "a\nc"),
    ];
    for (was, now) in others {
        assert!(!super::only_marks(was, now) && !super::only_marks_in_card(was, now), "{was:?} {now:?}");
    }
}

/// What was typed here, and what other servers and this computer keep, is nobody's fault to mend.
#[test]
fn other_items_stay_as_they_are() {
    let mut d = desk("others");
    let own = d.s.run("people.new", &json!({"first": "Cleo", "notes": "D:\\r\nE:\\r"})).unwrap()["id"].as_u64().unwrap();
    let mine = d.s.run("calendar.new", &json!({"title": "Mine", "start": "2026-11-05T09:00", "description": "D:\\r\nE:"})).unwrap();
    let mine = mine["id"].as_u64().unwrap();
    // One of the server's that differs from its card in more than marks.
    let c = d.contact();
    d.s.mailbox.contact_mut(c).unwrap().notes = "Other\\r\nwords".into();
    d.open();
    assert_eq!(d.s.mailbox.contact(own).unwrap().notes, "D:\\r\nE:\\r");
    assert_eq!(d.s.mailbox.event(mine).unwrap().description, "D:\\r\nE:");
    assert_eq!(d.s.mailbox.contact(c).unwrap().notes, "Other\\r\nwords");
}

/// Once, whether or not a text of it has a `\r` of its own: a calendar read as it is read now is
/// asked for as ever at every opening after.
#[test]
fn a_subscribed_calendar_is_fetched_once_more_whatever_its_server_says() {
    let mut s = Session::empty();
    let id = s.run("calendar.subscribe", &json!({"address": "https://a.example.org/x.ics"})).unwrap()["id"].as_u64().unwrap();
    let plan = PLAN.replace("VERSION:2.0", "VERSION:2.0\r\nX-WR-CALNAME:Club\\r\\nfixtures").replace("SUMMARY:", "SUMMARY:C:\\\\reports ");
    let read = |s: &mut Session| {
        s.run("sync.applySubscription", &json!({"calendar": id, "outcome": {"kind": "changed", "text": plan, "etag": "\"1\""}})).unwrap();
    };
    let asks = |s: &mut Session| {
        after_opening(s);
        s.run("sync.subscriptionRequest", &json!({"all": true})).unwrap()["requests"][0]["etag"].clone()
    };
    read(&mut s);
    assert_eq!(s.mailbox.calendar(id).unwrap().name, "Club fixtures");
    let e = s.mailbox.events.values().find(|e| e.calendar == id).unwrap().clone();
    assert_eq!(e.description, "Bring slides\nand tea\n");
    assert!(e.title.contains("C:\\reports"), "{}", e.title);
    // As the version before read it.
    s.mailbox.calendars.iter_mut().find(|c| c.id == id).unwrap().subscription.as_mut().unwrap().reader = 1;
    assert_eq!(asks(&mut s), "");
    read(&mut s);
    assert_eq!((asks(&mut s), asks(&mut s)), (json!("\"1\""), json!("\"1\"")));
}

#[test]
fn a_path_in_a_calendars_name_stays() {
    let mut s = Session::empty();
    let id = s.run("calendar.subscribe", &json!({"address": "https://a.example.org/x.ics"})).unwrap()["id"].as_u64().unwrap();
    let plan = PLAN.replace("VERSION:2.0", "VERSION:2.0\r\nX-WR-CALNAME:C:\\reports");
    s.run("sync.applySubscription", &json!({"calendar": id, "outcome": {"kind": "changed", "text": plan, "etag": "\"1\""}})).unwrap();
    assert_eq!(s.mailbox.calendar(id).unwrap().name, "C:\\reports");
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Answering a meeting on a calendar server (#209): what is asked of the owner first, what goes to
//! the server, and that no answer is given twice, mailed as well, or lost without a word. (With a
//! server in the process: `apps/mailcraft-cli/tests/dav_answers.rs`.)

use mailcraft_model::{
    Address, Attachment, DavAsk, DavCalendar, DavChange, DavDownload, DavListing, DavProblem, DavPutOver, DavRead, DavReadState, DavUpdated, Event,
    FolderKind, Id, Message, Response, ShowAs,
};
use serde_json::{Value, json};

use crate::Session;

const COLLECTION: &str = "https://dav.example.org/cal/ada/work/";

/// A folder of a test's own, gone with it.
struct Kept(std::path::PathBuf);

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn href() -> String {
    format!("{COLLECTION}m.ics")
}

/// Bo's meeting, where Ada's line is `mine`.
fn meeting(mine: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:m1\r\nDTSTART:20261120T100000Z\r\nDTEND:20261120T110000Z\r\nSUMMARY:Review\r\n\
ORGANIZER:mailto:bo@example.org\r\n{mine}\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:cy@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn said(partstat: &str) -> String {
    meeting(&format!("ATTENDEE;PARTSTAT={partstat};RSVP=TRUE:mailto:ada@example.org"))
}

/// A weekly series of Bo's with one day changed.
fn series(whole: &str, day: &str) -> String {
    let part = |lines: &str, stat: &str, title: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:s1\r\n{lines}\r\nDURATION:PT1H\r\nSUMMARY:{title}\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT={stat}:mailto:ada@example.org\r\nEND:VEVENT\r\n"
        )
    };
    let master = part("DTSTART:20261102T100000Z\r\nRRULE:FREQ=WEEKLY;COUNT=6", whole, "Weekly");
    let moved = part("RECURRENCE-ID:20261109T100000Z\r\nDTSTART:20261110T100000Z", day, "Moved");
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{master}{moved}END:VCALENDAR\r\n")
}

fn change(etag: &str, raw: &str) -> DavChange {
    DavChange { href: href(), etag: etag.into(), raw: Some(raw.into()), gone: false }
}

fn listing(schedules: Option<bool>) -> DavListing {
    let work = DavCalendar { href: COLLECTION.into(), name: "Work".into(), read_only: false, schedules, ..Default::default() };
    DavListing { calendars: vec![work], complete: true, capped: false }
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refusal(s: &mut Session, id: &str, params: Value) -> String {
    s.run(id, &params).expect_err(&format!("{id} {params} is refused")).to_string()
}

/// A run's end: what the server made of the answers, and what was read.
fn apply(s: &mut Session, account: Id, listing: Option<DavListing>, answered: Option<DavPutOver>, changes: Vec<DavChange>) -> Value {
    apply_in(s, account, COLLECTION, listing, answered, changes)
}

/// The same of the calendar `home`.
fn apply_in(s: &mut Session, account: Id, home: &str, listing: Option<DavListing>, answered: Option<DavPutOver>, changes: Vec<DavChange>) -> Value {
    let a = s.mailbox.account(account).unwrap();
    let (server, email) = (a.dav.as_ref().unwrap().identity(&a.email), a.email.clone());
    let read = DavRead { href: home.into(), state: DavReadState::Read, complete: true, sync_token: "t".into(), changes, ..Default::default() };
    let download = DavDownload {
        account,
        email,
        server,
        generation: s.dav_generation.get(&account).copied().unwrap_or(0),
        listing,
        collections: vec![read],
        answered: answered.map(|outcome| DavUpdated { href: format!("{home}m.ics"), outcome }).into_iter().collect(),
        ..Default::default()
    };
    run(s, "sync.applyDav", json!({"result": download}))
}

fn ask(s: &mut Session, account: Id) -> DavAsk {
    serde_json::from_value(run(s, "sync.davRequest", json!({"account": account}))["ask"].clone()).unwrap()
}

/// Ada's mailbox with the account's calendar read from a server that tells organizers the
/// answers, and `doc` in it under the ETag "1".
fn with(doc: &str) -> (Session, Id, Kept) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mc-dav-answers-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    // Sunday 2026-11-01, noon.
    s.clock.now = Some(1_793_534_400);
    s.path = Some(dir.join("mailbox.mailcraft"));
    let params = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let account = run(&mut s, "account.add", params)["id"].as_u64().unwrap();
    run(&mut s, "account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/ada/"]}));
    sends(&mut s, account, true);
    apply(&mut s, account, Some(listing(Some(true))), None, vec![change("\"1\"", doc)]);
    (s, account, Kept(dir))
}

/// The owner's answer to whether changes in the account's calendars go to its server.
fn sends(s: &mut Session, account: Id, yes: bool) {
    crate::cmd::dav_account::answer_sending(s, account, Some(yes), None).unwrap();
}

fn titled(s: &Session, title: &str) -> Event {
    s.mailbox.events.values().find(|e| e.title == title).map(|e| Event::clone(e)).unwrap_or_else(|| panic!("no event {title}"))
}

fn answer_of(s: &Session, title: &str) -> Response {
    titled(s, title).attendees.iter().find(|a| a.address.email == "ada@example.org").unwrap().response
}

fn accept(s: &mut Session, title: &str) -> Value {
    let id = titled(s, title).id;
    run(s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}))
}

fn outbox(s: &Session) -> usize {
    s.mailbox.messages.values().filter(|m| s.mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Outbox)).count()
}

#[test]
fn an_answer_goes_once_and_is_through_when_the_server_shows_it() {
    for (code, word, response) in
        [("accept", "ACCEPTED", Response::Accepted), ("tentative", "TENTATIVE", Response::Tentative), ("decline", "DECLINED", Response::Declined)]
    {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        let id = titled(&s, "Review").id;
        let told = run(&mut s, "calendar.respond", json!({"id": id, "response": code, "send": true}));
        assert_eq!(told, json!({"id": id, "response": response, "sent": true}));
        // (A declined meeting stays, as it does on the server; how it shows there is untouched.)
        assert_eq!((answer_of(&s, "Review"), titled(&s, "Review").show_as), (response, ShowAs::Busy));
        let going = ask(&mut s, account).answers;
        assert_eq!(going.len(), 1);
        assert_eq!((going[0].href.as_str(), going[0].etag.as_str(), going[0].body.as_str()), (href().as_str(), "\"1\"", said(word).as_str()));
        // The put's own word is not enough: until the meeting is read, nothing is given again.
        let took = apply(&mut s, account, None, Some(DavPutOver::Done), vec![]);
        assert_eq!(took["unanswered"], json!([]));
        let next = ask(&mut s, account);
        assert!(next.answers.is_empty());
        assert!(next.collections[0].known.is_empty() && next.collections[0].sync_token.is_empty(), "the meeting is read again");
        // (The server adds what it made of the sending.)
        let shown = said(word).replace("RSVP=TRUE", "SCHEDULE-STATUS=\"2.0\"");
        let took = apply(&mut s, account, None, None, vec![change("\"2\"", &shown)]);
        assert_eq!((took["sent"].clone(), took["unanswered"].clone()), (json!(1), json!([])));
        assert!(s.mailbox.event_changes.is_empty());
        assert_eq!((answer_of(&s, "Review"), titled(&s, "Review").origin.change_key.as_str()), (response, "\"2\""));
        assert!(ask(&mut s, account).answers.is_empty());
        assert_eq!(outbox(&s), 0, "the server tells the organizer: nothing is mailed");
    }
}

#[test]
fn nothing_goes_without_the_owners_yes_and_what_the_server_cant_do_is_refused() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let id = titled(&s, "Review").id;
    for (more, words) in [
        (json!({}), "\"send\": true"),
        (json!({"send": false}), "\"send\": true"),
        (json!({"send": true, "comment": "Late"}), "without a note"),
        (json!({"send": true, "propose": {"start": "2026-11-21T10:00", "end": "2026-11-21T11:00"}}), "can't be proposed"),
    ] {
        let mut params = json!({"id": id, "response": "tentative"});
        params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        assert!(refusal(&mut s, "calendar.respond", params.clone()).contains(words), "{params}");
    }
    assert!(s.mailbox.event_changes.is_empty() && ask(&mut s, account).answers.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::None);
    // Every other change of the meeting stays refused.
    for (command, params) in [
        ("calendar.edit", json!({"id": id, "title": "Mine", "send": true})),
        ("calendar.move", json!({"id": id, "start": "2026-11-21T10:00", "send": true})),
        ("calendar.delete", json!({"id": id, "send": true})),
        ("calendar.delete", json!({"id": id, "decline": true, "send": true})),
        ("calendar.showAs", json!({"id": id, "value": "free"})),
        ("calendar.reminder", json!({"id": id, "minutes": 5})),
    ] {
        refusal(&mut s, command, params);
    }
    // Switched off, it is as any meeting there.
    s.dav_writes = false;
    refusal(&mut s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}));
}

#[test]
fn a_meeting_is_answered_only_where_the_server_says_it_tells_the_organizer() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let id = titled(&s, "Review").id;
    let params = json!({"id": id, "response": "accept", "send": true});
    // Said not to be so any more; a listing that doesn't say leaves what is known.
    apply(&mut s, account, Some(listing(Some(false))), None, vec![]);
    assert!(refusal(&mut s, "calendar.respond", params.clone()).contains("doesn't send your answer"));
    apply(&mut s, account, Some(listing(None)), None, vec![]);
    refusal(&mut s, "calendar.respond", params.clone());
    apply(&mut s, account, Some(listing(Some(true))), None, vec![]);
    apply(&mut s, account, Some(listing(None)), None, vec![]);
    run(&mut s, "calendar.respond", params);
}

#[test]
fn a_document_that_doesnt_say_plainly_who_the_owner_is_is_refused() {
    let mine = "ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org";
    for (line, words) in [
        ("X-NOBODY:1".to_string(), "isn't among the people invited"),
        (format!("{mine}\r\nATTENDEE;EMAIL=ada@example.org:/1/principal/"), "doesn't say plainly"),
        ("ATTENDEE;SCHEDULE-AGENT=CLIENT:mailto:ada@example.org".into(), "doesn't send your answer"),
        ("ATTENDEE;SCHEDULE-AGENT=NONE:mailto:ada@example.org".into(), "doesn't send your answer"),
    ] {
        let (mut s, account, _kept) = with(&meeting(&line));
        let id = titled(&s, "Review").id;
        let said = refusal(&mut s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}));
        assert!(said.contains(words), "{said}");
        assert!(ask(&mut s, account).answers.is_empty());
    }
    // Without the document, or a strong ETag to answer over, neither.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let params = json!({"id": titled(&s, "Review").id, "response": "accept", "send": true});
    let file = s.path.take();
    assert!(refusal(&mut s, "calendar.respond", params.clone()).contains("hasn't been read whole"));
    s.path = file;
    apply(&mut s, account, None, None, vec![change("W/\"2\"", &said("NEEDS-ACTION"))]);
    assert!(refusal(&mut s, "calendar.respond", params).contains("hasn't been read whole"));
}

#[test]
fn a_changed_mind_before_it_leaves_is_one_answer_and_the_same_answer_is_none() {
    let (mut s, account, _kept) = with(&said("TENTATIVE"));
    let id = titled(&s, "Review").id;
    accept(&mut s, "Review");
    run(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    assert_eq!(s.mailbox.event_changes.len(), 1);
    // Back to what the server has: nothing is left to send.
    let told = run(&mut s, "calendar.respond", json!({"id": id, "response": "tentative", "send": true}));
    assert_eq!(told["sent"], false);
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::Tentative);
    // Undone before it leaves, it never does; once it has left, it can't be undone or given anew.
    accept(&mut s, "Review");
    run(&mut s, "edit.undo", json!({}));
    assert!(ask(&mut s, account).answers.is_empty());
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    assert!(s.run("edit.undo", &json!({})).is_err());
    assert!(refusal(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true})).contains("still on its way"));
}

#[test]
fn an_answer_whose_word_was_lost_is_settled_by_reading_the_meeting() {
    // It had arrived: through, with nothing given again.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![]);
    assert!(ask(&mut s, account).answers.is_empty());
    let took = apply(&mut s, account, None, None, vec![change("\"2\"", &said("ACCEPTED"))]);
    assert_eq!((took["sent"].clone(), took["unanswered"].clone()), (json!(1), json!([])));
    assert!(ask(&mut s, account).answers.is_empty());

    // It hadn't: the very version it was made on is still there, so it goes again, after a wait.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    for round in 0..super::dav_answers::MAX_TRIES {
        s.clock.now = s.clock.now.map(|now| now + 90_000);
        assert_eq!(ask(&mut s, account).answers.len(), 1, "round {round}");
        apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![]);
        assert!(ask(&mut s, account).answers.is_empty());
        let took = apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))]);
        let last = round + 1 == super::dav_answers::MAX_TRIES;
        assert_eq!(took["unanswered"], if last { json!(["Review"]) } else { json!([]) });
        assert!(ask(&mut s, account).answers.is_empty(), "not at once");
    }
    // Not for ever: given up, the meeting as the server has it.
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::None);
}

#[test]
fn an_answer_the_server_doesnt_take_is_given_up_and_the_owner_told() {
    let other = said("NEEDS-ACTION").replace("SUMMARY:Review", "SUMMARY:Review, moved");
    // Refused; changed there since (the read brings it at once, or at the next run); taken, but
    // the meeting shows another answer; gone.
    let cases: Vec<(DavPutOver, Vec<DavChange>, &str)> = vec![
        (DavPutOver::Refused, vec![], "Review"),
        (DavPutOver::Conflict, vec![change("\"2\"", &other)], "Review, moved"),
        (DavPutOver::NotNow, vec![change("\"2\"", &other)], "Review, moved"),
        (DavPutOver::Done, vec![change("\"2\"", &other)], "Review, moved"),
        (DavPutOver::Conflict, vec![DavChange { href: href(), gone: true, ..Default::default() }], ""),
    ];
    for (outcome, changes, title) in cases {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        ask(&mut s, account);
        let took = apply(&mut s, account, None, Some(outcome), changes);
        assert_eq!(took["unanswered"], json!(["Review"]), "{outcome:?}");
        assert!(s.mailbox.event_changes.is_empty(), "{outcome:?}");
        if title.is_empty() {
            assert!(s.mailbox.events.is_empty());
        } else {
            assert_eq!(answer_of(&s, title), Response::None, "{outcome:?}");
        }
        let next = ask(&mut s, account);
        assert!(next.answers.is_empty(), "{outcome:?}");
        assert!(next.collections[0].sync_token.is_empty(), "{outcome:?}: read again");
    }
    // Changed there with the answer in it already (given elsewhere): that is what was wanted.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let took = apply(&mut s, account, None, Some(DavPutOver::Conflict), vec![change("\"2\"", &said("ACCEPTED"))]);
    assert_eq!(took["unanswered"], json!([]));
    assert_eq!(answer_of(&s, "Review"), Response::Accepted);
    // A meeting changed there before the answer left: the owner answered another version.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    let took = apply(&mut s, account, None, None, vec![change("\"2\"", &other)]);
    assert_eq!(took["unsent"], json!(["Review"]));
    assert!(ask(&mut s, account).answers.is_empty());
    // Taken, and the server took the declined meeting away: nothing to tell.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let id = titled(&s, "Review").id;
    run(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    ask(&mut s, account);
    let gone = DavChange { href: href(), gone: true, ..Default::default() };
    assert_eq!(apply(&mut s, account, None, Some(DavPutOver::Done), vec![gone])["unanswered"], json!([]));
    assert!(s.mailbox.events.is_empty() && s.mailbox.event_changes.is_empty());
}

#[test]
fn an_answer_that_can_no_longer_be_written_is_given_up_not_kept_for_ever() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    apply(&mut s, account, Some(listing(Some(false))), None, vec![]);
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::None);
    // Its calendar isn't there any more.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let none = DavListing { calendars: vec![], complete: true, capped: false };
    let took = apply(&mut s, account, Some(none.clone()), None, vec![]);
    assert_eq!(took["unanswered"], json!(["Review"]));
    apply(&mut s, account, Some(none), None, vec![]);
    assert!(s.mailbox.events.is_empty());
}

#[test]
fn a_series_is_answered_whole_and_a_changed_day_of_it_on_its_own() {
    let doc = series("NEEDS-ACTION", "TENTATIVE");
    let (mut s, account, _kept) = with(&doc);
    let (whole, moved) = (titled(&s, "Weekly"), titled(&s, "Moved"));
    for day in ["2026-11-16", "2026-11-02"] {
        let params = json!({"id": whole.id, "response": "accept", "send": true, "scope": "occurrence", "occurrence": day});
        assert!(refusal(&mut s, "calendar.respond", params).contains("One day of a series"));
    }
    accept(&mut s, "Weekly");
    // (They are one document there: one answer at a time.)
    assert!(refusal(&mut s, "calendar.respond", json!({"id": moved.id, "response": "accept", "send": true})).contains("still on its way"));
    assert_eq!(ask(&mut s, account).answers[0].body, series("ACCEPTED", "TENTATIVE"));
    apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"2\"", &series("ACCEPTED", "TENTATIVE"))]);
    assert_eq!((answer_of(&s, "Weekly"), answer_of(&s, "Moved")), (Response::Accepted, Response::Tentative));
    run(&mut s, "calendar.respond", json!({"id": moved.id, "response": "decline", "send": true}));
    let going = ask(&mut s, account).answers;
    assert_eq!((going[0].href.clone(), going[0].etag.as_str(), going[0].body.clone()), (href(), "\"2\"", series("ACCEPTED", "DECLINED")));
    let took = apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"3\"", &series("ACCEPTED", "DECLINED"))]);
    assert_eq!(took["unanswered"], json!([]));
    assert_eq!(answer_of(&s, "Moved"), Response::Declined);
}

#[test]
fn an_invitation_to_one_day_alone_is_answered_for_that_day() {
    let doc = said("NEEDS-ACTION").replace("UID:m1\r\n", "UID:m1\r\nRECURRENCE-ID:20261120T100000Z\r\n");
    let (mut s, account, _kept) = with(&doc);
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers[0].body, doc.replace("NEEDS-ACTION", "ACCEPTED"));
}

/// Bo's invitation to the meeting, in the Inbox.
fn invitation(s: &mut Session, account: Id) -> Id {
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let ics = said("NEEDS-ACTION").replace("VERSION:2.0\r\n", "VERSION:2.0\r\nMETHOD:REQUEST\r\n");
    let message = Message {
        folder,
        message_id: "i1@example.org".into(),
        from: Address::new("Bo", "bo@example.org"),
        to: vec![Address::new("Ada", "ada@example.org")],
        subject: "Review".into(),
        attachments: vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())],
        ..Default::default()
    };
    s.mailbox.add_message(message).unwrap()
}

#[test]
fn the_invitation_in_the_mail_is_answered_through_the_server_and_never_mailed_too() {
    // (A JMAP account's invitations are mailed when no server takes the answer.)
    for jmap in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        if jmap {
            s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        }
        let message = invitation(&mut s, account);
        let told = run(&mut s, "calendar.invitation", json!({"message": message}));
        assert_eq!(
            (told["answerable"].clone(), told["serverTells"].clone(), told["canPropose"].clone(), told["canSend"].clone()),
            (json!(true), json!(true), json!(false), json!(true)),
            "jmap: {jmap}"
        );
        for more in [json!({"send": false}), json!({}), json!({"send": true, "comment": "Hm"})] {
            let mut params = json!({"message": message, "response": "accept"});
            params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            refusal(&mut s, "calendar.respond", params);
        }
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(true), 0), "jmap: {jmap}");
        assert_eq!(ask(&mut s, account).answers.len(), 1);
        // While it is on its way, and once it is through, the message mails nothing either.
        refusal(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"2\"", &said("ACCEPTED"))]);
        let again = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((again["onServer"].clone(), again["sent"].clone()), (json!(true), json!(false)));
        assert!(ask(&mut s, account).answers.is_empty());
        assert_eq!((outbox(&s), s.mailbox.events.len()), (0, 1), "jmap: {jmap}");
    }
}

#[test]
fn where_the_server_doesnt_tell_the_organizer_the_invitation_is_mailed_and_nothing_put() {
    // Not said to by the server, and by its document.
    for (schedules, doc) in
        [(false, said("NEEDS-ACTION")), (true, meeting("ATTENDEE;SCHEDULE-AGENT=CLIENT;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org"))]
    {
        let (mut s, account, _kept) = with(&doc);
        apply(&mut s, account, Some(listing(Some(schedules))), None, vec![]);
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        let message = invitation(&mut s, account);
        let told = run(&mut s, "calendar.invitation", json!({"message": message}));
        assert_eq!((told["serverTells"].clone(), told["answerable"].clone()), (json!(false), json!(true)));
        run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!(outbox(&s), 1);
        assert!(ask(&mut s, account).answers.is_empty());
    }
}

#[test]
fn a_forged_invitation_with_the_meetings_id_answers_nothing() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let message = invitation(&mut s, account);
    s.mailbox.message_mut(message).unwrap().from = Address::new("Bo", "mallory@example.net");
    refusal(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
    assert!(ask(&mut s, account).answers.is_empty());
}

#[test]
fn an_answer_that_goes_with_the_servers_settings_is_named() {
    let elsewhere = json!(["https://other.example.org/cal/ada/"]);
    for left in [false, true] {
        for command in ["account.davSet", "account.davOff", "account.edit"] {
            let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
            accept(&mut s, "Review");
            if left {
                assert_eq!(ask(&mut s, account).answers.len(), 1);
            }
            // The settings saved as they were drop nothing.
            let same = run(&mut s, "account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/ada/"]}));
            assert_eq!((same["unanswered"].clone(), s.mailbox.event_changes.len()), (json!([]), 1));
            let mut params = json!({"id": account});
            if command == "account.davSet" {
                params["calendarHomes"] = elsewhere.clone();
            }
            // (Of a kind that has no such server.)
            if command == "account.edit" {
                params["kind"] = json!("microsoft");
            }
            let told = run(&mut s, command, params);
            let named = |yes: bool| if yes { json!(["Review"]) } else { json!([]) };
            assert_eq!((told["unsent"].clone(), told["unanswered"].clone()), (named(!left), named(left)), "{command}, left: {left}");
            assert!(s.mailbox.event_changes.is_empty());
        }
    }
    // Nothing waited: nothing is named.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    assert_eq!(run(&mut s, "account.davOff", json!({"id": account}))["unanswered"], json!([]));
}

/// A run that brought nothing of the calendar, and what it stopped at.
fn unread(s: &mut Session, account: Id, problem: DavProblem) -> Value {
    let a = s.mailbox.account(account).unwrap();
    let (server, email) = (a.dav.as_ref().unwrap().identity(&a.email), a.email.clone());
    let generation = s.dav_generation.get(&account).copied().unwrap_or(0);
    run(s, "sync.applyDav", json!({"result": DavDownload { account, email, server, generation, problem, ..Default::default() }}))
}

#[test]
fn an_answer_whose_calendar_is_never_read_is_given_up_but_not_while_the_server_is_away() {
    for outcome in [DavPutOver::NotNow, DavPutOver::Done, DavPutOver::Refused] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        ask(&mut s, account);
        // The put's own run ended before the calendar was read.
        let a = s.mailbox.account(account).unwrap();
        let download = DavDownload {
            account,
            email: a.email.clone(),
            server: a.dav.as_ref().unwrap().identity(&a.email),
            generation: s.dav_generation.get(&account).copied().unwrap_or(0),
            problem: DavProblem::ServerErrors,
            answered: vec![DavUpdated { href: href(), outcome }],
            ..Default::default()
        };
        assert_eq!(run(&mut s, "sync.applyDav", json!({"result": download}))["unanswered"], json!([]), "{outcome:?}");
        for problem in [DavProblem::Unreachable, DavProblem::WrongPassword, DavProblem::Certificate, DavProblem::Busy] {
            for _ in 0..super::dav_answers::MAX_UNREAD {
                assert_eq!(unread(&mut s, account, problem)["unanswered"], json!([]), "{problem:?}");
            }
        }
        for round in 1..=HOURLY {
            // (Whatever the owner's address leads to answers, and never as a calendar.)
            let problem = [DavProblem::ServerErrors, DavProblem::Redirected, DavProblem::NotCalendarServer][round as usize % 3];
            s.clock.now = s.clock.now.map(|now| now + 3_600);
            let took = unread(&mut s, account, problem);
            let last = round == HOURLY;
            assert_eq!(took["unanswered"], if last { json!(["Review"]) } else { json!([]) }, "{outcome:?}, run {round}");
        }
        assert!(s.mailbox.event_changes.is_empty());
        assert!(ask(&mut s, account).answers.is_empty());
    }
}

#[test]
fn a_changed_day_whose_answer_was_refused_is_read_again_and_can_be_answered() {
    let doc = series("ACCEPTED", "NEEDS-ACTION");
    let (mut s, account, _kept) = with(&doc);
    accept(&mut s, "Moved");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    let took = apply(&mut s, account, None, Some(DavPutOver::Refused), vec![]);
    assert_eq!(took["unanswered"], json!(["Moved"]));
    let next = ask(&mut s, account);
    assert!(next.collections[0].known.iter().all(|k| k.href != href()), "the document is read again");
    apply(&mut s, account, None, None, vec![change("\"1\"", &doc)]);
    accept(&mut s, "Moved");
    assert_eq!(ask(&mut s, account).answers[0].body, series("ACCEPTED", "ACCEPTED"));
}

#[test]
fn a_refused_answer_that_the_meeting_shows_all_the_same_is_through() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let took = apply(&mut s, account, None, Some(DavPutOver::Refused), vec![change("\"2\"", &said("ACCEPTED"))]);
    assert_eq!((took["unanswered"].clone(), took["sent"].clone()), (json!([]), json!(1)));
    assert_eq!(answer_of(&s, "Review"), Response::Accepted);
    assert!(s.mailbox.event_changes.is_empty());
}

#[test]
fn runs_that_didnt_read_the_calendar_dont_use_up_the_tries() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![]);
    for _ in 0..6 {
        assert_eq!(unread(&mut s, account, DavProblem::ServerErrors)["unanswered"], json!([]));
    }
    // It never arrived, as the first good read shows: it goes again, after a wait.
    let took = apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    assert_eq!(took["unanswered"], json!([]));
    s.clock.now = s.clock.now.map(|now| now + 90_000);
    assert_eq!(ask(&mut s, account).answers.len(), 1);
}

/// Runs an hour apart that make a day, the first of them being its start.
const HOURLY: u32 = 25;

/// `runs` runs `every` seconds apart that the server answered and that didn't read the calendar;
/// whether the answer still waits after them.
fn waits_through(s: &mut Session, account: Id, runs: u32, every: i64) -> bool {
    for _ in 0..runs {
        s.clock.now = s.clock.now.map(|now| now + every);
        let told = unread(s, account, DavProblem::ServerErrors)["unanswered"].clone();
        if told != json!([]) {
            assert_eq!((told, s.mailbox.event_changes.len()), (json!(["Review"]), 0), "given up with a word");
            return false;
        }
    }
    s.mailbox.event_changes.len() == 1
}

fn given(outcome: DavPutOver) -> (Session, Id, Kept) {
    let (mut s, account, kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    apply(&mut s, account, None, Some(outcome), vec![]);
    (s, account, kept)
}

fn turn_clock(s: &mut Session, by: i64) {
    s.clock.now = s.clock.now.map(|now| now.saturating_add(by));
}

#[test]
fn an_outage_gives_no_answer_up_before_a_day_of_runs_that_count() {
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(waits_through(&mut s, account, 30, 60), "half an hour of a run a minute");
    // A day without the server: the run that finds it away gives nothing up, nor does the first
    // one that reaches it again.
    turn_clock(&mut s, 86_400);
    assert_eq!((unread(&mut s, account, DavProblem::Unreachable)["unanswered"].clone(), s.mailbox.event_changes.len()), (json!([]), 1));
    assert!(waits_through(&mut s, account, HOURLY - 2, 3_600));
    assert!(!waits_through(&mut s, account, 1, 3_600));
}

#[test]
fn a_clock_that_is_changed_neither_gives_an_answer_up_nor_keeps_it_for_ever() {
    // Set back for one run, then right again; and ahead.
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(waits_through(&mut s, account, 30, 60));
    turn_clock(&mut s, -172_800);
    assert!(waits_through(&mut s, account, 1, 60));
    turn_clock(&mut s, 172_800);
    assert!(waits_through(&mut s, account, 30, 60));
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(waits_through(&mut s, account, 30, 60));
    turn_clock(&mut s, 1_000_000_000);
    assert!(waits_through(&mut s, account, 30, 60));
    // Set back and left there: it takes a day of runs, no more.
    for back in [-1_000_000_000, i64::MIN] {
        let (mut s, account, _kept) = given(DavPutOver::NotNow);
        assert!(waits_through(&mut s, account, 30, 60));
        turn_clock(&mut s, back);
        assert!(waits_through(&mut s, account, 30, 60));
        assert!(waits_through(&mut s, account, HOURLY - 2, 3_600));
        assert!(!waits_through(&mut s, account, 1, 3_600));
    }
}

#[test]
fn a_good_read_starts_the_day_of_unread_runs_again() {
    let (mut s, account, _kept) = given(DavPutOver::Done);
    // A minute short of a day, then the calendar is read.
    assert!(waits_through(&mut s, account, HOURLY - 1, 3_600));
    assert!(waits_through(&mut s, account, 59, 60));
    assert_eq!(apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))])["unanswered"], json!([]));
    assert!(waits_through(&mut s, account, 30, 60));
}

#[test]
fn the_day_of_unread_runs_goes_on_after_a_restart() {
    let kept = |s: &Session| serde_json::to_value(&s.mailbox.event_changes[0]).unwrap();
    let keys = ["unread", "unreadAt", "unreadFor"];
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(keys.iter().all(|key| kept(&s).get(key).is_none()), "nothing is kept before it is needed");
    assert!(waits_through(&mut s, account, HOURLY - 1, 3_600));
    assert!(keys.iter().all(|key| kept(&s).get(key).is_some()), "{}", kept(&s));
    let before = s.mailbox.event_changes.clone();
    run(&mut s, "file.save", json!({}));
    let path = s.path.clone().unwrap();
    s.mailbox.event_changes.clear();
    run(&mut s, "file.open", json!({"path": path}));
    assert!(s.mailbox.event_changes == before);
    s.switch_dav(Some("1"));
    assert!(!waits_through(&mut s, account, 1, 3_600));
}

/// An appointment of the owner's own, on the same calendar.
const DENTIST: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:d\r\nDTSTART:20261124T100000Z\r\nDTEND:20261124T110000Z\r\nSUMMARY:Dentist\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn with_dentist(s: &mut Session, account: Id) {
    apply(s, account, None, None, vec![DavChange { href: format!("{COLLECTION}d.ics"), ..change("\"1\"", DENTIST) }]);
}

fn nothing_goes(ask: &DavAsk) -> bool {
    ask.creates.is_empty() && ask.updates.is_empty() && ask.deletes.is_empty() && ask.answers.is_empty()
}

/// As the desktop app starts: calendar servers are read, and nothing is sent to them.
#[test]
fn while_calendars_are_only_read_nothing_is_queued_or_sent() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    with_dentist(&mut s, account);
    let (dentist, meeting, calendar) = (titled(&s, "Dentist").id, titled(&s, "Review").id, titled(&s, "Dentist").calendar);
    let new = json!({"title": "New", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": calendar});
    let mut invite = new.clone();
    (invite["attendees"], invite["send"]) = (json!("bo@example.org"), json!(true));
    let changes = [
        ("calendar.new", new),
        ("calendar.newMeeting", invite),
        ("calendar.edit", json!({"id": dentist, "title": "Other"})),
        ("calendar.move", json!({"id": dentist, "start": "2026-11-21T10:00"})),
        ("calendar.reminder", json!({"id": dentist, "minutes": 5})),
        ("calendar.private", json!({"id": dentist, "value": true})),
        ("calendar.categorize", json!({"id": dentist, "category": "Red"})),
        ("calendar.copy", json!({"id": dentist, "start": "2026-11-21T10:00"})),
        ("calendar.delete", json!({"id": dentist})),
        ("calendar.delete", json!({"items": [{"id": dentist}]})),
        ("calendar.respond", json!({"id": meeting, "response": "accept", "send": true})),
    ];
    s.switch_dav(Some("read"));
    assert!(s.dav_enabled && !s.dav_may_send());
    let before = s.mailbox.events.clone();
    for (command, params) in changes {
        let said = refusal(&mut s, command, params);
        assert!(said.contains("MailCraft was started so that nothing is sent to calendar servers"), "{command}: {said}");
        assert!(s.mailbox.event_changes.is_empty() && s.mailbox.events == before, "{command}");
    }
    // A category given another name everywhere changes here alone, as on any calendar that is only read.
    s.mailbox.event_mut(dentist).unwrap().categories = vec!["Red".into()];
    run(&mut s, "category.set", json!({"name": "Red", "color": "#CC3333"}));
    run(&mut s, "category.rename", json!({"from": "Red", "to": "Blue"}));
    assert!(s.mailbox.event_changes.is_empty());
    // The invitation is answered by mail, and the server's copy stays as it is.
    s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    let message = invitation(&mut s, account);
    let told = run(&mut s, "calendar.invitation", json!({"message": message}));
    assert_eq!((told["serverTells"].clone(), told["onServer"].clone(), told["answerable"].clone()), (json!(false), json!(false), json!(true)));
    run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
    assert_eq!((outbox(&s), answer_of(&s, "Review")), (1, Response::None));
    assert!(s.mailbox.event_changes.is_empty() && nothing_goes(&ask(&mut s, account)));
}

/// What was queued while changes were sent waits while they aren't.
#[test]
fn what_waits_is_not_sent_while_calendars_are_only_read() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    with_dentist(&mut s, account);
    let (dentist, calendar) = (titled(&s, "Dentist").id, titled(&s, "Dentist").calendar);
    let new = json!({"title": "New", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": calendar});
    let gone = run(&mut s, "calendar.new", new.clone())["id"].as_u64().unwrap();
    run(&mut s, "calendar.edit", json!({"id": dentist, "title": "Other"}));
    accept(&mut s, "Review");
    let waits = s.mailbox.event_changes.clone();
    assert_eq!(waits.len(), 3);
    for (said, sent) in [(Some("read"), 0), (Some("0"), 0), (Some("1"), 1)] {
        s.switch_dav(said);
        if said == Some("0") {
            assert!(s.run("sync.davRequest", &json!({"account": account})).is_err());
            continue;
        }
        let ask = ask(&mut s, account);
        assert_eq!((ask.creates.len(), ask.updates.len(), ask.answers.len()), (sent, sent, sent), "{said:?}");
        assert_eq!(nothing_goes(&ask), sent == 0);
    }
    assert_eq!(s.mailbox.event_changes.len(), waits.len(), "{gone}");
    // A deletion waits as well.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    with_dentist(&mut s, account);
    let dentist = titled(&s, "Dentist").id;
    run(&mut s, "calendar.delete", json!({"id": dentist}));
    s.switch_dav(Some("read"));
    assert!(nothing_goes(&ask(&mut s, account)));
    s.switch_dav(Some("1"));
    assert_eq!(ask(&mut s, account).deletes.len(), 1);
}

/// The meeting is on this computer too (answered here before the server showed it): the mail is
/// answered by mail, once, on the copy here; the server's stays as it is and none is put.
#[test]
fn a_meeting_kept_here_as_well_is_answered_by_mail_once() {
    for queued in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
        let server = titled(&s, "Review");
        let copy = Event { id: 0, calendar: here, origin: Default::default(), title: "Here".into(), ..server.clone() };
        let copy = s.mailbox.add_event(copy).unwrap();
        if queued {
            // (Answered on the server's calendar first, and not sent yet: the later answer is the one.)
            run(&mut s, "calendar.respond", json!({"id": server.id, "response": "decline", "send": true}));
            assert_eq!(s.mailbox.event_changes.len(), 1);
        }
        let message = invitation(&mut s, account);
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": message}))["serverTells"], json!(false));
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((told["onServer"].clone(), told["event"].clone(), outbox(&s)), (json!(false), json!(copy), 1), "queued: {queued}");
        assert!(s.mailbox.event_changes.is_empty() && ask(&mut s, account).answers.is_empty(), "queued: {queued}");
        assert!(*s.mailbox.event(server.id).unwrap() == server, "queued: {queued}");
        // Nothing the server sends takes the copy here away, or changes it.
        let kept = s.mailbox.event(copy).unwrap().clone();
        apply(&mut s, account, None, None, vec![change("\"2\"", &said("DECLINED"))]);
        apply(&mut s, account, None, None, vec![DavChange { href: href(), gone: true, ..Default::default() }]);
        assert!(*s.mailbox.event(copy).unwrap() == kept, "queued: {queued}");
        assert!(s.mailbox.event(server.id).is_none());
    }
}

/// An answer whose put is out may have reached the organizer: no mail goes beside it.
#[test]
fn no_mail_goes_while_an_answer_to_the_server_is_out() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    accept(&mut s, "Review");
    ask(&mut s, account);
    s.switch_dav(Some("read"));
    let message = invitation(&mut s, account);
    let said_no = refusal(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
    assert!(said_no.contains("still on its way"), "{said_no}");
    assert_eq!(outbox(&s), 0);
    // Reading the meeting settles it, though nothing is sent.
    assert!(nothing_goes(&ask(&mut s, account)));
    apply(&mut s, account, None, None, vec![change("\"2\"", &said("ACCEPTED"))]);
    assert!(s.mailbox.event_changes.is_empty());
    run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
    assert_eq!(outbox(&s), 1);
}

/// The server has the meeting at another time than the mail: it is the organizer's meeting all the
/// same, and the answer goes there. Another organizer's is not.
#[test]
fn the_servers_copy_at_another_time_takes_the_answer_but_not_another_organizers() {
    let moved = said("NEEDS-ACTION").replace("DTSTART:202611", "DTSTART:202612").replace("DTEND:202611", "DTEND:202612");
    assert_ne!(moved, said("NEEDS-ACTION"));
    for (doc, through) in [(moved.clone(), true), (moved.replace("bo@example.org", "eve@example.org"), false)] {
        for writes in [true, false] {
            let (mut s, account, _kept) = with(&doc);
            s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
            if !writes {
                s.switch_dav(Some("read"));
            }
            let message = invitation(&mut s, account);
            run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
            let put = ask(&mut s, account).answers.len();
            assert_eq!((put, outbox(&s)), if through && writes { (1, 0) } else { (0, 1) }, "through: {through}, writes: {writes}");
        }
    }
}

/// The mail tells of a change that hasn't reached the calendar server: its document is the meeting as
/// it was, so the answer is mailed, once. One the server has as the mail does, or newer, goes there.
#[test]
fn an_answer_to_an_update_the_server_hasnt_got_is_mailed() {
    let at = |doc: String, sequence: u32| doc.replace("UID:m1\r\n", &format!("UID:m1\r\nSEQUENCE:{sequence}\r\n"));
    for (there, mailed, elsewhere) in [(1, 1, false), (2, 1, false), (1, 2, false), (1, 2, true)] {
        let (mut s, account, _kept) = with(&at(said("NEEDS-ACTION"), there));
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        let message = invitation(&mut s, account);
        let mut ics = at(said("NEEDS-ACTION").replace("VERSION:2.0\r\n", "VERSION:2.0\r\nMETHOD:REQUEST\r\n"), mailed);
        if elsewhere {
            ics = ics.replace("DTSTART:20261120T10", "DTSTART:20261120T09");
        }
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
        let by_server = there >= mailed;
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": message}))["serverTells"], json!(by_server), "{there} {mailed}");
        run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        let put = ask(&mut s, account).answers.len();
        assert_eq!((put, outbox(&s)), if by_server { (1, 0) } else { (0, 1) }, "{there} {mailed} {elsewhere}");
    }
}

/// Whether the server sends answers was asked for the account's address: with another one it is
/// asked again before an answer goes there.
#[test]
fn an_account_with_another_address_asks_the_server_again() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION").replace("cy@example.org", "ada@example.net"));
    run(&mut s, "account.davSet", json!({"id": account, "username": "ada"}));
    apply(
        &mut s,
        account,
        Some(listing(Some(true))),
        None,
        vec![change("\"1\"", &said("NEEDS-ACTION").replace("cy@example.org", "ada@example.net"))],
    );
    run(&mut s, "account.edit", json!({"id": account, "email": "ada@example.net"}));
    // The owner's yes was for the other address: nothing is answered there, or asked about answers.
    let id = titled(&s, "Review").id;
    let refused = refusal(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    assert!(refused.contains("aren't sent to its server"), "{refused}");
    let next = ask(&mut s, account);
    assert!(next.list_homes && !next.scheduling);
    sends(&mut s, account, true);
    let refused = refusal(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    assert!(refused.contains("doesn't send your answer"), "{refused}");
    // (Not an hour later: with the next run.)
    let next = ask(&mut s, account);
    assert!(next.list_homes && next.scheduling);
}

/// Ada's account, whose sign-in has a name of its own, is given another address that is invited too.
fn becomes_net(s: &mut Session, account: Id) {
    run(s, "account.edit", json!({"id": account, "email": "ada@example.net"}));
    // (With the yes there again by itself: the address alone has to be enough.)
    s.mailbox.account_mut(account).unwrap().dav.as_mut().unwrap().send_calendars = Some(true);
}

/// Two accounts, one whose owner lets changes go to its server and one whose owner doesn't: only the
/// first one's meeting is answered there, and only its server is asked about answers.
#[test]
fn an_answer_goes_only_where_the_owner_lets_changes_go() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let params = json!({"email": "bea@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let second = run(&mut s, "account.add", params)["id"].as_u64().unwrap();
    run(&mut s, "account.davSet", json!({"id": second, "calendarHomes": ["https://dav.example.org/cal/ada/"]}));
    let bea = said("NEEDS-ACTION").replace("ada@", "bea@").replace("SUMMARY:Review", "SUMMARY:Bea's");
    apply(&mut s, second, Some(listing(Some(true))), None, vec![change("\"1\"", &bea)]);
    for said_no in [false, true] {
        if said_no {
            sends(&mut s, second, false);
        }
        let id = titled(&s, "Bea's").id;
        let refused = refusal(&mut s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}));
        assert!(refused.contains("aren't sent to its server"), "{refused}");
        let told = run(&mut s, "sync.davRequest", json!({"account": second, "relist": true}));
        assert_eq!((told["ask"]["listHomes"].clone(), told["ask"]["scheduling"] == json!(true)), (json!(true), false));
    }
    accept(&mut s, "Review");
    assert_eq!((ask(&mut s, account).answers.len(), ask(&mut s, second).answers.len()), (1, 0));
}

/// An answer isn't counted with the changes that are lost or kept on this computer when a server is put
/// away: it is neither. It has words of its own.
#[test]
fn an_answer_is_no_change_that_is_kept_or_lost() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let id = titled(&s, "Review").id;
    accept(&mut s, "Review");
    let counted = |s: &Session| (super::dav_sync::waiting(s, account, None).0, super::dav_answers::under_way(&s.mailbox, account));
    assert_eq!(counted(&s), (0, 1));
    assert!(super::dav_sync::waiting_events(&s.mailbox).contains(&id), "it waits to be sent");
    ask(&mut s, account);
    assert_eq!(counted(&s), (0, 1));
    assert!(super::dav_sync::waiting_events(&s.mailbox).is_empty(), "it was");
    let told = run(&mut s, "account.davOff", json!({"id": account}));
    assert_eq!((told["lost"].clone(), told["notDeleted"].clone(), told["unanswered"].clone()), (json!([]), json!([]), json!(["Review"])));
}

/// An answer is one address's. When the account gets another one, invited to the same meeting, an
/// answer that waits is given up with a word: nobody answered for the new address. One the server has
/// already is looked for where it was put.
#[test]
fn an_answer_stays_the_address_s_it_was_given_for() {
    let both = |ada: &str, net: &str| said(ada).replace("PARTSTAT=ACCEPTED:mailto:cy@example.org", &format!("PARTSTAT={net}:mailto:ada@example.net"));
    let asked = both("NEEDS-ACTION", "NEEDS-ACTION");
    let start = || {
        let (mut s, account, kept) = with(&asked);
        run(&mut s, "account.davSet", json!({"id": account, "username": "ada"}));
        sends(&mut s, account, true);
        apply(&mut s, account, Some(listing(Some(true))), None, vec![change("\"1\"", &asked)]);
        accept(&mut s, "Review");
        (s, account, kept)
    };
    for changes in [vec![], vec![change("\"1\"", &asked)]] {
        let (mut s, account, _kept) = start();
        becomes_net(&mut s, account);
        assert!(ask(&mut s, account).answers.is_empty());
        let took = apply(&mut s, account, Some(listing(Some(true))), None, changes);
        assert_eq!(took["unsent"], json!(["Review"]));
        assert!(ask(&mut s, account).answers.is_empty() && s.mailbox.event_changes.is_empty());
        assert_eq!(outbox(&s), 0);
    }
    let (mut s, account, _kept) = start();
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    becomes_net(&mut s, account);
    let took = apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"2\"", &both("ACCEPTED", "NEEDS-ACTION"))]);
    assert_eq!((took["sent"].clone(), took["unanswered"].clone()), (json!(1), json!([])));
}

/// Two accounts of the owner's are invited, and only the second has the meeting on a calendar server: the
/// first one's invitation is answered as the first, by mail, and what waits for the second still goes.
#[test]
fn an_invitation_is_answered_as_the_account_it_came_to() {
    let bea = |stat: &str| {
        said("NEEDS-ACTION").replace("ATTENDEE;PARTSTAT=ACCEPTED:mailto:cy@example.org", &format!("ATTENDEE;PARTSTAT={stat}:mailto:bea@example.org"))
    };
    for waits in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        run(&mut s, "account.davOff", json!({"id": account}));
        let params = json!({"email": "bea@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
        let second = run(&mut s, "account.add", params)["id"].as_u64().unwrap();
        run(&mut s, "account.davSet", json!({"id": second, "calendarHomes": ["https://dav.example.org/cal/ada/"]}));
        sends(&mut s, second, true);
        apply(&mut s, second, Some(listing(Some(true))), None, vec![change("\"1\"", &bea("NEEDS-ACTION"))]);
        if waits {
            let id = titled(&s, "Review").id;
            run(&mut s, "calendar.respond", json!({"id": id, "response": "tentative", "send": true}));
        }
        let message = invitation(&mut s, account);
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new(
            "invite.ics",
            "text/calendar",
            bea("NEEDS-ACTION").replace("VERSION:2.0\r\n", "VERSION:2.0\r\nMETHOD:REQUEST\r\n").into_bytes(),
        )];
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": message}))["serverTells"], json!(false));
        run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!(outbox(&s), 1, "answered by mail, waits: {waits}");
        let mailed = s.mailbox.messages.values().find(|m| s.mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Outbox)).unwrap();
        assert_eq!(mailed.from.email, "ada@example.org");
        let going = ask(&mut s, second).answers;
        assert_eq!(going.iter().map(|a| a.body == bea("TENTATIVE")).collect::<Vec<_>>(), vec![true; usize::from(waits)]);
        // The second one's own invitation goes to its server.
        if !waits {
            let message = invitation(&mut s, second);
            run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
            assert_eq!((ask(&mut s, second).answers.len(), outbox(&s)), (1, 1));
        }
    }
}

/// The document isn't kept here any more (the mailbox file was copied without its folder): the refusal
/// says that Send/Receive brings it, and so it does.
#[test]
fn a_document_that_is_gone_is_fetched_again() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    crate::dav_raw::drop_one(s.path.as_deref().unwrap(), account, &href());
    crate::dav_raw::settle();
    assert_eq!(ask(&mut s, account).collections[0].known.len(), 1);
    let id = titled(&s, "Review").id;
    assert!(refusal(&mut s, "calendar.respond", json!({"id": id, "response": "accept", "send": true})).contains("Let Send/Receive finish"));
    assert!(ask(&mut s, account).collections[0].known.is_empty(), "it is asked for");
    apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
}

/// A series that shows as one day here (its rule can't be kept, or it only lists its days) is answered
/// as the series it is: said so, and never when one day was meant.
#[test]
fn a_series_that_shows_as_one_day_is_no_single_meeting() {
    for repeats in ["RDATE:20261127T100000Z,20261204T100000Z", "RRULE:FREQ=YEARLY;BYWEEKNO=47;COUNT=3", "RRULE:FREQ=HOURLY;INTERVAL=30;COUNT=3"] {
        let doc = said("NEEDS-ACTION").replace("SUMMARY:Review", &format!("{repeats}\r\nSUMMARY:Review"));
        let (mut s, account, _kept) = with(&doc);
        let e = titled(&s, "Review");
        assert!(e.recurrence.is_none(), "{repeats}");
        assert!(super::dav_answers::repeats(&s, &e), "{repeats}");
        let message = invitation(&mut s, account);
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": message}))["wholeSeries"], json!(true), "{repeats}");
        for one in [json!({"scope": "occurrence", "occurrence": "2026-11-20"}), json!({"occurrence": "2026-11-20"}), json!({"scope": "occurrence"})] {
            let mut params = json!({"id": e.id, "response": "decline", "send": true});
            params.as_object_mut().unwrap().extend(one.as_object().unwrap().clone());
            assert!(refusal(&mut s, "calendar.respond", params).contains("One day of a series"), "{repeats} {one}");
        }
        assert!(s.mailbox.event_changes.is_empty());
        run(&mut s, "calendar.respond", json!({"id": e.id, "response": "decline", "scope": "series", "send": true}));
        assert_eq!(ask(&mut s, account).answers.len(), 1);
    }
    let (s, ..) = with(&said("NEEDS-ACTION"));
    assert!(!super::dav_answers::repeats(&s, &titled(&s, "Review")));
}

/// Which part of the document an event is goes by its `UID`, not by its address: a changed day can have
/// the plain one, when the series itself can't be read or its `UID` has a `#`.
#[test]
fn a_changed_days_answer_is_never_the_series() {
    let whole = |doc: &str| doc.split("END:VEVENT").next().unwrap().contains("PARTSTAT=NEEDS-ACTION");
    let part = |doc: &str| doc.split("END:VEVENT").nth(1).unwrap().contains("PARTSTAT=ACCEPTED");
    // (a) The series has no start that can be read.
    let doc = series("NEEDS-ACTION", "NEEDS-ACTION").replacen("DTSTART:20261102T100000Z", "DTSTART:nonsense", 1);
    let (mut s, account, _kept) = with(&doc);
    assert_eq!(titled(&s, "Moved").origin.id, href(), "the day has the document's own address");
    accept(&mut s, "Moved");
    let body = ask(&mut s, account).answers.remove(0).body;
    assert!(whole(&body) && part(&body), "{body}");
    // (b) The `UID` has a `#`, and the day comes first in the document.
    let doc = series("NEEDS-ACTION", "NEEDS-ACTION").replace("UID:s1", "UID:s#1");
    let (head, rest) = doc.split_once("BEGIN:VEVENT").unwrap();
    let (first, second) = rest.split_once("BEGIN:VEVENT").unwrap();
    let second = second.strip_suffix("END:VCALENDAR\r\n").unwrap();
    let doc = format!("{head}BEGIN:VEVENT{second}BEGIN:VEVENT{first}END:VCALENDAR\r\n");
    for (title, nth) in [("Moved", 0), ("Weekly", 1)] {
        let (mut s, account, _kept) = with(&doc);
        accept(&mut s, title);
        let body = ask(&mut s, account).answers.remove(0).body;
        let said: Vec<bool> = body.split("END:VEVENT").take(2).map(|e| e.contains("PARTSTAT=ACCEPTED")).collect();
        assert_eq!(said, [nth == 0, nth == 1], "{title}");
    }
}

/// Yes to an answer the server has already sends nothing: that is said, and the invitation isn't noted as
/// answered by it. Where the server couldn't tell the organizer, the owner is told to write.
#[test]
fn an_answer_the_server_has_already_is_said_to_send_nothing() {
    let failed = said("ACCEPTED").replace("ORGANIZER:", "ORGANIZER;SCHEDULE-STATUS=\"5.1\":");
    for (doc, undelivered) in [(said("ACCEPTED"), false), (failed, true)] {
        let (mut s, account, _kept) = with(&doc);
        s.prefs.delete_answered_requests = true;
        let id = titled(&s, "Review").id;
        let message = invitation(&mut s, account);
        for params in [json!({"id": id, "response": "accept", "send": true}), json!({"message": message, "response": "accept", "send": true})] {
            if undelivered {
                let words = refusal(&mut s, "calendar.respond", params);
                assert!(words.contains("couldn't tell the organizer") && words.contains("\"Review\""), "{words}");
            } else {
                let told = run(&mut s, "calendar.respond", params);
                assert_eq!((told["sent"].clone(), told["already"].clone()), (json!(false), json!(true)));
            }
        }
        let kept = s.mailbox.message(message).unwrap();
        assert!(!kept.answered && Some(kept.folder) == s.mailbox.folder_of_kind(account, FolderKind::Inbox));
        assert!(s.mailbox.event_changes.is_empty() && outbox(&s) == 0);
        // Another answer goes all the same.
        run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!(ask(&mut s, account).answers.len(), 1);
        assert!(s.mailbox.message(message).is_some_and(|m| m.answered));
    }
}

/// With nothing sent to calendar servers, they aren't asked whether they send answers either.
#[test]
fn a_server_is_asked_about_answers_only_while_they_may_go_there() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    for on in [true, false] {
        s.switch_dav(Some(if on { "1" } else { "read" }));
        let told = run(&mut s, "sync.davRequest", json!({"account": account, "relist": true}));
        assert_eq!((told["ask"]["listHomes"].clone(), told["ask"]["scheduling"] == json!(true)), (json!(true), on));
    }
}

/// The server has the answer, and says that it couldn't tell the organizer: the owner is told so, once,
/// and nothing goes again.
#[test]
fn an_answer_the_server_couldnt_deliver_is_said() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let shown = said("ACCEPTED").replace("ORGANIZER:", "ORGANIZER;SCHEDULE-STATUS=\"5.1\":");
    let took = apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"2\"", &shown)]);
    assert_eq!((took["undelivered"].clone(), took["unanswered"].clone(), took["sent"].clone()), (json!(["Review"]), json!([]), json!(0)));
    assert_eq!(answer_of(&s, "Review"), Response::Accepted);
    assert!(s.mailbox.event_changes.is_empty() && ask(&mut s, account).answers.is_empty());
}

/// A mail's answer to one day of a series is about that day: an answer to the whole series that
/// waits for the server still goes, and one to that day gives way, however the mail names the day.
#[test]
fn an_answer_by_mail_to_one_day_leaves_the_waiting_one_to_the_series() {
    for (title, named) in [("Weekly", ":20261116T100000Z"), ("Moved", ";TZID=Europe/London:20261109T100000")] {
        let (mut s, account, _kept) = with(&series("NEEDS-ACTION", "NEEDS-ACTION"));
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        accept(&mut s, title);
        if title == "Moved" {
            // (Here as well, so that the mail is answered by mail.)
            let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
            let day = titled(&s, "Moved");
            let copy = Event { id: 0, calendar: here, origin: Default::default(), uid: "s1#20261109T100000".into(), ..day };
            s.mailbox.add_event(copy).unwrap();
        }
        let message = invitation(&mut s, account);
        let start = named.rsplit(':').next().unwrap();
        let ics = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID{named}\r\nDTSTART:{}Z\r\nDURATION:PT1H\r\nSUMMARY:Day\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            start.trim_end_matches('Z')
        );
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(false), 1), "{title}");
        assert_eq!(ask(&mut s, account).answers.len(), usize::from(title == "Weekly"), "{title}");
    }
}

/// The other way round: a mail's answer to the whole series leaves an answer to one changed day
/// that waits for the server, and only the series' own gives way.
#[test]
fn an_answer_by_mail_to_the_series_leaves_the_waiting_one_to_a_changed_day() {
    for (title, left) in [("Moved", 1), ("Weekly", 0)] {
        let (mut s, account, _kept) = with(&series("NEEDS-ACTION", "NEEDS-ACTION"));
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        accept(&mut s, title);
        // (Here as well, so that the mail is answered by mail.)
        let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
        let copy = Event { id: 0, calendar: here, origin: Default::default(), title: "Here".into(), ..titled(&s, "Weekly") };
        s.mailbox.add_event(copy).unwrap();
        let message = invitation(&mut s, account);
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:s1\r\nDTSTART:20261102T100000Z\r\nDURATION:PT1H\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:All\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.as_bytes().to_vec())];
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(false), 1), "{title}");
        assert_eq!(answer_of(&s, "Moved"), if left == 1 { Response::Accepted } else { Response::None }, "{title}");
        assert_eq!(ask(&mut s, account).answers.len(), left, "{title}");
    }
}

/// The server names a changed day by New York's clock and has it at a time of London's, and the
/// mail names it in UTC: it is the same day all the same, in winter (when London's clock is UTC's)
/// and in summer. Its waiting answer gives way to the mail's, and no mail goes while it is out.
#[test]
fn a_changed_day_is_the_mails_whatever_zones_the_two_sides_write_it_in() {
    for (first, day, moved, named) in [
        ("20261102T100000", "20261109T100000", "20261110T110000", "20261109T150000Z"),
        ("20270607T100000", "20270614T100000", "20270615T110000", "20270614T140000Z"),
    ] {
        let doc = series("NEEDS-ACTION", "NEEDS-ACTION")
            .replace("DTSTART:20261102T100000Z", &format!("DTSTART;TZID=America/New_York:{first}"))
            .replace("RECURRENCE-ID:20261109T100000Z", &format!("RECURRENCE-ID;TZID=America/New_York:{day}"))
            .replace("DTSTART:20261110T100000Z", &format!("DTSTART;TZID=Europe/London:{moved}"));
        for out in [false, true] {
            let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
            (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
            s.settle_zone();
            apply(&mut s, account, None, None, vec![change("\"2\"", &doc)]);
            s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
            accept(&mut s, "Moved");
            // (Here as well, so that the mail is answered by mail.)
            let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
            let copy = Event { id: 0, calendar: here, origin: Default::default(), uid: format!("s1#{named}"), ..titled(&s, "Moved") };
            s.mailbox.add_event(copy).unwrap();
            let message = invitation(&mut s, account);
            let ics = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID:{named}\r\nDTSTART:{named}\r\nDURATION:PT1H\r\nSUMMARY:Day\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            );
            s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
            let decline = json!({"message": message, "response": "decline", "send": true});
            if out {
                assert_eq!(ask(&mut s, account).answers.len(), 1, "{named}");
                let told = s.run("calendar.respond", &decline);
                assert!(told.as_ref().is_err_and(|e| e.to_string().contains("still on its way")), "{named}: {told:?}");
                assert_eq!(outbox(&s), 0, "{named}");
            } else {
                let told = run(&mut s, "calendar.respond", decline);
                assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(false), 1), "{named}");
                assert!(ask(&mut s, account).answers.is_empty(), "{named}");
            }
        }
    }
}

/// A whole day of a series that was changed on its own, which names itself by its day: the
/// invitation to it is answered through the server, and one from a copy here takes the waiting
/// answer's place.
#[test]
fn a_changed_whole_day_is_the_mails_too() {
    let whole = |text: String| {
        text.replace("DTSTART:20261102T100000Z", "DTSTART;VALUE=DATE:20261102")
            .replace("RECURRENCE-ID:20261109T100000Z", "RECURRENCE-ID;VALUE=DATE:20261109")
            .replace("DTSTART:20261110T100000Z", "DTSTART;VALUE=DATE:20261110")
            .replace("DURATION:PT1H", "DURATION:P1D")
    };
    let plain = whole(series("NEEDS-ACTION", "NEEDS-ACTION"));
    // (The last two: the mail, or the server, has the day written the other way that is read. By the
    // server's name it isn't found as the mail's meeting, but it is the same day: one answer goes.)
    let (short, long) = ("DATE:20261109", "DATE:2026-11-09");
    for (copy, mail, there) in [(false, short, short), (true, short, short), (false, long, short), (false, short, long)] {
        let by_server = !copy && there == short;
        let doc = plain.replace(short, there);
        let (mut s, account, _kept) = with(&doc);
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        let day = titled(&s, "Moved");
        assert!(day.all_day && day.origin.original == Some(1_794_182_400), "midnight of the ninth: {:?}", day.origin);
        if !by_server {
            accept(&mut s, "Moved");
        }
        if copy {
            let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
            let origin = mailcraft_model::remote::Origin { original: day.origin.original, ..Default::default() };
            s.mailbox.add_event(Event { id: 0, calendar: here, origin, ..day.clone() }).unwrap();
        }
        let message = invitation(&mut s, account);
        let (head, moved) = doc.split_once("RRULE:FREQ=WEEKLY;COUNT=6").unwrap();
        let moved = &moved[moved.find("BEGIN:VEVENT").unwrap()..];
        assert!(head.contains("BEGIN:VCALENDAR"));
        let ics = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\n{moved}").replace(there, mail);
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(by_server), usize::from(!by_server)), "{mail} {there}");
        let answers = ask(&mut s, account).answers;
        assert_eq!(answers.len(), usize::from(by_server), "{mail} {there}: one way or the other");
        if let Some(answer) = answers.first() {
            assert_eq!(answer.body, doc.replacen("NEEDS-ACTION", "~", 1).replace("NEEDS-ACTION", "DECLINED").replace('~', "NEEDS-ACTION"));
        }
    }
}

/// The pages of one read name a meeting as deleted, and later as there again without the answer
/// that the server took: what it says last is what holds, and the owner is told.
#[test]
fn a_meeting_deleted_and_there_again_in_one_read_is_the_one_that_is_there() {
    for (there, lost) in [("NEEDS-ACTION", json!(["Review"])), ("ACCEPTED", json!([]))] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        ask(&mut s, account);
        let gone = DavChange { href: href(), gone: true, ..Default::default() };
        let applied = apply(&mut s, account, None, Some(DavPutOver::Done), vec![gone, change("\"3\"", &said(there))]);
        assert_eq!(applied["unanswered"], lost, "{there}");
        assert!(s.mailbox.event_changes.is_empty());
        assert_eq!(answer_of(&s, "Review"), if there == "ACCEPTED" { Response::Accepted } else { Response::None });
    }
}

/// A meeting that went and came back as the version the owner answered, in one read, while the
/// answer waits: it waits on, and goes up once.
#[test]
fn an_answer_outlives_a_deletion_that_the_same_read_takes_back() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    let event = titled(&s, "Review").id;
    let gone = DavChange { href: href(), gone: true, ..Default::default() };
    let applied = apply(&mut s, account, None, None, vec![gone, change("\"1\"", &said("NEEDS-ACTION"))]);
    assert_eq!((applied["unanswered"].clone(), applied["kept"].clone()), (json!([]), json!([])));
    assert_eq!((titled(&s, "Review").id, answer_of(&s, "Review")), (event, Response::Accepted));
    let answers = ask(&mut s, account).answers;
    assert_eq!((answers.len(), answers[0].etag.as_str()), (1, "\"1\""));
    assert!(ask(&mut s, account).answers.is_empty(), "once");
}

/// Runs follow each other within seconds while a first read goes on: an answer the server took and
/// doesn't show yet is not given up for that, only after its tries in their time.
#[test]
fn quick_runs_dont_use_up_the_tries_of_an_answer() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    apply(&mut s, account, None, Some(DavPutOver::Done), vec![]);
    let mut later = |seconds: i64| {
        s.clock.now = s.clock.now.map(|now| now + seconds);
        assert!(ask(&mut s, account).answers.is_empty(), "never put again");
        apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))])["unanswered"].clone()
    };
    for n in 0..20 {
        assert_eq!(later(5), json!([]), "run {n}");
    }
    let given_up = (0..super::dav_answers::MAX_TRIES).find(|_| later(60) != json!([]));
    assert!(given_up.is_some(), "and not for ever");
}

/// The answer went up while the computer's clock was a year ahead: with the clock right again, it
/// is given up after its tries all the same, not a year later.
#[test]
fn a_clock_that_was_ahead_leaves_no_answer_out_for_ever() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let now = s.clock.now;
    s.clock.now = now.map(|now| now + 365 * 86_400);
    apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    s.clock.now = now;
    let given_up = (0..super::dav_answers::MAX_TRIES).find(|_| {
        s.clock.now = s.clock.now.map(|now| now + 60);
        assert!(ask(&mut s, account).answers.is_empty(), "never put again");
        apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))])["unanswered"] != json!([])
    });
    assert!(given_up.is_some());
}

/// A meeting on a calendar that a listing brought after a step of the owner's: undone, the step
/// and the answer go and the calendar stays; done again, the one answer is there to send.
#[test]
fn an_answer_goes_and_comes_back_with_undo_on_a_calendar_that_came_after_a_step() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let late = format!("{}late/", COLLECTION.trim_end_matches("work/"));
    run(&mut s, "calendar.new", json!({"title": "Lunch", "start": "2026-11-20T12:00"}));
    let mut both = listing(Some(true));
    both.calendars.push(DavCalendar { href: late.clone(), name: "Late".into(), schedules: Some(true), ..Default::default() });
    let account_now = s.mailbox.account(account).unwrap();
    let (server, email) = (account_now.dav.as_ref().unwrap().identity(&account_now.email), account_now.email.clone());
    let doc = said("NEEDS-ACTION").replace("SUMMARY:Review", "SUMMARY:Later");
    let there = DavChange { href: format!("{late}m.ics"), etag: "\"1\"".into(), raw: Some(doc), gone: false };
    let read = DavRead { href: late, state: DavReadState::Read, complete: true, sync_token: "t".into(), changes: vec![there], ..Default::default() };
    let generation = s.dav_generation.get(&account).copied().unwrap_or(0);
    let download = DavDownload { account, email, server, generation, listing: Some(both), collections: vec![read], ..Default::default() };
    run(&mut s, "sync.applyDav", json!({"result": download}));
    accept(&mut s, "Later");
    for _ in 0..2 {
        run(&mut s, "edit.undo", json!({}));
    }
    assert!(s.mailbox.events.values().all(|e| e.title != "Lunch") && s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Later"), Response::None);
    for _ in 0..2 {
        run(&mut s, "edit.redo", json!({}));
    }
    assert_eq!((answer_of(&s, "Later"), ask(&mut s, account).answers.len()), (Response::Accepted, 1));
}

/// The server names a changed day by the clock of another zone than the series': sent on, the
/// series has it on that very day, and doesn't skip it.
#[test]
fn a_series_sent_on_names_its_changed_day_as_the_server_does() {
    // (Ten in New York is three in London.)
    for (named, moved) in
        [("TZID=Europe/London:20270614T150000", "Europe/London:20270615T110000"), ("TZID=Asia/Tokyo:20270614T230000", "Asia/Tokyo:20270616T090000")]
    {
        let doc = series("NEEDS-ACTION", "NEEDS-ACTION")
            .replace("DTSTART:20261102T100000Z", "DTSTART;TZID=America/New_York:20270607T100000")
            .replace("RECURRENCE-ID:20261109T100000Z", &format!("RECURRENCE-ID;{named}"))
            .replace("DTSTART:20261110T100000Z", &format!("DTSTART;TZID={moved}"));
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
        s.settle_zone();
        apply(&mut s, account, None, None, vec![change("\"2\"", &doc)]);
        let weekly = titled(&s, "Weekly").id;
        run(&mut s, "calendar.forward", json!({"id": weekly, "to": "dana@example.org", "send": true}));
        assert!(s.mailbox.event_changes.is_empty(), "nothing for the server");
        let mail = s.mailbox.messages.values().find(|m| m.subject.starts_with("FW:")).unwrap();
        let mailed = String::from_utf8_lossy(&mail.attachments[0].data).into_owned();
        assert!(mailed.contains("RECURRENCE-ID;TZID=America/New_York:20270614T100000\r\n") && !mailed.contains("EXDATE"), "{named}: {mailed}");
        assert_eq!(mailed.matches("UID:s1\r\n").count(), 2, "{named}: {mailed}");
    }
}

/// The owner changes their mind while the server's last word is that it couldn't tell the organizer: an
/// answer that waits is taken back, and that is said; one on its way is waited for. Never a refusal
/// that leaves the withdrawn answer to go.
#[test]
fn a_changed_mind_takes_back_what_waits_also_where_the_organizer_couldnt_be_told() {
    let failed = said("ACCEPTED").replace("ORGANIZER:", "ORGANIZER;SCHEDULE-STATUS=\"5.1\":");
    for mail in [false, true] {
        for out in [false, true] {
            let (mut s, account, _kept) = with(&failed);
            let id = titled(&s, "Review").id;
            let message = invitation(&mut s, account);
            let who = if mail { json!({"message": message}) } else { json!({"id": id}) };
            let answer = |response: &str| {
                let mut params = who.clone();
                (params["response"], params["send"]) = (json!(response), json!(true));
                params
            };
            run(&mut s, "calendar.respond", answer("decline"));
            if out {
                assert_eq!(ask(&mut s, account).answers.len(), 1);
                assert!(refusal(&mut s, "calendar.respond", answer("accept")).contains("still on its way"));
                assert_eq!((s.mailbox.event_changes.len(), answer_of(&s, "Review")), (1, Response::Declined));
                continue;
            }
            // (Any other refusal leaves it as it was.)
            for wrong in [("comment", json!("Sorry")), ("send", Value::Null)] {
                let mut params = answer("accept");
                params[wrong.0] = wrong.1;
                refusal(&mut s, "calendar.respond", params);
                assert_eq!((s.mailbox.event_changes.len(), answer_of(&s, "Review")), (1, Response::Declined), "{}", wrong.0);
            }
            let told = run(&mut s, "calendar.respond", answer("accept"));
            assert_eq!((told["sent"].clone(), told["already"].clone(), told["undelivered"].clone()), (json!(false), json!(true), json!(["Review"])));
            assert_eq!((s.mailbox.event_changes.len(), answer_of(&s, "Review"), outbox(&s)), (0, Response::Accepted, 0), "mail: {mail}");
            assert!(ask(&mut s, account).answers.is_empty());
        }
    }
}

/// An answer that waits though the owner's yes isn't there.
fn accept_unasked(s: &mut Session, account: Id) {
    sends(s, account, true);
    accept(s, "Review");
    s.mailbox.account_mut(account).unwrap().dav.as_mut().unwrap().send_calendars = None;
}

/// An answer the owner replaced doesn't come back to go by an agent's undo without their yes.
#[test]
fn an_agent_doesnt_bring_back_an_answer_the_owner_replaced() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    let id = titled(&s, "Review").id;
    run(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    assert_eq!(s.undo_reverts(false), Some(crate::agent::Class::Send));
    s.agent = Some(Vec::new());
    refusal(&mut s, "edit.undo", json!({}));
    s.agent = None;
    assert_eq!(answer_of(&s, "Review"), Response::Declined);
    // The owner's own Undo asks nobody.
    assert!(s.undo());
    let body = &ask(&mut s, account).answers[0].body;
    assert!(body.contains("PARTSTAT=ACCEPTED"), "{body}");
}

/// What was given up with the yes doesn't come back with Undo or Redo, to go under a later yes.
#[test]
fn undo_doesnt_bring_back_an_answer_that_ended_with_the_yes() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    let id = titled(&s, "Review").id;
    run(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    assert_eq!(crate::cmd::dav_account::answer_sending(&mut s, account, Some(false), None).unwrap(), ["Review"]);
    sends(&mut s, account, true);
    assert!(!s.undo() && !s.redo());
    assert!(s.mailbox.event_changes.is_empty() && ask(&mut s, account).answers.is_empty());
    // Where nothing was given up, the steps stay.
    run(&mut s, "calendar.new", json!({"title": "Lunch", "start": "2026-11-13T12:00", "end": "2026-11-13T13:00"}));
    sends(&mut s, account, false);
    assert!(s.undo());
}

/// The owner no longer lets changes go to the server while an answer waits: it is given up and said, and
/// doesn't go should they let it again. One that is out is still settled by what the server shows.
#[test]
fn an_answer_that_waits_ends_with_the_owners_yes() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    // (Said again, it takes nothing back.)
    assert!(crate::cmd::dav_account::answer_sending(&mut s, account, Some(true), None).unwrap().is_empty());
    assert_eq!(crate::cmd::dav_account::answer_sending(&mut s, account, Some(false), None).unwrap(), ["Review"]);
    assert_eq!((s.mailbox.event_changes.len(), answer_of(&s, "Review")), (0, Response::None));
    sends(&mut s, account, true);
    assert!(ask(&mut s, account).answers.is_empty());
    // The yes went another way (a home on another server beside it, a file from elsewhere).
    accept(&mut s, "Review");
    let homes = ["https://dav.example.org/cal/ada/", "https://other.example.org/cal/ada/"];
    assert_eq!(run(&mut s, "account.davSet", json!({"id": account, "calendarHomes": homes}))["unanswered"], json!([]));
    assert!(ask(&mut s, account).answers.is_empty());
    let took = apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    assert_eq!((took["unsent"].clone(), s.mailbox.event_changes.len()), (json!(["Review"]), 0));
    // Nor under the next yes, given before any run: it was given for the one before, or came in a file.
    accept_unasked(&mut s, account);
    assert_eq!(crate::cmd::dav_account::answer_sending(&mut s, account, Some(true), None).unwrap(), ["Review"]);
    assert_eq!(s.mailbox.event_changes.len(), 0);
    // Out already.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    assert!(crate::cmd::dav_account::answer_sending(&mut s, account, Some(false), None).unwrap().is_empty());
    let took = apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"2\"", &said("ACCEPTED"))]);
    assert_eq!((took["sent"].clone(), took["unanswered"].clone()), (json!(1), json!([])));
}

/// The iCalendar part of the invitation in `message`: Bo's meeting `uid`, or (`day`) one day of it.
fn invite_to(s: &mut Session, account: Id, uid: &str, day: &str) -> Id {
    let message = invitation(s, account);
    let day = if day.is_empty() { String::new() } else { format!("RECURRENCE-ID:{day}\r\n") };
    let ics = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:{uid}\r\n{day}DTSTART:20261109T100000Z\r\nDURATION:PT1H\r\nSUMMARY:Day\r\n\
ORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
    message
}

/// A meeting whose own `UID` reads like the name of a day of another series (`s1#20261109T100000Z`) is not
/// that day: an invitation to the day neither answers it nor takes its waiting answer back. Nor the other
/// way round: an invitation to a meeting with such a `UID` isn't about the changed day.
#[test]
fn a_meeting_with_a_uid_like_a_days_name_is_not_that_day() {
    let alone = said("NEEDS-ACTION").replace("UID:m1", "UID:s1#20261109T100000Z");
    let days = series("NEEDS-ACTION", "NEEDS-ACTION");
    for (doc, title, uid, day) in [(&alone, "Review", "s1", "20261109T100000Z"), (&days, "Moved", "s1#20261109T100000Z", "")] {
        for waits in [false, true] {
            let (mut s, account, _kept) = with(doc);
            if waits {
                accept(&mut s, title);
            }
            let message = invite_to(&mut s, account, uid, day);
            let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
            assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(false), 1), "{title}, waits: {waits}");
            // The mail is about what the invitation named.
            let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
            let reply = s.mailbox.messages.values().find(|m| m.folder == folder).unwrap();
            let ics = String::from_utf8_lossy(&reply.attachments[0].data).to_string();
            assert!(ics.contains(&format!("\r\nUID:{uid}\r\n")) && ics.contains("RECURRENCE-ID") != day.is_empty(), "{ics}");
            assert_eq!(answer_of(&s, title), if waits { Response::Accepted } else { Response::None }, "{title}");
            assert_eq!(ask(&mut s, account).answers.len(), usize::from(waits), "{title}");
        }
    }
    // The same names where they do mean the same: answered through the server.
    for (doc, title, uid, day) in [(&alone, "Review", "s1#20261109T100000Z", ""), (&days, "Moved", "s1", "20261109T100000Z")] {
        let (mut s, account, _kept) = with(doc);
        let message = invite_to(&mut s, account, uid, day);
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s), answer_of(&s, title)), (json!(true), 0, Response::Declined), "{title}");
    }
}

/// An answer to the server that gave way to a mailed one doesn't come back, by the owner's Undo or Redo or
/// an agent's, whether the mail still waits, is on its way or went: the organizer would hear two.
#[test]
fn an_answer_that_gave_way_to_a_mail_stays_away() {
    let start = |kind, waits: bool| {
        let (mut s, account, kept) = with(&said("NEEDS-ACTION"));
        s.mailbox.account_mut(account).unwrap().kind = kind;
        if waits {
            accept(&mut s, "Review");
        }
        // (Here as well, so that the mail is answered by mail.)
        let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
        let copy = Event { id: 0, calendar: here, origin: Default::default(), title: "Here".into(), ..titled(&s, "Review") };
        s.mailbox.add_event(copy).unwrap();
        let message = invitation(&mut s, account);
        run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((outbox(&s), s.mailbox.event_changes.len()), (1, 0));
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let reply = s.mailbox.messages.values().find(|m| m.folder == folder).unwrap().id;
        (s, account, reply, kept)
    };
    for kind in [mailcraft_model::AccountKind::Imap, mailcraft_model::AccountKind::Jmap] {
        for (going, sent, agent) in [(false, false, false), (false, false, true), (true, false, false), (true, true, false), (true, true, true)] {
            let (mut s, account, reply, _kept) = start(kind, true);
            if going {
                s.send_marking(account, &[reply]);
            }
            if sent {
                let done = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
                s.mailbox.move_message(reply, done).unwrap();
                s.sending_answered(account);
            }
            s.agent = agent.then(|| crate::agent::Class::ALL.to_vec());
            for id in ["edit.undo", "edit.undo", "edit.redo", "edit.redo"] {
                let _ = s.run(id, &json!({}));
                assert!(s.mailbox.event_changes.is_empty(), "{kind:?} {id}, going: {going}, sent: {sent}, agent: {agent}");
            }
            s.agent = None;
            assert!(ask(&mut s, account).answers.is_empty());
        }
        // Where nothing gave way, the steps stay.
        assert!(start(kind, false).0.undo_label().is_some());
    }
    // And where no mail went: back to what the server has.
    let (mut s, _, _kept) = with(&said("TENTATIVE"));
    accept(&mut s, "Review");
    let id = titled(&s, "Review").id;
    run(&mut s, "calendar.respond", json!({"id": id, "response": "tentative", "send": true}));
    assert!(s.undo() && s.mailbox.event_changes.len() == 1);
}

/// The answer the server has already needs no room among the changes that wait.
#[test]
fn an_answer_the_server_has_already_needs_no_room() {
    let (mut s, account, _kept) = with(&said("ACCEPTED"));
    let other = |n: usize| mailcraft_model::remote::EventChange { account, remote: format!("x{n}"), ..Default::default() };
    s.mailbox.event_changes = (0..mailcraft_model::remote::MAX_EVENT_CHANGES).map(other).collect();
    let id = titled(&s, "Review").id;
    let told = run(&mut s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}));
    assert_eq!((told["already"].clone(), told["sent"].clone()), (json!(true), json!(false)));
    assert!(refusal(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true})).contains("Too many"));
}

/// The owner's yes ends while an answer is out, and is given again: an answer that then turns out never to
/// have arrived isn't put again under the new yes. One that arrived is through all the same.
#[test]
fn an_answer_out_under_a_yes_that_ended_isnt_put_again() {
    for arrived in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        assert_eq!(ask(&mut s, account).answers.len(), 1);
        apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![]);
        sends(&mut s, account, false);
        sends(&mut s, account, true);
        let there = if arrived { change("\"2\"", &said("ACCEPTED")) } else { change("\"1\"", &said("NEEDS-ACTION")) };
        let took = apply(&mut s, account, None, None, vec![there]);
        let lost = if arrived { json!([]) } else { json!(["Review"]) };
        assert_eq!((took["sent"].clone(), took["unanswered"].clone()), (json!(u8::from(arrived)), lost));
        s.clock.now = s.clock.now.map(|now| now + 90_000);
        assert!(s.mailbox.event_changes.is_empty() && ask(&mut s, account).answers.is_empty());
    }
}

/// An answer that never left is said not to have been sent, whatever ended it; one that did may be there.
#[test]
fn what_never_left_is_told_apart_from_what_may_be_there() {
    for left in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        if left {
            ask(&mut s, account);
        }
        let took = apply(&mut s, account, None, None, vec![change("\"2\"", &said("NEEDS-ACTION"))]);
        let named = |yes: bool| if yes { json!(["Review"]) } else { json!([]) };
        assert_eq!((took["unsent"].clone(), took["unanswered"].clone()), (named(!left), named(left)));
    }
}

/// The mails of answers in the Outbox.
fn replies(s: &Session) -> Vec<Id> {
    let outbox = |m: &Message| s.mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Outbox);
    s.mailbox.messages.values().filter(|m| outbox(m)).map(|m| m.id).collect()
}

/// How many answers wait or are on their way, by either route.
fn live(s: &Session) -> usize {
    replies(s).len() + s.mailbox.event_changes.len()
}

/// Ada's mailbox where the meeting is on the server and here as well: answered in the calendar it goes
/// through the server, answered from the invitation (the third) by mail.
fn both_ways(kind: mailcraft_model::AccountKind, doc: &str) -> (Session, Id, Id, Kept) {
    let (mut s, account, kept) = with(doc);
    s.mailbox.account_mut(account).unwrap().kind = kind;
    let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
    let copy = Event { id: 0, calendar: here, origin: Default::default(), title: "Here".into(), ..titled(&s, "Review") };
    s.mailbox.add_event(copy).unwrap();
    let message = invitation(&mut s, account);
    (s, account, message, kept)
}

/// Another calendar of the account that has the same meeting (the one of [`OTHER`]).
fn with_other_copy(s: &mut Session, account: Id, doc: &str) {
    let mut both = listing(Some(true));
    both.calendars.push(DavCalendar { href: OTHER.into(), name: "Other".into(), ..both.calendars[0].clone() });
    apply_in(s, account, OTHER, Some(both), None, vec![other("\"1\"", doc)]);
}

fn other(etag: &str, raw: &str) -> DavChange {
    DavChange { href: format!("{OTHER}m.ics"), ..change(etag, raw) }
}

const OTHER: &str = "https://dav.example.org/cal/ada/other/";

/// The server's copy of the meeting in the calendar `home`.
fn theirs(s: &Session, home: &str) -> Id {
    s.mailbox.events.values().find(|e| e.origin.id.starts_with(home)).unwrap().id
}

/// What is asked of `calendar.respond` for `response` by mail or through the server.
fn by(s: &Session, mail: bool, message: Id, response: &str) -> Value {
    to(s, if mail { None } else { Some(COLLECTION) }, message, response)
}

/// The same for the copy in the calendar `home`, or by mail (none).
fn to(s: &Session, home: Option<&str>, message: Id, response: &str) -> Value {
    let (key, id) = home.map_or(("message", message), |home| ("id", theirs(s, home)));
    json!({key: id, "response": response, "send": true})
}

/// Moves the one answer there is on to `state`: `going`, `gone` or `failed`; `waiting` is as it is.
fn becomes(s: &mut Session, account: Id, mail: bool, state: &str, word: &str) {
    becomes_in(s, account, if mail { None } else { Some(COLLECTION) }, state, word);
}

fn becomes_in(s: &mut Session, account: Id, home: Option<&str>, state: &str, word: &str) {
    if state == "waiting" {
        return;
    }
    let Some(home) = home else {
        let reply = replies(s)[0];
        s.send_marking(account, &[reply]);
        match state {
            "gone" => {
                let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
                s.mailbox.move_message(reply, sent).unwrap();
                s.sending_answered(account);
            }
            "failed" => {
                crate::cmd::graph_send::hold_in_outbox(&mut s.mailbox, account, &[(reply, "No such address".into())], false);
            }
            _ => {}
        }
        s.mailbox_changed();
        return;
    };
    assert_eq!(ask(s, account).answers.len(), 1);
    let shows = |etag: &str, word: &str| vec![DavChange { href: format!("{home}m.ics"), ..change(etag, &said(word)) }];
    match state {
        "gone" => apply_in(s, account, home, None, Some(DavPutOver::Done), shows("\"2\"", word)),
        "failed" => apply_in(s, account, home, None, Some(DavPutOver::Refused), shows("\"1\"", "NEEDS-ACTION")),
        _ => Value::Null,
    };
}

/// The rule itself, over everything it is about: whichever way the first answer went and whatever became of
/// it, whichever way the second goes, and whatever is undone and redone after, at most one waits or goes,
/// and it is never the older one while the newer is there.
#[test]
fn at_most_one_answer_waits_or_goes_whichever_way_they_go() {
    use mailcraft_model::AccountKind::{Imap, Jmap};
    let mut wrong = Vec::new();
    // By mail, or to the server's copy in one calendar or in another.
    let ways = [None, Some(COLLECTION), Some(OTHER)];
    for kind in [Imap, Jmap] {
        for (first, second) in ways.into_iter().flat_map(|first| ways.map(|second| (first, second))) {
            for state in ["waiting", "going", "gone", "failed"] {
                for (then, agent) in [("waiting", false), ("waiting", true), ("going", false), ("going", true), ("gone", false)] {
                    let case = format!("{kind:?}, {first:?} then {second:?}, first {state}, second {then}, agent: {agent}");
                    let (mut s, account, message, _kept) = both_ways(kind, &said("NEEDS-ACTION"));
                    with_other_copy(&mut s, account, &said("NEEDS-ACTION"));
                    let params = to(&s, first, message, "tentative");
                    run(&mut s, "calendar.respond", params);
                    becomes_in(&mut s, account, first, state, "TENTATIVE");
                    let (params, older) = (to(&s, second, message, "accept"), replies(&s));
                    if state == "going" {
                        let was = s.mailbox.clone();
                        match s.run("calendar.respond", &params) {
                            Ok(_) => wrong.push(format!("{case}: given beside one on its way")),
                            Err(e) => {
                                assert!(
                                    e.to_string().contains(if first.is_none() { "being sent by mail" } else { "still on its way" }),
                                    "{case}: {e}"
                                );
                                assert!(s.mailbox == was, "{case}: a refusal changes nothing");
                            }
                        }
                        continue;
                    }
                    let told = run(&mut s, "calendar.respond", params);
                    let named = if older.is_empty() { Value::Null } else { json!(["Review"]) };
                    if told["takenBack"] != named {
                        wrong.push(format!("{case}: said {}", told["takenBack"]));
                    }
                    let newer = replies(&s).into_iter().find(|m| !older.contains(m));
                    if live(&s) != 1 || newer.is_some() != second.is_none() {
                        wrong.push(format!("{case}: {} after the second", live(&s)));
                        continue;
                    }
                    becomes_in(&mut s, account, second, then, "ACCEPTED");
                    s.agent = agent.then(|| crate::agent::Class::ALL.to_vec());
                    for (n, step) in ["edit.undo", "edit.undo", "edit.undo", "edit.redo", "edit.redo", "edit.redo"].into_iter().enumerate() {
                        let _ = s.run(step, &json!({}));
                        let old = older.iter().any(|m| replies(&s).contains(m));
                        let there = newer.is_some_and(|m| s.mailbox.message(m).is_some());
                        if live(&s) > 1 || (there && (old || !s.mailbox.event_changes.is_empty())) || (then == "gone" && live(&s) > 0) {
                            wrong.push(format!("{case}: {} after step {n}, {step}", live(&s)));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// The one that took the last one's place may have been given up in between, or be the answer the server
/// has: no step from further back holds one that comes again.
#[test]
fn no_step_from_further_back_puts_an_older_answer_beside_a_newer_one() {
    use mailcraft_model::AccountKind::{Imap, Jmap};
    for kind in [Imap, Jmap] {
        // Through the server, taken back for what it has already, and then by mail.
        let (mut s, account, message, _kept) = both_ways(kind, &said("TENTATIVE"));
        for (mail, response) in [(false, "accept"), (false, "tentative"), (true, "decline")] {
            let params = by(&s, mail, message, response);
            run(&mut s, "calendar.respond", params);
        }
        becomes(&mut s, account, true, "going", "");
        for step in ["edit.undo", "edit.undo", "edit.redo", "edit.redo"] {
            let _ = s.run(step, &json!({}));
            assert_eq!((live(&s), replies(&s).len()), (1, 1), "{kind:?} {step}");
        }
        // By mail, deleted from the Outbox by hand, and then through the server.
        let (mut s, account, message, _kept) = both_ways(kind, &said("NEEDS-ACTION"));
        let params = by(&s, true, message, "tentative");
        run(&mut s, "calendar.respond", params);
        let first = replies(&s)[0];
        run(&mut s, "mail.delete", json!({"id": first}));
        let params = by(&s, false, message, "accept");
        assert!(run(&mut s, "calendar.respond", params).get("takenBack").is_none());
        for step in ["edit.undo", "edit.undo"] {
            let _ = s.run(step, &json!({}));
        }
        assert!(replies(&s).is_empty() && s.mailbox.event_changes.len() == 1, "{kind:?}");
        s.send_marking(account, &[first]);
        assert_eq!(live(&s), 1);
    }
}

/// Declined by mail, which is stuck in the Outbox, and then given the answer the server has already:
/// nothing is sent, and the mail doesn't go either.
#[test]
fn a_mail_that_is_stuck_doesnt_go_after_the_answer_the_server_has() {
    for doc in [said("ACCEPTED"), said("ACCEPTED").replace("ORGANIZER:", "ORGANIZER;SCHEDULE-STATUS=\"5.1\":")] {
        let (mut s, account, message, _kept) = both_ways(mailcraft_model::AccountKind::Imap, &doc);
        let params = by(&s, true, message, "decline");
        run(&mut s, "calendar.respond", params);
        let mail = replies(&s)[0];
        let params = by(&s, false, message, "accept");
        // (Whoever gives it: an agent's command does the same.)
        s.agent = Some(crate::agent::Class::ALL.to_vec());
        let told = run(&mut s, "calendar.respond", params);
        assert_eq!((told["already"].clone(), told["takenBack"].clone(), live(&s)), (json!(true), json!(["Review"]), 0));
        // Kept where a deleted message is, not dropped.
        assert_eq!(s.mailbox.message(mail).map(|m| m.folder), s.mailbox.folder_of_kind(account, FolderKind::Deleted));
    }
}

/// Only an answer to that very meeting gives way: not one to the series for one of its days, to another
/// organizer's meeting with the same `UID`, of another account, nor what only looks like an answer.
#[test]
fn a_mail_that_answers_something_else_stays() {
    // To the series and to its changed day, by mail each: the server has neither.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    s.switch_dav(None);
    let day = "20261109T100000Z";
    for (uid, day, response, left) in
        [("s1", "", "accept", 1), ("s1", day, "decline", 2), ("s1", day, "tentative", 2), ("S1", "", "decline", 2), ("s2", "", "accept", 3)]
    {
        let message = invite_to(&mut s, account, uid, day);
        run(&mut s, "calendar.respond", json!({"message": message, "response": response, "send": true}));
        assert_eq!(replies(&s).len(), left, "{uid} {day} {response}");
    }
    // A mail that isn't an answer of Ada's to Bo's meeting, for each reason one.
    let (mut s, _, message, _kept) = both_ways(mailcraft_model::AccountKind::Imap, &said("NEEDS-ACTION"));
    let params = by(&s, true, message, "tentative");
    run(&mut s, "calendar.respond", params);
    let mail = replies(&s)[0];
    let was = Message::clone(s.mailbox.message(mail).unwrap());
    let ics = String::from_utf8(was.attachments[0].data.to_vec()).unwrap();
    for (from, to) in [
        ("bo@example.org", "eve@example.org"),
        ("ada@example.org", "cy@example.org"),
        ("METHOD:REPLY", "METHOD:PUBLISH"),
        ("BEGIN:VEVENT", "BEGIN:VNOTHING"),
    ] {
        let before = s.mailbox.clone();
        s.mailbox.message_mut(mail).unwrap().attachments[0].data = ics.replace(from, to).into_bytes().into();
        let params = by(&s, false, message, "accept");
        assert!(run(&mut s, "calendar.respond", params).get("takenBack").is_none(), "{to}");
        assert_eq!(live(&s), 2, "{to}");
        s.mailbox = before;
    }
}

/// An answer that was out when the yes ended is given up for good: Undo of something that touched the
/// meeting doesn't take that word away.
#[test]
fn undo_doesnt_let_an_answer_go_again_under_a_later_yes() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION").replace("SUMMARY:", "CATEGORIES:Team\r\nSUMMARY:"));
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    // (A step while it is out that touches the meeting, and so holds the answer without the mark.)
    run(&mut s, "category.set", json!({"name": "Team", "color": "#C04040"}));
    run(&mut s, "category.rename", json!({"from": "Team", "to": "Crew"}));
    assert_eq!(titled(&s, "Review").categories, ["Crew"]);
    sends(&mut s, account, false);
    sends(&mut s, account, true);
    for step in ["edit.undo", "edit.redo"] {
        let _ = s.run(step, &json!({}));
        assert!(s.mailbox.event_changes.iter().all(|c| c.withdrawn), "{step}");
    }
    apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    s.clock.now = s.clock.now.map(|now| now + 90_000);
    assert!(ask(&mut s, account).answers.is_empty() && s.mailbox.event_changes.is_empty());
}

/// A series whose own `UID` reads like a day of another, with a day of its own changed in the same mail: the
/// mail is about that series, however its day is written.
#[test]
fn a_series_with_a_uid_like_a_days_name_and_a_changed_day_is_that_series() {
    for zone in ["Z", ""] {
        let (mut s, account, _kept) = with(&series("NEEDS-ACTION", "NEEDS-ACTION"));
        let message = invite_to(&mut s, account, "s1#20261109T100000Z", "");
        let part = String::from_utf8(s.mailbox.message(message).unwrap().attachments[0].data.to_vec()).unwrap();
        let event = part.split_once("BEGIN:VEVENT").unwrap().1.split_once("END:VCALENDAR").unwrap().0;
        let day = format!("BEGIN:VEVENT{}", event.replace("DTSTART:20261109", &format!("RECURRENCE-ID:20261116T100000{zone}\r\nDTSTART:20261117")));
        let both = part.replace("DURATION", "RRULE:FREQ=WEEKLY;COUNT=6\r\nDURATION").replace("END:VCALENDAR", &format!("{day}END:VCALENDAR"));
        s.mailbox.message_mut(message).unwrap().attachments[0].data = both.into_bytes().into();
        run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!(answer_of(&s, "Moved"), Response::None);
        let reply = s.mailbox.message(replies(&s)[0]).unwrap();
        let ics = String::from_utf8_lossy(&reply.attachments[0].data).to_string();
        assert!(ics.contains("\r\nUID:s1#20261109T100000Z\r\n") && !ics.contains("RECURRENCE-ID"), "{ics}");
    }
    // And a day alone that is named by a time without a zone is still a day.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let message = invite_to(&mut s, account, "s9", "20261109T100000");
    let about = run(&mut s, "calendar.invitation", json!({"message": message}));
    assert_eq!((about["uid"].clone(), about["occurrence"].clone()), (json!("s9"), json!("2026-11-09")));
}

/// An answer that is forwarded to a colleague is a mail to the colleague: it goes, whatever is answered
/// meanwhile. One to the organizer counts whoever else gets it.
#[test]
fn an_answer_that_is_forwarded_is_no_answer() {
    for (to, cc, counts) in [
        ("cy@example.org", "", false),
        ("bo@example.org", "", true),
        (" BO@Example.org ", "cy@example.org", true),
        ("cy@example.org", "bo@example.org", true),
    ] {
        for first in [false, true] {
            let (mut s, account, message, _kept) = both_ways(mailcraft_model::AccountKind::Imap, &said("NEEDS-ACTION"));
            let params = by(&s, true, message, "decline");
            run(&mut s, "calendar.respond", params);
            becomes(&mut s, account, true, "gone", "");
            let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
            let answer = s.mailbox.messages.values().find(|m| m.folder == sent).unwrap().id;
            run(&mut s, "mail.forward", json!({"id": answer}));
            run(&mut s, "compose.set", json!({"to": to.trim(), "cc": cc}));
            run(&mut s, "compose.send", json!({"confirmed": true}));
            let forward = replies(&s)[0];
            assert!(s.mailbox.message(forward).unwrap().attachments.iter().any(|a| a.name == "response.ics"));
            s.mailbox.message_mut(forward).unwrap().to[0].email = to.into();
            let params = by(&s, first, message, "accept");
            let told = run(&mut s, "calendar.respond", params);
            assert_eq!((replies(&s).contains(&forward), told.get("takenBack").is_some()), (!counts, counts), "{to} {cc}");
        }
    }
}

/// The day an answer by mail is about is named by its instant, so that it is known again however the next
/// invitation or the server's document writes it; a date stays one.
#[test]
fn an_answer_to_a_day_is_known_again_whatever_zone_names_it() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    s.switch_dav(None);
    let zoned = |s: &mut Session, named: &str| {
        let message = invite_to(s, account, "s7", "20261109T100000Z");
        let part = String::from_utf8(s.mailbox.message(message).unwrap().attachments[0].data.to_vec()).unwrap();
        let part = part.replace("RECURRENCE-ID:20261109T100000Z", &format!("RECURRENCE-ID{named}"));
        s.mailbox.message_mut(message).unwrap().attachments[0].data = part.into_bytes().into();
        message
    };
    let day = |s: &Session| {
        let reply = s.mailbox.message(replies(s)[0]).unwrap();
        let ics = String::from_utf8_lossy(&reply.attachments[0].data).to_string();
        ics.lines().find(|line| line.starts_with("RECURRENCE-ID")).unwrap().to_string()
    };
    for named in [
        ";TZID=America/New_York:20261109T050000",
        ";TZID=Europe/Berlin:20261109T110000",
        ":20261109T100000Z",
        ":20261109T1000Z",
        ":20261109t100000z",
        ":2026-11-09T10:00:00Z",
    ] {
        let message = zoned(&mut s, named);
        let about = run(&mut s, "calendar.invitation", json!({"message": message}));
        assert_eq!((about["uid"].clone(), about["occurrence"].clone()), (json!("s7"), json!("2026-11-09")), "{named}");
        run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((replies(&s).len(), day(&s).as_str()), (1, "RECURRENCE-ID:20261109T100000Z"), "{named}");
    }
    // Without a zone it is as written, in the usual spelling; and a date is a date.
    for (named, written) in [
        (":2026-11-09T10:00:00", "RECURRENCE-ID:20261109T100000"),
        (";VALUE=DATE:20261109", "RECURRENCE-ID;VALUE=DATE:20261109"),
        (";VALUE=DATE:2026-11-09", "RECURRENCE-ID;VALUE=DATE:20261109"),
    ] {
        for m in replies(&s) {
            s.mailbox.remove_message(m).unwrap();
        }
        let message = zoned(&mut s, named);
        run(&mut s, "calendar.respond", json!({"message": message, "response": "tentative", "send": true}));
        assert_eq!(day(&s), written, "{named}");
    }
}

/// The organizer's side: an answer that names the day in UTC is about that day of the series, also where the
/// series repeats in another zone, and its day there is another than in UTC.
#[test]
fn an_answer_that_names_its_day_in_utc_finds_the_organizers_day() {
    for zone in ["America/New_York", "Europe/London"] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named(zone));
        s.settle_zone();
        let calendar = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
        let own = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:own\r\nDTSTART;TZID=America/New_York:20261102T210000\r\nDURATION:PT1H\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\n\
SUMMARY:Late\r\nORGANIZER:mailto:ada@example.org\r\nATTENDEE:mailto:bo@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let here = s.clock.zone.unwrap();
        let event = mailcraft_ical::parse(own, &|at| here.offset_at(at)).events.remove(0);
        let series = s.mailbox.add_event(Event { calendar, ..event }).unwrap();
        let message = invite_to(&mut s, account, "own", "20261110T020000Z");
        let part = String::from_utf8(s.mailbox.message(message).unwrap().attachments[0].data.to_vec()).unwrap();
        let part = part
            .replace("METHOD:REQUEST", "METHOD:REPLY")
            .replace("mailto:bo", "mailto:x")
            .replace("mailto:ada", "mailto:bo")
            .replace("mailto:x", "mailto:ada");
        s.mailbox.message_mut(message).unwrap().attachments[0].data = part.into_bytes().into();
        let about = run(&mut s, "calendar.invitation", json!({"message": message}));
        assert_eq!(about["event"], json!(series), "{zone}: {about}");
    }
}

/// A mail that may have been sent is taken out too, and is not said to be unsent.
#[test]
fn an_answer_that_may_have_been_sent_is_said_apart() {
    for (held, key) in
        [(crate::cmd::graph_send::MAY_HAVE_GONE, "mayHaveGone"), ("It wasn't sent: no such address. Change it, or send it again.", "takenBack")]
    {
        for second in [false, true] {
            let (mut s, _, message, _kept) = both_ways(mailcraft_model::AccountKind::Imap, &said("NEEDS-ACTION"));
            let params = by(&s, true, message, "decline");
            run(&mut s, "calendar.respond", params);
            let mail = replies(&s)[0];
            s.mailbox.message_mut(mail).unwrap().set_held(held.into(), false);
            let params = by(&s, second, message, "accept");
            let told = run(&mut s, "calendar.respond", params);
            let named: Vec<&str> = ["takenBack", "mayHaveGone"].into_iter().filter(|key| told[*key] == json!(["Review"])).collect();
            assert_eq!((named, live(&s)), (vec![key], 1), "{held}");
        }
    }
}

/// Two copies are of one meeting only when the `UID`, the day and the organizer are the same: an answer to
/// another one is left to go. And the days of a series are told by their instants.
#[test]
fn an_answer_to_another_copy_gives_way_only_for_the_same_meeting() {
    for (doc, one, same) in [
        (series("NEEDS-ACTION", "NEEDS-ACTION"), true, true),
        (
            series("NEEDS-ACTION", "NEEDS-ACTION").replace("RECURRENCE-ID:20261109T100000Z", "RECURRENCE-ID;TZID=America/New_York:20261109T050000"),
            true,
            true,
        ),
        (series("NEEDS-ACTION", "NEEDS-ACTION").replace("bo@example.org", "eve@example.org"), true, false),
        (series("NEEDS-ACTION", "NEEDS-ACTION").replace("UID:s1", "UID:s2"), true, false),
        (series("NEEDS-ACTION", "NEEDS-ACTION"), false, false),
    ] {
        let (mut s, account, _kept) = with(&series("NEEDS-ACTION", "NEEDS-ACTION"));
        with_other_copy(&mut s, account, &doc);
        let copy =
            |s: &Session, home: &str, title: &str| s.mailbox.events.values().find(|e| e.origin.id.starts_with(home) && e.title == title).unwrap().id;
        let first = copy(&s, COLLECTION, "Moved");
        run(&mut s, "calendar.respond", json!({"id": first, "response": "tentative", "send": true}));
        let second = copy(&s, OTHER, if one { "Moved" } else { "Weekly" });
        run(&mut s, "calendar.respond", json!({"id": second, "response": "accept", "send": true}));
        assert_eq!(s.mailbox.event_changes.len(), if same { 1 } else { 2 }, "{doc}");
        assert!(s.mailbox.event_changes.iter().any(|c| c.event == second));
    }
}

/// An answer that goes takes away only itself: a category that was renamed meanwhile stays renamed, however
/// the answer ends.
#[test]
fn an_answer_that_is_taken_back_leaves_the_rest_of_the_meeting() {
    for end in ["yes ends", "refused", "changed mind", "by mail"] {
        let doc = said("NEEDS-ACTION").replace("SUMMARY:", "CATEGORIES:Team\r\nSUMMARY:");
        let (mut s, account, message, _kept) = both_ways(mailcraft_model::AccountKind::Imap, &doc);
        let params = by(&s, false, message, "accept");
        run(&mut s, "calendar.respond", params);
        run(&mut s, "category.set", json!({"name": "Team", "color": "#C04040"}));
        run(&mut s, "category.rename", json!({"from": "Team", "to": "Crew"}));
        match end {
            "yes ends" => sends(&mut s, account, false),
            "refused" => {
                ask(&mut s, account);
                apply(&mut s, account, None, Some(DavPutOver::Refused), vec![]);
            }
            "changed mind" => {
                let params = by(&s, false, message, "decline");
                run(&mut s, "calendar.respond", params);
            }
            _ => {
                let params = by(&s, true, message, "decline");
                run(&mut s, "calendar.respond", params);
            }
        }
        let left = if end == "changed mind" { Response::Declined } else { Response::None };
        assert_eq!((titled(&s, "Review").categories, answer_of(&s, "Review")), (vec!["Crew".to_string()], left), "{end}");
    }
}

/// How many times of Bo's weekly series `s1` something else takes (#2088), with `doc` on the server; and
/// how many documents were read for it.
fn weekly_against(doc: &str) -> (Value, usize) {
    let (mut s, account, _kept) = with(doc);
    let message = invitation(&mut s, account);
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:s1\r\nDTSTART:20261102T100000Z\r\nDURATION:PT1H\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\nSUMMARY:Weekly\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";
    s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.as_bytes().to_vec())];
    let reads = || crate::dav_raw::READS.with(std::cell::Cell::get);
    let before = reads();
    let told = run(&mut s, "calendar.invitation", json!({"message": message}));
    (told["series"].clone(), reads() - before)
}

/// Only a day of the series that was moved leaves its time. A meeting of its own whose `UID` reads like
/// that day's name takes one.
#[test]
fn a_meeting_named_like_a_day_of_the_series_takes_a_time_of_it() {
    let at = |doc: String, start: &str, end: &str| doc.replace("20261120T100000Z", start).replace("20261120T110000Z", end);
    let own = said("NEEDS-ACTION").replace("UID:m1", "UID:s1#20261109T100000Z");
    let own = at(own, "20261109T103000Z", "20261109T113000Z");
    assert_eq!(weekly_against(&own).0, json!({"times": 4, "taken": 1}));
    let day = said("NEEDS-ACTION").replace("UID:m1", "UID:s1\r\nRECURRENCE-ID:20261109T100000Z");
    let day = at(day, "20261109T150000Z", "20261109T160000Z");
    assert_eq!(weekly_against(&day).0, json!({"times": 3, "taken": 0}));
}

/// The server's document of a series is read as often for forty changed days as for two.
#[test]
fn a_series_with_many_changed_days_is_read_once_for_all_of_them() {
    let changed = |days: u32| {
        let days: String = (1..=days)
            .map(|n| {
                let date = mailcraft_time::Date::new(2026, 12, 1).unwrap().add_days(i64::from(n)).iso().replace('-', "");
                format!(
                    "BEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID:{date}T100000Z\r\nDTSTART:{date}T120000Z\r\nDURATION:PT1H\r\nSUMMARY:Day {n}\r\n\
ORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\n"
                )
            })
            .collect();
        weekly_against(&format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{days}END:VCALENDAR\r\n"))
    };
    let (few, many) = (changed(2), changed(40));
    assert_eq!(few.0, json!({"times": 4, "taken": 0}));
    assert!(few.1 > 0, "it is read");
    assert_eq!(few, many);
}

/// Two days written alike by the clocks of two zones are two days: an answer to one leaves the other's to go,
/// and the mail's invitation to one is not about the other.
#[test]
fn a_day_written_alike_in_another_zone_is_another_day() {
    let day = |zone: &str| {
        let doc = series("NEEDS-ACTION", "NEEDS-ACTION");
        doc.replace("RECURRENCE-ID:20261109T100000Z", &format!("RECURRENCE-ID;TZID={zone}:20261109T100000"))
    };
    let (mut s, account, _kept) = with(&day("America/New_York"));
    with_other_copy(&mut s, account, &day("America/Chicago"));
    for (home, response) in [(COLLECTION, "tentative"), (OTHER, "accept")] {
        let id = s.mailbox.events.values().find(|e| e.origin.id.starts_with(home) && e.title == "Moved").unwrap().id;
        run(&mut s, "calendar.respond", json!({"id": id, "response": response, "send": true}));
    }
    assert_eq!(s.mailbox.event_changes.len(), 2);

    for (zone, there) in [("America/New_York", true), ("America/Chicago", false)] {
        let (mut s, account, _kept) = with(&day("America/New_York"));
        let message = invite_to(&mut s, account, "s1", "20261109T100000");
        let part = &mut s.mailbox.message_mut(message).unwrap().attachments[0];
        let ics = String::from_utf8_lossy(&part.data).replace("RECURRENCE-ID:", &format!("RECURRENCE-ID;TZID={zone}:"));
        *part = Attachment::new("invite.ics", "text/calendar", ics.into_bytes());
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(there), usize::from(!there)), "{zone}");
        assert_eq!(answer_of(&s, "Moved"), if there { Response::Accepted } else { Response::None }, "{zone}");
    }
}

/// An answer that never arrived is put again after its wait, also when that was noted by a clock a day ahead.
#[test]
fn a_clock_that_was_ahead_keeps_no_answer_waiting() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let now = s.clock.now;
    s.clock.now = now.map(|now| now + 86_400);
    apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    assert!(ask(&mut s, account).answers.is_empty(), "it has its wait");
    s.clock.now = now.map(|now| now + 60);
    assert_eq!(ask(&mut s, account).answers.len(), 1);
}

/// An agent's question says what the answer is for, as the window's own does.
#[test]
fn an_agents_question_says_that_the_answer_is_for_the_series() {
    let whole = said("NEEDS-ACTION").replace("SUMMARY:", "RRULE:FREQ=WEEKLY;COUNT=4\r\nSUMMARY:");
    let changed = series("NEEDS-ACTION", "NEEDS-ACTION");
    for (doc, title, says) in [
        (&said("NEEDS-ACTION"), "Review", None),
        (&whole, "Review", Some("for the entire series")),
        (&changed, "Weekly", Some("not for the days of it that were changed on their own")),
        (&changed, "Moved", None),
    ] {
        let (s, _, _kept) = with(doc);
        let params = json!({"id": titled(&s, title).id, "response": "accept", "send": true});
        let told = crate::agent::describe(&s, "calendar.respond", &params);
        assert_eq!(told.contains("series"), says.is_some(), "{told}");
        assert!(says.is_none_or(|says| told.contains(says)), "{told}");
    }
}

/// A day of a whole-day series that was given a time, named by a zone's midnight: the reader has midnight UTC
/// for it where it sees the series, and that zone's in the mail, which has the day alone. It is one day.
#[test]
fn a_whole_day_given_a_time_is_known_by_its_zones_midnight() {
    let zone = "RECURRENCE-ID;TZID=America/New_York:20261109T000000";
    let doc = series("NEEDS-ACTION", "NEEDS-ACTION")
        .replace("DTSTART:20261102T100000Z", "DTSTART;VALUE=DATE:20261102")
        .replacen("DURATION:PT1H", "DURATION:P1D", 1)
        .replace("RECURRENCE-ID:20261109T100000Z", zone)
        .replace("DTSTART:20261110T100000Z", "DTSTART:20261109T100000Z");
    let (mut s, account, _kept) = with(&doc);
    let message = invite_to(&mut s, account, "s1", "20261109T000000");
    let part = &mut s.mailbox.message_mut(message).unwrap().attachments[0];
    let ics = String::from_utf8_lossy(&part.data).replace("RECURRENCE-ID:20261109T000000", zone);
    *part = Attachment::new("invite.ics", "text/calendar", ics.into_bytes());
    let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
    assert_eq!((told["onServer"].clone(), outbox(&s), answer_of(&s, "Moved")), (json!(true), 0, Response::Accepted));
}

/// An answer to an invitation that came with a mailbox file writes to its organizer: it waits until
/// the owner has seen it, and then goes, or never does.
#[test]
fn an_answer_that_came_with_a_mailbox_file_waits_for_the_owner() {
    for discard in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        sends(&mut s, account, true);
        accept(&mut s, "Review");
        s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
        // (Whether changes go to the server is asked again too: a question of its own, whose yes ends
        // no answer that still waits for the owner.)
        s.mailbox.take_back_answers();
        assert!(ask(&mut s, account).answers.is_empty() && !s.mailbox.event_changes.is_empty());
        sends(&mut s, account, true);
        assert!(ask(&mut s, account).answers.is_empty(), "held");
        let held = s.mailbox.held_from_file();
        assert_eq!((held.len(), held[0].to.is_empty()), (1, false), "and says who is written to");
        crate::cmd::from_file::tests::yes(&mut s, "sync.sendHeldChanges", json!({"discard": discard})).unwrap();
        assert_eq!(ask(&mut s, account).answers.len(), usize::from(!discard));
    }
}

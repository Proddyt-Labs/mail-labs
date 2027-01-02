// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An invitation somebody passed on, in an account whose server keeps its calendar (#3465): the
//! server is asked for the meeting, and when it hasn't got it the answers are there, with the
//! words and the question an invitation that isn't from its organizer always has.

use mailcraft_model::remote::EventsDownload;
use mailcraft_model::sync::EwsDirectoryResult;
use mailcraft_model::{Account, AccountKind, EwsServer};

use super::*;
use crate::ews_calendar::EwsCalendarJob;

/// The stretches the server was asked for, and what it has.
type Exchange = Arc<Mutex<(Vec<(i64, i64)>, Vec<RemoteEvent>)>>;

/// The meeting, passed on by Cy.
fn from_cy(meeting: &Meeting) -> Message {
    Message { from: Address::new("Cy Tran", "cy@example.org"), ..meeting.mail() }
}

/// An app with an Exchange server account whose calendar was read before the mail came.
fn exchange() -> (MailApp, Exchange, u64) {
    let server: Exchange = Default::default();
    let shared = server.clone();
    let services = Services {
        ews_calendar: Some(Box::new(move |job: EwsCalendarJob| {
            let (tx, rx) = std::sync::mpsc::channel();
            let mut server = shared.lock().unwrap();
            let request = &job.request;
            server.0.push((request.from, request.to));
            let events = server.1.iter().filter(|e| (request.from..request.to).contains(&e.start)).cloned().collect();
            let download = EventsDownload {
                account: request.account,
                email: OWNER.into(),
                from: request.from,
                to: request.to,
                complete: true,
                events,
                read_at: request.read_at,
                ..Default::default()
            };
            let _ = tx.send(EwsDirectoryResult { account: request.account, email: OWNER.into(), events: vec![download], ..Default::default() });
            rx
        })),
        ..Default::default()
    };
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), services);
    app.autosave = false;
    let ews = EwsServer { url: "https://mail.example.org/EWS/Exchange.asmx".into(), ..Default::default() };
    let account = Account { name: "Avery Quinn".into(), email: OWNER.into(), kind: AccountKind::Exchange, ews: Some(ews), ..Default::default() };
    let account = app.session.mailbox.add_account(account);
    app.passwords.insert(account, "not-a-real-password".into());
    // Its main calendar is here, from days that have nothing to do with the meeting.
    let read = EventsDownload { account, email: OWNER.into(), from: NOW - 200_000, to: NOW - 100_000, complete: true, ..Default::default() };
    mailcraft_engine::cmd::remote::apply_events(&mut app.session, &read).unwrap();
    app.session.driver.set_auto_sync(true);
    (app, server, account)
}

fn question(harness: &Window) -> String {
    match &harness.state().dialog {
        Some(Dialog::Confirm { ask, .. }) => ask.text.clone(),
        _ => panic!("no question"),
    }
}

#[test]
fn an_exchange_server_is_asked_for_the_meeting_and_then_it_can_be_answered() {
    let (mut app, server, account) = exchange();
    let request = deliver(&mut app, account, vec![from_cy(&Meeting::default())])[0];
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, request);
    harness.run_steps(8);
    // Asked once, for the days round the meeting: from the day before it to the day after.
    let midnight = THURSDAY - 14 * 3_600;
    assert_eq!(server.lock().unwrap().0, [(midnight - 86_400, midnight + 2 * 86_400)]);
    assert!(ANSWERS.iter().all(|kind| hit(&harness, kind, request).is_some()));
    assert!(!says(&harness, "isn't on your calendar here yet") && says(&harness, "You haven't answered this invitation yet."));
    assert!(says(&harness, "This message didn't come from the address of the meeting's organizer."));
    if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
        harness.render().unwrap().save(std::path::Path::new(&dir).join("forwarded-invitation.png")).unwrap();
    }
    // The question names who is written to, and says that the message came from somebody else.
    press(&mut harness, "invitationAccept", request);
    let text = question(&harness);
    assert!(text.contains("Bo Marsh <bo@example.org> organizes") && text.contains("didn't come from the address"), "{text}");
    assert!(outbox(harness.state(), account).is_empty(), "nothing is sent before the owner says so");
    answer(&mut harness, "Send the Response Now");
    let waiting = outbox(harness.state(), account);
    assert!(matches!(waiting.as_slice(), [(to, _, part)] if to == "bo@example.org" && part.contains("METHOD:REPLY")), "{waiting:?}");
    assert!(says(&harness, "Accepted on"));
    // The server has it after all, an hour later: once on the calendar, and nothing more is sent.
    server.lock().unwrap().1.push(invited("g-7", "uid-design-review", THURSDAY + 3_600));
    harness.state_mut().ews_calendar_around(account, mailcraft_time::Date::new(2026, 10, 15).unwrap()).unwrap();
    harness.run_steps(8);
    let here = events(harness.state(), "Design review");
    assert!(matches!(here.as_slice(), [only] if only.origin.id == "g-7"), "{here:?}");
    assert_eq!(outbox(harness.state(), account).len(), 1);
    // What was answered stays said, and it isn't asked again.
    assert!(says(&harness, "Accepted on") && !says(&harness, "You haven't answered this invitation yet."));
    assert!(ANSWERS.iter().all(|kind| hit(&harness, kind, request).is_none()));
}

#[test]
fn one_the_owner_is_not_invited_to_asks_the_same_question() {
    let (mut app, _, account) = exchange();
    let theirs = Meeting::default().ics().replace("CN=Avery Quinn", "CN=Jo").replace(OWNER, "jo@example.org");
    let mail = Message { from: Address::new("Jo", "jo@example.org"), ..carrying("FW: Design review", theirs.into_bytes()) };
    let request = deliver(&mut app, account, vec![mail])[0];
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, request);
    harness.run_steps(8);
    // Whom it was for stays said.
    assert!(says(&harness, "Required Jo; Cy Tran"));
    press(&mut harness, "invitationAccept", request);
    let text = question(&harness);
    assert!(text.contains("Bo Marsh <bo@example.org> organizes") && text.contains("Send your answer to the organizer?"), "{text}");
    assert!(text.contains("didn't come from the address"), "{text}");
    assert_eq!(asked(&harness).map(|(_, ways)| ways), Some(vec!["Send the Response Now".to_string(), "Don't Send a Response".to_string()]));
    assert!(outbox(harness.state(), account).is_empty());
}

#[test]
fn one_from_its_organizer_waits_and_look_again_asks_an_exchange_server() {
    let (mut app, server, account) = exchange();
    let request = deliver(&mut app, account, vec![Meeting::default().mail()])[0];
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, request);
    harness.run_steps(8);
    assert_eq!(said(&mut harness, request)["blocked"], "calendar");
    assert!(ANSWERS.iter().all(|kind| hit(&harness, kind, request).is_none()) && says(&harness, "isn't on your calendar here yet"));
    server.lock().unwrap().1.push(invited("g-7", "uid-design-review", THURSDAY));
    let before = server.lock().unwrap().0.len();
    press(&mut harness, "invitationFind", request);
    harness.run_steps(8);
    assert_eq!(server.lock().unwrap().0.len(), before + 1);
    assert!(ANSWERS.iter().all(|kind| hit(&harness, kind, request).is_some()));
    assert_eq!(said(&mut harness, request)["onServer"], true);
}

#[test]
fn a_microsoft_account_answers_one_its_server_has_not_got() {
    let (mut app, server, account) = microsoft(Vec::new());
    // It comes five minutes after the calendar was last read.
    server.lock().unwrap().read_at = NOW;
    sync(&mut app);
    app.session.clock.now = Some(NOW + 600);
    server.lock().unwrap().read_at = NOW + 600;
    let request = deliver(&mut app, account, vec![Message { received: NOW + 300, ..from_cy(&Meeting::default()) }])[0];
    assert_eq!(app.execute("calendar.invitation", json!({"message": request})).unwrap()["blocked"], "calendar");
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, request);
    harness.run_steps(8);
    assert!(ANSWERS.iter().all(|kind| hit(&harness, kind, request).is_some()));
    press(&mut harness, "invitationTentative", request);
    answer(&mut harness, "Send the Response Now");
    assert_eq!(outbox(harness.state(), account).len(), 1);
    assert!(server.lock().unwrap().jobs.iter().all(|job| job.ops.is_empty()), "nothing goes to the server's calendar");
}

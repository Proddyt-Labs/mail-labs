// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A change the server refuses with a code this program has no words of its own for (#2682): the
//! reason the owner reads names the code, and the log says the refusal at warn level with the kind
//! of change. The log names the code only when it is one of the service's published list
//! (`ResponseCode::logged`): any other is whatever the server wrote, which could be the password
//! it was sent. Nothing else the server wrote (its `MessageText`) and nothing of the item (a
//! title, a name, a folder's name) reaches either.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::Once;
use std::sync::atomic::AtomicBool;

use mailcraft_model::contact_sync::{ContactChangeKind, ContactField, ContactOp, ContactResult, ContactsUpload};
use mailcraft_model::remote::{EventChangeKind, EventFields, EventOp, EventResult, EventTime, EventsUpload, RemoteContact};
use mailcraft_model::sync::{
    ChangeOutcome, DraftUp, EwsDirectoryRequest, EwsDirectoryResult, EwsMailRequest, EwsMailResult, FolderChange, MessageChange, MessageOutcome,
    SendOutcome, SendUp,
};
use mailcraft_model::{Address, Message, Response};

use crate::error::UNLOGGED_CODE;
use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";
/// A code of the service's published list that this program has no words for.
const NEW_CODE: &str = "ErrorIncorrectUpdatePropertyCount";
/// A code written as the service writes its codes that is none of its list: it could be a password
/// too. The reason may name it, the log never.
const MADE_UP: &str = "ErrorPurplemonkey";
/// A password, as a server that was sent it could write it back in place of a code: letters and
/// digits, as a code is. The reason may name it (only the owner reads that), the log never.
const PASSWORD: &str = "Hunter2Secret";
/// What the server writes beside its code: its own words, which may hold anything.
const SERVER_TEXT: &str = "Lovelace may not have this one";
/// What the items are called here: never in a reason a server's code gives, nor in the log.
const TITLE: &str = "Dinner with Grace";

thread_local! {
    static LOGGED: RefCell<Vec<(log::Level, String)>> = const { RefCell::new(Vec::new()) };
}

/// A logger that keeps what this thread logs, for a test to read.
struct Kept;

impl log::Log for Kept {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        LOGGED.with(|logged| logged.borrow_mut().push((record.level(), record.args().to_string())));
    }
    fn flush(&self) {}
}

/// What this thread logs from here on is kept.
fn keep_log() {
    static KEPT: Kept = Kept;
    // (Both in one `Once`: a test that comes here while another is between the two waits for the
    // level too, so a warn of its own is never dropped at the level `Off` the log starts at.)
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        if log::set_logger(&KEPT).is_ok() {
            log::set_max_level(log::LevelFilter::Trace);
        }
    });
    LOGGED.with(|logged| logged.borrow_mut().clear());
}

fn logged() -> Vec<(log::Level, String)> {
    LOGGED.with(|logged| logged.borrow().clone())
}

/// The warn line that names `code` and says what was asked (`doing`); none of the log names the
/// item or repeats the server's own words.
fn assert_warned(code: &str, doing: &str) {
    let logged = logged();
    assert!(
        logged.iter().any(|(level, line)| *level == log::Level::Warn && line.contains(code) && line.contains(doing)),
        "a warn line names {code} and {doing}: {logged:?}"
    );
    for (_, line) in &logged {
        assert!(!line.contains("Lovelace") && !line.contains("Grace"), "the log names nothing of the item or of the server's words: {line}");
    }
}

/// No line of the log names `code`: a code with words of its own here is said in them, and only
/// they (the arm that names a code comes after every one that has words).
fn assert_not_logged(code: &str) {
    let logged = logged();
    assert!(logged.iter().all(|(_, line)| !line.contains(code)), "nothing logged names {code}: {logged:?}");
}

/// The warn line says what was asked (`doing`) and that its code isn't named, and no line of the
/// log names `code`: a code none of those named here may be anything, a password included.
fn assert_warned_unnamed(code: &str, doing: &str) {
    assert_warned(UNLOGGED_CODE, doing);
    assert_not_logged(code);
}

/// The warn line for `code` and `doing` as the log may say it: [`NEW_CODE`], one of the
/// service's list, is named; a made-up code and the password never are.
fn assert_warned_as_logged(code: &str, doing: &str) {
    if code == NEW_CODE { assert_warned(code, doing) } else { assert_warned_unnamed(code, doing) }
}

/// The reason names `code`, and nothing of the item or of the server's words.
fn assert_named(reason: &str, code: &str) {
    assert!(reason.contains(code), "the reason names {code}: {reason:?}");
    assert!(!reason.contains("Lovelace") && !reason.contains("Grace"), "nothing but the code: {reason:?}");
}

/// Answers every `operation` with a refusal that carries `code` and words of the server's own; the
/// rest as the stand-in does.
struct Refusing<'a> {
    inner: &'a StandIn,
    operation: &'static str,
    code: &'static str,
}

impl HttpExchange for Refusing<'_> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let operation = self.operation;
        if body.contains(&format!("<m:{operation} ")) || body.contains(&format!("<m:{operation}>")) {
            let message = format!(
                r#"<m:{operation}ResponseMessage ResponseClass="Error"><m:MessageText>{SERVER_TEXT}</m:MessageText><m:ResponseCode>{}</m:ResponseCode><m:DescriptiveLinkKey>0</m:DescriptiveLinkKey></m:{operation}ResponseMessage>"#,
                self.code
            );
            return Ok(HttpResponse::new(200, crate::standin::response(operation, &message).into_bytes()));
        }
        self.inner.exchange(request).await
    }
}

fn client() -> Client {
    Client::new(URL, Secret::new(AUTHORIZATION)).unwrap()
}

fn directory(exchange: &impl HttpExchange, request: &EwsDirectoryRequest) -> EwsDirectoryResult {
    let cancel = AtomicBool::new(false);
    block_on(sync_directory(&client(), exchange, request, &cancel, &mut |_| true)).unwrap()
}

fn mail(exchange: &impl HttpExchange, request: &EwsMailRequest) -> EwsMailResult {
    let cancel = AtomicBool::new(false);
    let mut all = EwsMailResult::default();
    block_on(sync_mail(&client(), exchange, request, &cancel, &mut |_| true, &mut |piece| all.absorb(piece))).unwrap();
    all
}

fn event_op(kind: EventChangeKind) -> EventOp {
    EventOp {
        kind,
        remote: if kind == EventChangeKind::Create { String::new() } else { "event-1".into() },
        change_key: if kind == EventChangeKind::Create { String::new() } else { "key-1".into() },
        fields: EventFields {
            title: Some(TITLE.into()),
            time: Some(EventTime { start: 1_791_993_600, end: 1_791_997_200, all_day: false }),
            ..Default::default()
        },
        response: if kind == EventChangeKind::Respond { Response::Accepted } else { Response::None },
        ..Default::default()
    }
}

fn events_refused(kind: EventChangeKind, operation: &'static str, code: &'static str) -> mailcraft_model::remote::EventOutcome {
    let standin = StandIn::new();
    let refusing = Refusing { inner: &standin, operation, code };
    let request = EwsDirectoryRequest {
        account: 1,
        email: "ada@example.org".into(),
        url: URL.into(),
        changes: Some(EventsUpload { account: 1, email: "ada@example.org".into(), ops: vec![event_op(kind)], ..Default::default() }),
        ..Default::default()
    };
    let result = directory(&refusing, &request);
    let outcomes = result.uploaded.expect("the change was answered").outcomes;
    assert_eq!(outcomes.len(), 1);
    outcomes.into_iter().next().unwrap()
}

/// An appointment the server won't make, change, delete or answer for a code this program has no
/// words for says the code, and the log says the refusal with the kind of change: the next such
/// refusal names itself in the account's problems (#2682).
#[test]
fn an_event_refused_with_a_code_of_no_words_here_names_the_code() {
    for (kind, operation) in [
        (EventChangeKind::Create, "CreateItem"),
        (EventChangeKind::Update, "UpdateItem"),
        (EventChangeKind::Delete, "DeleteItem"),
        (EventChangeKind::Respond, "CreateItem"),
    ] {
        for code in [NEW_CODE, MADE_UP, PASSWORD] {
            keep_log();
            let outcome = events_refused(kind, operation, code);
            assert_eq!(outcome.result, EventResult::Refused, "{kind:?}: {outcome:?}");
            assert_named(&outcome.error, code);
            assert_warned_as_logged(code, &format!("{kind:?}"));
        }
    }
}

/// A code that is no short identifier is no code (`ResponseCode::from_name`): the reason says an
/// unnamed error, and the server's text never reaches it nor the log.
#[test]
fn an_event_refused_with_words_for_a_code_names_none_of_them() {
    keep_log();
    let outcome = events_refused(EventChangeKind::Create, "CreateItem", "Lovelace and Grace said no");
    assert_eq!(outcome.result, EventResult::Refused, "{outcome:?}");
    assert_named(&outcome.error, "an unnamed error");
    assert_warned(UNLOGGED_CODE, "Create");
}

/// A code that has words here still has them, and nothing of it is logged.
#[test]
fn an_event_refused_with_a_code_that_has_words_here_says_them() {
    keep_log();
    let outcome = events_refused(EventChangeKind::Update, "UpdateItem", "ErrorIrresolvableConflict");
    assert_eq!((outcome.result, outcome.error.as_str()), (EventResult::Refused, "it was changed on the server meanwhile"), "{outcome:?}");
    assert_not_logged("ErrorIrresolvableConflict");
}

fn contact_op(kind: ContactChangeKind) -> ContactOp {
    ContactOp {
        kind,
        contact: 8,
        remote: if kind == ContactChangeKind::Create { String::new() } else { "c-2".into() },
        fields: BTreeSet::from([ContactField::DisplayName]),
        values: RemoteContact {
            change_key: if kind == ContactChangeKind::Create { String::new() } else { "k-2".into() },
            display_name: "Grace Hopper".into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The same for a contact the server won't make, change or delete.
#[test]
fn a_contact_refused_with_a_code_of_no_words_here_names_the_code() {
    for (kind, operation) in
        [(ContactChangeKind::Create, "CreateItem"), (ContactChangeKind::Change, "UpdateItem"), (ContactChangeKind::Delete, "DeleteItem")]
    {
        for code in [NEW_CODE, MADE_UP, PASSWORD] {
            keep_log();
            let standin = StandIn::new();
            let refusing = Refusing { inner: &standin, operation, code };
            let request = EwsDirectoryRequest {
                account: 1,
                email: "ada@example.org".into(),
                url: URL.into(),
                contact_changes: Some(ContactsUpload { account: 1, email: "ada@example.org".into(), ops: vec![contact_op(kind)] }),
                ..Default::default()
            };
            let result = directory(&refusing, &request);
            let outcomes = result.contacts_uploaded.expect("the change was answered").outcomes;
            assert_eq!(outcomes.len(), 1);
            assert_eq!(outcomes[0].result, ContactResult::Refused, "{kind:?}: {:?}", outcomes[0]);
            assert_named(&outcomes[0].error, code);
            assert_warned_as_logged(code, &format!("{kind:?}"));
        }
    }
}

fn folder_request(change: FolderChange) -> EwsMailRequest {
    EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), inbox_pass: false, changes: vec![change], ..Default::default() }
}

/// The same for a folder the server won't make, rename, move or delete.
#[test]
fn a_folder_change_refused_with_a_code_of_no_words_here_names_the_code() {
    let standin = StandIn::new();
    // (One the server has and holds nothing in, for the delete: what it holds is looked at first.)
    let made = mail(&standin, &folder_request(FolderChange::Create { folder: 9, name: "Empty".into(), parent: String::new(), parent_folder: None }));
    let ChangeOutcome::Done { folder: empty } = &made.changes[0].outcome else { panic!("{:?}", made.changes) };
    let changes = [
        (FolderChange::Create { folder: 10, name: TITLE.into(), parent: String::new(), parent_folder: None }, "CreateFolder", "Create"),
        (FolderChange::Rename { folder: 10, id: "folder-1".into(), name: TITLE.into() }, "UpdateFolder", "Rename"),
        (FolderChange::Move { folder: 10, id: "folder-1".into(), name: String::new(), parent: String::new() }, "MoveFolder", "Move"),
        (FolderChange::Delete { id: empty.id.clone(), shown: Default::default() }, "DeleteFolder", "Delete"),
    ];
    for (change, operation, doing) in changes {
        for code in [NEW_CODE, MADE_UP, PASSWORD] {
            keep_log();
            let refusing = Refusing { inner: &standin, operation, code };
            let result = mail(&refusing, &folder_request(change.clone()));
            let ChangeOutcome::Refused { why } = &result.changes[0].outcome else { panic!("{doing}: {:?}", result.changes) };
            assert_named(why, code);
            assert_warned_as_logged(code, doing);
        }
    }
}

/// A folder change refused with a code that has words here still says them, and logs nothing of it.
#[test]
fn a_folder_change_refused_with_a_code_that_has_words_here_says_them() {
    keep_log();
    let standin = StandIn::new();
    let refusing = Refusing { inner: &standin, operation: "CreateFolder", code: "ErrorFolderExists" };
    let change = FolderChange::Create { folder: 10, name: TITLE.into(), parent: String::new(), parent_folder: None };
    let result = mail(&refusing, &folder_request(change));
    let ChangeOutcome::Refused { why } = &result.changes[0].outcome else { panic!("{:?}", result.changes) };
    assert_eq!(why, "a folder of that name is there already");
    assert_not_logged("ErrorFolderExists");
}

/// A message the server won't move, copy, delete or mark has a status only, as before, and the
/// refusal is said in the log (its code only when it is one of the service's list).
#[test]
fn a_message_change_refused_with_a_code_is_logged() {
    let changes = [
        (MessageChange::Move { message: 1, id: "item-1".into(), to: "folder-1".into(), to_folder: None }, "MoveItem"),
        (MessageChange::Copy { copy: 2, id: "item-1".into(), to: "folder-1".into(), to_folder: None, marker: String::new() }, "CopyItem"),
        (MessageChange::Delete { id: "item-1".into() }, "DeleteItem"),
        (MessageChange::Update { message: 1, id: "item-1".into(), read: Some(true), flag: None, categories: None, importance: None }, "UpdateItem"),
    ];
    for (change, operation) in changes {
        // (Two codes of the service's list are named in the log, each with its own status; a
        // made-up one and the password are not.)
        for (code, status, named) in [(NEW_CODE, 400, true), (MADE_UP, 400, false), (PASSWORD, 400, false), ("ErrorAccessDenied", 403, true)] {
            keep_log();
            let standin = StandIn::new();
            let refusing = Refusing { inner: &standin, operation, code };
            let request = EwsMailRequest {
                email: "ada@example.org".into(),
                url: URL.into(),
                inbox_pass: false,
                messages: vec![change.clone()],
                ..Default::default()
            };
            let result = mail(&refusing, &request);
            assert_eq!(result.messages.len(), 1, "{operation}: {:?}", result.messages);
            assert_eq!(result.messages[0].outcome, MessageOutcome::Refused { status }, "{operation}: {:?}", result.messages);
            if named {
                assert_warned(code, "message change");
            } else {
                assert_warned_unnamed(code, "message change");
            }
        }
    }
}

/// A draft the server won't make or change has a status only, and the refusal is said in the log
/// (its code only when it is one of the service's list).
#[test]
fn a_draft_refused_with_a_code_is_logged() {
    let new = DraftUp { message: 5, marker: "mark-9".into(), saves: 1, subject: Some(TITLE.into()), ..Default::default() };
    let changed = DraftUp { id: "draft-1".into(), change_key: "key-1".into(), ..new.clone() };
    for (draft, operation, doing) in [(new, "CreateItem", "a new draft"), (changed, "UpdateItem", "a draft's change")] {
        for code in [NEW_CODE, MADE_UP, PASSWORD] {
            keep_log();
            let standin = StandIn::new();
            let refusing = Refusing { inner: &standin, operation, code };
            let request = EwsMailRequest {
                email: "ada@example.org".into(),
                url: URL.into(),
                inbox_pass: false,
                drafts: vec![draft.clone()],
                ..Default::default()
            };
            let result = mail(&refusing, &request);
            assert_eq!(result.drafts[0].refused, Some(400), "{doing}: {:?}", result.drafts);
            assert_warned_as_logged(code, doing);
        }
    }
}

/// What a send whose `CreateItem` is answered with `code` comes to.
fn send_answered(code: &'static str) -> SendOutcome {
    let standin = StandIn::new();
    let refusing = Refusing { inner: &standin, operation: "CreateItem", code };
    let message = Box::new(Message {
        subject: TITLE.into(),
        from: Address::new("Ada", "ada@example.org"),
        to: vec![Address::new("Zoe", "zoe@example.org")],
        date: 1_791_993_600,
        message_id: "m1@example.org".into(),
        ..Default::default()
    });
    let send = SendUp { message: 3, draft: None, mime: Some(message), discard: String::new(), ..Default::default() };
    let request = EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), inbox_pass: false, sends: vec![send], ..Default::default() };
    let mut result = mail(&refusing, &request);
    assert_eq!(result.sent.len(), 1, "{code}");
    result.sent.remove(0).outcome
}

/// A send the server turns away before anything was done, for a code it has no plain words for
/// here (a request it doesn't take, a draft it no longer has), says the code.
#[test]
fn a_send_turned_away_with_a_code_of_no_words_here_names_the_code() {
    for code in ["ErrorSchemaValidation", "ErrorInvalidRequest", "ErrorItemNotFound"] {
        keep_log();
        let SendOutcome::Held { lost: false, why } = send_answered(code) else { panic!("{code}") };
        assert_named(&why, code);
        assert_warned(code, "send");
    }
}

/// A send turned away with a code that has plain words here still says them, and logs nothing of
/// it.
#[test]
fn a_send_turned_away_with_a_code_that_has_words_here_says_them() {
    keep_log();
    let outcome = send_answered("ErrorSendAsDenied");
    assert_eq!(outcome, SendOutcome::Held { lost: false, why: mailcraft_model::sync::SEND_AS_DENIED.to_owned() });
    assert_not_logged("ErrorSendAsDenied");
}

/// A send answered with a code that may follow its being sent is held as "may have been sent", as
/// before; the log says so (naming the code only when it is one of the service's list), and
/// doesn't call the answer lost. (A send turned away before anything was done has a code of
/// `NOT_SENT`'s, each one of the list.)
#[test]
fn a_send_answered_with_a_code_that_may_follow_it_is_held_and_logged() {
    for code in [NEW_CODE, MADE_UP, PASSWORD] {
        keep_log();
        assert_eq!(send_answered(code), SendOutcome::Held { lost: true, why: String::new() });
        assert_warned_as_logged(code, "send");
        assert!(logged().iter().all(|(_, line)| !line.contains("was lost")), "{:?}", logged());
    }
}

/// Two codes taken here as one case (`ErrorMailboxMoveInProgress` with
/// `ErrorMailboxStoreUnavailable`, `ErrorInternalServerTransientError` with
/// `ErrorInternalServerError`) are named as the server gave them, in the reason and in the log;
/// what is done about them is the same as before (an event's change waits to be tried again).
#[test]
fn a_code_taken_as_one_case_with_another_is_named_as_the_server_gave_it() {
    for (code, other) in
        [("ErrorMailboxMoveInProgress", "ErrorMailboxStoreUnavailable"), ("ErrorInternalServerTransientError", "ErrorInternalServerError")]
    {
        keep_log();
        let standin = StandIn::new();
        let refusing = Refusing { inner: &standin, operation: "CreateFolder", code };
        let change = FolderChange::Create { folder: 10, name: TITLE.into(), parent: String::new(), parent_folder: None };
        let result = mail(&refusing, &folder_request(change));
        let ChangeOutcome::Refused { why } = &result.changes[0].outcome else { panic!("{code}: {:?}", result.changes) };
        assert_named(why, code);
        assert!(!why.contains(other), "{code} is not named {other}: {why:?}");
        assert_warned(code, "Create");
        assert_not_logged(other);

        keep_log();
        assert_eq!(send_answered(code), SendOutcome::Held { lost: true, why: String::new() }, "{code}");
        assert_warned(code, "send");
        assert_not_logged(other);

        let outcome = events_refused(EventChangeKind::Create, "CreateItem", code);
        assert_eq!((outcome.result, outcome.error.as_str()), (EventResult::Failed, "the server couldn't do it just now"), "{code}");
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Changes going up against the strict stand-in (#252, E6): each change of a message and of a
//! folder, drafts made, found by their marker and changed, messages sent and held when the answer
//! is lost, what a server lacks, and a busy server.

use std::cell::Cell;
use std::future::Future;
use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{
    AttachmentUp, AttachmentsUp, CategoriesUp, ChangeOutcome, DraftBody, DraftUp, EwsMailRequest, EwsMailResult, FlagUp, FolderChange, MessageChange,
    MessageOutcome, SendOutcome, SendUp, SyncedAttachment,
};
use mailcraft_model::{Address, FlagStatus, Importance, Message};

use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

fn client() -> Client {
    Client::new(URL, Secret::new(AUTHORIZATION)).unwrap()
}

fn base() -> EwsMailRequest {
    EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), inbox_pass: false, ..Default::default() }
}

fn run_with<E: HttpExchange>(exchange: &E, request: &EwsMailRequest) -> (Vec<EwsMailResult>, Vec<u32>) {
    let (mut pieces, mut waits) = (Vec::new(), Vec::new());
    let cancel = AtomicBool::new(false);
    block_on(sync_mail(
        &client(),
        exchange,
        request,
        &cancel,
        &mut |ms| {
            waits.push(ms);
            true
        },
        &mut |piece| pieces.push(piece),
    ))
    .unwrap();
    (pieces, waits)
}

fn run(standin: &StandIn, request: &EwsMailRequest) -> EwsMailResult {
    let (pieces, _) = run_with(standin, request);
    let mut all = EwsMailResult::default();
    for piece in pieces {
        all.absorb(piece);
    }
    all
}

/// Loses the answer to the first request of an operation that is never repeated: it is done, and
/// the program is told the answer went missing.
struct Losing<'a> {
    inner: &'a StandIn,
    operation: &'static str,
    lost: Cell<u32>,
}

impl HttpExchange for Losing<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let done = block_on(self.inner.exchange(request)).unwrap();
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let hit = body.contains(&format!("<m:{} ", self.operation)) || body.contains(&format!("<m:{}>", self.operation));
        let lose = hit && !request.is_repeatable() && self.lost.get() > 0;
        if lose {
            self.lost.set(self.lost.get() - 1);
        }
        std::future::ready(if lose { Err(TransportError::Lost) } else { done })
    }
}

fn mail(standin: &StandIn, subject: &str) -> String {
    standin.state().deliver("inbox", subject, false)
}

fn done(result: &EwsMailResult, at: usize) -> &MessageOutcome {
    &result.messages.get(at).unwrap().outcome
}

#[test]
fn read_flag_categories_and_importance_go_up_in_one_change() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    standin.state().items[0].categories = vec!["Blue".into(), "Red".into()];
    let flag = FlagUp { status: FlagStatus::Flagged, start: Some(1_791_900_000), due: Some(1_792_000_000), completed: None };
    let change = MessageChange::Update {
        message: 1,
        id: id.clone(),
        read: Some(true),
        flag: Some(flag.clone()),
        // Taken away here: Red. Added here: Green. Added on the server meanwhile: Blue is kept (it was synced).
        categories: Some(CategoriesUp { synced: vec!["Red".into(), "Blue".into()], here: vec!["Blue".into(), "Green".into()] }),
        importance: Some(Importance::High),
    };
    let result = run(&standin, &EwsMailRequest { messages: vec![change], ..base() });
    let MessageOutcome::Done { categories, flag: went, .. } = done(&result, 0) else { panic!("{:?}", done(&result, 0)) };
    assert_eq!(categories.as_deref(), Some(&["Blue".to_string(), "Green".to_string()][..]));
    assert_eq!(went.as_ref(), Some(&flag));
    let state = standin.state();
    let item = state.item(&id).unwrap();
    assert!(item.read && item.flagged && item.importance == "High");
    assert_eq!(item.categories, ["Blue", "Green"]);
    assert!(state.deletes.is_empty());
}

#[test]
fn a_flag_cleared_and_a_message_marked_unread_go_up() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    {
        let mut s = standin.state();
        s.items[0].read = true;
        s.items[0].flagged = true;
        s.items[0].flag = "Flagged".into();
    }
    let change = MessageChange::Update {
        message: 1,
        id: id.clone(),
        read: Some(false),
        flag: Some(FlagUp { status: FlagStatus::None, ..Default::default() }),
        categories: Some(CategoriesUp { synced: vec![], here: vec![] }),
        importance: None,
    };
    let result = run(&standin, &EwsMailRequest { messages: vec![change], ..base() });
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }));
    let state = standin.state();
    assert!(!state.item(&id).unwrap().read && !state.item(&id).unwrap().flagged);
}

#[test]
fn a_server_without_a_flag_leaves_it_here_and_the_rest_goes_up() {
    let standin = StandIn::new();
    standin.state().lacks_flag = true;
    let (a, b) = (mail(&standin, "One"), mail(&standin, "Two"));
    let flag = FlagUp { status: FlagStatus::Flagged, start: Some(1), due: Some(2), completed: None };
    let changes = vec![
        MessageChange::Update { message: 1, id: a.clone(), read: Some(true), flag: Some(flag.clone()), categories: None, importance: None },
        MessageChange::Update { message: 2, id: b.clone(), read: None, flag: Some(flag.clone()), categories: None, importance: None },
    ];
    let result = run(&standin, &EwsMailRequest { messages: changes, ..base() });
    // Both are done as far as the server goes: the flag stays here, nothing is refused.
    assert!(matches!(done(&result, 0), MessageOutcome::Done { flag: Some(_), .. }));
    assert!(matches!(done(&result, 1), MessageOutcome::Done { flag: Some(_), .. }));
    let state = standin.state();
    assert!(state.item(&a).unwrap().read && !state.item(&a).unwrap().flagged);
    // (The second never asked: the first had told the run.)
    let updates = state.requests.iter().filter(|r| r.operation == "UpdateItem").count();
    assert_eq!(updates, 2, "one that failed and was made again without the flag, and nothing for the second");
}

#[test]
fn a_move_gives_the_message_its_new_id_and_a_copy_makes_one() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    let archive = standin.state().add_folder("Archive");
    let changes = vec![
        MessageChange::Copy { copy: 7, id: id.clone(), to: archive.clone(), to_folder: None, marker: "m".into() },
        MessageChange::Move { message: 1, id: id.clone(), to: archive.clone(), to_folder: None },
    ];
    let result = run(&standin, &EwsMailRequest { messages: changes, ..base() });
    let MessageOutcome::Done { folder, id: copy, .. } = done(&result, 0) else { panic!() };
    assert_eq!((folder.as_str(), copy.is_empty()), (archive.as_str(), false));
    let MessageOutcome::Done { folder, id: moved, .. } = done(&result, 1) else { panic!() };
    assert!(*folder == archive && !moved.is_empty() && *moved != id);
    let state = standin.state();
    assert!(state.item(&id).is_none());
    assert_eq!(state.items.iter().filter(|i| i.folder == archive).count(), 2);
}

#[test]
fn moves_into_one_folder_go_up_in_one_request_and_each_is_answered() {
    let standin = StandIn::new();
    let ids: Vec<String> = ["One", "Two", "Three"].iter().map(|subject| mail(&standin, subject)).collect();
    let archive = standin.state().add_folder("Archive");
    // The third is gone from the server already: only it is told so.
    standin.state().items.retain(|item| item.id != ids[2]);
    let changes: Vec<MessageChange> =
        ids.iter().zip(1..).map(|(id, message)| MessageChange::Move { message, id: id.clone(), to: archive.clone(), to_folder: None }).collect();
    let result = run(&standin, &EwsMailRequest { messages: changes, ..base() });
    let (MessageOutcome::Done { folder: a, id: first, .. }, MessageOutcome::Done { id: second, .. }) = (done(&result, 0), done(&result, 1)) else {
        panic!("{:?} {:?}", done(&result, 0), done(&result, 1))
    };
    assert!(*a == archive && !first.is_empty() && !second.is_empty());
    assert!(matches!(done(&result, 2), MessageOutcome::Gone));
    let state = standin.state();
    assert_eq!(state.requests.iter().filter(|r| r.operation == "MoveItem").count(), 1);
    assert_eq!(state.items.iter().filter(|item| item.folder == archive).count(), 2);
}

/// A big move is told of while it goes on: a program closed in the middle of it knows the new ids
/// of what was moved so far, and a run called off stops with nothing moved that it hasn't told.
#[test]
fn a_big_move_is_told_of_as_it_goes() {
    let standin = StandIn::new();
    let ids: Vec<String> = (0..600).map(|n| mail(&standin, &format!("Mail {n}"))).collect();
    let archive = standin.state().add_folder("Archive");
    let changes: Vec<MessageChange> =
        ids.iter().zip(1..).map(|(id, message)| MessageChange::Move { message, id: id.clone(), to: archive.clone(), to_folder: None }).collect();
    let request = EwsMailRequest { messages: changes, push_only: true, ..base() };
    let cancel = AtomicBool::new(false);
    let mut told = Vec::new();
    block_on(sync_mail(&client(), &standin, &request, &cancel, &mut |_| true, &mut |piece: EwsMailResult| {
        told.extend(piece.messages.into_iter().map(|done| match done.outcome {
            MessageOutcome::Done { id, .. } => id,
            other => panic!("{other:?}"),
        }));
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }))
    .unwrap();
    let moved: Vec<String> = standin.state().items.iter().filter(|i| i.folder == archive).map(|i| i.id.clone()).collect();
    assert!((250..600).contains(&told.len()), "{} told of", told.len());
    assert_eq!(told.iter().collect::<std::collections::BTreeSet<_>>(), moved.iter().collect());
}

/// A draft or a message with big files can take long to go up: what was done before it is known
/// here by then, and a message that was sent isn't held as one that may have been.
#[test]
fn what_was_done_is_told_of_before_the_next_draft_or_message_goes_up() {
    let standin = StandIn::new();
    let archive = standin.state().add_folder("Archive");
    let ids = [mail(&standin, "One"), mail(&standin, "Two")];
    let messages = ids.iter().zip(1..).map(|(id, message)| MessageChange::Move { message, id: id.clone(), to: archive.clone(), to_folder: None });
    let send = |id| SendUp { message: id, mime: Some(message("zoe@example.org", "")), ..Default::default() };
    let request = EwsMailRequest {
        messages: messages.collect(),
        drafts: vec![draft("mark-1", "Hello"), draft("mark-2", "Hello again")],
        sends: vec![send(3), send(4)],
        push_only: true,
        ..base()
    };
    let in_folder = |name: &str| {
        let state = standin.state();
        let folder = state.folder_id(name).unwrap();
        state.items.iter().filter(|i| i.folder == folder).count()
    };
    let (mut told, mut steps) = ((0, 0, 0), Vec::new());
    block_on(sync_mail(&client(), &standin, &request, &AtomicBool::new(false), &mut |_| true, &mut |piece: EwsMailResult| {
        told = (told.0 + piece.messages.len(), told.1 + piece.drafts.len(), told.2 + piece.sent.len());
        assert_eq!((told.1, told.2), (in_folder("drafts"), in_folder("sentitems")), "nothing went up that isn't told of");
        steps.push(told);
    }))
    .unwrap();
    steps.dedup();
    assert_eq!(steps, [(2, 0, 0), (2, 1, 0), (2, 2, 0), (2, 2, 1), (2, 2, 2)]);
}

/// A message that went is told of before anything that is done after it: taking its draft away
/// (found by its marker or not), and looking for clear copies. The draft is told of as left with
/// it, and then as deleted, so that one the run doesn't get to is deleted by the next.
#[test]
fn a_message_that_went_is_told_of_before_its_draft_is_taken_away() {
    for case in ["saved", "unknown", "clear copies"] {
        let standin = StandIn::new();
        let (send, clear_copies, left) = match case {
            "saved" => {
                let send = saved_draft_to_send(&standin);
                let id = send.draft.as_ref().unwrap().id.clone();
                (send, Vec::new(), id)
            }
            "unknown" => (draft_made_but_unknown(&standin), Vec::new(), mailcraft_model::sync::marker_id("mark-9")),
            _ => {
                run(&standin, &EwsMailRequest { drafts: vec![draft("mark-7", "Hello")], ..base() });
                let send = SendUp { message: 5, mime: Some(message("zoe@example.org", "")), ..Default::default() };
                (send, vec!["mark-7".to_string()], String::new())
            }
        };
        let request = EwsMailRequest { sends: vec![send], clear_copies, push_only: true, ..base() };
        let drafts = || {
            let state = standin.state();
            let folder = state.folder_id("drafts").unwrap();
            state.items.iter().filter(|i| i.folder == folder).count()
        };
        let (mut told, mut deleted) = (Vec::new(), Vec::new());
        block_on(sync_mail(&client(), &standin, &request, &AtomicBool::new(false), &mut |_| true, &mut |piece: EwsMailResult| {
            if !piece.sent.is_empty() {
                assert_eq!((drafts(), piece.cleared.len()), (1, 0), "{case}");
            }
            told.extend(piece.sent);
            deleted.extend(piece.messages);
        }))
        .unwrap();
        assert_eq!((told.len(), &told[0].outcome, &told[0].draft_left), (1, &SendOutcome::Sent, &left), "{case}");
        assert_eq!(
            deleted.iter().map(|d| d.change.id().to_string()).collect::<Vec<_>>(),
            Vec::from_iter(Some(left).filter(|l| !l.is_empty())),
            "{case}"
        );
        assert_eq!(drafts(), 0, "{case}");
    }
}

#[test]
fn moves_into_different_folders_are_asked_one_by_one() {
    let standin = StandIn::new();
    let (a, b) = (mail(&standin, "One"), mail(&standin, "Two"));
    let first = standin.state().add_folder("First");
    let second = standin.state().add_folder("Second");
    let changes = vec![
        MessageChange::Move { message: 1, id: a, to: first.clone(), to_folder: None },
        MessageChange::Move { message: 2, id: b, to: second.clone(), to_folder: None },
    ];
    let result = run(&standin, &EwsMailRequest { messages: changes, ..base() });
    assert!(matches!(done(&result, 0), MessageOutcome::Done { folder, .. } if *folder == first));
    assert!(matches!(done(&result, 1), MessageOutcome::Done { folder, .. } if *folder == second));
    assert_eq!(standin.state().requests.iter().filter(|r| r.operation == "MoveItem").count(), 2);
}

#[test]
fn a_delete_for_good_is_a_soft_delete_and_never_a_hard_one() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    let result = run(&standin, &EwsMailRequest { messages: vec![MessageChange::Delete { id: id.clone() }], ..base() });
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }));
    assert_eq!(standin.state().deletes, ["SoftDelete"]);
    assert!(standin.state().item(&id).is_none());
    // Gone already: nothing to do.
    let again = run(&standin, &EwsMailRequest { messages: vec![MessageChange::Delete { id }], ..base() });
    assert!(matches!(done(&again, 0), MessageOutcome::Gone));
}

/// #2964 review: the copy of a message moved out of the account goes, recoverably.
#[test]
fn the_original_of_a_message_moved_out_is_deleted_softly() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    let out = MessageChange::MovedOut { message: 7, id: id.clone() };
    let result = run(&standin, &EwsMailRequest { messages: vec![out.clone()], ..base() });
    // (One answer, for that change: the message is let go of by it.)
    assert_eq!(result.messages.iter().map(|d| &d.change).collect::<Vec<_>>(), [&out]);
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }));
    assert_eq!(standin.state().deletes, ["SoftDelete"]);
    assert!(standin.state().item(&id).is_none());
    let again = run(&standin, &EwsMailRequest { messages: vec![out.clone()], ..base() });
    assert_eq!(again.messages.iter().map(|d| &d.change).collect::<Vec<_>>(), [&out]);
    assert!(matches!(done(&again, 0), MessageOutcome::Gone));
}

#[test]
fn deletes_go_up_in_one_request_and_each_is_answered() {
    let standin = StandIn::new();
    let ids: Vec<String> = ["One", "Two", "Three", "Four"].iter().map(|subject| mail(&standin, subject)).collect();
    // The third is gone from the server already: only it is told so.
    standin.state().items.retain(|item| item.id != ids[2]);
    let changes: Vec<MessageChange> = ids.iter().map(|id| MessageChange::Delete { id: id.clone() }).collect();
    let result = run(&standin, &EwsMailRequest { messages: changes, ..base() });
    for at in [0, 1, 3] {
        assert!(matches!(done(&result, at), MessageOutcome::Done { .. }), "{at}");
    }
    assert!(matches!(done(&result, 2), MessageOutcome::Gone));
    let state = standin.state();
    assert_eq!(state.requests.iter().filter(|r| r.operation == "DeleteItem").count(), 1);
    assert_eq!(state.deletes, ["SoftDelete"]);
    assert!(state.items.is_empty());
}

/// Answers every request for `operation` with `answer`, the server having done nothing.
struct Answering<'a> {
    inner: &'a StandIn,
    operation: &'static str,
    answer: HttpResponse,
}

impl HttpExchange for Answering<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let hit = body.contains(&format!("<m:{} ", self.operation)) || body.contains(&format!("<m:{}>", self.operation));
        std::future::ready(if hit { Ok(self.answer.clone()) } else { block_on(self.inner.exchange(request)).unwrap() })
    }
}

/// The answer to `operation` made of these response messages.
fn answer_of(operation: &str, messages: &str) -> HttpResponse {
    let xml = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
         <m:{operation}Response xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\">\
         <m:ResponseMessages>{messages}</m:ResponseMessages></m:{operation}Response></s:Body></s:Envelope>"
    );
    HttpResponse::new(200, xml.into_bytes())
}

fn message_of(operation: &str, class: &str, code: &str) -> String {
    format!(
        "<m:{operation}ResponseMessage ResponseClass=\"{class}\"><m:ResponseCode>{code}</m:ResponseCode><m:DescriptiveLinkKey>0</m:DescriptiveLinkKey></m:{operation}ResponseMessage>"
    )
}

/// The target folder is gone: the server answers the batch with one refusal for the whole request
/// (the stand-in does), and each message is refused and put back, as when they went one by one.
#[test]
fn moves_into_a_folder_the_server_no_longer_has_are_each_refused() {
    let standin = StandIn::new();
    let ids: Vec<String> = ["One", "Two", "Three"].iter().map(|subject| mail(&standin, subject)).collect();
    let archive = standin.state().add_folder("Archive");
    standin.state().folders.retain(|folder| folder.id != archive);
    let changes: Vec<MessageChange> =
        ids.iter().zip(1..).map(|(id, message)| MessageChange::Move { message, id: id.clone(), to: archive.clone(), to_folder: None }).collect();
    let result = run(&standin, &EwsMailRequest { messages: changes, ..base() });
    for at in 0..3 {
        assert!(matches!(done(&result, at), MessageOutcome::Refused { .. }), "{at}: {:?}", done(&result, at));
    }
    let state = standin.state();
    assert_eq!(state.requests.iter().filter(|r| r.operation == "MoveItem").count(), 1);
    assert!(ids.iter().all(|id| state.item(id).is_some()), "nothing moved");
}

/// One refusal for a whole delete request is each message's; a refusal of one item leaves the others done.
#[test]
fn a_refusal_for_the_whole_request_is_each_ones_and_one_for_an_item_is_its_own() {
    let standin = StandIn::new();
    let ids: Vec<String> = ["One", "Two", "Three"].iter().map(|subject| mail(&standin, subject)).collect();
    let changes = |ids: &[String]| -> Vec<MessageChange> { ids.iter().map(|id| MessageChange::Delete { id: id.clone() }).collect() };
    let whole = Answering { inner: &standin, operation: "DeleteItem", answer: fault_answer("DeleteItem", "ErrorAccessDenied") };
    let (pieces, _) = run_with(&whole, &EwsMailRequest { messages: changes(&ids), ..base() });
    let mut result = EwsMailResult::default();
    pieces.into_iter().for_each(|piece| result.absorb(piece));
    for at in 0..3 {
        assert!(matches!(done(&result, at), MessageOutcome::Refused { .. }), "{at}: {:?}", done(&result, at));
    }
    // An answer for each: the first was done, the second refused with access denied.
    let each = answer_of("DeleteItem", &(message_of("DeleteItem", "Success", "NoError") + &message_of("DeleteItem", "Error", "ErrorAccessDenied")));
    let refusing = Answering { inner: &standin, operation: "DeleteItem", answer: each };
    let (pieces, _) = run_with(&refusing, &EwsMailRequest { messages: changes(&ids[..2]), ..base() });
    let mut result = EwsMailResult::default();
    pieces.into_iter().for_each(|piece| result.absorb(piece));
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }), "{:?}", done(&result, 0));
    assert!(matches!(done(&result, 1), MessageOutcome::Refused { .. }), "{:?}", done(&result, 1));
}

/// A short answer is not a refusal: one message that is not an error for several items is a
/// truncated answer, and says so. A warning counts as done, as it does for a single item (the
/// service only sends one for `ResolveNames`).
#[test]
fn a_short_answer_is_still_not_the_answer_and_a_warning_is_done() {
    let standin = StandIn::new();
    let two = changes::DeleteItem::many(&["a", "b"], DeleteMode::SoftDelete);
    let short =
        Answering { inner: &standin, operation: "DeleteItem", answer: answer_of("DeleteItem", &message_of("DeleteItem", "Success", "NoError")) };
    let reply = block_on(client().call(&short, &two.element())).unwrap().unwrap();
    assert!(matches!(two.answers(&reply), Err(crate::error::Error::Unexpected)));
    let one = changes::DeleteItem::many(&["a"], DeleteMode::SoftDelete);
    let warned =
        Answering { inner: &standin, operation: "DeleteItem", answer: answer_of("DeleteItem", &message_of("DeleteItem", "Warning", "NoError")) };
    let reply = block_on(client().call(&warned, &one.element())).unwrap().unwrap();
    assert!(matches!(one.answers(&reply).unwrap().as_slice(), [Ok(())]));
}

/// A server answers a batch item by item, and may be busy for one item and not for the others: that
/// one is its own, and what was done is not asked for again (an item moved is no longer where the
/// request names it: asked again it would be recorded as gone). With nothing done beside it a busy
/// message is the whole request's, asked again after the wait, as it always was.
#[test]
fn a_busy_item_beside_items_that_were_done_is_its_own_and_the_rest_are_not_asked_again() {
    use crate::error::{Error, ResponseCode};
    let standin = StandIn::new();
    let ok = |operation: &str| message_of(operation, "Success", "NoError");
    let busy = |operation: &str| message_of(operation, "Error", "ErrorServerBusy");
    let denied = |operation: &str| message_of(operation, "Error", "ErrorAccessDenied");
    let call = |operation: &'static str, element: &crate::soap::Element, messages: String| {
        let answering = Answering { inner: &standin, operation, answer: answer_of(operation, &messages) };
        block_on(client().call(&answering, element)).unwrap()
    };
    // Deletes: done, busy, done.
    let delete = changes::DeleteItem::many(&["a", "b", "c"], DeleteMode::SoftDelete);
    let reply = call("DeleteItem", &delete.element(), ok("DeleteItem") + &busy("DeleteItem") + &ok("DeleteItem")).unwrap();
    assert_eq!(delete.answers(&reply).unwrap(), [Ok(()), Err(ResponseCode::ServerBusy), Ok(())]);
    // Moves: busy, done.
    let moves = changes::MoveItem::many(&["a", "b"], "target");
    let reply = call("MoveItem", &moves.element(), busy("MoveItem") + &ok("MoveItem")).unwrap();
    let answers = moves.answers(&reply).unwrap();
    assert!(matches!(answers.as_slice(), [Err(ResponseCode::ServerBusy), Ok(_)]), "{answers:?}");
    // Nothing done beside it, or only refusals: the whole request is busy.
    for messages in
        [busy("DeleteItem") + &busy("DeleteItem") + &busy("DeleteItem"), denied("DeleteItem") + &busy("DeleteItem") + &denied("DeleteItem")]
    {
        assert!(matches!(call("DeleteItem", &delete.element(), messages), Err(Error::Busy { .. })));
    }
    assert!(matches!(call("MoveItem", &moves.element(), busy("MoveItem") + &busy("MoveItem")), Err(Error::Busy { .. })));
}

/// Through a run: the deletes that were done are done, and the busy one is neither refused nor put
/// back: it is left for the next run.
#[test]
fn a_busy_delete_beside_done_ones_is_left_for_the_next_run_not_refused() {
    let standin = StandIn::new();
    let ids: Vec<String> = ["One", "Two"].iter().map(|subject| mail(&standin, subject)).collect();
    let changes: Vec<MessageChange> = ids.iter().map(|id| MessageChange::Delete { id: id.clone() }).collect();
    let each = answer_of("DeleteItem", &(message_of("DeleteItem", "Success", "NoError") + &message_of("DeleteItem", "Error", "ErrorServerBusy")));
    let partial = Answering { inner: &standin, operation: "DeleteItem", answer: each };
    let (pieces, _) = run_with(&partial, &EwsMailRequest { messages: changes, ..base() });
    let mut result = EwsMailResult::default();
    pieces.into_iter().for_each(|piece| result.absorb(piece));
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }), "{:?}", done(&result, 0));
    assert!(
        result.messages.iter().all(|m| !matches!(m.outcome, MessageOutcome::Refused { .. } | MessageOutcome::Gone)),
        "the busy one is not refused"
    );
    assert_eq!(result.messages.len(), 1, "and nothing is said of it: it is worked out again next run");
}

/// Answers a `DeleteItem` of more than one item with `answer`, the server having done nothing;
/// every other request goes to the stand-in.
struct BatchAnswering<'a> {
    inner: &'a StandIn,
    answer: HttpResponse,
}

impl HttpExchange for BatchAnswering<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let hit = body.contains("<m:DeleteItem ") && body.matches("<t:ItemId ").count() > 1;
        std::future::ready(if hit { Ok(self.answer.clone()) } else { block_on(self.inner.exchange(request)).unwrap() })
    }
}

/// The deletes of `ids` through a run whose batch of deletes is answered with `answer`.
fn deletes_answered(standin: &StandIn, ids: &[String], answer: HttpResponse) -> EwsMailResult {
    let changes: Vec<MessageChange> = ids.iter().map(|id| MessageChange::Delete { id: id.clone() }).collect();
    let (pieces, _) = run_with(&BatchAnswering { inner: standin, answer }, &EwsMailRequest { messages: changes, ..base() });
    let mut result = EwsMailResult::default();
    pieces.into_iter().for_each(|piece| result.absorb(piece));
    result
}

/// A batch of deletes answered short (fewer messages than ids) may have been done in part: none is
/// refused and put back for it; each is asked alone (#2417).
#[test]
fn a_short_answer_to_a_batch_of_deletes_refuses_none() {
    let standin = StandIn::new();
    let ids: Vec<String> = ["One", "Two", "Three"].iter().map(|subject| mail(&standin, subject)).collect();
    let short = answer_of("DeleteItem", &(message_of("DeleteItem", "Success", "NoError") + &message_of("DeleteItem", "Success", "NoError")));
    let result = deletes_answered(&standin, &ids, short);
    assert!((0..3).all(|at| matches!(done(&result, at), MessageOutcome::Done { .. })), "{:?}", result.messages);
    let state = standin.state();
    assert_eq!(state.requests.iter().filter(|r| r.operation == "DeleteItem").count(), 3, "each was asked alone");
    assert!(state.items.is_empty());
}

/// One `ErrorItemNotFound` for a batch is no item's answer: it can be a single item's, and spread
/// over all it would have every one taken as gone from the server. It is a truncated answer; a
/// folder's refusal is still each one's (#2417).
#[test]
fn one_item_not_found_for_a_batch_is_no_answer_for_each() {
    use crate::error::{Error, ResponseCode};
    let standin = StandIn::new();
    let call = |operation: &'static str, element: &crate::soap::Element, messages: String| {
        let answering = Answering { inner: &standin, operation, answer: answer_of(operation, &messages) };
        block_on(client().call(&answering, element)).unwrap().unwrap()
    };
    let gone = |operation: &str| message_of(operation, "Error", "ErrorItemNotFound");
    let moves = changes::MoveItem::many(&["a", "b"], "target");
    assert!(matches!(moves.answers(&call("MoveItem", &moves.element(), gone("MoveItem"))), Err(Error::Unexpected)));
    let deletes = changes::DeleteItem::many(&["a", "b"], DeleteMode::SoftDelete);
    assert!(matches!(deletes.answers(&call("DeleteItem", &deletes.element(), gone("DeleteItem"))), Err(Error::Unexpected)));
    let denied = message_of("MoveItem", "Error", "ErrorAccessDenied");
    assert_eq!(moves.answers(&call("MoveItem", &moves.element(), denied)).unwrap().len(), 2);
    let to_gone = message_of("MoveItem", "Error", "ErrorToFolderNotFound");
    let answers = moves.answers(&call("MoveItem", &moves.element(), to_gone)).unwrap();
    assert!(answers.iter().all(|a| matches!(a, Err(ResponseCode::Other(name)) if name == "ErrorToFolderNotFound")), "{answers:?}");
    // Through a run: no message is taken as gone; each is asked alone, and deleted.
    let ids: Vec<String> = ["One", "Two"].iter().map(|subject| mail(&standin, subject)).collect();
    let result = deletes_answered(&standin, &ids, answer_of("DeleteItem", &gone("DeleteItem")));
    assert!((0..2).all(|at| matches!(done(&result, at), MessageOutcome::Done { .. })), "{:?}", result.messages);
}

/// No request carries more than 25 items.
#[test]
fn twenty_six_deletes_go_up_in_two_requests() {
    let standin = StandIn::new();
    let ids: Vec<String> = (0..26).map(|n| mail(&standin, &format!("Mail {n}"))).collect();
    let changes: Vec<MessageChange> = ids.iter().map(|id| MessageChange::Delete { id: id.clone() }).collect();
    let result = run(&standin, &EwsMailRequest { messages: changes, ..base() });
    assert!((0..26).all(|at| matches!(done(&result, at), MessageOutcome::Done { .. })));
    let state = standin.state();
    assert_eq!(state.requests.iter().filter(|r| r.operation == "DeleteItem").count(), 2);
    assert!(state.items.is_empty());
}

#[test]
fn delete_item_to_the_deleted_items_folder_moves_it_there() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    let op = changes::DeleteItem::new(&id, DeleteMode::MoveToDeletedItems);
    block_on(client().call(&standin, &op.element())).unwrap().unwrap();
    let state = standin.state();
    let deleted = state.folder_id("deleteditems").unwrap();
    assert!(state.items.iter().all(|i| i.folder == deleted) && state.items.len() == 1);
    assert_eq!(state.deletes, ["MoveToDeletedItems"]);
}

#[test]
fn a_change_to_a_message_the_server_lost_says_so() {
    let standin = StandIn::new();
    let result = run(
        &standin,
        &EwsMailRequest {
            messages: vec![
                MessageChange::Update { message: 1, id: "AAMkNoSuchItem".into(), read: Some(true), flag: None, categories: None, importance: None },
                MessageChange::Move { message: 2, id: "x".into(), to: "y".into(), to_folder: None },
            ],
            ..base()
        },
    );
    // (An update with nothing set is an update with nothing to set: asked, and the item isn't there.)
    assert!(matches!(done(&result, 0), MessageOutcome::Gone | MessageOutcome::Refused { .. }));
}

#[test]
fn folders_are_made_renamed_moved_and_deleted_softly() {
    let standin = StandIn::new();
    let changes = vec![
        FolderChange::Create { folder: 10, name: "Projects".into(), parent: String::new(), parent_folder: None },
        FolderChange::Create { folder: 11, name: "Apollo".into(), parent: String::new(), parent_folder: Some(10) },
    ];
    let result = run(&standin, &EwsMailRequest { changes, ..base() });
    let ChangeOutcome::Done { folder: projects } = &result.changes[0].outcome else { panic!() };
    let ChangeOutcome::Done { folder: apollo } = &result.changes[1].outcome else { panic!() };
    assert_eq!((projects.name.as_str(), apollo.parent.as_str()), ("Projects", projects.id.as_str()));
    // A name taken is refused, in words.
    let again = run(
        &standin,
        &EwsMailRequest {
            changes: vec![FolderChange::Create { folder: 12, name: "projects".into(), parent: String::new(), parent_folder: None }],
            ..base()
        },
    );
    assert!(matches!(&again.changes[0].outcome, ChangeOutcome::Refused { why } if why.contains("already")));
    let changes = vec![
        FolderChange::Rename { folder: 10, id: projects.id.clone(), name: "Work".into() },
        FolderChange::Move { folder: 11, id: apollo.id.clone(), name: String::new(), parent: String::new() },
        FolderChange::Delete { id: apollo.id.clone(), shown: Default::default() },
        FolderChange::Delete { id: apollo.id.clone(), shown: Default::default() },
    ];
    let result = run(&standin, &EwsMailRequest { changes, ..base() });
    assert!(matches!(&result.changes[0].outcome, ChangeOutcome::Done { folder } if folder.name == "Work"));
    assert!(matches!(&result.changes[1].outcome, ChangeOutcome::Done { folder } if folder.parent.is_empty()));
    assert!(matches!(&result.changes[2].outcome, ChangeOutcome::Done { .. }));
    assert!(matches!(&result.changes[3].outcome, ChangeOutcome::Gone));
    let state = standin.state();
    // (The second finds it gone when what it holds is looked at first, AU3-H7: it isn't asked.)
    assert_eq!(state.deletes, ["SoftDelete"]);
    assert!(state.folders.iter().any(|f| f.name == "Work") && state.folders.iter().all(|f| f.name != "Apollo"));
}

#[test]
fn a_special_folder_cannot_be_deleted() {
    let standin = StandIn::new();
    let inbox = standin.state().folder_id("inbox").unwrap();
    let result = run(&standin, &EwsMailRequest { changes: vec![FolderChange::Delete { id: inbox, shown: Default::default() }], ..base() });
    assert!(matches!(&result.changes[0].outcome, ChangeOutcome::OwnFolder { .. }));
}

#[test]
fn a_special_folder_the_server_wont_move_is_said_to_be_its_own() {
    // #1069: the server's word (`ErrorMoveDistinguishedFolder`) has the folder put back and
    // marked, not left where it was moved to here.
    let standin = StandIn::new();
    let junk = standin.state().folder_id("junkemail").unwrap();
    let deleted = standin.state().folder_id("deleteditems").unwrap();
    let result =
        run(&standin, &EwsMailRequest { changes: vec![FolderChange::Move { folder: 9, id: junk, name: String::new(), parent: deleted }], ..base() });
    assert!(matches!(&result.changes[0].outcome, ChangeOutcome::OwnFolder { why } if why.contains("moved")), "{:?}", result.changes);
}

fn draft(marker: &str, subject: &str) -> DraftUp {
    let file = AttachmentUp {
        name: "notes.txt".into(),
        mime: "text/plain".into(),
        hash: 11,
        size: 5,
        data: std::sync::Arc::new(b"hello".to_vec()),
        ..Default::default()
    };
    DraftUp {
        message: 5,
        marker: marker.into(),
        saves: 1,
        subject: Some(subject.into()),
        body: Some(DraftBody { html: false, content: "Dear Zoe".into(), hash: 3 }),
        to: Some(vec![Address::new("Zoe", "zoe@example.org")]),
        cc: Some(vec![]),
        bcc: Some(vec![Address::new("", "kit@example.org")]),
        importance: Some(Importance::Normal),
        attachments: Some(AttachmentsUp { here: vec![file], synced: vec![] }),
        ..Default::default()
    }
}

#[test]
fn a_draft_is_made_in_drafts_with_its_file_and_then_changed_in_place() {
    let standin = StandIn::new();
    let result = run(&standin, &EwsMailRequest { drafts: vec![draft("mark-1", "Hello")], ..base() });
    let made = &result.drafts[0];
    assert!(!made.id.is_empty() && made.fields && !made.change_key.is_empty());
    let files = made.attachments.as_ref().unwrap();
    assert_eq!((files.len(), files[0].name.as_str(), files[0].id.is_empty()), (1, "notes.txt", false));
    {
        let state = standin.state();
        let item = state.item(&made.id).unwrap();
        assert!(item.draft && item.folder == state.folder_id("drafts").unwrap());
        assert_eq!((item.subject.as_str(), item.marker.as_str(), item.bcc.len(), item.files.len()), ("Hello", "mark-1", 1, 1));
    }
    // Saved again: the subject changes, the file is taken off and another is added.
    let other = AttachmentUp {
        name: "plan.pdf".into(),
        mime: "application/pdf".into(),
        hash: 22,
        size: 3,
        data: std::sync::Arc::new(b"pdf".to_vec()),
        ..Default::default()
    };
    let again = DraftUp {
        id: made.id.clone(),
        change_key: made.change_key.clone(),
        subject: Some("Hello again".into()),
        body: None,
        to: None,
        cc: None,
        bcc: Some(vec![]),
        importance: Some(Importance::High),
        attachments: Some(AttachmentsUp { here: vec![other], synced: files.clone() }),
        ..draft("mark-1", "")
    };
    let result = run(&standin, &EwsMailRequest { drafts: vec![again], ..base() });
    let changed = &result.drafts[0];
    assert!(changed.fields && !changed.conflict && changed.refused.is_none());
    let files = changed.attachments.as_ref().unwrap();
    assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["plan.pdf"]);
    let state = standin.state();
    let item = state.item(&made.id).unwrap();
    assert_eq!((item.subject.as_str(), item.importance.as_str(), item.bcc.len()), ("Hello again", "High", 0));
    assert_eq!(item.files.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["plan.pdf"]);
    assert_eq!(state.items.iter().filter(|i| i.draft).count(), 1, "changed in place, not made again");
}

#[test]
fn a_draft_changed_elsewhere_is_not_written_over() {
    let standin = StandIn::new();
    let result = run(&standin, &EwsMailRequest { drafts: vec![draft("mark-2", "Hello")], ..base() });
    let made = &result.drafts[0];
    standin.state().edit_subject(&made.id, "Edited on the server");
    let again =
        DraftUp { id: made.id.clone(), change_key: made.change_key.clone(), subject: Some("Mine".into()), attachments: None, ..draft("mark-2", "") };
    let result = run(&standin, &EwsMailRequest { drafts: vec![again], ..base() });
    assert!(result.drafts[0].conflict);
    assert_eq!(standin.state().item(&made.id).unwrap().subject, "Edited on the server");
}

#[test]
fn a_draft_whose_make_was_lost_is_found_by_its_marker_and_never_made_twice() {
    let standin = StandIn::new();
    let losing = Losing { inner: &standin, operation: "CreateItem", lost: Cell::new(1) };
    let request = EwsMailRequest { drafts: vec![draft("mark-3", "Hello")], ..base() };
    let (pieces, _) = run_with(&losing, &request);
    // The server made it; the run has no answer for it.
    assert!(pieces.iter().all(|p| p.drafts.is_empty()));
    assert_eq!(standin.state().items.iter().filter(|i| i.draft).count(), 1);
    // The next run finds it by its marker and brings it up to date.
    let result = run(&standin, &request);
    assert!(!result.drafts[0].id.is_empty() && result.drafts[0].fields);
    assert_eq!(standin.state().items.iter().filter(|i| i.draft).count(), 1, "found, not made again");
    // Its file is on it once: the found draft's files are those it holds, not added a second time.
    let state = standin.state();
    let item = state.items.iter().find(|i| i.draft).unwrap();
    assert_eq!(item.files.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["notes.txt"]);
    drop(state);
    assert_eq!(result.drafts[0].attachments.as_ref().map(Vec::len), Some(1));
}

#[test]
fn a_file_whose_add_was_lost_is_not_added_twice() {
    let standin = StandIn::new();
    let made = run(
        &standin,
        &EwsMailRequest { drafts: vec![DraftUp { attachments: Some(AttachmentsUp::default()), ..draft("mark-4", "Hello") }], ..base() },
    );
    let made = &made.drafts[0];
    assert!(made.attachments.as_ref().is_some_and(Vec::is_empty));
    // The file is added, and the answer to that is lost: the server has it, the run doesn't know.
    let file = draft("mark-4", "").attachments.unwrap().here;
    let next = |here: Vec<AttachmentUp>| DraftUp {
        id: made.id.clone(),
        change_key: made.change_key.clone(),
        subject: None,
        body: None,
        to: None,
        cc: None,
        bcc: None,
        importance: None,
        attachments: Some(AttachmentsUp { here, synced: vec![] }),
        ..draft("mark-4", "")
    };
    let losing = Losing { inner: &standin, operation: "CreateAttachment", lost: Cell::new(1) };
    let _ = run_with(&losing, &EwsMailRequest { drafts: vec![next(file.clone())], ..base() });
    assert_eq!(standin.state().item(&made.id).unwrap().files.len(), 1);
    // The next run (which still has nothing synced) takes it as added, and adds nothing.
    let result = run(&standin, &EwsMailRequest { drafts: vec![next(file.clone())], ..base() });
    let files = result.drafts[0].attachments.as_ref().unwrap();
    assert_eq!((files.len(), files[0].name.as_str(), files[0].id.is_empty()), (1, "notes.txt", false));
    assert_eq!(standin.state().item(&made.id).unwrap().files.len(), 1, "not added twice");
    // A file of the same name and another size is another file.
    let other = AttachmentUp { size: 99, data: std::sync::Arc::new(vec![1; 99]), hash: 77, ..file[0].clone() };
    run(&standin, &EwsMailRequest { drafts: vec![next(vec![other])], ..base() });
    assert_eq!(standin.state().item(&made.id).unwrap().files.len(), 2);
}

fn message(to: &str, bcc: &str) -> Box<Message> {
    Box::new(Message {
        subject: "Quarterly".into(),
        from: Address::new("Ada", "ada@example.org"),
        to: vec![Address::new("Zoe", to)],
        bcc: if bcc.is_empty() { vec![] } else { vec![Address::new("", bcc)] },
        date: 1_791_993_600,
        message_id: "m1@example.org".into(),
        body: mailcraft_model::Body { text: "Numbers attached.".into(), ..Default::default() },
        ..Default::default()
    })
}

#[test]
fn a_message_never_saved_goes_as_mime_with_its_bcc_and_a_copy_is_filed_in_sent_items() {
    let standin = StandIn::new();
    let send =
        SendUp { message: 3, draft: None, mime: Some(message("zoe@example.org", "kit@example.org")), discard: String::new(), ..Default::default() };
    let result = run(&standin, &EwsMailRequest { sends: vec![send], ..base() });
    assert_eq!(result.sent[0].outcome, SendOutcome::Sent);
    let state = standin.state();
    let out = String::from_utf8_lossy(&state.outgoing[0]).into_owned();
    assert!(out.contains("Subject: Quarterly") && out.to_lowercase().contains("bcc: kit@example.org"), "{out}");
    let sent = state.folder_id("sentitems").unwrap();
    assert!(state.items.iter().any(|i| i.folder == sent && i.subject == "Quarterly"));
}

#[test]
fn a_message_that_cannot_go_is_held_with_why() {
    let standin = StandIn::new();
    let sends = vec![
        SendUp { message: 1, draft: None, mime: Some(message("not an address", "")), discard: String::new(), ..Default::default() },
        SendUp {
            message: 2,
            draft: None,
            mime: Some(Box::new(Message { to: vec![], ..*message("a@example.org", "") })),
            discard: String::new(),
            ..Default::default()
        },
    ];
    let result = run(&standin, &EwsMailRequest { sends, ..base() });
    assert!(matches!(&result.sent[0].outcome, SendOutcome::Held { lost: false, why } if !why.is_empty()));
    assert!(matches!(&result.sent[1].outcome, SendOutcome::Held { lost: false, why } if why.contains("no recipients")));
    assert!(standin.state().outgoing.is_empty());
}

/// A draft saved on the stand-in and the request that sends it (as the engine makes it for an
/// Exchange server account: the draft's id and the message's MIME).
fn saved_draft_to_send(standin: &StandIn) -> SendUp {
    let made = run(standin, &EwsMailRequest { drafts: vec![draft("mark-4", "Hello")], ..base() });
    let id = made.drafts[0].id.clone();
    assert!(!id.is_empty());
    SendUp {
        message: 5,
        draft: Some(DraftUp { id, ..draft("mark-4", "Hello") }),
        mime: Some(message("zoe@example.org", "kit@example.org")),
        discard: String::new(),
        ..Default::default()
    }
}

#[test]
fn a_saved_draft_is_sent_once_as_its_mime_with_one_copy_in_sent_items_and_no_draft_left() {
    let standin = StandIn::new();
    let send = saved_draft_to_send(&standin);
    let result = run(&standin, &EwsMailRequest { sends: vec![send], ..base() });
    assert_eq!(result.sent[0].outcome, SendOutcome::Sent);
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }), "its draft is deleted");
    let state = standin.state();
    assert_eq!(state.outgoing.len(), 1);
    let out = String::from_utf8_lossy(&state.outgoing[0]).into_owned();
    assert!(out.contains("Subject: Quarterly") && out.to_lowercase().contains("bcc: kit@example.org"), "{out}");
    // One copy in Sent Items, none left in Drafts, taken away with a soft delete.
    let (sent, drafts) = (state.folder_id("sentitems").unwrap(), state.folder_id("drafts").unwrap());
    assert_eq!(state.items.iter().filter(|i| i.folder == sent).count(), 1);
    assert!(state.items.iter().all(|i| i.folder != drafts));
    assert_eq!(state.deletes, ["SoftDelete"]);
}

/// A draft whose make was lost: it is on the server, and nothing here knows its id, only its marker.
fn draft_made_but_unknown(standin: &StandIn) -> SendUp {
    let losing = Losing { inner: standin, operation: "CreateItem", lost: Cell::new(1) };
    let (pieces, _) = run_with(&losing, &EwsMailRequest { drafts: vec![draft("mark-9", "Hello")], ..base() });
    assert!(pieces.iter().all(|p| p.drafts.is_empty()), "the make was lost");
    let state = standin.state();
    let drafts = state.folder_id("drafts").unwrap();
    assert_eq!(state.items.iter().filter(|i| i.folder == drafts).count(), 1, "but it is there");
    drop(state);
    SendUp {
        message: 5,
        draft: Some(draft("mark-9", "Hello")),
        mime: Some(message("zoe@example.org", "kit@example.org")),
        discard: String::new(),
        ..Default::default()
    }
}

#[test]
fn a_draft_whose_make_was_lost_is_found_by_its_marker_and_taken_away_after_the_send() {
    let standin = StandIn::new();
    let send = draft_made_but_unknown(&standin);
    let result = run(&standin, &EwsMailRequest { sends: vec![send], ..base() });
    assert_eq!(result.sent[0].outcome, SendOutcome::Sent);
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }), "its draft is deleted");
    let state = standin.state();
    assert_eq!(state.outgoing.len(), 1);
    let (sent, drafts) = (state.folder_id("sentitems").unwrap(), state.folder_id("drafts").unwrap());
    assert_eq!(state.items.iter().filter(|i| i.folder == sent).count(), 1);
    assert!(state.items.iter().all(|i| i.folder != drafts), "no ghost draft is left");
}

#[test]
fn when_the_look_for_the_draft_is_lost_its_marker_is_carried_and_the_next_run_takes_it_away() {
    let standin = StandIn::new();
    let send = draft_made_but_unknown(&standin);
    let refusing = Refusing { inner: &standin, operation: "FindItem", code: "ErrorInternalServerError" };
    let (pieces, _) = run_with(&refusing, &EwsMailRequest { sends: vec![send], ..base() });
    let sent: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
    assert_eq!(sent[0].outcome, SendOutcome::Sent);
    assert_eq!(sent[0].draft_left, mailcraft_model::sync::marker_id("mark-9"));
    assert_eq!(standin.state().outgoing.len(), 1, "sent once");
    // The next run is told of an ordinary delete by that marker: the draft goes, nothing is sent.
    let delete = MessageChange::Delete { id: sent[0].draft_left.clone() };
    let result = run(&standin, &EwsMailRequest { messages: vec![delete.clone()], ..base() });
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }), "{:?}", done(&result, 0));
    let state = standin.state();
    assert_eq!(state.outgoing.len(), 1);
    let drafts = state.folder_id("drafts").unwrap();
    assert!(state.items.iter().all(|i| i.folder != drafts));
    drop(state);
    // And once it is gone, the same delete is gone, not an error.
    let again = run(&standin, &EwsMailRequest { messages: vec![delete], ..base() });
    assert!(matches!(done(&again, 0), MessageOutcome::Gone), "{:?}", done(&again, 0));
}

#[test]
fn a_saved_draft_whose_send_is_lost_is_held_and_kept() {
    let standin = StandIn::new();
    let send = saved_draft_to_send(&standin);
    let losing = Losing { inner: &standin, operation: "CreateItem", lost: Cell::new(1) };
    let (pieces, _) = run_with(&losing, &EwsMailRequest { sends: vec![send], ..base() });
    let held: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].outcome, SendOutcome::Held { lost: true, why: String::new() });
    assert!(held[0].draft_left.is_empty());
    let state = standin.state();
    // It went once; the draft stays where it was for the owner to look at, and nothing was deleted.
    assert_eq!(state.outgoing.len(), 1);
    let drafts = state.folder_id("drafts").unwrap();
    assert_eq!(state.items.iter().filter(|i| i.folder == drafts).count(), 1);
    assert!(state.deletes.is_empty());
}

#[test]
fn a_draft_that_cannot_be_taken_away_after_a_clear_send_is_named_and_the_message_is_not_sent_again() {
    let standin = StandIn::new();
    let send = saved_draft_to_send(&standin);
    let id = send.draft.as_ref().unwrap().id.clone();
    let refusing = Refusing { inner: &standin, operation: "DeleteItem", code: "ErrorAccessDenied" };
    let (pieces, _) = run_with(&refusing, &EwsMailRequest { sends: vec![send], ..base() });
    let sent: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].outcome, SendOutcome::Sent);
    assert_eq!(sent[0].draft_left, id);
    assert_eq!(standin.state().outgoing.len(), 1, "sent once");
    // The next run is told by the engine of an ordinary delete, not of a send: the message
    // goes once only, and the delete takes the draft away.
    let delete = MessageChange::Delete { id: id.clone() };
    let result = run(&standin, &EwsMailRequest { messages: vec![delete], ..base() });
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }), "{:?}", done(&result, 0));
    let state = standin.state();
    assert_eq!(state.outgoing.len(), 1);
    let drafts = state.folder_id("drafts").unwrap();
    assert!(state.items.iter().all(|i| i.folder != drafts));
}

/// Answers an operation with a refusal in its place, without letting the stand-in do it.
struct Refusing<'a> {
    inner: &'a StandIn,
    operation: &'static str,
    code: &'static str,
}

impl HttpExchange for Refusing<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let hit = body.contains(&format!("<m:{} ", self.operation)) || body.contains(&format!("<m:{}>", self.operation));
        let answer = if hit { Ok(fault_answer(self.operation, self.code)) } else { block_on(self.inner.exchange(request)).unwrap() };
        std::future::ready(answer)
    }
}

#[test]
fn a_send_whose_answer_was_lost_is_held_and_never_sent_twice() {
    {
        let (operation, send) = (
            "CreateItem",
            SendUp { message: 3, draft: None, mime: Some(message("zoe@example.org", "")), discard: String::new(), ..Default::default() },
        );
        let standin = StandIn::new();
        let losing = Losing { inner: &standin, operation, lost: Cell::new(1) };
        let (pieces, _) = run_with(&losing, &EwsMailRequest { sends: vec![send], ..base() });
        let held: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
        assert_eq!(held.len(), 1, "{operation}");
        assert_eq!(held[0].outcome, SendOutcome::Held { lost: true, why: String::new() }, "{operation}");
        // It went once; the run did not send it again.
        assert_eq!(standin.state().outgoing.len(), 1, "{operation}");
    }
}

#[test]
fn a_busy_server_is_waited_for_before_a_write_and_the_write_goes_once() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    standin.state().busy = (1, 1000);
    let change = MessageChange::Update { message: 1, id: id.clone(), read: Some(true), flag: None, categories: None, importance: None };
    let (pieces, waits) = run_with(&standin, &EwsMailRequest { messages: vec![change], ..base() });
    assert_eq!(waits, [1000]);
    assert!(pieces.iter().any(|p| !p.messages.is_empty()));
    assert!(standin.state().item(&id).unwrap().read);
}

#[test]
fn the_inbox_pass_sends_and_changes_nothing() {
    let standin = StandIn::new();
    let id = mail(&standin, "Budget");
    let change = MessageChange::Update { message: 1, id: id.clone(), read: Some(true), flag: None, categories: None, importance: None };
    let result = run(&standin, &EwsMailRequest { messages: vec![change], inbox_pass: true, ..base() });
    assert!(result.messages.is_empty() && !standin.state().item(&id).unwrap().read);
}

#[test]
fn an_answer_that_changes_nothing_is_not_in_the_piece() {
    let standin = StandIn::new();
    // A change of a folder under a parent made in this run that was not made: it waits.
    let changes = vec![FolderChange::Create { folder: 3, name: "Orphan".into(), parent: String::new(), parent_folder: Some(99) }];
    let result = run(&standin, &EwsMailRequest { changes, ..base() });
    assert!(result.changes.is_empty());
    let _ = SyncedAttachment::default();
}

/// Lets the stand-in do what a request asks, then hands the program another answer in its place:
/// the server has acted, and what comes back is not what it said.
struct Replacing<'a> {
    inner: &'a StandIn,
    operation: &'static str,
    answer: HttpResponse,
}

impl HttpExchange for Replacing<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let done = block_on(self.inner.exchange(request)).unwrap();
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let hit = body.contains(&format!("<m:{} ", self.operation)) || body.contains(&format!("<m:{}>", self.operation));
        std::future::ready(if hit && !request.is_repeatable() { Ok(self.answer.clone()) } else { done })
    }
}

fn fault_answer(operation: &str, code: &str) -> HttpResponse {
    let xml = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
         <m:{operation}Response xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\">\
         <m:ResponseMessages><m:{operation}ResponseMessage ResponseClass=\"Error\"><m:MessageText>x</m:MessageText><m:ResponseCode>{code}</m:ResponseCode>\
         <m:DescriptiveLinkKey>0</m:DescriptiveLinkKey></m:{operation}ResponseMessage></m:ResponseMessages></m:{operation}Response></s:Body></s:Envelope>"
    );
    HttpResponse::new(200, xml.into_bytes())
}

#[test]
fn a_word_that_may_follow_the_send_holds_it_as_maybe_sent_and_only_a_refusal_before_it_does_not() {
    let sends = || {
        [("CreateItem", SendUp { message: 3, draft: None, mime: Some(message("zoe@example.org", "")), discard: String::new(), ..Default::default() })]
    };
    let may_have_gone = |answer: HttpResponse| {
        for (operation, send) in sends() {
            let standin = StandIn::new();
            let replacing = Replacing { inner: &standin, operation, answer: answer.clone() };
            let (pieces, _) = run_with(&replacing, &EwsMailRequest { sends: vec![send], ..base() });
            let held: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
            assert_eq!(held.len(), 1, "{operation}");
            assert_eq!(held[0].outcome, SendOutcome::Held { lost: true, why: String::new() }, "{operation}");
            assert_eq!(standin.state().outgoing.len(), 1, "{operation}: sent once");
        }
    };
    // A 5xx, a 500 fault, an answer that is no SOAP, and the codes that may follow processing.
    may_have_gone(HttpResponse::new(500, Vec::new()));
    may_have_gone(HttpResponse::new(502, b"<html>bad gateway</html>".to_vec()));
    may_have_gone(HttpResponse::new(200, b"not xml at all".to_vec()));
    may_have_gone(HttpResponse::new(200, Vec::new()));
    for code in ["ErrorInternalServerError", "ErrorTimeoutExpired", "ErrorMailboxStoreUnavailable", "ErrorSomethingNobodyKnows"] {
        for (operation, send) in sends() {
            let standin = StandIn::new();
            let replacing = Replacing { inner: &standin, operation, answer: fault_answer("CreateItem", code) };
            let (pieces, _) = run_with(&replacing, &EwsMailRequest { sends: vec![send], ..base() });
            let held: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
            assert_eq!(held[0].outcome, SendOutcome::Held { lost: true, why: String::new() }, "{operation} {code}");
        }
    }
    // A refusal before anything was done is a plain "wasn't sent".
    for (operation, send) in sends() {
        let standin = StandIn::new();
        let replacing = Replacing { inner: &standin, operation, answer: fault_answer(operation, "ErrorInvalidRecipients") };
        let (pieces, _) = run_with(&replacing, &EwsMailRequest { sends: vec![send], ..base() });
        let held: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
        assert!(matches!(&held[0].outcome, SendOutcome::Held { lost: false, why } if !why.is_empty()), "{operation}: {:?}", held[0].outcome);
    }
}

#[test]
fn a_bare_503_to_a_send_is_lost_and_only_a_soap_busy_is_waited_out() {
    let (operation, send) =
        ("CreateItem", SendUp { message: 3, draft: None, mime: Some(message("zoe@example.org", "")), discard: String::new(), ..Default::default() });
    let standin = StandIn::new();
    let replacing = Replacing { inner: &standin, operation, answer: HttpResponse::new(503, Vec::new()) };
    let (pieces, waits) = run_with(&replacing, &EwsMailRequest { sends: vec![send.clone()], ..base() });
    let held: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
    assert_eq!(held[0].outcome, SendOutcome::Held { lost: true, why: String::new() });
    assert!(waits.is_empty(), "a bare 503 is not waited out and asked again");
    assert_eq!(standin.state().outgoing.len(), 1);
    // A SOAP ErrorServerBusy comes before anything is done: waited out, asked again, sent once.
    let standin = StandIn::new();
    standin.state().busy = (1, 1000);
    let (pieces, waits) = run_with(&standin, &EwsMailRequest { sends: vec![send], ..base() });
    assert_eq!(waits, [1000]);
    assert!(pieces.iter().flat_map(|p| &p.sent).any(|d| d.outcome == SendOutcome::Sent));
    assert_eq!(standin.state().outgoing.len(), 1);
}

/// Turns the first `times` requests that send or make something away with `answer`, before the
/// stand-in hears of them; the rest go through.
struct TurningAway<'a> {
    inner: &'a StandIn,
    times: Cell<u32>,
    answer: HttpResponse,
}

impl HttpExchange for TurningAway<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let hit = !request.is_repeatable() && self.times.get() > 0;
        if hit {
            self.times.set(self.times.get() - 1);
        }
        std::future::ready(if hit { Ok(self.answer.clone()) } else { block_on(self.inner.exchange(request)).unwrap() })
    }
}

#[test]
fn a_send_turned_away_for_too_many_requests_never_may_have_been_sent() {
    let send = || SendUp { message: 3, draft: None, mime: Some(message("zoe@example.org", "")), discard: String::new(), ..Default::default() };
    // A 429, with nothing in it: waited out as the server asks, and the message goes once.
    let busy = HttpResponse::new(429, Vec::new()).with_field("Retry-After", "7");
    let standin = StandIn::new();
    let turning = TurningAway { inner: &standin, times: Cell::new(1), answer: busy.clone() };
    let (pieces, waits) = run_with(&turning, &EwsMailRequest { sends: vec![send()], ..base() });
    assert_eq!(waits, [7_000]);
    assert_eq!(pieces.iter().flat_map(|p| &p.sent).map(|d| d.outcome.clone()).collect::<Vec<_>>(), [SendOutcome::Sent]);
    assert_eq!(standin.state().outgoing.len(), 1);
    // For as long as the run waits: the message is not told of as held, and goes with the next.
    let turning = TurningAway { inner: &standin, times: Cell::new(u32::MAX), answer: busy };
    let (pieces, _) = run_with(&turning, &EwsMailRequest { sends: vec![send()], ..base() });
    assert!(
        pieces.iter().flat_map(|p| &p.sent).all(|d| d.outcome == SendOutcome::Waits),
        "{:?}",
        pieces.iter().flat_map(|p| &p.sent).collect::<Vec<_>>()
    );
    assert_eq!(standin.state().outgoing.len(), 1);
    // Too many recipients: it wasn't sent, waiting won't change that, and why is said.
    for code in ["ErrorExceededMaxRecipientLimit", "ErrorExceededMaxRecipientLimitBlock"] {
        let standin = StandIn::new();
        let refusing = Refusing { inner: &standin, operation: "CreateItem", code };
        let (pieces, _) = run_with(&refusing, &EwsMailRequest { sends: vec![send()], ..base() });
        let held: Vec<_> = pieces.iter().flat_map(|p| &p.sent).collect();
        assert!(matches!(&held[0].outcome, SendOutcome::Held { lost: false, why } if !why.is_empty()), "{code}: {:?}", held[0].outcome);
    }
}

/// A limit that passes by itself (so many requests at once, so many messages in a time): what is to
/// go waits for a later run, each message told of as not in doubt, so that a restart meanwhile
/// doesn't hold it. No other is tried on the same run, the mail is read all the same, and the
/// message goes once.
#[test]
fn a_send_over_a_limit_that_passes_waits_and_goes_with_a_later_run() {
    let send = |id| SendUp { message: id, draft: None, mime: Some(message("zoe@example.org", "")), discard: String::new(), ..Default::default() };
    for code in ["ErrorExceededConnectionCount", "ErrorExceededMessageLimit", "ErrorSubmissionQuotaExceeded"] {
        let standin = StandIn::new();
        let turning = TurningAway { inner: &standin, times: Cell::new(1), answer: fault_answer("CreateItem", code) };
        let (pieces, waits) = run_with(&turning, &EwsMailRequest { sends: vec![send(3), send(4)], ..base() });
        let told: Vec<_> = pieces.iter().flat_map(|p| &p.sent).map(|d| (d.message, d.outcome.clone())).collect();
        assert_eq!(told, [(3, SendOutcome::Waits), (4, SendOutcome::Waits)], "{code}");
        assert_eq!((standin.state().outgoing.len(), waits.len()), (0, 0), "{code}: nothing more is tried in this run");
        assert!(pieces.iter().flat_map(|p| &p.errors).any(|line| line.contains("takes no more messages")), "{code}: said");
        assert!(pieces.last().is_some_and(|p| p.whole && p.busy_for.is_none()), "{code}: the mail is read");
        // The next run asks again, and each goes once.
        let (pieces, _) = run_with(&turning, &EwsMailRequest { sends: vec![send(3), send(4)], ..base() });
        assert!(pieces.iter().flat_map(|p| &p.sent).all(|d| d.outcome == SendOutcome::Sent), "{code}");
        assert_eq!(standin.state().outgoing.len(), 2, "{code}");
    }
}

#[test]
fn a_line_break_or_nul_in_a_subject_name_category_or_folder_name_never_reaches_the_xml() {
    use crate::changes::{CreateFolder, ItemUpdate, RenameFolder, UpdateItem};
    use crate::compose::{CreateDraft, DraftContent};
    let nasty = "Hi\r\nBcc: evil@example.org\0there";
    let clean = "HiBcc: evil@example.org".to_owned() + "there";
    let who = Address::new(nasty, "zoe@example.org\r\nX: y");
    let update =
        ItemUpdate { subject: Some(nasty.into()), categories: Some(vec![nasty.into()]), to: Some(vec![who.clone()]), ..ItemUpdate::default() };
    let xml = UpdateItem::marks("ID1", update).element().write();
    let draft = DraftContent {
        subject: nasty.into(),
        to: vec![who],
        attachments: vec![AttachmentUp { name: nasty.into(), content_id: nasty.into(), ..Default::default() }],
        marker: nasty.into(),
        ..Default::default()
    };
    let drafted = CreateDraft::new(None, draft).element().write();
    let folders = [CreateFolder::new("P1", nasty).element().write(), RenameFolder::new("F1", nasty).element().write()];
    for xml in [xml, drafted].iter().chain(folders.iter()) {
        assert!(!xml.contains(['\r', '\n', '\0']) && !xml.contains("&#13;") && !xml.contains("&#10;"), "{xml}");
        assert!(xml.contains(&clean) || xml.contains("zoe@example.org"), "{xml}");
    }
}

#[test]
fn two_drafts_with_one_marker_go_on_with_the_newest_and_a_third_is_never_made() {
    let standin = StandIn::new();
    let first = run(&standin, &EwsMailRequest { drafts: vec![draft("mark-8", "Hello")], ..base() });
    let older = first.drafts[0].id.clone();
    let newer = {
        let mut state = standin.state();
        let mut copy = state.item(&older).unwrap().clone();
        copy.id = state.next_id("item");
        let id = copy.id.clone();
        state.items.push(copy);
        id
    };
    assert_eq!(standin.state().items.iter().filter(|i| i.draft).count(), 2);
    let result = run(&standin, &EwsMailRequest { drafts: vec![draft("mark-8", "Hello again")], ..base() });
    assert_eq!(result.drafts[0].id, newer, "the newest is the one gone on with");
    assert_eq!(standin.state().items.iter().filter(|i| i.draft).count(), 2, "no third");
    assert_eq!(standin.state().item(&newer).unwrap().subject, "Hello again");
    assert_eq!(standin.state().item(&older).unwrap().subject, "Hello");
}

#[test]
fn a_draft_asks_for_a_read_receipt_where_the_schema_puts_it() {
    use crate::changes::{ItemUpdate, UpdateItem};
    use crate::compose::{CreateDraft, DraftContent};
    let who = Address::new("Zoe", "zoe@example.org");
    let draft = DraftContent { to: vec![who.clone()], reply_to: vec![who], read_receipt: true, ..Default::default() };
    let xml = CreateDraft::new(None, draft).element().write();
    let (bcc_or_to, asked, reply) =
        (xml.find("t:ToRecipients").unwrap(), xml.find("<t:IsReadReceiptRequested>true<").unwrap(), xml.find("t:ReplyTo").unwrap());
    assert!(bcc_or_to < asked && asked < reply, "{xml}");
    assert!(!CreateDraft::new(None, DraftContent::default()).element().write().contains("IsReadReceiptRequested"));
    let update = ItemUpdate { read_receipt: Some(false), ..ItemUpdate::default() };
    let xml = UpdateItem::draft("ID1", "CK", update).element().write();
    assert!(xml.contains("message:IsReadReceiptRequested") && xml.contains("<t:IsReadReceiptRequested>false<"), "{xml}");
}

#[test]
fn a_draft_asks_for_a_delivery_receipt_beside_the_read_receipt() {
    use crate::changes::{ItemUpdate, UpdateItem};
    use crate::compose::{CreateDraft, DraftContent};
    let who = Address::new("Zoe", "zoe@example.org");
    let draft = DraftContent { to: vec![who.clone()], reply_to: vec![who], read_receipt: true, delivery_receipt: true, ..Default::default() };
    let xml = CreateDraft::new(None, draft).element().write();
    let (read, delivery, reply) = (
        xml.find("<t:IsReadReceiptRequested>true<").unwrap(),
        xml.find("<t:IsDeliveryReceiptRequested>true<").unwrap(),
        xml.find("t:ReplyTo").unwrap(),
    );
    assert!(read < delivery && delivery < reply, "{xml}");
    assert!(!CreateDraft::new(None, DraftContent::default()).element().write().contains("IsDeliveryReceiptRequested"));
    let update = ItemUpdate { delivery_receipt: Some(false), ..ItemUpdate::default() };
    let xml = UpdateItem::draft("ID1", "CK", update).element().write();
    assert!(xml.contains("message:IsDeliveryReceiptRequested") && xml.contains("<t:IsDeliveryReceiptRequested>false<"), "{xml}");
}

#[test]
fn a_message_sent_asks_for_a_delivery_receipt_on_the_item_that_goes() {
    let standin = StandIn::new();
    let mut going = message("zoe@example.org", "");
    going.delivery_receipt = true;
    let send = SendUp { message: 4, draft: None, mime: Some(going), discard: String::new(), ..Default::default() };
    let result = run(&standin, &EwsMailRequest { sends: vec![send], ..base() });
    assert_eq!(result.sent[0].outcome, SendOutcome::Sent);
    let state = standin.state();
    let sent = state.folder_id("sentitems").unwrap();
    let item = state.items.iter().find(|i| i.folder == sent && i.subject == "Quarterly").unwrap();
    assert!(item.delivery_receipt);
    assert!(!message("zoe@example.org", "").delivery_receipt);
}

/// An Encrypted message as the host hands it to a run: its body for everybody but the Bcc recipients,
/// and the message each Bcc recipient has of their own (bodies of a stand-in's: the server reads no
/// encryption). The recipients of the Bcc line are `bcc`; `to` is who the message itself is for.
fn encrypted_bcc(to: &[&str], bcc: &[&str]) -> Box<Message> {
    use mailcraft_model::encrypting::{BlindCopy, EncryptTo, Encryption};
    let body = |tag: u8| mailcraft_model::Original::new(mailcraft_mime_model::smime_enveloped(&[0x30, 0x03, 0x02, 0x01, tag]).unwrap()).unwrap();
    let people = |all: &[&str]| all.iter().map(|a| Address::new("", *a)).collect::<Vec<_>>();
    Box::new(Message {
        subject: "Rota".into(),
        from: Address::new("Ada", "ada@example.org"),
        to: people(to),
        bcc: people(bcc),
        date: 1_791_993_600,
        message_id: "rota@example.org".into(),
        encrypt: Some(true),
        encrypt_with: Some(Encryption {
            format: mailcraft_model::digital_signature::SignatureFormat::Smime,
            recipients: vec![EncryptTo {
                address: "zoe@example.org".into(),
                fingerprint: "AB".into(),
                key: std::sync::Arc::new(vec![1]),
                own: false,
            }],
            own_address: "ada@example.org".into(),
        }),
        original: Some(body(0xAA)),
        blind_copies: bcc
            .iter()
            .enumerate()
            .map(|(at, a)| BlindCopy { address: (*a).to_string(), original: body(0xB0 + u8::try_from(at).unwrap_or(0)) })
            .collect(),
        ..Default::default()
    })
}

fn bcc_send(message: Box<Message>) -> EwsMailRequest {
    EwsMailRequest { sends: vec![SendUp { message: 3, draft: None, mime: Some(message), discard: String::new(), ..Default::default() }], ..base() }
}

/// Answers a send that stops the run (the server busy, and nobody to wait for it) from the `after`th
/// `CreateItem` on.
struct BusyFrom<'a> {
    inner: &'a StandIn,
    after: u32,
    seen: Cell<u32>,
}

impl HttpExchange for BusyFrom<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if body.contains("<m:CreateItem ") || body.contains("<m:CreateItem>") {
            let at = self.seen.get();
            self.seen.set(at + 1);
            if at >= self.after {
                return std::future::ready(Ok(fault_answer("CreateItem", "ErrorServerBusy")));
            }
        }
        std::future::ready(block_on(self.inner.exchange(request)).unwrap())
    }
}

/// A run whose waits are refused: what the server's busy answers stop.
fn run_refusing_waits<E: HttpExchange>(exchange: &E, request: &EwsMailRequest) -> EwsMailResult {
    let mut pieces = Vec::new();
    let cancel = AtomicBool::new(false);
    let _ = block_on(sync_mail(&client(), exchange, request, &cancel, &mut |_| false, &mut |piece| pieces.push(piece)));
    let mut all = EwsMailResult::default();
    for piece in pieces {
        all.absorb(piece);
    }
    all
}

#[test]
fn an_encrypted_message_to_bcc_recipients_goes_theirs_first_and_only_the_message_itself_is_filed() {
    let standin = StandIn::new();
    let result = run(&standin, &bcc_send(encrypted_bcc(&["zoe@example.org"], &["erin@example.org", "finn@example.org"])));
    assert_eq!(result.sent[0].outcome, SendOutcome::Sent);
    assert_eq!(result.sent[0].blind_sent, ["erin@example.org", "finn@example.org"]);
    let state = standin.state();
    assert_eq!(state.outgoing.len(), 3);
    // Erin's, Finn's, then the message itself, each told by its own Encrypted part (CodeRabbit on
    // #1116): never the message before a Bcc recipient's that may fail.
    // (Each is one Encrypted part: its body, read back from base64, carries the tag.)
    let tag_of = |mime: &Vec<u8>| {
        let text = String::from_utf8_lossy(mime);
        let body: String = text.split_once("\r\n\r\n").map_or("", |(_, b)| b).chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = mailcraft_charset::base64::STANDARD.decode(body).unwrap_or_default();
        [0xB0u8, 0xB1, 0xAA].into_iter().find(|t| bytes.windows(5).any(|w| w == [0x30, 0x03, 0x02, 0x01, *t])).unwrap_or(0)
    };
    let order: Vec<u8> = state.outgoing.iter().map(tag_of).collect();
    assert_eq!(order, [0xB0, 0xB1, 0xAA]);
    let sent_items = state.folder_id("sentitems").unwrap();
    assert_eq!(state.items.iter().filter(|i| i.folder == sent_items).count(), 1, "one copy in Sent Items");
}

#[test]
fn a_run_stopped_after_a_bcc_message_never_reports_the_message_sent() {
    // Stopped at the second of three: Erin's went, and the message is neither Sent nor lost.
    for after in [1, 2] {
        let standin = StandIn::new();
        let busy = BusyFrom { inner: &standin, after, seen: Cell::new(0) };
        let request = bcc_send(encrypted_bcc(&["zoe@example.org"], &["erin@example.org", "finn@example.org"]));
        let result = run_refusing_waits(&busy, &request);
        assert!(!result.sent.iter().any(|d| d.outcome == SendOutcome::Sent), "stopped after {after}: {:?}", result.sent);
        let went: Vec<&String> = result.sent.iter().flat_map(|d| &d.blind_sent).collect();
        assert_eq!(went.len(), after as usize, "{:?}", result.sent);
        assert_eq!(standin.state().outgoing.len(), after as usize);
    }
}

#[test]
fn a_send_again_gives_those_who_had_theirs_nothing_more() {
    let standin = StandIn::new();
    let mut message = encrypted_bcc(&["zoe@example.org"], &["erin@example.org", "finn@example.org"]);
    // Erin's went in a run that was stopped: only Finn's is made now, and the message is sent without Erin.
    message.blind_sent = vec!["erin@example.org".into()];
    message.blind_copies.retain(|c| c.address != "erin@example.org");
    let result = run(&standin, &bcc_send(message));
    assert_eq!(result.sent[0].outcome, SendOutcome::Sent);
    assert_eq!(result.sent[0].blind_sent, ["finn@example.org"]);
    let state = standin.state();
    assert_eq!(state.outgoing.len(), 2, "Finn's and the message itself");
    let text: Vec<String> = state.outgoing.iter().map(|o| String::from_utf8_lossy(o).into_owned()).collect();
    assert!(!text.iter().any(|t| t.contains("erin@example.org")), "{text:?}");
}

#[test]
fn an_encrypted_message_to_bcc_recipients_alone_goes_and_the_last_of_theirs_is_filed() {
    let standin = StandIn::new();
    let result = run(&standin, &bcc_send(encrypted_bcc(&[], &["erin@example.org", "finn@example.org"])));
    assert_eq!(result.sent[0].outcome, SendOutcome::Sent, "{:?}", result.sent);
    assert_eq!(result.sent[0].blind_sent.len(), 2);
    let state = standin.state();
    assert_eq!(state.outgoing.len(), 2);
    let sent_items = state.folder_id("sentitems").unwrap();
    assert_eq!(state.items.iter().filter(|i| i.folder == sent_items).count(), 1);
}

/// #30 part 7, CodeRabbit on #1116: the clear copies a save whose answer was lost left in Drafts,
/// found by their marker, are each moved to Deleted Items (never deleted for good); a look that
/// can't be made is said to be unfinished, to be made again.
#[test]
fn the_clear_copies_of_a_marker_are_moved_to_deleted_items() {
    let standin = StandIn::new();
    let first = run(&standin, &EwsMailRequest { drafts: vec![draft("mark-7", "Hello")], ..base() });
    let one = first.drafts[0].id.clone();
    let two = {
        let mut state = standin.state();
        let mut copy = state.item(&one).unwrap().clone();
        copy.id = state.next_id("item");
        let id = copy.id.clone();
        state.items.push(copy);
        id
    };
    let result = run(&standin, &EwsMailRequest { clear_copies: vec!["mark-7".into(), "mark-none".into(), "bad marker".into()], ..base() });
    assert_eq!(result.cleared.len(), 3);
    let mut taken = result.cleared[0].taken.clone();
    taken.sort();
    let mut both = vec![one, two];
    both.sort();
    assert_eq!(taken, both);
    assert!(!result.cleared[0].unfinished && result.cleared[0].refused == 0);
    assert!(result.cleared[1].taken.is_empty() && !result.cleared[1].unfinished, "none there");
    let state = standin.state();
    let deleted = state.folder_id("deleteditems").unwrap();
    assert!(state.items.iter().filter(|i| i.marker == "mark-7").all(|i| i.folder == deleted));
    assert!(state.deletes.iter().all(|d| d == "MoveToDeletedItems"));
    drop(state);
    // An answer that doesn't say it holds the last is not taken for all of them.
    let body = crate::standin::response(
        "FindItem",
        &crate::standin_mail::ok_message("FindItem", "<m:RootFolder TotalItemsInView=\"1\"><t:Items/></m:RootFolder>"),
    );
    let reply = crate::Reply::parse(body.as_bytes()).unwrap();
    let (found, whole) = crate::compose::FindDraft::new(None, "mark-7").all(&reply).unwrap();
    assert!(found.is_empty() && !whole);
    // Nor one with a copy whose id can't be used: it is skipped, and looked for again (#2417).
    let long = "i".repeat(1_025);
    let body = crate::standin::response(
        "FindItem",
        &crate::standin_mail::ok_message(
            "FindItem",
            &format!(
                "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:Message><t:ItemId Id=\"good\"/></t:Message><t:Message><t:ItemId Id=\"{long}\"/></t:Message></t:Items></m:RootFolder>"
            ),
        ),
    );
    let reply = crate::Reply::parse(body.as_bytes()).unwrap();
    let (found, whole) = crate::compose::FindDraft::new(None, "mark-7").all(&reply).unwrap();
    assert_eq!((found.len(), whole), (1, false));
}

/// Asked alone after a batch it couldn't read, a delete done is kept with the piece when a later
/// one finds the server gone (#2417): the run stops, and what was done is told.
struct BatchThenAway<'a> {
    inner: &'a StandIn,
    answer: HttpResponse,
    alone: std::sync::atomic::AtomicUsize,
}

impl HttpExchange for BatchThenAway<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let deleting = body.contains("<m:DeleteItem ");
        let many = body.matches("<t:ItemId ").count() > 1;
        std::future::ready(if deleting && many {
            Ok(self.answer.clone())
        } else if deleting && self.alone.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0 {
            Err(TransportError::Unreachable)
        } else {
            block_on(self.inner.exchange(request)).unwrap()
        })
    }
}

#[test]
fn a_delete_done_alone_is_kept_when_a_later_one_stops_the_run() {
    let standin = StandIn::new();
    let ids: Vec<String> = ["One", "Two", "Three"].iter().map(|subject| mail(&standin, subject)).collect();
    let changes: Vec<MessageChange> = ids.iter().map(|id| MessageChange::Delete { id: id.clone() }).collect();
    let short = answer_of("DeleteItem", &message_of("DeleteItem", "Success", "NoError"));
    let away = BatchThenAway { inner: &standin, answer: short, alone: Default::default() };
    let (pieces, _) = run_with(&away, &EwsMailRequest { messages: changes, ..base() });
    let mut result = EwsMailResult::default();
    pieces.into_iter().for_each(|piece| result.absorb(piece));
    assert_eq!(result.messages.len(), 1, "{:?}", result.messages);
    assert!(matches!(done(&result, 0), MessageOutcome::Done { .. }), "{:?}", result.messages);
}

/// Encrypt on and nothing decided what it is encrypted to, a draft put in the Outbox included:
/// held, and nothing of it reaches the server.
#[test]
fn a_message_or_a_draft_to_be_encrypted_with_no_key_is_held_and_never_handed_over() {
    for draft in [false, true] {
        let standin = StandIn::new();
        let clear = Box::new(Message { encrypt: Some(true), draft, ..*message("zoe@example.org", "") });
        let all = run(&standin, &bcc_send(clear));
        assert!(matches!(all.sent.as_slice(), [d] if matches!(&d.outcome, SendOutcome::Held { lost: false, .. })), "{draft}: {:?}", all.sent);
        assert!(!standin.state().requests.iter().any(|r| r.operation == "CreateItem"), "{draft}");
    }
}

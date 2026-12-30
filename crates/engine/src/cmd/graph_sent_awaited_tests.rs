// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1175: a draft sent here that the server says left Drafts a run before it lists it in Sent Items,
//! under the id it had or a new one, stays. And in no order of events is anything sent again, deleted
//! on the server, lost or doubled for good that wasn't before: each is run beside the same with an
//! answer that says no Message-ID, which goes the way every message went before (`Way::Before`).

use mailcraft_model::sync::{DraftDone, MessageChange, MessageChangeDone, MessageOutcome, SendDone, SendOutcome, ServerDraft};
use mailcraft_model::{Address, FlagStatus, ServerFolder};
use serde_json::json;

use super::*;
use crate::Session;

const T: i64 = 1_800_000_000;
/// The Message-ID the server gave the draft.
const MID: &str = "D1@mail.example";
/// The id Sent Items lists it under: the draft's, or a new one.
const FILED: [&str; 2] = ["AAkD1", "AAkS9"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Before,
    Now,
}

fn answer(id: Id, server: &str, way: Way) -> SendDone {
    let message_id = if way == Way::Now { MID.to_string() } else { String::new() };
    SendDone {
        message: id,
        outcome: SendOutcome::Sent,
        draft: Some(DraftDone { id: server.into(), message_id, ..Default::default() }),
        ..Default::default()
    }
}

/// A draft of the server's, `server`, sent from here just now: its answer taken in.
fn send(s: &mut Session, account: Id, server: &str, way: Way) -> Id {
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = s
        .mailbox
        .add_message(Message {
            folder: outbox,
            message_id: format!("{server}@here.example"),
            subject: "Figures".into(),
            to: vec![Address::new("Kit", "kit@example.org")],
            body: Body { text: "As written here.".into(), html: None },
            date: T - 60,
            read: true,
            server: Some(ServerMessage { id: server.into(), folder: "FD".into(), read: Some(true), ..Default::default() }),
            server_draft: Some(ServerDraft { marker: "mc-1".into(), ..Default::default() }),
            ..Default::default()
        })
        .unwrap();
    super::super::graph_send::send_done(&mut s.mailbox, account, &answer(id, server, way), mailcraft_i18n::Lang::English, &mut Vec::new());
    id
}

fn start() -> (Session, Id) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.accounts[0].id;
    mb.accounts[0].kind = AccountKind::Microsoft;
    for (kind, id) in [(FolderKind::Drafts, "FD"), (FolderKind::Sent, "FS"), (FolderKind::Inbox, "FI"), (FolderKind::Deleted, "FT")] {
        let folder = mb.folder_of_kind(account, kind).unwrap();
        mb.folder_mut(folder).unwrap().server = Some(ServerFolder { id: id.into(), ..Default::default() });
    }
    (Session::at(mb, T, 0), account)
}

fn just_sent(way: Way) -> (Session, Id, Id) {
    let (mut s, account) = start();
    let id = send(&mut s, account, "AAkD1", way);
    (s, account, id)
}

fn left(id: &str) -> MessagePage {
    MessagePage { folder: "FD".into(), removed: vec![id.into()], ..Default::default() }
}

fn listed(folder: &str, id: &str, draft: bool) -> MessagePage {
    let server = ServerMessage { id: id.into(), folder: folder.into(), read: Some(true), ..Default::default() };
    let there = GraphMessage {
        server,
        message_id: format!("<{MID}>"),
        subject: "Figures".into(),
        to: vec![Address::new("Kit", "kit@example.org")],
        draft: Some(draft),
        received: T,
        ..Default::default()
    };
    MessagePage { folder: folder.into(), messages: vec![there], ..Default::default() }
}

/// The pages of a run `after` seconds from the start, then its end when every folder was read.
fn run(s: &mut Session, account: Id, after: i64, pages: &[MessagePage], whole: bool) {
    let mut down =
        Down { clock: Some(mailcraft_model::RuleClock { now: T + after, zone: mailcraft_time::Zone::system(), due_hour: 17 }), ..Default::default() };
    let mut index = ServerIndex::default();
    for page in pages {
        take_page(&mut s.mailbox, &mut index, account, page, &mut down);
    }
    if whole {
        sweep(&mut s.mailbox, account, None, &mut down);
    }
}

/// The messages in Sent Items: each one's id here and on the server.
fn in_sent(s: &Session, account: Id) -> Vec<(Id, String)> {
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    s.mailbox.messages_in(sent).map(|m| (m.id, m.server.as_ref().map(|s| s.id.clone()).unwrap_or_default())).collect()
}

/// What the next run would do to the server and what is here, without the ids given here.
fn state(s: &Session, account: Id) -> (Vec<Id>, Vec<String>, Vec<String>) {
    let sends = super::super::graph_send::sends(s, account).iter().map(|up| up.message).collect();
    let ups = super::super::graph_up::message_changes(s, account, 100).0;
    let ups = ups.iter().map(|c| match c {
        MessageChange::Copy { id, to, .. } => format!("copy {id} {to}"),
        MessageChange::Move { id, to, .. } => format!("move {id} {to}"),
        MessageChange::Delete { id } => format!("delete {id}"),
        MessageChange::MovedOut { id, .. } => format!("out {id}"),
        _ => "marks".into(),
    });
    let mut here: Vec<String> = s
        .mailbox
        .messages
        .values()
        .map(|m| {
            let server = m.server.as_ref().map(|s| (s.id.as_str(), s.folder.as_str(), s.gone));
            format!("{:?} {server:?} draft {} out {:?}", s.mailbox.folder(m.folder).map(|f| f.kind), m.draft, m.moving_out.as_ref().map(|o| &o.id))
        })
        .collect();
    here.sort();
    (sends, ups.collect(), here)
}

/// What the owner may do with the message sent.
const ACTS: [&str; 7] = ["nothing", "flag", "move", "outbox", "copy", "delete", "away"];

fn act(s: &mut Session, account: Id, id: Id, what: &str) {
    let to = |s: &Session, kind| s.mailbox.folder_of_kind(account, kind).unwrap();
    match what {
        "flag" => s.run("mail.flag", &json!({"ids": [id], "flag": "flagged"})),
        "move" => s.run("mail.move", &json!({"ids": [id], "folder": to(s, FolderKind::Inbox)})),
        "outbox" => s.run("mail.move", &json!({"ids": [id], "folder": to(s, FolderKind::Outbox)})),
        "copy" => s.run("mail.copy", &json!({"ids": [id], "folder": to(s, FolderKind::Inbox)})),
        "delete" => s.run("mail.deletePermanently", &json!({"ids": [id]})),
        "away" => {
            let local = s.mailbox.imported_folder(false).unwrap();
            s.run("mail.move", &json!({"ids": [id], "folder": local}))
        }
        _ => return,
    }
    .unwrap();
}

/// Left Drafts, listed nowhere yet: it stays, the same message, and is the one Sent Items then lists
/// under either id, with what was changed here meanwhile. Under a new id the server's word on what
/// it is counts, so it is fetched again.
#[test]
fn a_draft_sent_stays_until_sent_items_lists_it() {
    for filed in FILED {
        let (mut s, account, id) = just_sent(Way::Now);
        run(&mut s, account, 0, &[left("AAkD1")], true);
        run(&mut s, account, 60, &[], true);
        assert_eq!(in_sent(&s, account), [(id, "AAkD1".to_string())], "{filed}");
        assert_eq!(state(&s, account).1, Vec::<String>::new(), "nothing goes up by an id that may have gone");
        act(&mut s, account, id, "flag");
        // (Kept with the mailbox.)
        s.mailbox = crate::io::read_mailbox(&crate::io::write_mailbox(&s.mailbox).unwrap()).unwrap();
        run(&mut s, account, 120, &[listed("FS", filed, false)], true);
        assert_eq!(in_sent(&s, account), [(id, filed.to_string())]);
        let m = s.mailbox.message(id).unwrap();
        assert!(m.flag == FlagStatus::Flagged && m.server.as_ref().is_some_and(|s| !s.gone && s.filing.is_none()));
        assert_eq!((m.body.text.as_str(), m.unfetched), ("As written here.", filed != "AAkD1"));
        assert_eq!(state(&s, account).1, ["marks"], "the flag goes up to it");
        // From then on it is a message as any other.
        run(&mut s, account, 180, &[MessagePage { folder: "FS".into(), removed: vec![filed.into()], ..Default::default() }], true);
        assert!(s.mailbox.messages.is_empty());
    }
}

/// The answer that a flag set on the message was refused: the server has no `AAkD1` any more.
fn flag_refused(s: &mut Session, account: Id, id: Id) {
    act(s, account, id, "flag");
    let up = super::super::graph_up::message_changes(s, account, 100).0;
    let [change @ MessageChange::Update { .. }] = up.as_slice() else { panic!("{up:?}") };
    let done = MessageChangeDone { change: change.clone(), outcome: MessageOutcome::Gone, there: None };
    super::super::graph_up::message_done(&mut s.mailbox, account, &done, &mut Default::default());
    assert!(s.mailbox.message(id).unwrap().server.as_ref().is_some_and(|s| s.gone));
}

/// Flagged before the removal is read: the flag is refused, as the draft is gone, and only then is
/// it said to have left Drafts. It waits all the same. But one that Sent Items had listed, and that
/// was deleted there since, goes at once.
#[test]
fn one_found_gone_before_it_is_said_to_have_left_drafts_stays_too() {
    for filed in FILED {
        let (mut s, account, id) = just_sent(Way::Now);
        run(&mut s, account, 0, &[], true);
        flag_refused(&mut s, account, id);
        run(&mut s, account, 60, &[left("AAkD1")], true);
        assert_eq!(in_sent(&s, account), [(id, "AAkD1".to_string())], "{filed}");
        run(&mut s, account, 120, &[listed("FS", filed, false)], true);
        assert_eq!(in_sent(&s, account), [(id, filed.to_string())]);
    }
    for refused in [false, true] {
        // (In Sent Items, or in a folder another program put it in.)
        for (folder, draft) in [("FS", false), ("FI", false), ("FI", true)] {
            let (mut s, account, id) = just_sent(Way::Now);
            run(&mut s, account, 0, &[listed(folder, "AAkD1", draft)], true);
            if refused && folder == "FS" {
                flag_refused(&mut s, account, id);
            }
            run(&mut s, account, 60, &[MessagePage { folder: folder.into(), removed: vec!["AAkD1".into()], ..Default::default() }], true);
            assert!(s.mailbox.messages.is_empty(), "{folder} {draft} {refused}");
        }
    }
}

/// Listed in Drafts once more as it is sent, a draft or not, or without a word on it: it waits.
#[test]
fn one_listed_in_drafts_while_it_is_sent_stays_too() {
    for draft in [Some(true), Some(false), None] {
        let (mut s, account, id) = just_sent(Way::Now);
        let mut page = listed("FD", "AAkD1", true);
        page.messages[0].draft = draft;
        run(&mut s, account, 0, &[page], true);
        run(&mut s, account, 60, &[left("AAkD1")], true);
        assert_eq!(in_sent(&s, account), [(id, "AAkD1".to_string())], "{draft:?}");
    }
}

/// Not for ever, nor once the clock is set back; and not at all when the server said no Message-ID.
#[test]
fn a_draft_sent_and_never_listed_goes_after_a_while() {
    for (way, after, stays) in [(Way::Now, SENT_LISTED_WITHIN - 1, 1), (Way::Now, SENT_LISTED_WITHIN, 0), (Way::Now, -1, 0), (Way::Before, 0, 0)] {
        let (mut s, account, _) = just_sent(way);
        run(&mut s, account, 0, &[left("AAkD1")], false);
        run(&mut s, account, after, &[], true);
        assert_eq!(s.mailbox.messages.len(), stays, "{way:?} {after}");
    }
}

/// Whatever the owner did before the server said it left Drafts, and whenever it is then listed: as
/// before, but that the message left alone (or flagged) stays the one it was.
#[test]
fn what_was_done_before_it_left_drafts_goes_as_it_did() {
    for what in ACTS {
        for filed in FILED {
            for listing in 0..4 {
                let end = |way| {
                    let (mut s, account, id) = just_sent(way);
                    act(&mut s, account, id, what);
                    let sent = listed("FS", filed, false);
                    match listing {
                        // Before the removal, with it, in the next run, and with a run cut off between.
                        0 => run(&mut s, account, 0, &[sent, left("AAkD1")], true),
                        1 => run(&mut s, account, 0, &[left("AAkD1"), sent], true),
                        2 => {
                            run(&mut s, account, 0, &[left("AAkD1")], true);
                            if what == "outbox" {
                                assert_eq!(super::super::graph_send::sends(&s, account).len(), 1, "as it was: sent again");
                            }
                            run(&mut s, account, 60, &[sent], true);
                        }
                        _ => {
                            run(&mut s, account, 0, &[left("AAkD1")], false);
                            run(&mut s, account, 60, &[sent], true);
                        }
                    }
                    state(&s, account)
                };
                let (before, mut now) = (end(Way::Before), end(Way::Now));
                if what == "flag" && now.1 != before.1 {
                    // The flag was lost with the message; it goes up now.
                    assert_eq!((now.1.as_slice(), before.1.len()), (["marks".to_string()].as_slice(), 0));
                    now.1.clear();
                }
                assert_eq!(now, before, "{what} {filed} {listing}");
            }
        }
    }
}

/// What is done while it waits: nothing is sent or deleted on the server, and once it is listed the
/// server's copy is in Sent Items once. It ends as it did for a message marked gone in a run that
/// was cut off before Sent Items was read, the one time there was such a message to do it with; but
/// for one put in the Outbox, which was then sent again.
#[test]
fn what_is_done_while_it_waits_sends_and_deletes_nothing() {
    for what in ACTS {
        for undone in [false, true] {
            for filed in FILED {
                for runs in 0..3 {
                    let why = format!("{what} undone {undone} {filed} {runs}");
                    let end = |way| {
                        let (mut s, account, id) = just_sent(way);
                        run(&mut s, account, 0, &[left("AAkD1")], way == Way::Now);
                        act(&mut s, account, id, what);
                        if undone && what != "nothing" {
                            s.run("edit.undo", &json!({})).unwrap();
                        }
                        for n in 0..runs {
                            // (The last one after the wait.)
                            run(&mut s, account, 60 + n * SENT_LISTED_WITHIN, &[], way == Way::Now);
                            let (sends, ups, _) = state(&s, account);
                            assert!(sends.is_empty() && ups.is_empty(), "{why}: {sends:?} {ups:?}");
                        }
                        run(&mut s, account, 2_000, &[listed("FS", filed, false)], true);
                        (state(&s, account), in_sent(&s, account))
                    };
                    let ((sends, ups, here), sent) = end(Way::Now);
                    assert!(sends.is_empty() && ups.iter().all(|up| up == "marks"), "{why}: {sends:?} {ups:?}");
                    assert_eq!(sent.iter().map(|(_, id)| id.as_str()).collect::<Vec<_>>(), [filed], "{why}");
                    // A copy, or the message moved to a folder on this computer, is the owner's own there.
                    // (That move can't be undone, which the undo says; nor can one into an Outbox.)
                    let own = usize::from(what == "away" || (what == "copy" && !undone));
                    assert_eq!(here.len(), 1 + own, "{why}: {here:?}");
                    let ((sends, ups_then, here_then), _) = end(Way::Before);
                    if what == "outbox" && filed != "AAkD1" {
                        assert_eq!(sends.len(), 1, "{why}: sent again, as it was");
                    } else {
                        assert_eq!((sends.len(), &here_then), (0, &here), "{why}");
                    }
                    assert!(ups_then.iter().all(|up| up == "marks"), "{why}: {ups_then:?}");
                }
            }
        }
    }
}

/// Deleted for good while it waits, listed again as before, and only then undone: once, in the end.
#[test]
fn a_deletion_undone_after_the_listing_leaves_one() {
    for filed in FILED {
        let (mut s, account, id) = just_sent(Way::Now);
        run(&mut s, account, 0, &[left("AAkD1")], true);
        act(&mut s, account, id, "delete");
        run(&mut s, account, 60, &[listed("FS", filed, false)], true);
        let _ = s.run("edit.undo", &json!({}));
        run(&mut s, account, 120, &[listed("FS", filed, false)], true);
        assert_eq!(in_sent(&s, account).iter().map(|(_, id)| id.as_str()).collect::<Vec<_>>(), [filed]);
        assert_eq!(state(&s, account).1, Vec::<String>::new());
    }
}

/// Two messages of one Message-ID: which is which can't be told, so each goes as before.
#[test]
fn two_of_one_message_id_go_as_they_did() {
    let end = |way, pages: &[&[MessagePage]]| {
        let (mut s, account) = start();
        send(&mut s, account, "AAkD1", way);
        send(&mut s, account, "AAkD2", way);
        run(&mut s, account, 0, &[left("AAkD1"), left("AAkD2")], pages.len() > 1);
        for (n, pages) in (1..).zip(pages) {
            run(&mut s, account, n * 60, pages, true);
        }
        state(&s, account)
    };
    let both = [listed("FS", "AAkS8", false), listed("FS", "AAkS9", false)];
    let orders: [&[&[MessagePage]]; 3] = [&[&both], &[&both[..1], &both[1..]], &[&both[..1]]];
    for pages in orders {
        assert_eq!(end(Way::Now, pages), end(Way::Before, pages));
    }
    // Listed under the draft's id and a new one: two there, two here, in either order.
    for ids in [["AAkD1", "AAkS9"], ["AAkS9", "AAkD1"]] {
        let end = |way| {
            let (mut s, account, _) = just_sent(way);
            run(&mut s, account, 0, &[left("AAkD1")], true);
            run(&mut s, account, 60, &ids.map(|id| listed("FS", id, false)), true);
            state(&s, account)
        };
        assert_eq!(end(Way::Now), end(Way::Before), "{ids:?}");
    }
}

/// The draft's own id and a new one in Sent Items, both with its Message-ID: the message sent is the
/// one under its own id, whichever the page lists first, and a flag set meanwhile stays with it. On
/// two pages the first one listed is it, as what is still to come isn't known: two all the same.
#[test]
fn the_drafts_own_id_goes_before_a_message_id() {
    for ids in [["AAkD1", "AAkS9"], ["AAkS9", "AAkD1"]] {
        for one_page in [true, false] {
            let (mut s, account, id) = just_sent(Way::Now);
            run(&mut s, account, 0, &[left("AAkD1")], true);
            act(&mut s, account, id, "flag");
            let [mut first, second] = ids.map(|id| listed("FS", id, false));
            if one_page {
                first.messages.extend(second.messages);
                run(&mut s, account, 60, &[first], true);
            } else {
                run(&mut s, account, 60, &[first, second], true);
            }
            let sent = in_sent(&s, account);
            assert_eq!(sent.len(), 2, "{ids:?} {one_page}");
            let its = if one_page { "AAkD1" } else { ids[0] };
            assert!(sent.contains(&(id, its.to_string())), "{ids:?} {one_page}: {sent:?}");
            assert_eq!(s.mailbox.message(id).unwrap().flag, FlagStatus::Flagged);
        }
    }
}

/// Listed in Drafts again, a draft, after it left: a draft there, as before, and no message sent.
#[test]
fn one_back_in_drafts_is_a_draft_as_before() {
    let end = |way| {
        let (mut s, account, _) = just_sent(way);
        run(&mut s, account, 0, &[left("AAkD1")], true);
        run(&mut s, account, 60, &[listed("FD", "AAkD1", true)], true);
        state(&s, account)
    };
    assert_eq!(end(Way::Now), end(Way::Before));
}

/// A mailbox file with something else in the record's place opens, and goes as before.
#[test]
fn a_record_that_is_none_is_let_go_of() {
    for odd in [json!(7), json!({"left": "soon"}), json!([])] {
        let mut value = serde_json::to_value(ServerMessage { id: "AAkD1".into(), ..Default::default() }).unwrap();
        value["filing"] = odd;
        let m: ServerMessage = serde_json::from_value(value).unwrap();
        assert!(m.id == "AAkD1" && m.filing.is_none_or(|f| f.left.is_none()));
    }
}

/// #1652: what is kept to write it again with goes once it is filed as sent, sent as the server's
/// draft here.
#[test]
fn a_draft_sent_keeps_no_copy_of_its_signature() {
    let (mut s, account) = start();
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = s
        .mailbox
        .add_message(Message {
            folder: outbox,
            server: Some(ServerMessage { id: "AAkD1".into(), folder: "FD".into(), ..Default::default() }),
            server_draft: Some(ServerDraft { marker: "mc-1".into(), ..Default::default() }),
            signature: Some(Box::new(mailcraft_model::KeptSignature { html: "<p>Avery</p>".into(), at: 0 })),
            ..Default::default()
        })
        .unwrap();
    super::super::graph_send::send_done(&mut s.mailbox, account, &answer(id, "AAkD1", Way::Now), mailcraft_i18n::Lang::English, &mut Vec::new());
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(account, FolderKind::Sent));
    assert_eq!(m.signature, None);
}

/// Nor when the answer to the send was lost, and a later listing says that it went.
#[test]
fn a_draft_whose_answer_was_lost_keeps_no_copy_of_its_signature_once_it_is_found_sent() {
    for pending in [false, true] {
        for afresh in [false, true] {
            let (mut s, account) = start();
            let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
            let id = s
                .mailbox
                .add_message(Message {
                    folder: outbox,
                    sending: true,
                    server: Some(ServerMessage { id: "AAkD1".into(), folder: "FD".into(), ..Default::default() }),
                    server_draft: Some(ServerDraft { marker: "mc-1".into(), pending, ..Default::default() }),
                    signature: Some(Box::new(mailcraft_model::KeptSignature { html: "<p>Avery</p>".into(), at: 0 })),
                    ..Default::default()
                })
                .unwrap();
            super::super::graph_send::hold_lost(&mut s.mailbox, account, &[id], "Microsoft", mailcraft_i18n::Lang::English, &mut Vec::new());
            // Still a draft there: it may be sent again, or taken back.
            run(&mut s, account, 10, &[listed("FD", "AAkD1", true)], false);
            assert!(s.mailbox.message(id).unwrap().signature.is_some());
            let gone = if afresh { MessagePage { folder: "FD".into(), afresh: true, ..Default::default() } } else { left("AAkD1") };
            run(&mut s, account, 20, &[gone, listed("FS", "AAkD1", false)], true);
            let m = s.mailbox.message(id).unwrap();
            assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(account, FolderKind::Sent), "pending {pending}, afresh {afresh}");
            assert_eq!(m.signature, None, "pending {pending}, afresh {afresh}");
        }
    }
}

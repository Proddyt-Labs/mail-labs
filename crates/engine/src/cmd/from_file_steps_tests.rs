// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! No message that came with a mailbox file goes out without its owner's yes to that message, wherever in
//! the file it lay and whatever put it into an Outbox since; and the owner's own mail is not kept waiting
//! by that. Messages are written as a file has them, in JSON. Synthetic addresses only.

use mailcraft_model::sync::{FolderListing, GraphFolder};
use mailcraft_model::{AccountKind, CameFrom, FolderKind, Id, Mailbox, Message, Queued, ServerFolder};
use serde_json::{Value, json};

use super::tests::{NOW, in_step, yes};
use super::{Known, hold};
use crate::Session;
use crate::cmd::{account, ews_mail, graph_mail, graph_place, graph_send, graph_up, jmap_mail};

const KINDS: [AccountKind; 4] = [AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap];
const WHOSE: [CameFrom; 3] = [CameFrom::Elsewhere, CameFrom::Earlier, CameFrom::Update];
const SELF_ENDING: &str = graph_send::UNREADABLE_HELD;

/// What three runs of each account are given to send, asked as the hosts ask for it.
pub(super) fn runs_send(s: &mut Session) -> Vec<String> {
    let accounts: Vec<(Id, AccountKind)> = s.mailbox.accounts.iter().map(|a| (a.id, a.kind)).collect();
    let mut went = Vec::new();
    for _ in 0..3 {
        for (id, kind) in &accounts {
            s.send_hold_unanswered(*id);
            let with = json!({"account": id});
            let of = |sends: Vec<mailcraft_model::sync::SendUp>| sends.into_iter().map(|u| u.message).collect::<Vec<_>>();
            let ids = match kind {
                AccountKind::Imap => {
                    s.run("sync.request", &with).unwrap();
                    account::sync_request(s, *id).unwrap().outbox.iter().map(|m| m.id).collect()
                }
                AccountKind::Microsoft => {
                    s.run("sync.graphRequest", &with).unwrap();
                    of(graph_mail::graph_mail_request(s, *id).unwrap().sends)
                }
                AccountKind::Exchange => {
                    s.run("sync.ewsRequest", &with).unwrap();
                    of(ews_mail::ews_mail_request(s, *id, false).unwrap().sends)
                }
                AccountKind::Jmap => {
                    s.run("sync.jmapRequest", &with).unwrap();
                    of(jmap_mail::jmap_mail_request(s, *id, false).unwrap().sends)
                }
                _ => of(graph_send::sends(s, *id)),
            };
            went.extend(ids.into_iter().map(|id| s.mailbox.message(id).unwrap().subject.clone()));
        }
    }
    went.sort_unstable();
    went.dedup();
    went
}

/// Message `subject` as a file says it is, with what it claims of itself.
pub(super) fn letter(subject: &str, folder: Id, account: Id, claims: &Value) -> Message {
    let mut m = serde_json::to_value(Message {
        folder,
        account,
        subject: subject.into(),
        to: vec![mailcraft_model::Address::new("", "bo@example.net")],
        from: mailcraft_model::Address::new("", "ada@example.org"),
        body: mailcraft_model::Body { text: "Hello".into(), html: None },
        date: NOW,
        ..Default::default()
    })
    .unwrap();
    for (key, value) in claims.as_object().unwrap() {
        m[key] = value.clone();
    }
    serde_json::from_value(m).unwrap()
}

/// Written to a file and read from it again.
fn reopened(mb: &Mailbox) -> Mailbox {
    let mut mb: Mailbox = serde_json::from_str(&serde_json::to_string(mb).unwrap()).unwrap();
    mb.repair();
    mb
}

fn known(why: CameFrom) -> Known {
    if why == CameFrom::Elsewhere { Known::default() } else { Known { rules: true, answers: true, why } }
}

/// A mailbox with two accounts, of `kind` and an IMAP one, and a message in every place one can lie in.
pub(super) fn everywhere(kind: AccountKind, claims: &Value) -> (Session, Id, Id) {
    let (mut s, account, _) = in_step(kind);
    let add = json!({"email": "eve@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let other = s.run("account.add", &add).unwrap()["id"].as_u64().unwrap();
    let mb = &mut s.mailbox;
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let under = mb.add_folder(account, Some(outbox), "Under").unwrap();
    let old = mb.add_folder(account, None, "Old").unwrap();
    let f = mb.folder_mut(old).unwrap();
    if kind == AccountKind::Imap {
        f.remote = "Old".into();
    } else {
        f.server = Some(ServerFolder { id: "f-Old".into(), name: "Old".into(), ..Default::default() });
    }
    let local = mb.imported_folder(false).unwrap();
    let of = |mb: &Mailbox, kind| mb.folder_of_kind(account, kind).unwrap();
    let places =
        [outbox, under, old, local, of(mb, FolderKind::Inbox), of(mb, FolderKind::Drafts), of(mb, FolderKind::Sent), of(mb, FolderKind::Deleted)];
    for (n, folder) in places.into_iter().enumerate() {
        mb.add_message(letter(&format!("place {n}"), folder, account, claims)).unwrap();
    }
    // Moved out of an Outbox, and not on the server of where it was moved to yet.
    for (n, (to, folder)) in [(account, old), (other, mb.folder_of_kind(other, FolderKind::Inbox).unwrap())].into_iter().enumerate() {
        let message = mb.add_message(letter(&format!("placed {n}"), folder, to, claims)).unwrap();
        let marker = format!("marker-{n}");
        mb.queued.push(Queued::PlaceMessage { account: to, message, marker, copy: false, from: Some(outbox), tries: 0, stored: false });
    }
    // Deleted, and kept until the server says that it is; under ids of the file's choice.
    for (n, (folder, id)) in [(outbox, 0), (under, 7_000_000), (old, 1), (outbox, 7_000_001)].into_iter().enumerate() {
        let kept = Box::new(Message { id, ..letter(&format!("kept {n}"), folder, account, claims) });
        mb.queued.push(Queued::DeleteMessage { account, id: format!("gone-{n}"), kept: Some(kept) });
    }
    (s, account, other)
}

type Step = fn(&mut Session, Id, Id);

/// What the program, a server or the owner does that can put a message somewhere else, none of it a yes
/// to sending one.
fn steps() -> Vec<(&'static str, Step)> {
    let listed: Step = |s, account, _| {
        if s.mailbox.account(account).is_none_or(|a| a.kind == AccountKind::Imap) {
            return;
        }
        let there = s.mailbox.folders.iter().filter(|f| f.account == account && f.kind != FolderKind::Outbox);
        let folders = there
            .filter_map(|f| f.server.as_ref().map(|s| (s.id.clone(), f)))
            .filter(|(id, _)| id != "f-Old")
            .map(|(id, f)| GraphFolder { id, name: f.name.clone(), kind: f.kind, well_known: true, ..Default::default() })
            .collect();
        let listing = FolderListing { folders, complete: true };
        for _ in 0..4 {
            graph_mail::take_listing(&mut s.mailbox, account, &listing, &mut Default::default());
        }
    };
    let refused: Step = |s, account, _| {
        for q in std::mem::take(&mut s.mailbox.queued) {
            match q {
                Queued::DeleteMessage { id, kept, .. } => {
                    graph_up::put_back(&mut s.mailbox, account, &id, kept, None);
                }
                Queued::PlaceMessage { message, copy, from, .. } => graph_place::put_back(&mut s.mailbox, message, copy, from),
                _ => {}
            }
        }
    };
    let removed: Step = |s, _, other| {
        let _ = s.run("account.remove", &json!({"id": other}));
    };
    let moved: Step = |s, account, _| {
        let outboxes: Vec<Id> = s.mailbox.folders.iter().filter(|f| f.kind == FolderKind::Outbox && f.account == account).map(|f| f.id).collect();
        let all: Vec<Id> = s.mailbox.messages.keys().copied().collect();
        for (id, folder) in all.into_iter().flat_map(|id| outboxes.iter().map(move |f| (id, *f))) {
            let _ = s.run("mail.copy", &json!({"id": id, "folder": folder}));
            let _ = s.run("mail.move", &json!({"id": id, "folder": folder}));
        }
    };
    let copied: Step = |s, account, _| {
        let local = s.mailbox.imported_folder(false).unwrap();
        let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
        for id in s.mailbox.messages.keys().copied().collect::<Vec<_>>() {
            let _ = s.mailbox.copy_message(id, local);
            let _ = s.mailbox.copy_message(id, drafts);
        }
    };
    let out_and_in: Step = |s, account, _| {
        let (outbox, drafts) =
            (s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap(), s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap());
        for id in s.mailbox.messages_in(outbox).map(|m| m.id).collect::<Vec<_>>() {
            let _ = s.run("mail.move", &json!({"id": id, "folder": drafts}));
            let _ = s.run("mail.move", &json!({"id": id, "folder": outbox}));
        }
    };
    let undone: Step = |s, _, _| {
        for _ in 0..5 {
            let _ = s.run("edit.undo", &json!({}));
        }
    };
    let redone: Step = |s, _, _| {
        for _ in 0..5 {
            let _ = s.run("edit.redo", &json!({}));
        }
    };
    let started: Step = |s, _, _| s.mailbox = reopened(&reopened(&s.mailbox));
    let changes: Step = |s, _, _| {
        if s.mailbox.held_count() > 0 {
            yes(s, "sync.sendHeldChanges", json!({})).unwrap();
        }
    };
    vec![
        ("the yes to its changes", changes),
        ("a complete listing", listed),
        ("refused by the server", refused),
        ("started twice", started),
        ("copied", copied),
        ("moved by hand", moved),
        ("undone", undone),
        ("redone", redone),
        ("taken out and put back", out_and_in),
        ("the other account removed", removed),
    ]
}

/// Everything in an Outbox is seen to wait, and no run sends any of it.
fn none_goes(s: &mut Session, what: &str) {
    assert_eq!(runs_send(s), Vec::<String>::new(), "{what}");
    for m in s.mailbox.messages.values().filter(|m| s.mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Outbox)) {
        assert!(m.on_hold() && m.held != SELF_ENDING, "{what}: {} waits for nothing anybody sees: {:?}", m.subject, m.held);
    }
}

/// A message in every place one can be stored in, whatever the file says of it, through every step that can
/// move it, each by itself and all in a row: none goes without its owner's yes, and then that one alone.
#[test]
fn nothing_of_a_file_goes_wherever_it_lay_and_whatever_moved_it() {
    let words = ["", SELF_ENDING, mailcraft_model::MOVED_INTO_OUTBOX, "It goes by itself"];
    for kind in KINDS {
        for (n, why) in WHOSE.into_iter().enumerate() {
            for mix in 0..words.len() * 2 {
                let claims = json!({
                    "held": words[mix % words.len()],
                    "goes": (mix & 4 != 0).then_some(true),
                    "heldFrom": (mix % 3 == 0).then_some("earlier"),
                    "sending": mix % 3 == n,
                    "heldUnsent": mix % 2 == 0,
                });
                let (from, account, other) = everywhere(kind, &claims);
                let file = reopened(&from.mailbox);
                let open = || {
                    let mut s = Session::at(file.clone(), NOW, 0);
                    hold(&mut s.mailbox, known(why));
                    s
                };
                let said = |step: &str| format!("{kind:?}, {why:?}, {claims}: {step}");
                none_goes(&mut open(), &said("opened"));
                let mut row = open();
                for (name, step) in steps() {
                    let mut alone = open();
                    step(&mut alone, account, other);
                    none_goes(&mut alone, &said(name));
                    step(&mut row, account, other);
                    none_goes(&mut row, &said(&format!("{name}, after all before it")));
                }
                // The owner's yes to one of them is to that one.
                let outbox = row.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
                let one = row
                    .mailbox
                    .messages_in(outbox)
                    .find(|m| !m.draft && !m.only_a_part_here() && m.server.is_none())
                    .map(|m| (m.id, m.subject.clone()));
                let (id, subject) = one.unwrap_or_else(|| panic!("{}", said("none was put into the Outbox")));
                row.agent = Some(crate::agent::Class::ALL.to_vec());
                let refused = row.run("mail.sendAgain", &json!({"id": id})).unwrap_err().to_string();
                assert!(refused.contains("only the owner"), "{}: {refused}", said("an agent's Send Again"));
                row.agent = None;
                row.run("mail.sendAgain", &json!({"id": id})).unwrap();
                assert_eq!(runs_send(&mut row), [subject], "{}", said("Send Again"));
                // And to sending it from there: put in once more, it waits once more.
                out_and_in(&mut row, account);
                none_goes(&mut row, &said("put back after the yes"));
            }
        }
    }
}

fn out_and_in(s: &mut Session, account: Id) {
    if let Some((_, step)) = steps().into_iter().find(|(name, _)| *name == "taken out and put back") {
        step(s, account, 0);
    }
}

/// A message whose folder its server hasn't any more goes back into the Outbox the file says it came from,
/// and so does one whose account is removed, or that the owner moves there: it is held, whatever it says
/// of why it is held, and what would end by itself doesn't.
#[test]
fn a_message_put_into_an_outbox_by_a_step_of_the_program_waits_there() {
    for kind in [AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap] {
        for name in ["a complete listing", "the other account removed", "moved by hand"] {
            let (from, account, other) = everywhere(kind, &json!({"held": SELF_ENDING}));
            let mut s = Session::at(reopened(&from.mailbox), NOW, 0);
            hold(&mut s.mailbox, known(CameFrom::Elsewhere));
            let (_, step) = steps().into_iter().find(|(step, _)| *step == name).unwrap();
            step(&mut s, account, other);
            let subject = if name == "the other account removed" { "placed 1" } else { "placed 0" };
            let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
            // (A Microsoft account's Outbox takes no mail its server is still to be given.)
            if name != "moved by hand" {
                assert!(s.mailbox.messages_in(outbox).any(|m| m.subject == subject), "{kind:?}: {name} puts it there");
            }
            none_goes(&mut s, &format!("{kind:?}: {name}"));
        }
    }
}

/// A deletion the server refuses puts the message back where mail is kept, never into an Outbox.
#[test]
fn a_refused_deletion_puts_nothing_into_an_outbox() {
    let (from, account, _) = everywhere(AccountKind::Microsoft, &json!({}));
    let mut s = Session::at(reopened(&from.mailbox), NOW, 0);
    hold(&mut s.mailbox, known(CameFrom::Elsewhere));
    for q in std::mem::take(&mut s.mailbox.queued) {
        if let Queued::DeleteMessage { id, kept, .. } = q {
            graph_up::put_back(&mut s.mailbox, account, &id, kept, None);
        }
    }
    let kept: Vec<_> = s.mailbox.messages.values().filter(|m| m.subject.starts_with("kept")).collect();
    assert_eq!(kept.len(), 4, "none is lost");
    assert!(kept.iter().all(|m| !s.mailbox.is_send_queue(m.folder)));
    none_goes(&mut s, "refused");
}

/// At the first start after the update, what the version before would have sent by itself is asked about, or
/// says that it may have gone; none goes unasked, whatever is said of it.
#[test]
fn the_first_start_after_the_update_lets_nothing_go_unasked() {
    for why in WHOSE {
        for (sending, from) in [(true, None), (false, None), (true, Some("update")), (false, Some("earlier"))] {
            let (mut s, account, _) = in_step(AccountKind::Imap);
            let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
            let claims = json!({"held": SELF_ENDING, "sending": sending, "heldFrom": from});
            let id = s.mailbox.add_message(letter("Mine", folder, account, &claims)).unwrap();
            s.mailbox = reopened(&s.mailbox);
            hold(&mut s.mailbox, known(why));
            let what = format!("{why:?}, {claims}");
            none_goes(&mut s, &what);
            let m = s.mailbox.message(id).unwrap();
            assert_eq!(m.held.starts_with("It may have been sent"), sending, "{what}: {}", m.held);
            if super::held_mail(&s.mailbox).is_empty() {
                assert!(sending && why == CameFrom::Update, "{what}: asked about once");
                continue;
            }
            yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
            assert_eq!(runs_send(&mut s), if sending { vec![] } else { vec!["Mine".to_string()] }, "{what}");
        }
    }
}

/// One yes to all of it sends nothing that was held for another reason, in the owner's mailbox that another
/// computer wrote last too; and that it was is still said, however often the mailbox goes to and fro.
#[test]
fn all_of_it_is_mine_sends_nothing_that_was_held_for_a_reason() {
    let reasons = [
        ("It wasn't sent: refused. Change it, or send it again.", "It was held for another reason before. Look at it before you send it again."),
        (mailcraft_model::MOVED_INTO_OUTBOX, mailcraft_model::MOVED_INTO_OUTBOX),
        (graph_send::KEPT_ENCRYPTED_HELD, graph_send::KEPT_ENCRYPTED_HELD),
        (graph_send::UNREADABLE_COPY_HELD, graph_send::UNREADABLE_COPY_HELD),
        (graph_send::MAY_HAVE_GONE, graph_send::MAY_HAVE_GONE),
    ];
    for (reason, said) in reasons {
        let (mut s, account, _) = in_step(AccountKind::Imap);
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let id = s.mailbox.add_message(letter("Refused", folder, account, &json!({"held": reason}))).unwrap();
        for day in 0..3 {
            let waits = s.mailbox.add_message(letter("Waits", folder, account, &json!({}))).unwrap();
            s.mailbox = reopened(&s.mailbox);
            hold(&mut s.mailbox, known(CameFrom::Elsewhere));
            assert_eq!(super::stays(&s), [id], "{reason}, day {day}");
            assert_eq!(super::held_besides(s.mailbox.message(id).unwrap()), Some(said), "day {day}");
            yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
            assert_eq!(runs_send(&mut s), ["Waits"], "{reason}, day {day}");
            assert_eq!(s.mailbox.message(id).unwrap().held, said, "day {day}");
            s.mailbox.forget_message(waits).unwrap();
        }
        // By a yes of its own it goes.
        if reason != graph_send::KEPT_ENCRYPTED_HELD {
            s.run("mail.sendAgain", &json!({"id": id})).unwrap();
            assert_eq!(runs_send(&mut s), ["Refused"], "{reason}");
        }
    }
}

/// A draft open while the owner says that all of it is theirs is theirs as well: saved again, it has no mark
/// of a file.
#[test]
fn a_draft_open_at_the_yes_is_the_owners_from_then_on() {
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = s.mailbox.add_message(letter("Mine", folder, account, &json!({"draft": true}))).unwrap();
    hold(&mut s.mailbox, known(CameFrom::Earlier));
    s.run("mail.editDraft", &json!({"id": id})).unwrap();
    yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
    s.run("compose.set", &json!({"body": "Longer"})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let saved = s.compose.as_ref().unwrap().draft.unwrap();
    assert!(!s.mailbox.message(saved).unwrap().on_hold() && !super::lets_go(&s, "compose.send", &json!({})));
    s.run("compose.send", &json!({})).unwrap();
    assert_eq!(runs_send(&mut s), ["Mine"]);
}

/// What an account's server took is no longer here to send.
fn taken(s: &mut Session) -> Vec<String> {
    let went = runs_send(s);
    let gone: Vec<Id> =
        s.mailbox.messages.values().filter(|m| went.contains(&m.subject) && s.mailbox.is_send_queue(m.folder)).map(|m| m.id).collect();
    for id in gone {
        s.mailbox.forget_message(id).unwrap();
    }
    went
}

fn writes(s: &mut Session, account: Id, subject: &str) {
    s.run("mail.new", &json!({"account": account, "to": "bo@example.net", "subject": subject, "body": "Hello"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
}

/// The owner's own mail: after the update what waited is asked about once and goes, what was held stays as
/// it was, and from then on nothing waits; drafts, mail sent again and new mail go with Send alone.
#[test]
fn the_owners_mail_goes_after_the_update_and_every_day_after() {
    for kind in KINDS {
        let (mut s, account, _) = in_step(kind);
        let of = |s: &Session, kind| s.mailbox.folder_of_kind(account, kind).unwrap();
        let (outbox, drafts, sent) = (of(&s, FolderKind::Outbox), of(&s, FolderKind::Drafts), of(&s, FolderKind::Sent));
        s.mailbox.add_message(letter("Waits", outbox, account, &json!({}))).unwrap();
        s.mailbox.add_message(letter("Later", outbox, account, &json!({"send_at": NOW - 5, "sendAt": NOW - 5}))).unwrap();
        let refused = s.mailbox.add_message(letter("Refused", outbox, account, &json!({"held": "It wasn't sent: refused"}))).unwrap();
        let gone = s.mailbox.add_message(letter("Gone", outbox, account, &json!({"sending": true}))).unwrap();
        let draft = s.mailbox.add_message(letter("Draft", drafts, account, &json!({"draft": true}))).unwrap();
        let old = s.mailbox.add_message(letter("Old", sent, account, &json!({}))).unwrap();
        s.mailbox = reopened(&s.mailbox);
        hold(&mut s.mailbox, Known::UPDATED);
        assert_eq!((super::held_mail(&s.mailbox).len(), super::stays(&s).len()), (2, 0), "{kind:?}: asked about once, with one answer");
        yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
        assert_eq!(taken(&mut s), ["Later", "Waits"], "{kind:?}");
        assert_eq!(s.mailbox.message(refused).unwrap().held, "It wasn't sent: refused");
        assert!(s.mailbox.message(gone).unwrap().held.starts_with("It may have been sent"));
        for day in 0..3 {
            s = Session::at(reopened(&s.mailbox), NOW, 0);
            assert!(super::held_mail(&s.mailbox).is_empty(), "{kind:?}, day {day}");
            writes(&mut s, account, "New");
            assert_eq!(taken(&mut s), ["New"], "{kind:?}, day {day}");
        }
        s.run("mail.editDraft", &json!({"id": draft})).unwrap();
        s.run("compose.send", &json!({})).unwrap();
        assert_eq!(taken(&mut s), ["Draft"], "{kind:?}");
        s.run("mail.resend", &json!({"id": old})).unwrap();
        s.run("compose.send", &json!({})).unwrap();
        assert_eq!(taken(&mut s), ["Old"], "{kind:?}");
        for id in [refused, gone] {
            s.run("mail.sendAgain", &json!({"id": id})).unwrap();
        }
        assert_eq!(taken(&mut s), ["Gone", "Refused"], "{kind:?}");
    }
}

/// What 0.19.0 left in an Outbox, in every shape its Send leaves it in, also in an Outbox that 0.8.0 or before
/// bound to a server's folder: read again it is as it was, held for nothing, and goes with the one yes.
#[test]
fn a_queue_as_an_earlier_version_left_it_is_read_as_it_is_and_goes() {
    use mailcraft_model::sync::{ServerDraft, ServerMessage};
    for kind in KINDS {
        for bound in [false, true] {
            let (mut s, account, _) = in_step(kind);
            let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
            let f = s.mailbox.folder_mut(outbox).unwrap();
            if bound && kind == AccountKind::Imap {
                f.remote = "Outbox".into();
            } else if bound {
                f.server = Some(ServerFolder { id: "f-Outbox".into(), name: "Outbox".into(), ..Default::default() });
            }
            let mut shapes = vec![("New", None, None), ("Delayed", None, None)];
            if matches!(kind, AccountKind::Microsoft | AccountKind::Exchange) {
                // (A draft only kept here, one its server has, and one begun in another program.)
                let there = || Some(ServerMessage { id: "AAkD1".into(), folder: "f-Drafts".into(), ..Default::default() });
                let draft = |marker: &str, pending| Some(ServerDraft { marker: marker.into(), pending, saves: 1, ..Default::default() });
                shapes.extend([
                    ("Draft here", None, draft("m-1", true)),
                    ("Draft there", there(), draft("m-2", true)),
                    ("Draft gone up", there(), draft("m-3", false)),
                    ("Draft from elsewhere", there(), draft("", true)),
                ]);
            }
            let mut subjects = Vec::new();
            for (subject, server, draft) in shapes {
                let mut m = letter(subject, outbox, account, &json!({}));
                m.send_at = (subject == "Delayed").then_some(NOW - 5);
                (m.server, m.server_draft) = (server, draft);
                s.mailbox.add_message(m).unwrap();
                subjects.push(subject.to_string());
            }
            subjects.sort_unstable();
            let was = s.mailbox.clone();
            s.mailbox = reopened(&s.mailbox);
            assert!(s.mailbox.messages == was.messages, "{kind:?}, bound: {bound}");
            hold(&mut s.mailbox, Known::UPDATED);
            assert_eq!((super::held_mail(&s.mailbox).len(), super::stays(&s).len()), (subjects.len(), 0), "{kind:?}, bound: {bound}");
            yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
            assert_eq!(taken(&mut s), subjects, "{kind:?}, bound: {bound}");
        }
    }
}

/// One mailbox used on two computers by turns: what the other one left waiting is asked about at each turn,
/// goes with the yes, and what is written here goes with Send.
#[test]
fn a_mailbox_used_on_two_computers_sends_all_its_mail() {
    for kind in KINDS {
        let (mut s, account, _) = in_step(kind);
        for turn in 0..4 {
            s = Session::at(reopened(&s.mailbox), NOW, 0);
            hold(&mut s.mailbox, known(CameFrom::Elsewhere));
            assert_eq!(super::held_mail(&s.mailbox).len(), usize::from(turn > 0), "{kind:?}, turn {turn}");
            writes(&mut s, account, "Written here");
            assert_eq!(taken(&mut s), ["Written here"], "{kind:?}, turn {turn}: before any answer");
            if turn > 0 {
                yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
                assert_eq!(taken(&mut s), ["Left"], "{kind:?}, turn {turn}");
            }
            writes(&mut s, account, "Left");
        }
    }
}

/// Every way to send asks the one question, and the answer is no for a message of a file that nobody let go,
/// however it came to lie in an Outbox and though nothing says yet that it is held.
#[test]
fn no_way_to_send_takes_a_message_nobody_let_go() {
    for kind in KINDS {
        let (mut s, account, _) = in_step(kind);
        let of = |s: &Session, kind| s.mailbox.folder_of_kind(account, kind).unwrap();
        let (outbox, sent) = (of(&s, FolderKind::Outbox), of(&s, FolderKind::Sent));
        let id = s.mailbox.add_message(Message { date: 0, ..letter("Theirs", sent, account, &json!({})) }).unwrap();
        hold(&mut s.mailbox, known(CameFrom::Elsewhere));
        // (As no step does it.)
        s.mailbox.message_mut(id).unwrap().folder = outbox;
        let m = s.mailbox.message(id).unwrap();
        assert!(!m.on_hold() && !s.mailbox.may_go(m) && !crate::cmd::send_later::waits_in_outbox(&s, m));
        let given = match kind {
            AccountKind::Imap => account::sync_request(&s, account).unwrap().outbox.len(),
            _ => graph_send::sends(&s, account).len(),
        };
        assert_eq!((given, graph_send::waiting(&s, account), crate::sync_driver::round::outbox(&s, account).count()), (0, 0, 0), "{kind:?}");
        assert!(!graph_send::mark_sending(&mut s.mailbox, account, &[id]) && !graph_send::date_undated(&mut s.mailbox, account, NOW), "{kind:?}");
        none_goes(&mut s, &format!("{kind:?}"));
        assert_eq!(super::held_mail(&s.mailbox), [id], "{kind:?}: the owner sees that it waits");
        s.run("mail.sendAgain", &json!({"id": id})).unwrap();
        assert_eq!(runs_send(&mut s), ["Theirs"], "{kind:?}");
    }
}

/// In the owner's own mailbox too: what only waits to be read again, taken out of the Outbox and put back, is
/// held as anything moved in is, and doesn't go by itself.
#[test]
fn moved_into_an_outbox_nothing_goes_by_itself() {
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = s.mailbox.add_message(letter("Mine", outbox, account, &json!({"held": SELF_ENDING}))).unwrap();
    out_and_in(&mut s, account);
    assert_eq!(s.mailbox.message(id).unwrap().held, mailcraft_model::MOVED_INTO_OUTBOX);
    none_goes(&mut s, "moved in");
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    assert_eq!(runs_send(&mut s), ["Mine"]);
}

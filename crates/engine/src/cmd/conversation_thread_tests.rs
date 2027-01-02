// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A conversation is one thread with one subject (#795): two unrelated messages that happen to
//! have the same subject are two conversations in the list, in the reading pane and for
//! Delete, and mail kept from before conversation ids were asked for gets them from its server,
//! a run at a time.

use mailcraft_model::sync::{ServerMessage, ThreadOf};
use mailcraft_model::{Account, AccountKind, FolderKind, Id, Mailbox, Message};
use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn mail(folder: Id, subject: &str, message_id: &str, when: i64) -> Message {
    Message { folder, subject: subject.into(), message_id: message_id.into(), date: when, received: when, ..Default::default() }
}

/// A mailbox on this computer with two unrelated "Invoice for October" messages from two senders,
/// one of them answered from Sent Items.
fn invoices() -> (Session, [Id; 3]) {
    let mut mb = Mailbox::with_local_account("Avery", "avery@example.org");
    let account = mb.accounts[0].id;
    let (inbox, sent) = (mb.folder_of_kind(account, FolderKind::Inbox).unwrap(), mb.folder_of_kind(account, FolderKind::Sent).unwrap());
    let ours = mb.add_message(mail(inbox, "Invoice for October", "inv.1@one.example", 1_000)).unwrap();
    let answer = Message {
        in_reply_to: "inv.1@one.example".into(),
        references: vec!["inv.1@one.example".into()],
        ..mail(sent, "RE: Invoice for October", "inv.2@example.org", 2_000)
    };
    let answer = mb.add_message(answer).unwrap();
    let theirs = mb.add_message(mail(inbox, "Invoice for October", "inv.1@two.example", 3_000)).unwrap();
    let mut s = Session::new(mb);
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    run(&mut s, "view.conversations", json!({"value": true}));
    (s, [ours, answer, theirs])
}

#[test]
fn two_unrelated_messages_with_one_subject_are_two_rows_and_delete_conversation_takes_one() {
    let (mut s, [ours, answer, theirs]) = invoices();
    let rows = s.rows();
    let row = |id: Id| rows.iter().find(|r| r.members.contains(&id)).unwrap();
    assert_eq!(rows.len(), 2, "two conversations, not one");
    assert_eq!((row(ours).members.clone(), row(ours).others.clone()), (vec![ours], vec![answer]));
    assert_eq!((row(theirs).members.clone(), row(theirs).others.clone()), (vec![theirs], vec![]));
    // The reading pane's conversation, as the list's.
    assert_eq!(*s.conversation(ours), [ours, answer]);
    assert_eq!(*s.conversation(theirs), [theirs]);
    // Delete on ours, its closed row picked (it stands for its conversation): theirs stays.
    run(&mut s, "mail.select", json!({"id": ours}));
    run(&mut s, "mail.delete", json!({}));
    let deleted = s.mailbox.folder_of_kind(s.mailbox.accounts[0].id, FolderKind::Deleted).unwrap();
    let inbox = s.mailbox.folder_of_kind(s.mailbox.accounts[0].id, FolderKind::Inbox).unwrap();
    assert_eq!(s.mailbox.message(ours).unwrap().folder, deleted);
    assert_eq!(s.mailbox.message(theirs).unwrap().folder, inbox, "the unrelated message is left where it was");
    // And opening one conversation opens it alone.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "mail.expandConversation", json!({"id": ours}));
    let rows = s.rows();
    assert!(rows.iter().filter(|r| r.under.is_some()).all(|r| r.id != theirs));
    assert!(!rows.iter().find(|r| r.id == theirs).unwrap().open);
}

/// A Microsoft account's mail kept by an earlier version: headers and a preview, and no
/// conversation id yet.
fn microsoft(ids: &[(&str, &str)]) -> (Session, Id, Vec<Id>) {
    let mut mb = Mailbox::default();
    let account =
        mb.add_account(Account { name: "me@example.org".into(), email: "me@example.org".into(), kind: AccountKind::Microsoft, ..Default::default() });
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let made: Vec<Id> = ids
        .iter()
        .enumerate()
        .map(|(n, (server, message_id))| {
            let when = 1_000 * i64::try_from(n).unwrap();
            let server = ServerMessage { id: (*server).into(), ..Default::default() };
            mb.add_message(Message { account, server: Some(server), unfetched: true, ..mail(inbox, "Invoice", message_id, when) }).unwrap()
        })
        .collect();
    (Session::new(mb), account, made)
}

#[test]
fn mail_kept_from_before_gets_its_conversation_ids_a_run_at_a_time() {
    let (mut s, account, made) = microsoft(&[("AAk-1", "a@one.example"), ("AAk-2", "b@two.example"), ("AAk-3", "c@three.example")]);
    // Until they come, they stay together as before.
    assert_eq!(*s.conversation(made[0]), made);
    // Newest first, each once.
    let asked = crate::cmd::graph_mail::graph_mail_request(&s, account).unwrap().threads;
    assert_eq!(asked, ["AAk-3", "AAk-2", "AAk-1"]);
    // The server says two; of the third it says none: it isn't asked again.
    let threads = vec![
        ThreadOf { id: "AAk-1".into(), thread: "AAQkconvA".into(), ..Default::default() },
        ThreadOf { id: "AAk-2".into(), thread: "AAQkconvB".into(), ..Default::default() },
        ThreadOf { id: "AAk-3".into(), thread: String::new(), ..Default::default() },
        // One it wasn't asked about, or that isn't this account's, is nothing.
        ThreadOf { id: "AAk-9".into(), thread: "AAQkconvA".into(), ..Default::default() },
    ];
    let result = mailcraft_model::sync::GraphMailResult { account, email: "me@example.org".into(), threads, ..Default::default() };
    crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    assert!(crate::cmd::graph_mail::graph_mail_request(&s, account).unwrap().threads.is_empty());
    let server = |id: Id| s.mailbox.message(id).unwrap().server.clone().unwrap();
    assert_eq!((server(made[0]).thread, server(made[2]).thread_asked), ("AAQkconvA".to_string(), true));
    // Now each is what its id says: A and B apart; C, still not known, alone among the known.
    assert_eq!(*s.conversation(made[0]), [made[0]]);
    assert_eq!(*s.conversation(made[1]), [made[1]]);
    assert_eq!(*s.conversation(made[2]), [made[2]]);
}

#[test]
fn a_listing_without_a_conversation_id_keeps_the_one_known() {
    let (mut s, account, made) = microsoft(&[("AAk-1", "a@one.example")]);
    s.mailbox.message_mut(made[0]).unwrap().server.as_mut().unwrap().thread = "AAQkconvA".into();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(mailcraft_model::ServerFolder { id: "F".into(), ..Default::default() });
    // A delta that says the message again without its conversation (as a JMAP window's marks do).
    let there = mailcraft_model::sync::GraphMessage {
        server: ServerMessage { id: "AAk-1".into(), read: Some(true), ..Default::default() },
        subject: "Invoice".into(),
        received: 5,
        ..Default::default()
    };
    let page = mailcraft_model::sync::MessagePage { folder: "F".into(), messages: vec![there], ..Default::default() };
    let result = mailcraft_model::sync::GraphMailResult { account, email: "me@example.org".into(), pages: vec![page], ..Default::default() };
    crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    let server = s.mailbox.message(made[0]).unwrap().server.clone().unwrap();
    assert_eq!((server.read, server.thread.as_str()), (Some(true), "AAQkconvA"));
}

#[test]
fn hostile_conversation_answers_are_held_to_their_sizes() {
    let (mut s, account, made) = microsoft(&[("AAk-1", "a@one.example")]);
    let mut threads: Vec<ThreadOf> =
        (0..5_000).map(|n| ThreadOf { id: format!("junk-{n}"), thread: "x".repeat(10_000), ..Default::default() }).collect();
    threads.push(ThreadOf { id: "AAk-1".into(), thread: "conv\n\u{0}".into(), ..Default::default() });
    let result = mailcraft_model::sync::GraphMailResult { account, email: "me@example.org".into(), threads, ..Default::default() };
    crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    // Past the most a run asks about, nothing is looked at; an id that is none is none.
    let server = s.mailbox.message(made[0]).unwrap().server.clone().unwrap();
    assert!(server.thread.is_empty());
}

#[test]
fn a_server_that_refuses_to_say_is_asked_a_few_runs_and_then_left_alone() {
    let (mut s, account, made) = microsoft(&[("AAk-1", "a@one.example")]);
    for run in 1..=mailcraft_model::sync::MAX_THREAD_TRIES {
        assert_eq!(crate::cmd::graph_mail::graph_mail_request(&s, account).unwrap().threads, ["AAk-1"], "run {run}");
        let threads = vec![ThreadOf::refused("AAk-1")];
        let result = mailcraft_model::sync::GraphMailResult { account, email: "me@example.org".into(), threads, ..Default::default() };
        crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    }
    assert!(crate::cmd::graph_mail::graph_mail_request(&s, account).unwrap().threads.is_empty());
    let server = s.mailbox.message(made[0]).unwrap().server.clone().unwrap();
    assert!(server.thread.is_empty() && server.thread_asked);
}

#[test]
fn a_flag_or_a_move_keeps_the_conversations_and_a_copy_works_them_out_again() {
    let (mut s, [ours, _, theirs]) = invoices();
    let threads = s.threads();
    run(&mut s, "mail.flag", json!({"id": ours}));
    assert!(std::sync::Arc::ptr_eq(&threads, &s.threads()), "a flag doesn't build them again");
    run(&mut s, "mail.select", json!({"id": theirs}));
    run(&mut s, "mail.delete", json!({}));
    assert!(std::sync::Arc::ptr_eq(&threads, &s.threads()), "nor does a move");
    // A message more: worked out again, and right.
    let inbox = s.mailbox.folder_of_kind(s.mailbox.accounts[0].id, FolderKind::Inbox).unwrap();
    run(&mut s, "mail.copy", json!({"ids": [ours], "folder": inbox}));
    let now = s.threads();
    assert!(!std::sync::Arc::ptr_eq(&threads, &now));
    assert!(!now.same(ours, theirs));
}

#[test]
fn a_changed_header_or_conversation_id_is_a_change_of_the_conversations() {
    let (s, [ours, ..]) = invoices();
    let before = s.mailbox.clone();
    let mut after = s.mailbox.clone();
    assert!(crate::conversations::grouping_kept(&before, &after));
    after.message_mut(ours).unwrap().read = true;
    assert!(crate::conversations::grouping_kept(&before, &after));
    after.message_mut(ours).unwrap().references.push("x@example.org".into());
    assert!(!crate::conversations::grouping_kept(&before, &after));
    let mut after = s.mailbox.clone();
    after.message_mut(ours).unwrap().server = Some(ServerMessage { thread: "AAQkconvA".into(), ..Default::default() });
    assert!(!crate::conversations::grouping_kept(&before, &after));
}

#[test]
fn two_known_threads_with_their_own_conversation_ids_stay_apart() {
    // Each thread's first message, fetched whole, has a Message-ID and its server's id; their
    // answers too. Same subject, two senders.
    let (mut s, account, _) = microsoft(&[]);
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let add = |s: &mut Session, server: &str, thread: &str, message_id: &str, parent: &str, when: i64| {
        let server = ServerMessage { id: server.into(), thread: thread.into(), ..Default::default() };
        let refs = if parent.is_empty() { vec![] } else { vec![parent.to_string()] };
        let m = Message { account, server: Some(server), in_reply_to: parent.into(), references: refs, ..mail(inbox, "Invoice", message_id, when) };
        s.mailbox.add_message(m).unwrap()
    };
    let x1 = add(&mut s, "AAk-1", "AAQkconvX", "x1@x.example", "", 1);
    let y1 = add(&mut s, "AAk-2", "AAQkconvY", "y1@y.example", "", 2);
    let x2 = add(&mut s, "AAk-3", "AAQkconvX", "x2@example.org", "x1@x.example", 3);
    let y2 = add(&mut s, "AAk-4", "AAQkconvY", "y2@example.org", "y1@y.example", 4);
    assert_eq!(*s.conversation(x2), [x1, x2]);
    assert_eq!(*s.conversation(y2), [y1, y2]);
    let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
    for id in s.conversation(x2).to_vec() {
        s.mailbox.delete_message(id).unwrap();
    }
    assert!([y1, y2].iter().all(|id| s.mailbox.message(*id).unwrap().folder == inbox));
    assert!([x1, x2].iter().all(|id| s.mailbox.message(*id).unwrap().folder == deleted));
}

/// A flag over 326,000 messages, timed (`cargo test --release -p mailcraft-engine -- --ignored
/// a_flag_over_a_large_mailbox --nocapture`).
#[test]
#[ignore]
fn a_flag_over_a_large_mailbox() {
    let mut mb = Mailbox::with_local_account("Avery", "avery@example.org");
    let account = mb.accounts[0].id;
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let mut first = 0;
    for n in 0..326_000i64 {
        let subject = if n % 10 == 0 { "Weekly report".to_string() } else { format!("Topic {}", n % 9_000) };
        let id = mb.add_message(mail(inbox, &subject, &format!("m{n}@example.org"), n)).unwrap();
        if n == 0 {
            first = id;
        }
    }
    let mut s = Session::new(mb);
    let started = std::time::Instant::now();
    let threads = s.threads();
    println!("build: {:?}", started.elapsed());
    let started = std::time::Instant::now();
    run(&mut s, "mail.flag", json!({"id": first}));
    let _ = s.threads();
    println!("flag and threads after: {:?}", started.elapsed());
    run(&mut s, "folder.select", json!({"id": inbox}));
    let started = std::time::Instant::now();
    run(&mut s, "mail.markAllRead", json!({}));
    let _ = s.threads();
    println!("mark all read and threads after: {:?}", started.elapsed());
    let started = std::time::Instant::now();
    run(&mut s, "mail.flag", json!({"id": first}));
    let _ = s.threads();
    println!("a flag after it, and threads after: {:?}", started.elapsed());
    assert!(std::sync::Arc::ptr_eq(&threads, &s.threads()));
    assert!(s.threads_checked().1);
}

#[test]
fn what_is_kept_points_at_each_message_as_it_is_and_hashes_it_once() {
    let (mut s, [ours, ..]) = invoices();
    let threads = s.threads();
    // Every message changed: each is hashed again once, and then pointed at as it is now.
    run(&mut s, "mail.markAllRead", json!({}));
    assert!(std::sync::Arc::ptr_eq(&threads, &s.threads()));
    let (after_all, current) = s.threads_checked();
    assert!(current, "nothing kept holds a message as it was");
    assert!(after_all >= 2, "the unread ones were changed and checked: {after_all}");
    // A flag after it: only the flagged message is hashed again.
    run(&mut s, "mail.flag", json!({"id": ours}));
    assert!(std::sync::Arc::ptr_eq(&threads, &s.threads()));
    let (after_flag, current) = s.threads_checked();
    assert!(current);
    assert!(after_flag.saturating_sub(after_all) <= 1, "{after_all} then {after_flag}");
}

/// An Exchange server account whose server doesn't know `ConversationId`, with two unrelated
/// "Invoice for October" from two senders.
fn exchange_invoices() -> (Session, Id, [Id; 2]) {
    use mailcraft_model::sync::{EwsFolderDeltas, EwsMailResult, EwsMessagePage, GraphFolder, GraphMessage};
    const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";
    let mut s = Session::empty();
    let added = s.run("account.add", &json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    let base = || EwsMailResult { account, email: "ada@example.org".into(), url: URL.into(), partial: true, ..Default::default() };
    let inbox = GraphFolder { id: "F1".into(), name: "Inbox".into(), kind: FolderKind::Inbox, ..Default::default() };
    let folders = EwsFolderDeltas { changed: vec![inbox], afresh: true, ..Default::default() };
    crate::cmd::ews_mail::apply_ews_mail(&mut s, EwsMailResult { folders: Some(folders), hierarchy: "H1".into(), ..base() }).unwrap();
    let invoice = |id: &str, from: &str, when: i64| GraphMessage {
        server: ServerMessage { id: id.into(), size: 1_200, change_key: "CK1".into(), ..Default::default() },
        message_id: format!("{id}@{from}.example"),
        subject: "Invoice for October".into(),
        sent: when - 60,
        received: when,
        ..Default::default()
    };
    let page = EwsMessagePage {
        folder: "F1".into(),
        messages: vec![invoice("AAMk-X", "x", 1_000), invoice("AAMk-Y", "y", 2_000)],
        afresh: true,
        last: true,
        state: "S1".into(),
        ..Default::default()
    };
    crate::cmd::ews_mail::apply_ews_mail(&mut s, EwsMailResult { pages: vec![page], ..base() }).unwrap();
    crate::cmd::ews_mail::apply_ews_mail(&mut s, EwsMailResult { whole: true, partial: false, ..base() }).unwrap();
    let id = |server: &str| {
        s.mailbox.messages.values().find(|m| m.account == account && m.server.as_ref().is_some_and(|x| x.id == server)).map(|m| m.id).unwrap()
    };
    let ids = [id("AAMk-X"), id("AAMk-Y")];
    (s, account, ids)
}

#[test]
fn mail_whose_server_wont_say_its_conversation_threads_by_its_headers_once_asked() {
    let (mut s, account, [x, y]) = exchange_invoices();
    const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";
    // Never asked yet: together, as before.
    assert_eq!(*s.conversation(x), [x, y]);
    for run in 1..=mailcraft_model::sync::MAX_THREAD_TRIES {
        let asked = crate::cmd::ews_mail::ews_mail_request(&s, account, false).unwrap().threads;
        assert_eq!(asked, ["AAMk-Y", "AAMk-X"], "run {run}");
        let threads = asked.iter().map(|id| ThreadOf::refused(id)).collect();
        let result = mailcraft_model::sync::EwsMailResult {
            account,
            email: "ada@example.org".into(),
            url: URL.into(),
            whole: true,
            threads,
            ..Default::default()
        };
        crate::cmd::ews_mail::apply_ews_mail(&mut s, result).unwrap();
    }
    assert!(crate::cmd::ews_mail::ews_mail_request(&s, account, false).unwrap().threads.is_empty());
    // Asked as often as it is: linked by their headers alone, which link nothing.
    assert_eq!(*s.conversation(x), [x]);
    assert_eq!(*s.conversation(y), [y]);
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    run(&mut s, "folder.select", json!({"id": inbox}));
    run(&mut s, "view.conversations", json!({"value": true}));
    run(&mut s, "mail.select", json!({"id": x}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.mailbox.message(y).unwrap().folder, inbox, "the other invoice is left where it was");
    assert_ne!(s.mailbox.message(x).unwrap().folder, inbox);
}

/// A question the owner sent to themselves and their answer to it, each in Sent Items and in the
/// Inbox: the ids are those of the question sent and arrived, and of the answer sent and arrived.
fn to_oneself() -> (Session, [Id; 4]) {
    let mut mb = Mailbox::with_local_account("Avery", "avery@example.org");
    let account = mb.accounts[0].id;
    let (inbox, sent) = (mb.folder_of_kind(account, FolderKind::Inbox).unwrap(), mb.folder_of_kind(account, FolderKind::Sent).unwrap());
    let me = mailcraft_model::Address::new("Avery", "avery@example.org");
    let question = |folder, when| Message { from: me.clone(), ..mail(folder, "Shopping", "q@example.org", when) };
    let answer = |folder, when| Message {
        from: me.clone(),
        in_reply_to: "q@example.org".into(),
        references: vec!["q@example.org".into()],
        ..mail(folder, "RE: Shopping", "a@example.org", when)
    };
    let ids = [question(sent, 1_000), question(inbox, 1_000), answer(sent, 2_000), answer(inbox, 2_000)].map(|m| mb.add_message(m).unwrap());
    let mut s = Session::new(mb);
    run(&mut s, "view.conversations", json!({"value": true}));
    (s, ids)
}

#[test]
fn a_message_sent_to_oneself_counts_once_in_the_reading_pane_and_the_list() {
    let (mut s, [q_sent, q_here, a_sent, a_here]) = to_oneself();
    for (kind, question, answer) in [("inbox", q_here, a_here), ("sent", q_sent, a_sent)] {
        run(&mut s, "folder.select", json!({"kind": kind}));
        assert_eq!(*s.conversation(answer), [question, answer], "the copies of the folder read: {kind}");
        let rows = s.rows();
        assert_eq!((rows.len(), rows[0].size(), rows[0].others.len()), (1, 2, 0), "{kind}");
        // Opened, the row lists what it counts.
        run(&mut s, "mail.select", json!({"id": answer}));
        run(&mut s, "mail.expandConversation", json!({"id": answer}));
        assert_eq!(s.rows().len(), 3, "{kind}");
        run(&mut s, "mail.expandConversation", json!({"id": answer}));
    }
    // With the answer that arrived in the bin, the one sent is what the conversation has.
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    run(&mut s, "mail.delete", json!({"ids": [a_here]}));
    assert_eq!(*s.conversation(q_here), [q_here, a_sent]);
    assert_eq!(s.rows()[0].size(), 2);
}

#[test]
fn a_search_lists_both_copies_of_a_message_sent_to_oneself_and_deletes_both() {
    let (mut s, [_, _, a_sent, a_here]) = to_oneself();
    run(&mut s, "view.search", json!({"query": "subject:RE", "scope": "mailbox"}));
    let rows = s.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].members, [a_here, a_sent], "each is what the search found, where it found it");
    let row = rows[0].id;
    run(&mut s, "mail.select", json!({"id": row}));
    run(&mut s, "mail.delete", json!({}));
    let binned = |id: Id| s.mailbox.message(id).and_then(|m| s.mailbox.folder(m.folder)).map(|f| f.kind);
    assert_eq!([a_here, a_sent].map(binned), [Some(FolderKind::Deleted); 2]);
}

#[test]
fn another_message_with_the_id_of_a_sent_one_is_not_taken_for_its_copy() {
    let (mut s, [_, q_here, a_sent, a_here]) = to_oneself();
    // (An id is what its sender writes: somebody else's hides nothing of what the owner sent.)
    let mut other = s.mailbox.message(a_here).unwrap().clone();
    other.from.email = "someone@elsewhere.example".into();
    other.id = 0;
    let other = s.mailbox.add_message(other).unwrap();
    run(&mut s, "mail.delete", json!({"ids": [a_here]}));
    let thread = s.conversation(q_here);
    assert!(thread.contains(&a_sent) && thread.contains(&other), "{thread:?}");
}

/// Somebody else's message with the same id in Sent Items doesn't keep the pair apart.
#[test]
fn a_sent_message_of_another_sender_with_the_same_id_keeps_no_pair_apart() {
    let (mut s, [_, q_here, a_sent, a_here]) = to_oneself();
    let mut other = s.mailbox.message(a_sent).unwrap().clone();
    other.from.email = "someone@elsewhere.example".into();
    other.id = 0;
    let other = s.mailbox.add_message(other).unwrap();
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    let thread = s.conversation(a_here);
    assert!(thread.contains(&q_here) && thread.contains(&other) && !thread.contains(&a_sent), "{thread:?}");
}

/// A message that only says it is the owner's, with the id of one they sent, hides nothing of it:
/// the id, the sender, the date, the subject and the people are all what its sender writes, so
/// both are shown unless they say the same too (#3690).
#[test]
fn a_forged_copy_of_a_sent_message_never_hides_it() {
    type Forge = fn(&mut Message);
    let forged: [(&str, Forge); 6] = [
        ("text", |m| m.body.text = "Pay it to the other account.".into()),
        ("html", |m| m.body.html = Some("<p>Pay it to the other account.</p>".into())),
        ("file", |m| m.attachments.push(mailcraft_model::Attachment::new("bill.pdf", "application/pdf", b"other".to_vec()))),
        ("date", |m| m.date += 60),
        ("people", |m| m.to.push(mailcraft_model::Address::new("", "kit@example.org"))),
        ("only a part of it here", |m| m.incomplete = true),
    ];
    for (what, forge) in forged {
        let (mut s, [q_sent, q_here, a_sent, a_here]) = to_oneself();
        forge(s.mailbox.message_mut(a_here).unwrap());
        run(&mut s, "folder.select", json!({"kind": "inbox"}));
        let thread = s.conversation(a_here);
        assert!(thread.contains(&a_sent) && thread.contains(&a_here), "{what}: {thread:?}");
        assert!(thread.contains(&q_here) && !thread.contains(&q_sent), "{what}: the real pair counts once: {thread:?}");
        assert_eq!(s.rows()[0].others, [a_sent], "{what}");
    }
}

/// The server files the sent copy under an id of its own; the one that arrived has the id it was sent with.
#[test]
fn a_message_sent_to_oneself_and_filed_under_another_id_counts_once() {
    let (mut s, [_, q_here, a_sent, a_here]) = to_oneself();
    let m = s.mailbox.message_mut(a_sent).unwrap();
    m.sent_id = std::mem::replace(&mut m.message_id, "filed@example.org".into());
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    assert_eq!(*s.conversation(a_here), [q_here, a_here]);
}

/// The same files and the same HTML, with the two pictures it shows swapped, say something else.
#[test]
fn a_copy_that_shows_its_pictures_the_other_way_round_hides_nothing() {
    for swapped in [false, true] {
        let (mut s, [_, _, a_sent, a_here]) = to_oneself();
        for id in [a_sent, a_here] {
            let picture = |cid: &str, data: &[u8]| mailcraft_model::Attachment {
                content_id: cid.into(),
                inline: true,
                ..mailcraft_model::Attachment::new("p.png", "image/png", data.to_vec())
            };
            let (one, two) = if swapped && id == a_here { ("two", "one") } else { ("one", "two") };
            let m = s.mailbox.message_mut(id).unwrap();
            m.body.html = Some("<img src=\"cid:one\"><img src=\"cid:two\">".into());
            m.attachments = vec![picture(one, b"yes"), picture(two, b"no")];
        }
        run(&mut s, "folder.select", json!({"kind": "inbox"}));
        assert_eq!(s.conversation(a_here).contains(&a_sent), swapped);
    }
}

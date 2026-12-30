// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A search works out what the reading pane shows of each body it reads, and that costs: a sender
//! can make a body cost a third of a second (seventh review, GHSA-xh67-66vf-wmp6). One search reads
//! no more than [`Session::search_work`] of HTML (and no longer than [`Session::search_time`]),
//! newest first, and says how many it left; what it read is kept for the next one. Counted in
//! bodies worked out, not in time, so that these never depend on the machine.
use mailcraft_model::shown::remembered;
use mailcraft_model::{Body, Id};
use mailcraft_time::{Date, DateTime};

use crate::*;

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

/// Bytes of HTML in each body, and the looks each is read in (wide or narrow, light or dark).
const KB: usize = 32;
const LOOKS: u64 = 4;
const MESSAGES: usize = 24;

/// The sample mailbox, with `MESSAGES` more messages in the Inbox, each a body of its own of `KB`
/// KB of HTML in four looks, saying "invoice" (one a minute older than the last); newest first.
/// The Inbox's other messages are text alone, so that the search's counts are these messages'.
/// The bodies are these tests' alone: what a body shows is remembered for the whole process
/// (`remembered`), and one that another file's test made too would be found without being read
/// whenever that test ran first (`rules_budget_tests` made "budget-e", "budget-h" and "budget-i").
fn mailbox(tag: &str) -> (Session, Vec<Id>) {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let inbox = s.view.folder;
    for m in s.mailbox.messages.values_mut() {
        std::sync::Arc::make_mut(m).body.html = None;
    }
    let template = s.mailbox.messages.values().find(|m| m.folder == inbox && !m.draft).map(|m| (**m).clone()).unwrap();
    let sheet = "<style>@media (max-width:600px){.c{color:#123}} @media (prefers-color-scheme: dark){.c{color:#eee}}</style>";
    let para = "<p class=c>Autumn offers on everything in store, this week only.</p>";
    let mut ids = Vec::new();
    for i in 0..MESSAGES {
        let mut m = template.clone();
        m.id = 0;
        m.subject = format!("Statement {i}");
        (m.date, m.received) = (now() - 60 * (i as i64 + 1), 0);
        m.body = Body {
            text: String::new(),
            html: Some(format!("{sheet}<p>Your invoice {tag} {i} (a search's)</p>{}", para.repeat(KB * 1024 / para.len()))),
        };
        (m.attachments, m.hidden_text, m.kept) = (Vec::new(), String::new(), None);
        ids.push(s.mailbox.add_message(m).unwrap());
    }
    s.search_time = std::time::Duration::from_secs(3600);
    (s, ids)
}

/// Each search's bodies worked out, rows found among `ids`, and messages said not searched.
fn search(s: &mut Session, q: &str, ids: &[Id]) -> (usize, usize, usize) {
    let before = remembered::worked();
    s.view.search = q.into();
    let rows = s.rows();
    let found = rows.iter().filter(|r| ids.contains(&r.id)).count();
    (remembered::worked() - before, found, s.unsearched)
}

#[test]
fn a_search_reads_no_more_than_its_budget_and_says_what_it_left() {
    let (mut s, ids) = mailbox("budget-a");
    // Room for five bodies' reading.
    let each = (KB * 1024) as u64 * LOOKS;
    s.search_work = 5 * each + each / 2;
    let (worked, found, unsearched) = search(&mut s, "invoice", &ids);
    assert!(worked <= 6, "{worked} bodies worked out");
    assert!(found >= 5, "{found}");
    // Every message not found is said to be not searched: none is taken for no match.
    assert_eq!(found + unsearched, MESSAGES, "{found} found, {unsearched} not searched");
    // The newest are those searched.
    let rows = s.rows();
    assert!(ids.iter().take(found).all(|id| rows.iter().any(|r| r.id == *id)));
    // Searched again (as the owner types on), what was read is free, and the search goes further.
    let (worked, more, unsearched) = search(&mut s, "invoic", &ids);
    assert!(worked <= 6, "{worked} bodies worked out again");
    assert!(more > found && more + unsearched == MESSAGES, "{more} found, {unsearched} not searched");
    // And at last finds every one, saying nothing was left.
    for q in ["invoi", "invo", "inv", "in"] {
        search(&mut s, q, &ids);
    }
    let (worked, all, unsearched) = search(&mut s, "invoice ", &ids);
    assert_eq!((worked, all, unsearched), (0, MESSAGES, 0));
}

#[test]
fn a_search_with_no_budget_reads_only_what_it_has_read_before() {
    let (mut s, ids) = mailbox("budget-b");
    s.search_work = 0;
    let (worked, found, unsearched) = search(&mut s, "invoice", &ids);
    assert_eq!((worked, found, unsearched), (0, 0, MESSAGES));
    // Out of time comes to the same.
    let (mut late, ids) = mailbox("budget-c");
    late.search_time = std::time::Duration::ZERO;
    let (worked, found, unsearched) = search(&mut late, "invoice", &ids);
    assert_eq!((worked, found, unsearched), (0, 0, MESSAGES));
    // A word the rest of a message has needs no body read.
    let (worked, found, unsearched) = search(&mut s, "statement", &ids);
    assert_eq!((worked, found, unsearched), (0, MESSAGES, 0));
    // What it read once, it reads again for nothing: given the time, then none.
    s.search_work = u64::MAX;
    assert_eq!(search(&mut s, "invoice", &ids), (MESSAGES, MESSAGES, 0));
    s.search_work = 0;
    assert_eq!(search(&mut s, "invoice ", &ids), (0, MESSAGES, 0));
}

/// So does a search for attachments, which lays out a body to tell whether it shows its picture in
/// place (#2806): the ones it left are said to be not searched, and it goes on from there.
#[test]
fn a_search_for_attachments_keeps_to_the_budget() {
    let (mut s, ids) = mailbox("budget-files");
    for id in &ids {
        let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(id).unwrap());
        let html = m.body.html.take().unwrap();
        m.body.html = Some(format!("{html}<p hidden><img src=\"cid:logo@a.example\"></p>"));
        let logo = mailcraft_model::Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec());
        m.attachments = vec![mailcraft_model::Attachment { content_id: "logo@a.example".into(), inline: true, ..logo }];
    }
    s.search_work = 0;
    let (_, found, unsearched) = search(&mut s, "has:attachment", &ids);
    assert_eq!((found, unsearched), (0, MESSAGES));
    // Room for five bodies' layout, each in four looks.
    let each = s.mailbox.message(ids[0]).unwrap().body.html.as_deref().unwrap().len() as u64 * LOOKS;
    s.search_work = 5 * each;
    let (_, found, unsearched) = search(&mut s, "has:attachment ", &ids);
    assert!((1..=6).contains(&found) && found + unsearched == MESSAGES, "{found} found, {unsearched} not searched");
    s.search_work = u64::MAX;
    let (_, found, unsearched) = search(&mut s, "has:attachment", &ids);
    assert_eq!((found, unsearched), (MESSAGES, 0));
}

/// A list built again while a search is open (mail came in) is searched within the budget too.
#[test]
fn a_list_built_again_during_a_search_keeps_to_the_budget() {
    let (mut s, ids) = mailbox("budget-d");
    let each = (KB * 1024) as u64 * LOOKS;
    s.search_work = 2 * each;
    search(&mut s, "invoice", &ids);
    let builds = s.list_builds();
    s.run("mail.flag", &serde_json::json!({"id": ids[MESSAGES - 1]})).unwrap();
    let before = remembered::worked();
    let _ = s.rows();
    assert!(remembered::worked() - before <= 2);
    assert!(s.list_builds() > builds, "built again");
    assert!(s.unsearched > 0);
}

/// Every list a search builds keeps to the search's budget: the window's, one built for a caller
/// that can't fill the window's (a question put to the owner, a dialog), the one a Delete or a
/// Move selects the next row from, and `mail.list` (an agent's, the command line's), which says
/// what it left. With no budget, none reads a body (eighth review: a Delete read every body).
#[test]
fn every_list_a_search_builds_keeps_to_its_budget() {
    let (mut s, ids) = mailbox("budget-only-e");
    s.search_work = 0;
    let worked = |f: &mut dyn FnMut()| {
        let before = remembered::worked();
        f();
        remembered::worked() - before
    };
    let (read, found, unsearched) = search(&mut s, "invoice", &ids);
    assert_eq!((read, found, unsearched), (0, 0, MESSAGES));
    assert_eq!(worked(&mut || drop(crate::list::rows(&s))), 0);
    assert_eq!(worked(&mut || assert_eq!(crate::list::rows_within(&s).1, MESSAGES)), 0);
    s.view.conversations = true;
    s.sel.messages = vec![ids[0]];
    assert_eq!(worked(&mut || drop(s.acting_on_in(&crate::list::rows(&s)))), 0);
    // Deleted during the search: the next row is picked from a list built within the budget.
    s.sel.messages = vec![ids[1]];
    assert_eq!(worked(&mut || drop(s.run("mail.delete", &serde_json::json!({"ids": [ids[1]]})).unwrap())), 0);
    assert!(s.rows().iter().all(|r| !ids.contains(&r.id)));
    assert_eq!(s.unsearched, MESSAGES - 1);
    let listed = s.run("mail.list", &serde_json::json!({"query": "invoice"})).unwrap();
    // (The sample's own invoice is found by its subject.)
    assert_eq!((listed["rows"].as_u64(), listed["unsearched"].as_u64()), (Some(1), Some(MESSAGES as u64 - 1)));
    // A list with no search leaves nothing out.
    assert_eq!(s.run("mail.list", &serde_json::json!({"query": ""})).unwrap()["unsearched"], 0);
}

/// The list a Delete or a Move picks the next row from reads no body, and lists what the list
/// before it listed, though what was read for that is no longer remembered.
#[test]
fn the_row_after_a_delete_is_found_without_reading_a_body() {
    let (mut s, ids) = mailbox("budget-h");
    s.search_work = 0;
    s.view.search = "invoice".into();
    let before: Vec<crate::list::Row> = ids.iter().map(|id| crate::list::Row::of(s.mailbox.message(*id).unwrap(), 0)).collect();
    let worked = remembered::worked();
    let rows = crate::list::rows_read_before(&s, &before);
    assert_eq!(remembered::worked(), worked);
    assert!(ids.iter().all(|id| rows.iter().any(|r| r.id == *id)));
}

/// The snippets of one `mail.list` are worked out within a budget: past it a row has none, and
/// says so, never the text part instead.
#[test]
fn a_lists_snippets_keep_to_a_budget() {
    let (mut s, ids) = mailbox("budget-i");
    for id in &ids {
        let m = s.mailbox.message_mut(*id).unwrap();
        let html = m.body.html.take().unwrap();
        m.body = Body { text: "Text part words.".into(), html: Some(html.repeat(8)) };
    }
    let before = remembered::worked();
    let listed = s.run("mail.list", &serde_json::json!({"limit": 1000})).unwrap();
    let worked = remembered::worked() - before;
    // (Each some 256 KB in four looks: four fit in 4 MB, and the one that goes past it.)
    assert!(worked <= 5, "{worked} bodies worked out");
    let rows = listed["messages"].as_array().unwrap();
    let unread: Vec<&serde_json::Value> = rows.iter().filter(|r| r["snippetUnread"] == true).collect();
    assert!(unread.len() >= ids.len() - 5, "{} without a snippet", unread.len());
    assert!(unread.iter().all(|r| r["snippet"] == ""));
    assert!(rows.iter().all(|r| !r["snippet"].as_str().unwrap_or("").contains("Text part")));
}

/// A message listed only because it is selected, though the search couldn't say of it, is listed
/// once and not counted as left out of the search too.
#[test]
fn a_selected_message_the_search_couldnt_read_is_listed_not_counted() {
    let (mut s, ids) = mailbox("budget-f");
    s.search_work = 0;
    s.view.search = "statement invoice".into();
    s.sel.messages = vec![ids[0]];
    s.keep_listed();
    let rows = s.rows();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![ids[0]]);
    assert_eq!(s.unsearched, MESSAGES - 1);
}

/// Rough timings (`cargo test -p mailcraft-engine --release search_budget_cost -- --ignored --nocapture`):
/// a hostile mailbox (100 messages of 1 MB of HTML in 14 looks) and a large plain one (10,000
/// newsletters in two looks), each searched as the owner types; with `UNBOUNDED=1`, as a search
/// with no bound would.
#[test]
#[ignore = "a timing note, not a check"]
fn search_budget_cost() {
    use std::time::Instant;
    let mut sheet = String::from("<style>");
    for w in 0..6 {
        sheet.push_str(&format!("@media (max-width:{}px){{.c{w}{{color:#123}}}}", 320 + w * 160));
    }
    sheet.push_str("@media (prefers-color-scheme: dark){.c1{color:#eee}}</style>");
    let hostile = |i: usize| format!("{sheet}<p>{i}</p>{}", "<p class=c1>Autumn offers on everything this week only.</p>".repeat(19_500));
    let benign = |i: usize| {
        let para = format!("<p class=c>Order {i} is on its way to you; thank you for shopping with us this autumn.</p>");
        format!("<style>@media (max-width:600px){{.c{{color:#123}}}}</style>{}", para.repeat(40))
    };
    for (name, count, body) in [("hostile", 100, &hostile as &dyn Fn(usize) -> String), ("benign", 10_000, &benign)] {
        let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
        let inbox = s.view.folder;
        let template = s.mailbox.messages.values().find(|m| m.folder == inbox && !m.draft).map(|m| (**m).clone()).unwrap();
        for i in 0..count {
            let mut m = template.clone();
            m.id = 0;
            (m.date, m.received) = (now() - 60 * (i as i64 + 1), 0);
            m.body = Body { text: String::new(), html: Some(body(i)) };
            s.mailbox.add_message(m).unwrap();
        }
        if std::env::var_os("UNBOUNDED").is_some() {
            (s.search_work, s.search_time) = (u64::MAX, std::time::Duration::from_secs(3600));
        }
        for q in ["invoice", "invoices", "invoice"] {
            let t = Instant::now();
            s.view.search = q.into();
            let n = s.rows().len();
            println!("{name} {q:?}: {n} rows, {} unsearched, {:?}", s.unsearched, t.elapsed());
        }
        // A Delete during the search, and the list the window draws after it.
        let Some(first) = s.mailbox.messages.values().find(|m| m.body.html.is_some()).map(|m| m.id) else { continue };
        s.sel.messages = vec![first];
        let t = Instant::now();
        s.run("mail.delete", &serde_json::json!({"ids": [first]})).unwrap();
        let n = s.rows().len();
        println!("{name} delete: {n} rows, {} unsearched, {:?}", s.unsearched, t.elapsed());
    }
}

/// A row's line asks whether the pane shows the text part of HTML without a word: of a costly body
/// not worked out yet, it reads nothing and has no line, never one the pane may not show.
#[test]
fn a_row_reads_no_costly_body_for_its_line() {
    let m = mailcraft_model::Message {
        body: Body { text: "Text part, row-budget.".into(), html: Some(format!("<p>{}</p>", "<p class=c></p>".repeat(10_000))) },
        ..Default::default()
    };
    let before = remembered::worked();
    assert_eq!(crate::list::preview(&m, 140), "");
    assert_eq!(remembered::worked(), before, "nothing read");
    // Once it is worked out (the pane opened it), the line is the text part the pane shows.
    assert_eq!(m.shown_text(), "Text part, row-budget.");
    assert_eq!(crate::list::preview(&m, 140), "Text part, row-budget.");
}

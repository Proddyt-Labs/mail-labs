// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A search saved in Favorites counts its unread mail, as a folder's row does (#2626).

use mailcraft_model::SearchFavorite;
use serde_json::json;

use crate::list::{SavedSearchUnread, saved_search_unread};
use crate::{Session, sample};

fn session() -> Session {
    let now = mailcraft_time::DateTime::new(mailcraft_time::Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

fn saved(query: &str, scope: &str, folder: u64) -> SearchFavorite {
    SearchFavorite { id: 1, name: "Saved".into(), query: query.into(), scope: scope.into(), folder }
}

/// What the list shows of the search's unread mail, built the way a click on its row builds it.
fn listed_unread(s: &mut Session, fav: &SearchFavorite) -> u64 {
    s.run("folder.select", &json!({"id": fav.folder})).unwrap();
    s.run("view.filter", &json!({"value": "unread"})).unwrap();
    let found = s.run("view.search", &json!({"query": fav.query, "scope": fav.scope})).unwrap()["found"].as_u64().unwrap();
    s.run("view.search", &json!({"query": ""})).unwrap();
    s.run("view.filter", &json!({"value": "all"})).unwrap();
    found
}

#[test]
fn the_count_is_what_the_search_lists_unread() {
    let mut s = session();
    let inbox = s.view.folder;
    for (query, scope) in [("the", "everywhere"), ("the", "folder"), ("has:attachment", "mailbox"), ("from:ada", "subfolders")] {
        let fav = saved(query, scope, inbox);
        let counted = saved_search_unread(&s, &fav).unwrap().found().expect("every body is in memory") as u64;
        assert_eq!(counted, listed_unread(&mut s, &fav), "{query} in {scope}");
    }
    assert!(saved_search_unread(&s, &saved("the", "everywhere", inbox)).unwrap().found() > Some(0), "the sample has unread mail the search finds");
}

#[test]
fn reading_a_message_it_finds_takes_it_off_the_count() {
    let mut s = session();
    let fav = saved("the", "everywhere", s.view.folder);
    let before = saved_search_unread(&s, &fav).unwrap().found().unwrap();
    let query = mailcraft_model::search::Query::parse("the").on(s.today(), s.prefs.week_start);
    let offset = s.offset_at(0);
    let one = s.mailbox.messages.values().find(|m| !m.read && query.matches(m, offset)).map(|m| m.id).unwrap();
    s.run("mail.markRead", &json!({"ids": [one]})).unwrap();
    assert_eq!(saved_search_unread(&s, &fav), Some(SavedSearchUnread::Found(before - 1)));
}

#[test]
fn a_search_with_nothing_to_look_in_counts_nothing() {
    let s = session();
    // Its folder was removed: a click searches whatever folder is open, so no count is right.
    assert_eq!(saved_search_unread(&s, &saved("the", "folder", 0)), None);
    // Every mailbox needs no folder.
    assert!(saved_search_unread(&s, &saved("the", "everywhere", 0)).is_some());
    assert_eq!(saved_search_unread(&s, &saved("   ", "everywhere", s.view.folder)), None);
    // A scope the file got wrong is the folder's, as `search.favorite` would have refused it.
    assert_eq!(saved_search_unread(&s, &saved("the", "inbox", s.view.folder)), saved_search_unread(&s, &saved("the", "folder", s.view.folder)));
}

/// Adds an unread message to the inbox whose body alone holds `word`, and returns its id.
fn body_only(s: &mut Session, word: &str) -> mailcraft_model::Id {
    let folder = s.view.folder;
    let mut m = mailcraft_model::Message { folder, subject: "Plain subject".into(), ..Default::default() };
    m.body.text = format!("Only the body says {word}.");
    s.mailbox.add_message(m).unwrap()
}

/// Moves the body of `id` to disk, as `Session::let_go_of_content` does when the window has been
/// out of sight for a while.
fn keep_on_disk(s: &mut Session, id: mailcraft_model::Id) {
    let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap());
    let r = mailcraft_model::ContentRef { sha256: [7; 32], len: m.body.text.len() as u64 };
    m.body.text.clear();
    m.kept = Some(Box::new(mailcraft_model::KeptBody { text: Some(r), ..Default::default() }));
    assert!(m.body_is_kept());
}

#[test]
fn a_body_kept_on_disk_leaves_the_count_undecided_not_lower() {
    let mut s = session();
    let id = body_only(&mut s, "quillwort");
    let fav = saved("quillwort", "everywhere", s.view.folder);
    assert_eq!(saved_search_unread(&s, &fav), Some(SavedSearchUnread::Found(1)));
    keep_on_disk(&mut s, id);
    // The body isn't brought back for a count: the message is neither found nor taken for no match.
    assert_eq!(saved_search_unread(&s, &fav), Some(SavedSearchUnread::Undecided));
}

/// Whether a message has attachments may turn on what its HTML shows in place (#2806), which is
/// worked out within the session's search budget: past it, the count is undecided, not lower.
#[test]
fn a_search_for_attachments_past_its_budget_leaves_the_count_undecided() {
    let mut s = session();
    let folder = s.view.folder;
    let mut m = mailcraft_model::Message { folder, subject: "Hidden logo".into(), ..Default::default() };
    m.body.html = Some("<p>Hello, saved search</p><p hidden><img src=\"cid:logo@a.example\"></p>".into());
    let logo = mailcraft_model::Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec());
    m.attachments = vec![mailcraft_model::Attachment { content_id: "logo@a.example".into(), inline: true, ..logo }];
    let html = m.body.html.as_ref().unwrap().len() as u64;
    s.mailbox.add_message(m).unwrap();
    let fav = saved("has:attachment subject:\"hidden logo\"", "everywhere", folder);
    s.search_work = html - 1;
    assert_eq!(saved_search_unread(&s, &fav), Some(SavedSearchUnread::Undecided));
    s.search_work = html;
    assert_eq!(saved_search_unread(&s, &fav), Some(SavedSearchUnread::Found(1)));
}

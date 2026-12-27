// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A search saved in Favorites shows its unread mail beside its name, as a folder's row does (#2626).

use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::people_view::testing::{self, Window};

fn window() -> Window {
    let mut w = testing::window("view.mail");
    let _ = w.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    w.run_steps(2);
    w
}

/// Saves `query` searched across every mailbox as "Saved", and returns its id.
fn save(w: &mut Window, query: &str) -> u64 {
    let saved = w.state_mut().execute("search.favorite", json!({"name": "Saved", "query": query, "scope": "everywhere"})).unwrap();
    w.run_steps(2);
    saved["id"].as_u64().unwrap()
}

#[test]
fn a_saved_search_shows_how_much_of_what_it_finds_is_unread() {
    let mut w = window();
    let id = save(&mut w, "the");
    let fav = w.state().session.mailbox.search_favorites[0].clone();
    let n = mailcraft_engine::list::saved_search_unread(&w.state().session, &fav).unwrap().found().unwrap();
    assert!(n > 0);
    let pill = w.state().hit.rect("searchFavoriteCount", id).expect("the count beside the name");
    let row = w.state().hit.rect("searchFavorite", id).unwrap();
    assert!(row.contains_rect(pill) && pill.min.x > row.center().x, "flush right in its row");
    // A screen reader hears it with the name.
    w.get_by_label(&format!("Saved, {}", crate::tln!(n, "{n} unread", "{n} unread")));
}

#[test]
fn reading_what_it_finds_takes_the_count_away() {
    let mut w = window();
    let id = save(&mut w, "the");
    assert!(w.state().hit.rect("searchFavoriteCount", id).is_some());
    let unread: Vec<u64> = w.state().session.mailbox.messages.values().filter(|m| !m.read).map(|m| m.id).collect();
    w.state_mut().execute("mail.markRead", json!({"ids": unread})).unwrap();
    w.run_steps(2);
    assert!(w.state().hit.rect("searchFavoriteCount", id).is_none(), "nothing unread, no count");
    w.get_by_label("Saved");
}

#[test]
fn a_search_that_finds_nothing_unread_shows_no_count() {
    let mut w = window();
    let id = save(&mut w, "zzqqxx-nowhere");
    assert!(w.state().hit.rect("searchFavoriteCount", id).is_none());
}

#[test]
fn several_saved_searches_are_counted_one_a_frame_and_all_shown() {
    let mut w = window();
    for q in ["the", "atlas", "review"] {
        w.state_mut().execute("search.favorite", json!({"name": q, "query": q, "scope": "everywhere"})).unwrap();
    }
    // A message marked read changes the mailbox: each search is counted again, one a frame.
    let one = w.state().session.mailbox.messages.values().find(|m| !m.read).map(|m| m.id).unwrap();
    w.state_mut().execute("mail.markRead", json!({"ids": [one]})).unwrap();
    w.run_steps(6);
    let favs = w.state().session.mailbox.search_favorites.clone();
    assert_eq!(favs.len(), 3);
    for fav in favs {
        let n = mailcraft_engine::list::saved_search_unread(&w.state().session, &fav).and_then(|n| n.found()).unwrap_or(0);
        assert_eq!(w.state().hit.rect("searchFavoriteCount", fav.id).is_some(), n > 0, "{}", fav.query);
    }
}

/// Another zone on the same day counts again: `received:today` is matched by the zone's clock, and
/// a new offset changes neither the mailbox nor the day.
#[test]
fn another_zone_on_the_same_day_counts_again() {
    use mailcraft_time::{Date, DateTime};
    let mut w = window();
    let noon = DateTime::new(Date::new(2026, 10, 26).unwrap(), 12, 0, 0).unwrap().civil_seconds();
    let s = &mut w.state_mut().session;
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    let m = mailcraft_model::Message { account, folder, subject: "zymurgy".into(), date: noon, received: noon, ..Default::default() };
    s.mailbox.add_message(m).unwrap();
    // No calendar items: nothing is moved to the new zone's clock, so the mailbox stays as it is.
    s.mailbox.events.clear();
    s.mailbox.event_changes.clear();
    s.mailbox.event_checks.clear();
    // 00:30 on October 26 in UTC: the message came in today.
    s.clock.now = Some(noon - 11 * 3600 - 30 * 60);
    s.clock.offset = Some(0);
    s.clock.zone = None;
    let id = save(&mut w, "zymurgy received:today");
    w.run_steps(2);
    assert!(w.state().hit.rect("searchFavoriteCount", id).is_some());
    // Thirteen hours east it is still the 26th, but the message came in on the 27th.
    w.state_mut().session.clock.offset = Some(13 * 60);
    assert_eq!(w.state().session.today(), Date::new(2026, 10, 26).unwrap());
    w.run_steps(2);
    assert!(w.state().hit.rect("searchFavoriteCount", id).is_none(), "counted again in the new zone");
}

/// A body moved to disk can't be searched for the count: the row shows no number rather than one
/// lower than a click on it lists.
#[test]
fn a_count_left_undecided_by_a_body_on_disk_shows_no_number() {
    let mut w = window();
    let s = &mut w.state_mut().session;
    let folder = s.view.folder;
    // Two unread messages whose bodies alone hold the word: one stays in memory, one goes to disk.
    let mut m = mailcraft_model::Message { folder, subject: "Plain subject".into(), ..Default::default() };
    m.body.text = "Only the body says quillwort.".into();
    s.mailbox.add_message(m.clone()).unwrap();
    let msg = s.mailbox.add_message(m).unwrap();
    let id = save(&mut w, "quillwort");
    assert!(w.state().hit.rect("searchFavoriteCount", id).is_some(), "counted while the body is in memory");
    let s = &mut w.state_mut().session;
    let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&msg).unwrap());
    let text = std::mem::take(&mut m.body.text);
    let r = mailcraft_model::ContentRef { sha256: [7; 32], len: text.len() as u64 };
    m.kept = Some(Box::new(mailcraft_model::KeptBody { text: Some(r), ..Default::default() }));
    // Marking another message read changes the mailbox, so the search is counted again.
    let other = s.mailbox.messages.values().find(|m| !m.read && m.id != msg).map(|m| m.id).unwrap();
    w.state_mut().execute("mail.markRead", json!({"ids": [other]})).unwrap();
    w.run_steps(4);
    let fav = w.state().session.mailbox.search_favorites[0].clone();
    let n = mailcraft_engine::list::saved_search_unread(&w.state().session, &fav);
    assert_eq!(n, Some(mailcraft_engine::list::SavedSearchUnread::Undecided), "the one on disk leaves it undecided");
    assert!(w.state().hit.rect("searchFavoriteCount", id).is_none(), "no 1 while the list may show 2");
    w.get_by_label("Saved");
}

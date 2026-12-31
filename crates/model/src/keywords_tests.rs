// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Categories as the keywords of an IMAP server.

use proptest::prelude::*;

use crate::Message;
use crate::keywords::*;
use crate::sync::{FolderDelta, MessageKeywords, RemoteFlags, SyncResult};

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| w.to_string()).collect()
}

/// A message with the categories `here`, whose server last said `there`.
fn message(here: &[&str], there: &[&str]) -> Message {
    Message { categories: words(here), keywords: ServerKeywords { words: words(there), ..Default::default() }, ..Default::default() }
}

fn unlisted(_: &str) -> Option<String> {
    None
}

#[test]
fn a_name_is_written_as_a_keyword_and_read_back() {
    for (name, word) in [
        ("Work", "Work"),
        ("Project Red", "Project&20Red"),
        ("Caf\u{e9}", "Caf&c3&a9"),
        ("R&D", "R&26D"),
        ("$Work", "&24Work"),
        ("US$", "US$"),
        ("(a) {b} [c] %d *e \"f\" g\\h", "&28a&29&20&7bb}&20[c&5d&20&25d&20&2ae&20&22f&22&20g&5ch"),
        ("To-do, a/b; c:d", "To-do,&20a/b;&20c:d"),
    ] {
        assert_eq!(keyword_of(name).as_deref(), Some(word), "{name}");
        assert_eq!(category_of(word).as_deref(), Some(name), "{word}");
    }
}

#[test]
fn a_name_that_means_something_else_or_is_too_long_has_no_keyword() {
    for name in ["", "Junk", "NonJunk", "NOTJUNK", "Forwarded", "mdnsent"] {
        assert_eq!(keyword_of(name), None, "{name}");
    }
    assert!(keyword_of(&"a".repeat(MAX_KEYWORD)).is_some());
    assert_eq!(keyword_of(&"a".repeat(MAX_KEYWORD + 1)), None);
    assert_eq!(keyword_of(&"\u{e9}".repeat(22)), None, "132 bytes written out");
}

#[test]
fn a_keyword_with_a_meaning_of_its_own_is_no_category() {
    for word in ["", "\\Seen", "\\*", "$Junk", "$MDNSent", "$Forwarded", "$label1", "junk", "NonJunk", "two words", "a)", "a\"b", "a\r\nb", "\u{e9}"]
    {
        assert_eq!(category_of(word), None, "{word:?}");
    }
    assert_eq!(category_of(&"a".repeat(MAX_KEYWORD + 1)), None);
    // An escape can't bring back a line break, nor what shows nothing at all.
    assert_eq!(category_of("a&0d&0ab").as_deref(), Some("a  b"));
    assert_eq!(category_of("&20&0a"), None);
}

#[test]
fn a_keyword_not_written_as_ours_is_shown_as_it_is() {
    for word in ["R&D", "a&", "a&2", "a&zz", "a&ff", "&+a"] {
        assert_eq!(category_of(word).as_deref(), Some(word));
    }
}

#[test]
fn only_the_difference_goes_up() {
    let m = message(&["Work", "Project Red"], &["work", "old", "$forwarded"]);
    assert_eq!(changes(&m, |_| true), (words(&["Project&20Red"]), words(&["old", "$forwarded"])));
    // Not a name the message came with, which isn't on the list.
    assert_eq!(changes(&m, |name| name == "Work").0, words(&[]));
    let m = Message { forwarded: true, ..message(&[], &[]) };
    assert_eq!(changes(&m, |_| false), (words(&["$Forwarded"]), words(&[])));
    assert_eq!(changes(&message(&["R&D"], &["R&D"]), |_| true), Default::default(), "however the server writes it");
}

#[test]
fn what_the_server_does_not_keep_stays_here_until_the_owner_changes_it() {
    let mut m = message(&["Work"], &[]);
    m.keywords.took(&[], &[], &words(&["Work"]));
    assert_eq!(changes(&m, |_| true), Default::default());
    take_in(&mut m, &[], false, unlisted);
    assert_eq!((m.categories.clone(), changes(&m, |_| true)), (words(&["Work"]), Default::default()), "a listing without it takes nothing off");
    m.keywords.ask_again("WORK");
    assert_eq!(changes(&m, |_| true).0, words(&["Work"]));
}

#[test]
fn what_changed_there_comes_down_and_what_changed_here_stays() {
    // Here: Red added, Blue taken off. There: Green added, Old taken off.
    let mut m = message(&["Same", "Old", "Red"], &["same", "old", "blue"]);
    let seen = take_in(&mut m, &words(&["same", "blue", "green"]), false, |name| (name == "green").then(|| "Green".to_string()));
    assert!(seen);
    assert_eq!(m.categories, words(&["Same", "Red", "Green"]));
    assert_eq!(changes(&m, |_| true), (words(&["Red"]), words(&["blue"])));
    // The same again says nothing new, in any letter case.
    assert!(as_known(&m, &words(&["GREEN", "Same", "Blue"])));
    assert!(!take_in(&mut m, &words(&["SAME", "blue", "green"]), false, unlisted));
}

#[test]
fn the_forwarded_mark_goes_both_ways() {
    let mut m = message(&[], &[]);
    assert!(take_in(&mut m, &words(&["$forwarded"]), false, unlisted));
    assert!(m.forwarded && changes(&m, |_| true) == Default::default());
    assert!(take_in(&mut m, &[], false, unlisted));
    assert!(!m.forwarded);
    m.forwarded = true;
    assert!(!take_in(&mut m, &[], false, unlisted), "marked here: it waits");
    assert_eq!(changes(&m, |_| true).0, words(&["$Forwarded"]));
}

#[test]
fn a_fresh_listing_can_clear_the_forwarded_mark_before_arrival() {
    for cut in [false, true] {
        let mut m = Message { uid: 7, forwarded: true, categories: vec!["Header".into()], ..Default::default() };
        m.keywords.words = vec![FORWARDED.into()];
        let mut whole = SyncResult { folders: vec![FolderDelta { new: vec![m], ..Default::default() }], ..Default::default() };
        let listed = if cut { vec![MessageKeywords { uid: 7, words: vec![], cut }] } else { vec![] };
        let later = FolderDelta { flags: vec![RemoteFlags { uid: 7, ..Default::default() }], keywords: Some(listed), ..Default::default() };
        whole.absorb(SyncResult { folders: vec![later], ..Default::default() });

        let m = &mut whole.folders[0].new[0];
        let words = known_on_arrival(&m.keywords);
        arrived(m, &words, |_| None);
        assert_eq!(m.forwarded, cut);
        assert_eq!(forwarded_change(m), (vec![], vec![]));
        assert_eq!(m.categories, ["Header"]);
    }
}

#[test]
fn a_keyword_taken_off_before_arrival_takes_the_header_category_too() {
    let mut m = Message { categories: words(&["Work", "Header"]), ..Default::default() };
    m.keywords.words = words(&["work"]);
    refresh_arrival(&mut m, &[], false);

    let listed = known_on_arrival(&m.keywords);
    arrived(&mut m, &listed, unlisted);

    assert_eq!(m.categories, ["Header"]);
}

#[test]
fn the_forwarded_mark_after_a_full_list_is_not_sent_back_on_arrival() {
    let mut m = Message::default();
    m.keywords.words = (0..MAX_KEYWORDS).map(|n| format!("k{n}")).collect();
    let mut listed = m.keywords.words.clone();
    listed[MAX_KEYWORDS - 1] = FORWARDED.into();
    refresh_arrival(&mut m, &listed, true);

    let words = known_on_arrival(&m.keywords);
    arrived(&mut m, &words, unlisted);

    assert!(m.forwarded);
    assert_eq!(m.categories.len(), MAX_KEYWORDS);
    assert_eq!(forwarded_change(&m), (vec![], vec![]));
}

#[test]
fn a_list_cut_short_takes_nothing_off() {
    let mut m = message(&["Work"], &["work"]);
    take_in(&mut m, &words(&["red"]), true, unlisted);
    assert_eq!(m.categories, words(&["Work", "red"]));
    assert_eq!(changes(&m, |_| true), Default::default());
}

#[test]
fn a_full_list_cut_short_takes_nothing_off_and_sends_nothing_again() {
    let mut m = message(&["Work"], &["work"]);
    m.keywords.there_anew();
    let others: Vec<String> = (0..MAX_KEYWORDS).map(|n| format!("k{n}")).collect();
    for _ in 0..2 {
        take_in(&mut m, &others, true, unlisted);
        assert!(m.has_category("Work") && changes(&m, |_| true) == Default::default());
    }
    // It wasn't seen to be lost on the way yet: the whole list says so, and it goes up again.
    take_in(&mut m, &others, false, unlisted);
    assert_eq!(changes(&m, |_| true), (words(&["Work"]), words(&[])));
}

#[test]
fn a_category_given_before_a_move_survives_a_mailbox_that_drops_it() {
    let mut m = Message { uid: 1, folder: 1, account: 1, forwarded: true, ..message(&["Work"], &[]) };
    m.synced = Some(RemoteFlags::of(&m, 1));
    m.lies_in(2, 1, 0, None);
    // It goes up where the message was, and isn't where it is now.
    m.keywords.took(&words(&["Work", "$Forwarded"]), &[], &[]);
    take_in(&mut m, &[], false, unlisted);
    assert_eq!((m.categories.clone(), m.forwarded), (words(&["Work"]), true));
    assert_eq!(changes(&m, |_| true).0, words(&["Work", "$Forwarded"]));
}

#[test]
fn a_move_to_another_account_forgets_its_server_and_not_the_sender() {
    let mut m = Message { uid: 1, folder: 1, account: 1, ..message(&["Sale"], &[]) };
    arrived(&mut m, &words(&["red"]), unlisted);
    m.categories.push("Home".into());
    m.keywords.took(&[], &[], &words(&["Home"]));
    m.lies_in(2, 2, 0, None);
    // What the first server had, and what it refused, are asked of the other.
    assert_eq!(changes(&m, |_| true), (words(&["red", "Home"]), words(&[])));
    take_in(&mut m, &[], false, unlisted);
    assert_eq!((m.categories.len(), changes(&m, |_| true).0), (3, words(&["red", "Home"])));
    m.keywords.ask_again("sale");
    assert!(changes(&m, |_| true).0.contains(&"Sale".to_string()));
}

#[test]
fn what_was_not_seen_to_be_kept_is_not_let_go() {
    let mut m = message(&["Work"], &[]);
    m.keywords.took(&words(&["Work"]), &[], &[]);
    assert!(!only_here(&m, |_| true));
    m.keywords.there_anew();
    assert!(only_here(&m, |_| true));
    take_in(&mut m, &words(&["work"]), false, unlisted);
    assert!(!only_here(&m, |_| true));
    // One its sender wrote comes down again with it, and is no reason to keep it.
    m = message(&["Sale"], &[]);
    m.keywords.came_with = words(&["Sale"]);
    assert!(!only_here(&m, |_| true));
}

#[test]
fn a_keyword_lost_in_a_move_goes_up_again() {
    let mut m = message(&["Work"], &["work", "old"]);
    m.keywords.moved = true;
    take_in(&mut m, &words(&["old"]), false, unlisted);
    assert_eq!(m.categories, words(&["Work"]));
    assert_eq!(changes(&m, |_| true), (words(&["Work"]), words(&["old"])), "and one taken off meanwhile still goes");
    take_in(&mut m, &words(&["work"]), false, unlisted);
    take_in(&mut m, &[], false, unlisted);
    assert!(m.categories.is_empty(), "from then on, one gone there goes here");
}

#[test]
fn categories_a_message_came_with_are_not_sent() {
    let mut m = message(&["Sale", "Work"], &[]);
    arrived(&mut m, &words(&["work", "red"]), unlisted);
    assert_eq!(m.categories, words(&["Sale", "Work", "red"]));
    assert_eq!(changes(&m, |_| true), Default::default());
    // However many it came with.
    let mut names: Vec<String> = (0..499).map(|n| format!("filler {n}")).collect();
    names.push("Red category".into());
    let mut m = Message { categories: names, ..Default::default() };
    arrived(&mut m, &[], unlisted);
    assert_eq!(changes(&m, |_| true), Default::default());
}

/// A category its sender wrote that no keyword can hold (`Junk`, or a long name) is the sender's all
/// the same: it stays in a copy put on a server, and isn't sent once it has a name that can be.
#[test]
fn a_senders_category_without_a_keyword_is_still_the_senders() {
    let long = "\u{65e5}".repeat(40);
    for name in ["Junk", "Forwarded", long.as_str()] {
        assert_eq!(keyword_of(name), None);
        let mut m = message(&[name], &[]);
        arrived(&mut m, &[], unlisted);
        m.keywords.tidy();
        m.categories.push("Private".into());
        let mut copy = m.clone();
        drop_the_owners(&mut copy);
        assert_eq!(copy.categories, words(&[name]));
        m.categories[0] = "Offers".into();
        m.keywords.renamed(name, "Offers");
        assert_eq!(changes(&m, |_| true).0, words(&["Private"]), "{name}");
        // And from one that can be to one that can't, and back.
        m.keywords.renamed("Offers", name);
        m.keywords.renamed(name, "Sale");
        m.categories[0] = "Sale".into();
        assert_eq!(changes(&m, |_| true).0, words(&["Private"]), "{name}");
        // The owner gives it that category: it goes.
        m.keywords.ask_again("sale");
        assert_eq!(changes(&m, |_| true).0, words(&["Sale", "Private"]), "{name}");
    }
    // However its header has it: longer than a list would, or with a tab in it.
    for name in ["a".repeat(125), "a\tb".into(), "\u{65e5}".repeat(4000)] {
        let mut m = message(&[&name], &[]);
        arrived(&mut m, &[], unlisted);
        assert_eq!(changes(&m, |_| true), Default::default());
        drop_the_owners(&mut m);
        assert_eq!(m.categories, [name]);
    }
}

#[test]
fn flags_that_say_nothing_are_left_out() {
    let flags = words(&["\\Seen", "$MDNSent", "Work", "WORK", "$Forwarded", "NonJunk", "a&20b"]);
    assert_eq!(known(&flags), words(&["Work", "$Forwarded", "a&20b"]));
    let many: Vec<String> = (0..500).map(|n| format!("k{n}")).collect();
    assert_eq!(known(&many).len(), MAX_KEYWORDS);
}

#[test]
fn a_file_with_anything_in_it_is_tidied() {
    let mut k = ServerKeywords {
        words: vec!["x\r\nA1 LOGOUT".into(), "ok".into(), "y".repeat(10_000)],
        kept_here: vec!["a b".into(); 100],
        ..Default::default()
    };
    k.words.extend((0..5000).map(|n| format!("k{n}")));
    k.came_with = k.words.clone();
    assert!(!k.is_tidy());
    k.tidy();
    assert!(k.is_tidy());
    assert_eq!((k.words.len(), k.words[0].as_str(), k.kept_here.len(), k.came_with.len()), (1000, "ok", 0, 1000));
}

/// A sender's `Keywords:` header can bring 500 names, and a pile of such messages is looked at in
/// every listing and every request: each costs what its names cost, not each name against each.
#[test]
fn many_names_cost_what_each_costs_and_not_each_against_each() {
    let names: Vec<String> = (0..500).map(|n| format!("filler number {n}")).collect();
    let mut m = Message { categories: names.clone(), ..Default::default() };
    arrived(&mut m, &words(&["work"]), unlisted);
    let lists: Vec<Vec<String>> = (0..2).map(|k| (0..MAX_KEYWORDS).map(|n| format!("k{k}.{n}")).collect()).collect();
    let t = std::time::Instant::now();
    for n in 0..200 {
        assert!(as_known(&m, &words(&["work"])));
        assert_eq!(changes(&m, |_| true), Default::default());
        assert!(!only_here(&m, |_| true));
        let mut other = m.clone();
        // (A server that says something else each time.)
        for k in 0..2 {
            assert!(take_in(&mut other, &lists[(n + k) % 2], false, unlisted));
        }
        assert_eq!((other.categories.len(), other.keywords.came_with.len()), (500 + MAX_KEYWORDS, 500));
    }
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
}

proptest! {
    /// Any name reads back as it was, and what is sent is one word that ends no list or line.
    #[test]
    fn any_name_survives_the_round(name in "\\PC{0,60}") {
        if let Some(word) = keyword_of(&name) {
            let fits = word.len() <= MAX_KEYWORD && word.bytes().all(|b| b.is_ascii_graphic() && !b"(){%*\"\\]".contains(&b));
            prop_assert!(fits, "a keyword as the protocol has them");
            prop_assert_eq!(category_of(&word), crate::remote::category_name(&name));
            let lower = category_of(&word.to_ascii_lowercase());
            prop_assert_eq!(lower.map(|n| n.to_ascii_lowercase()), category_of(&word).map(|n| n.to_ascii_lowercase()));
        }
    }

    /// Whatever a server lists, twice, the message settles: nothing is left to send.
    #[test]
    fn whatever_a_server_says_settles(a in prop::collection::vec("[ -~]{0,12}|&[0-9a-f]{2}|\\PC{0,6}", 0..80), b in prop::collection::vec("[ -~]{0,12}", 0..80)) {
        let mut m = Message::default();
        for list in [&a, &b, &a] {
            take_in(&mut m, &known(list), false, unlisted);
            prop_assert_eq!(changes(&m, |_| true), Default::default());
        }
    }
}

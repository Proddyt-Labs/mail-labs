// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::*;

#[test]
fn a_name_ending_in_a_quote_survives_the_round_trip() {
    for name in ["Ada \"Countess\"", "Bob \"Bobby\""] {
        let list = vec![Address::new(name, "ada@example.org")];
        assert_eq!(Address::parse_list(&format_list(&list)), list, "{name}");
    }
}

/// A name written back quoted, with a quote, a backslash, a comma or a semicolon in it, reads back
/// as the same one name (#1262).
#[test]
fn a_name_written_back_quoted_reads_back_the_same() {
    for typed in ["O\"Brien, Pat", "Smith, John", "Doe; Jane", "back\\slash, too", "\"", "plain"] {
        let line = Address::new("", typed).quoted();
        assert_eq!(Address::parse_list(&line), [Address::new("", typed)], "{line}");
        let twice = format!("{line}; {}", Address::new("", typed).quoted());
        assert_eq!(Address::parse_list(&twice).len(), 2, "{twice}");
    }
    assert_eq!(Address::parse("\"O\\\"Brien, Pat\""), Some(Address::new("", "O\"Brien, Pat")));
    assert_eq!(Address::parse("\"a@example.org\""), Some(Address::new("", "a@example.org")));
}

#[test]
fn a_name_shown_is_cleaned_and_one_that_shows_nothing_gives_way_to_the_address() {
    let who = |name: &str, email: &str| Address { name: name.into(), email: email.into() };
    // (#454) One line, without what shows nothing, cut with an ellipsis.
    assert_eq!(who("Dana\nLevi\u{200b}", "dana@example.org").shown_name(200), "Dana Levi");
    assert_eq!(who("Dana Levi", "dana@example.org").shown_name(5), "Dana…");
    // A name of nothing that shows is none: the address is shown instead.
    assert_eq!(who("\u{200b}\u{202e}\u{3164} ", "billing@pay.example").shown_name(200), "billing@pay.example");
    assert_eq!(who("", "billing@pay.example").shown_name(200), "billing@pay.example");
    assert_eq!(who("\u{200b}", "\u{202e}").shown_name(200), "");
    // The address keeps its spaces, which inside quotes are part of it; what shows nothing goes,
    // and a line break or a tab is a space.
    assert_eq!(who("", "\"a  b\"@example.org").shown_name(254), "\"a  b\"@example.org");
    assert_eq!(who("\u{200b}", " \"a\u{202e}\t b\"@exa\u{200b}mple.org\n").shown_name(254), "\"a  b\"@example.org");
    assert_eq!(who("", "\u{200b} \u{3164}\n").shown_name(200), "");
    assert_eq!(who("", "\u{2800}\u{fe0f} \u{fe0f}").shown_name(200), "");
    // An address whose first letter is written with an accent after it is all there.
    assert_eq!(who("", "e\u{301}lise@example.org").shown_name(254), "e\u{301}lise@example.org");
    assert_eq!(who("", "\u{1f1e9}\u{1f1ea}@example.org").shown_name(254), "\u{1f1e9}\u{1f1ea}@example.org");
    assert_eq!(who("", "billing@pay.example").shown_name(5), "bill…");
    assert_eq!(who("", "billing@pay.example").shown_name(0), "");
    // It is cut where a letter ends: a letter goes with its accent written after it.
    assert_eq!(who("", "ce\u{301}line@example.org").shown_name(3), "c…");
    assert_eq!(who("", "ce\u{301}line@example.org").shown_name(4), "ce\u{301}…");
    assert_eq!(who("", "e\u{301}@example.org").shown_name(2), "…");
}

/// A person beside an address, as names are shown (#454): the name one line, without what shows
/// nothing, and quoted when it needs it; the address alone when the name shows nothing.
#[test]
fn a_name_beside_its_address_is_shown_cleaned() {
    let who = |name: &str, email: &str| Address { name: name.into(), email: email.into() };
    assert_eq!(who("Dana\nLevi\u{200b}", "dana@example.org").shown_full(200), "Dana Levi <dana@example.org>");
    assert_eq!(who("Levi,\r\nDana", "dana@example.org").shown_full(200), "\"Levi, Dana\" <dana@example.org>");
    assert_eq!(who("\u{200b}\u{202e} ", "billing@pay.example").shown_full(200), "billing@pay.example");
    assert_eq!(who("Dana Levi", "dana@example.org").shown_full(4), "\"Dan…\" <dana@example.org>");
    // What is written back reads back as the same person, the name as shown.
    let line = who("Levi,\nDana\u{202e}", "dana@example.org").shown_full(200);
    assert_eq!(Address::parse_list(&line), [Address::new("Levi, Dana", "dana@example.org")]);

    let list = [who("Ann\u{200b}", "ann@example.org"), who("\u{200b}", ""), who("Bo\nRay", "bo@example.org"), who("", "cy@example.org")];
    assert_eq!(shown_list_capped(&list, 10, 200), ("Ann <ann@example.org>; Bo Ray <bo@example.org>; cy@example.org".to_string(), 0));
    assert_eq!(shown_list_capped(&list, 1, 200), ("Ann <ann@example.org>".to_string(), 3));

    // Nobody on the whole list shows anything: no names and no count. Somebody past the first
    // ones who does is counted.
    let mut blank = vec![who("\u{200b}", ""); 101];
    assert_eq!(shown_list_capped(&blank, 100, 200), (String::new(), 0));
    blank.push(who("", "dee@example.org"));
    assert_eq!(shown_list_capped(&blank, 100, 200), (String::new(), 2));
}

#[test]
fn a_contact_s_first_and_last_name_are_cut_once_as_one_name() {
    let who = |first: &str, middle: &str, last: &str| crate::Contact {
        first: first.into(),
        middle: middle.into(),
        last: last.into(),
        ..Default::default()
    };
    // One ellipsis, where a letter ends, however long the first name is.
    assert_eq!(who("ce\u{301}line", "", "Dion").shown_name(3), "c…");
    assert_eq!(who(&"N".repeat(300), "", "Dion").shown_name(200), format!("{}…", "N".repeat(199)));
    assert_eq!(who("Ada", "", "Lovelace").shown_name(8), "Ada Lov…");
    // A part that shows nothing leaves no space behind.
    assert_eq!(who(" Ada\n", "\u{200b}", "Love\u{200b}lace").shown_name(200), "Ada Lovelace");
    assert_eq!(who("\u{200b}", "", "Lovelace").shown_name(200), "Lovelace");
    assert_eq!(who("\u{200b}", " ", "\u{202e}").shown_name(200), "");
}

#[test]
fn a_written_list_reads_back_as_it_was() {
    let l = vec![
        Address::new("Team\\", "a@example.org"),
        Address::new("DOMAIN\\ada", "ada@example.org"),
        Address::new("Ada \"the\\\" L", "l@example.org"),
        Address::new("", "\"last,first\"@example.org"),
        Address::new("Last", "\"last;first\"@example.org"),
        Address::new("", "bob@example.org"),
    ];
    assert_eq!(Address::parse_list(&format_list(&l)), l, "{}", format_list(&l));
    // Typed by hand, a `\` in a name is the name's own.
    assert_eq!(Address::parse("\"DOMAIN\\ada\" <ada@example.org>"), Some(Address::new("DOMAIN\\ada", "ada@example.org")));
    assert_eq!(Address::parse("\"ada@example.org"), Some(Address::new("", "ada@example.org")));
}

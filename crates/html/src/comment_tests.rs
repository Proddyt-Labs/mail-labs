// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where an HTML comment ends: everywhere the comment states of the HTML Living Standard's
//! tokenizer end one (`-->`, `--!>`, the empty `<!-->` and `<!--->`, the end of the input), and
//! nowhere else. What comes after it is the message's, in the reading pane, its plain text, the
//! message-list preview and the quote of a reply.

use crate::tokenizer::{Token, Tokenizer};
use crate::{BlockKind, blocks_to_text, images, parse, preview, quotable, quote_to_text, shown_text, to_text};

/// The text the tokenizer gives for `html`, the tags left out.
fn text(html: &str) -> String {
    Tokenizer::new(html)
        .filter_map(|t| match t {
            Token::Text(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// How much of `rest`, what follows a comment's `<!--`, the comment takes: the comment states of
/// the HTML Living Standard's tokenizer (13.2.5.43 to 13.2.5.52) one character at a time.
/// `None`: it runs to the end of the input.
fn standard_comment_end(rest: &[u8]) -> Option<usize> {
    #[derive(Clone, Copy)]
    enum S {
        Start,
        StartDash,
        Comment,
        Lt,
        LtBang,
        LtBangDash,
        LtBangDashDash,
        EndDash,
        End,
        EndBang,
    }
    let mut state = S::Start;
    let mut i = 0;
    loop {
        let c = rest.get(i).copied();
        // `false`: the character is read again, in the next state.
        let (next, consumed) = match (state, c) {
            (S::Start, Some(b'-')) => (S::StartDash, true),
            (S::Start, Some(b'>')) => return Some(i + 1),
            (S::Start, _) => (S::Comment, false),
            (S::StartDash, Some(b'-')) => (S::End, true),
            (S::StartDash, Some(b'>')) => return Some(i + 1),
            (S::StartDash, None) => return None,
            (S::StartDash, _) => (S::Comment, false),
            (S::Comment, Some(b'<')) => (S::Lt, true),
            (S::Comment, Some(b'-')) => (S::EndDash, true),
            (S::Comment, None) => return None,
            (S::Comment, _) => (S::Comment, true),
            (S::Lt, Some(b'!')) => (S::LtBang, true),
            (S::Lt, Some(b'<')) => (S::Lt, true),
            (S::Lt, _) => (S::Comment, false),
            (S::LtBang, Some(b'-')) => (S::LtBangDash, true),
            (S::LtBang, _) => (S::Comment, false),
            (S::LtBangDash, Some(b'-')) => (S::LtBangDashDash, true),
            (S::LtBangDash, _) => (S::EndDash, false),
            // `>`, the end, or a nested comment: all read again in the comment end state.
            (S::LtBangDashDash, _) => (S::End, false),
            (S::EndDash, Some(b'-')) => (S::End, true),
            (S::EndDash, None) => return None,
            (S::EndDash, _) => (S::Comment, false),
            (S::End, Some(b'>')) => return Some(i + 1),
            (S::End, Some(b'!')) => (S::EndBang, true),
            (S::End, Some(b'-')) => (S::End, true),
            (S::End, None) => return None,
            (S::End, _) => (S::Comment, false),
            (S::EndBang, Some(b'-')) => (S::EndDash, true),
            (S::EndBang, Some(b'>')) => return Some(i + 1),
            (S::EndBang, None) => return None,
            (S::EndBang, _) => (S::Comment, false),
        };
        state = next;
        if consumed {
            i += 1;
        }
    }
}

#[test]
fn a_comment_ends_where_the_standard_ends_it() {
    for (html, shown) in [
        ("a<!-- x -->b", "ab"),
        // Closed with `--!>`: an error the standard forgives, ending the comment all the same.
        ("a<!-- x --!>b", "ab"),
        ("a<!----!>b", "ab"),
        ("a<!-- x ---!>b", "ab"),
        ("a<!-- x --->b", "ab"),
        ("a<!-- x --!-->b", "ab"),
        ("a<!-- x --!--!>b", "ab"),
        ("a<!-- --!> x --!>b", "a x --!>b"),
        // Empty, and closed at once.
        ("a<!-->b", "ab"),
        ("a<!--->b", "ab"),
        ("a<!---->b", "ab"),
        // A comment opened inside one ends with it.
        ("a<!-- <!-- x --!>b", "ab"),
        ("a<!-- x <!-->b", "ab"),
        ("a<!-- x <!--!>b", "ab"),
        // None of these ends it; the `-->` after them does.
        ("a<!-- x -- > y -->b", "ab"),
        ("a<!-- x --! > y -->b", "ab"),
        ("a<!-- x --!-> y -->b", "ab"),
        ("a<!-- x --!!> y -->b", "ab"),
        ("a<!-- x -!> y -->b", "ab"),
        ("a<!-- x - -> y -->b", "ab"),
        ("a<!--!> y -->b", "ab"),
        ("a<!---!> y -->b", "ab"),
        ("a<!-- x <!-> y -->b", "ab"),
        // Never ended: it runs to the end.
        ("a<!-- x --!", "a"),
        ("a<!-- x --", "a"),
        ("a<!-- x -", "a"),
        ("a<!---", "a"),
        ("a<!--", "a"),
        ("a<!--!", "a"),
        ("a<!-- b <p>c", "a"),
    ] {
        assert_eq!(text(html), shown, "{html:?}");
    }
}

#[test]
fn every_short_comment_ends_where_the_standard_ends_it() {
    // Every text of up to 7 of these after `<!--`: what follows the end the standard finds is
    // read as it would be on its own, and nothing is read when there is no end.
    const ALPHABET: &[u8] = b"-!<>x";
    let mut seen = 0usize;
    for len in 0..=7u32 {
        for mut n in 0..ALPHABET.len().pow(len) {
            let mut rest = String::new();
            for _ in 0..len {
                rest.push(char::from(ALPHABET[n % ALPHABET.len()]));
                n /= ALPHABET.len();
            }
            let html = format!("<!--{rest}");
            let after = standard_comment_end(rest.as_bytes()).map(|end| &html[4 + end..]);
            let expected: Vec<Token<'_>> = after.map(|after| Tokenizer::new(after).collect()).unwrap_or_default();
            let got: Vec<Token<'_>> = Tokenizer::new(&html).collect();
            assert_eq!(got, expected, "{html:?}");
            seen += 1;
        }
    }
    assert_eq!(seen, 97_656);
}

#[test]
fn many_comments_closed_with_a_bang_are_read_in_one_pass() {
    let html = "<!-- x --!>y".repeat(100_000);
    assert_eq!(Tokenizer::new(&html).count(), 100_000);
    let html = "<!-- x -->y".repeat(100_000);
    assert_eq!(Tokenizer::new(&html).count(), 100_000);
    // One comment, never closed, full of near-ends.
    for s in ["<!-- --!".repeat(50_000), format!("<!--{}", "--!-".repeat(100_000)), format!("<!--{}", "-".repeat(300_000))] {
        assert_eq!(Tokenizer::new(&s).count(), 0);
    }
}

#[test]
fn the_rest_of_the_message_is_read_after_a_comment_closed_with_a_bang() {
    let html = "<p>Hello</p><!-- header end --!><p>Your order has shipped.</p><p>Thanks</p>";
    // The same message without the comment.
    let plain = "<p>Hello</p><p>Your order has shipped.</p><p>Thanks</p>";
    // The reading pane.
    assert!(blocks_to_text(&parse(plain)).contains("Thanks"));
    assert_eq!(blocks_to_text(&parse(html)), blocks_to_text(&parse(plain)));
    // Its plain text (search, a reply in plain text).
    assert_eq!(to_text(html), to_text(plain));
    assert_eq!(quote_to_text(html), quote_to_text(plain));
    // What search, rules and agents read.
    let said = |html: &str| shown_text(Some(html), "", true, |_| None).into_owned();
    assert!(said(plain).contains("Thanks"));
    assert_eq!(said(html), said(plain));
    // The message list's line.
    assert!(preview(plain, 200).contains("Thanks"));
    assert_eq!(preview(html, 200), preview(plain, 200));
    // The original quoted in a reply or a forward.
    assert!(quotable(plain).contains("Thanks"));
    assert_eq!(quotable(html), quotable(plain));
    // A picture after it is drawn.
    let html = "<p>a</p><!-- c --!><img src=\"cid:logo@a.example\" width=40 height=40>";
    let blocks = parse(html);
    let drawn: Vec<&str> = images(&blocks)
        .into_iter()
        .filter_map(|b| match &b.kind {
            BlockKind::Image { src, .. } => Some(src.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(drawn, ["cid:logo@a.example"]);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Superscript and subscript: how far text is raised or lowered, and that its words stay words.

use crate::{Block, BlockKind, MAX_RISE, Span, parse, parse_text, preview, quotable, quote_to_text, to_text};

/// The text, rise and size of every span of a message.
fn spans(html: &str) -> Vec<(String, i8, Option<u8>)> {
    parse(html).iter().flat_map(|b| &b.spans).map(|s| (s.text.clone(), s.rise, s.size)).collect()
}

fn rise(html: &str) -> i8 {
    parse(html).iter().flat_map(|b| &b.spans).last().map_or(0, |s| s.rise)
}

#[test]
fn sup_and_sub_are_raised_and_lowered_and_smaller() {
    assert_eq!(spans("the 5<sup>th</sup> of"), [("the 5".into(), 0, None), ("th".into(), 33, Some(10)), (" of".into(), 0, None)]);
    assert_eq!(spans("H<sub>2</sub>O"), [("H".into(), 0, None), ("2".into(), -20, Some(10)), ("O".into(), 0, None)]);
    // Smaller than the text it stands in, a heading's too, whose size the message doesn't give.
    assert_eq!(spans("<div style='font-size:30px'>5<sup>th</sup></div>")[1].2, Some(21));
    assert_eq!(spans("<h1>5<sup>th</sup></h1>")[1], ("th".into(), 33, Some(14)));
    // A size of its own is kept.
    assert_eq!(spans("5<sup style='font-size:18px'>th</sup>")[1], ("th".into(), 33, Some(18)));
}

#[test]
fn a_style_raises_and_lowers_text() {
    let styled = |value: &str| rise(&format!("x<span style='vertical-align:{value}'>y</span>"));
    assert_eq!(styled("super"), 33);
    assert_eq!(styled("SUB !important"), -20);
    // A length is a share of the size of the text round it; a share is one of its line.
    assert_eq!(rise("<div style='font-size:20px'>x<span style='vertical-align:4px'>y</span></div>"), 20);
    assert_eq!(styled("-0.25em"), -25);
    assert_eq!(styled("50%"), 60);
    // Alone, it changes no size (as in a browser).
    assert_eq!(spans("x<span style='vertical-align:super'>y</span>")[1].2, None);
    // From the message's style sheet as from the element.
    assert_eq!(rise("<style>.up{vertical-align:super}</style>x<span class='up'>y</span>"), 33);
    // What says nothing of the kind raises nothing.
    for value in ["baseline", "middle", "top", "text-top", "0", "0px", "4", "calc(1px)", "var(--x)", "NaNpx", ""] {
        assert_eq!(styled(value), 0, "{value:?}");
    }
    // A later word takes back an earlier one.
    assert_eq!(rise("x<span style='vertical-align:super;vertical-align:baseline'>y</span>"), 0);
    // A style sheet that puts a `<sup>` on the baseline to move it by `top` (as many do) leaves it raised.
    assert_eq!(rise("<style>sup{font-size:75%;line-height:0;position:relative;vertical-align:baseline;top:-.5em}</style>x<sup>y</sup>"), 33);
    // Its own `style` puts it on the line, unless that moves it too (a sheet made into styles).
    for (name, raised) in [("sup", 33), ("sub", -20)] {
        assert_eq!(rise(&format!("x<{name} style='vertical-align:baseline'>y</{name}>")), 0, "{name}");
        assert_eq!(rise(&format!("x<{name} style='position:relative;vertical-align:baseline;top:-.5em'>y</{name}>")), raised, "{name}");
        for (moves, on_line) in
            [("top:-.5em;bottom:auto", false), ("bottom:auto;top:-.5em", false), ("top:-.5em;top:auto", true), ("top:0;bottom:0", true)]
        {
            let there = rise(&format!("x<{name} style='vertical-align:baseline;{moves}'>y</{name}>"));
            assert_eq!(there, if on_line { 0 } else { raised }, "{name} {moves}");
        }
        // On the line, it is a share of a heading's size as before.
        let size = |style: &str| spans(&format!("<h1>5<{name} style='{style}'>th</{name}></h1>"))[1].2;
        assert_eq!(size("vertical-align:baseline"), size(""), "{name}");
        assert_eq!(
            rise(&format!("x<{name} style='vertical-align:baseline;vertical-align:{name}{}'>y</{name}>", if name == "sup" { "er" } else { "" })),
            raised,
            "{name}"
        );
    }
}

#[test]
fn a_cell_is_not_raised_by_its_vertical_align_nor_by_what_is_round_the_table() {
    fn cells(blocks: &[Block], out: &mut Vec<Span>) {
        for b in blocks {
            out.extend(b.spans.iter().cloned());
            if let BlockKind::Table(table) = &b.kind {
                table.rows.iter().flat_map(|r| &r.cells).for_each(|c| cells(&c.blocks, out));
            }
        }
    }
    let mut all = Vec::new();
    cells(&parse("<sup><table border=1><tr><td style='vertical-align:super'>a</td><td>m<sup>2</sup></td></tr></table></sup>"), &mut all);
    let rises: Vec<(&str, i8)> = all.iter().map(|s| (s.text.as_str(), s.rise)).collect();
    assert_eq!(rises, [("a", 0), ("m", 0), ("2", 33)]);
}

#[test]
fn nested_and_hostile_rises_are_bounded() {
    // The second is a share of the smaller text it stands in (10 pixels in a line of 13).
    assert_eq!(rise("a<sup>b<sup>c</sup></sup>"), 58);
    assert_eq!(rise("a<sup>b<sub>c</sub></sup>"), 18);
    assert_eq!(rise(&format!("a{}b", "<sup>".repeat(200))), MAX_RISE);
    assert_eq!(rise(&format!("a{}b", "<sub>".repeat(200))), -MAX_RISE);
    for value in ["99999px", "99999em", "99999%"] {
        assert_eq!(rise(&format!("a<span style='vertical-align:{value}'>b</span>")), MAX_RISE, "{value}");
        assert_eq!(rise(&format!("a<span style='vertical-align:-{value}'>b</span>")), -MAX_RISE, "{value}");
    }
}

/// An ordinal is one word wherever a message is read as text.
#[test]
fn the_words_stay_whole() {
    let html = "<p>Tuesday the 5<sup>th</sup>, 20 m<sup>2</sup>, H<sub>2</sub>O</p>";
    let text = "Tuesday the 5th, 20 m2, H2O";
    assert_eq!(to_text(html).trim(), text);
    assert_eq!(quote_to_text(html).trim(), text);
    assert_eq!(preview(html, 200).trim(), text);
    // And a reply quotes them raised.
    let quoted = quotable("5<sup>th</sup> <span style='vertical-align:super'>x</span>");
    assert!(quoted.contains("5<sup>th</sup>") && quoted.contains("vertical-align:super"), "{quoted}");
    assert_eq!(rise(&quoted), 33);
    assert_eq!(parse_text("5<sup>th</sup>").iter().flat_map(|b| &b.spans).map(|s| s.rise).collect::<Vec<_>>(), [0, 33]);
}

/// Spans kept before there was a rise are read as they were, and one with none is written as before.
#[test]
fn an_older_span_still_loads() {
    let plain = serde_json::to_string(&Span::plain("x")).unwrap();
    assert!(!plain.contains("rise"), "{plain}");
    assert_eq!(serde_json::from_str::<Span>(&plain).unwrap(), Span::plain("x"));
    let raised = Span { rise: 33, ..Span::plain("th") };
    assert_eq!(serde_json::from_str::<Span>(&serde_json::to_string(&raised).unwrap()).unwrap(), raised);
}

/// How far a text in raised text is raised goes by the sizes the two have, whatever raised them.
#[test]
fn a_rise_inside_another_goes_by_the_sizes_the_text_has() {
    // The same size: the inner one takes the outer one back whole.
    let back = "<p style='font-size:20px'>x<span style='vertical-align:4px'>a<span style='vertical-align:-4px'>b</span></span></p>";
    assert_eq!(spans(back), [("x".into(), 0, Some(20)), ("a".into(), 20, Some(20)), ("b".into(), 0, Some(20))]);
    // A pixel is a pixel in text that is smaller, or larger, than the line's.
    let px = |size: u8| format!("<p style='font-size:20px'>x<sup style='font-size:{size}px'>a<span style='vertical-align:2px'>b</span></sup></p>");
    assert_eq!([rise(&px(10)), rise(&px(40))], [43, 43]);
    // Text of another size alone stays on the baseline of what it is in.
    let large = "<span style='vertical-align:super'>a<span style='font-size:40px'>b</span>c</span>";
    assert_eq!(parse(large).iter().flat_map(|b| &b.spans).map(|s| s.rise).collect::<Vec<_>>(), [33, 33, 33]);
}

/// What can't be read says nothing: the declaration before it stands.
#[test]
fn an_unreadable_rise_leaves_the_one_before_it() {
    for bad in ["bogus", "4", "", "calc(1px)", "NaNpx", "1e99em"] {
        assert_eq!(rise(&format!("x<span style='vertical-align:super;vertical-align:{bad}'>y</span>")), 33, "{bad:?}");
    }
    for reset in ["baseline", "middle", "text-top", "0", "0px", "0%", "initial"] {
        assert_eq!(rise(&format!("x<span style='vertical-align:super;vertical-align:{reset}'>y</span>")), 0, "{reset:?}");
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Addresses written as ordinary text in an HTML message are links while it is read (#3259). The
//! people and addresses are invented.

use super::{Block, BlockKind, MAX_FOUND_LINKS, Span, autolink, is_safe_url, link_addresses, parse, text_blocks};

/// The blocks of `html` as the reading pane has them.
fn read(html: &str) -> Vec<Block> {
    let mut blocks = parse(html);
    link_addresses(&mut blocks);
    blocks
}

/// Every span, in reading order, looking inside tables.
fn spans(blocks: &[Block]) -> Vec<&Span> {
    let mut out = Vec::new();
    for block in blocks {
        out.extend(&block.spans);
        if let BlockKind::Table(table) = &block.kind {
            for cell in table.rows.iter().flat_map(|r| &r.cells) {
                out.extend(spans(&cell.blocks));
            }
        }
    }
    out
}

/// Each link as its text (the spans side by side that lead to one place), its address and whether
/// MailCraft made it.
fn links(blocks: &[Block]) -> Vec<(String, String, bool)> {
    let mut out: Vec<(String, String, bool)> = Vec::new();
    let mut open = false;
    for span in spans(blocks) {
        match &span.link {
            Some(url) if open && out.last().is_some_and(|(_, to, found)| **to == **url && *found == span.found) => {
                if let Some((text, ..)) = out.last_mut() {
                    text.push_str(&span.text);
                }
            }
            Some(url) => out.push((span.text.clone(), url.to_string(), span.found)),
            None => {}
        }
        open = span.link.is_some();
    }
    out
}

/// The links MailCraft made in `html`: text and address.
fn found(html: &str) -> Vec<(String, String)> {
    links(&read(html)).into_iter().filter(|(.., found)| *found).map(|(text, url, _)| (text, url)).collect()
}

fn pair(text: &str, url: &str) -> (String, String) {
    (text.to_string(), url.to_string())
}

const ADA: &str = "mailto:ada.lovelace@example.org";

#[test]
fn web_and_mail_addresses_in_the_text_are_links() {
    assert_eq!(
        found("<p>See https://example.org/notes, www.example.org or write to ada.lovelace@example.org.</p>"),
        [
            pair("https://example.org/notes", "https://example.org/notes"),
            pair("www.example.org", "https://www.example.org"),
            pair("ada.lovelace@example.org", ADA)
        ]
    );
}

/// A footnote's mark is no part of the address before it, nor is what comes after the mark.
#[test]
fn an_address_ends_where_text_is_raised_or_lowered() {
    let page = || vec![pair("https://example.org/page", "https://example.org/page")];
    assert_eq!(found("<p>https://example.org/page<sup>1</sup></p>"), page());
    assert_eq!(found("<p>https://example.org/page<sub>2</sub>/more</p>"), page());
    assert_eq!(found("<p>https://example.org/<b>page</b><sup></sup><sup>3</sup>, and</p>"), page());
    assert_eq!(found("<p>ada.lovelace@example.org<sup>1</sup></p>"), [pair("ada.lovelace@example.org", ADA)]);
    // One that is raised itself is whole.
    assert_eq!(found("<p>Notes<sup>1 https://example.org/page</sup></p>"), page());
    assert_eq!(found("<p><sup>1</sup> https://example.org/page and <sup>2</sup>, ada.lovelace@example.org</p>").len(), 2);
}

#[test]
fn every_kind_of_text_block_is_read() {
    for html in [
        "<h2>ada.lovelace@example.org</h2>",
        "<ul><li>ada.lovelace@example.org</li></ul>",
        "<blockquote><p>ada.lovelace@example.org</p></blockquote>",
        "<pre>ada.lovelace@example.org</pre>",
        "<p><code>ada.lovelace@example.org</code></p>",
        "<table border=1><tr><td>Write to</td><td>ada.lovelace@example.org</td></tr></table>",
        "<table border=1><tr><td><table border=1><tr><td>a</td><td>ada.lovelace@example.org</td></tr></table></td><td>b</td></tr></table>",
    ] {
        assert_eq!(found(html), [pair("ada.lovelace@example.org", ADA)], "{html}");
    }
}

/// An automatic reply that writes an address twice, the second in two spans of one style.
#[test]
fn an_address_in_several_spans_is_one_link() {
    let html = "<p><span style=\"font-size:11pt\">Ada Lovelace &lt;ada.lovelace@example.org&lt;mailto:</span>\
                <span style=\"font-size:11pt\">ada.lovelace</span><span style=\"font-size:11pt\">@example.org&gt;&gt;</span></p>"
        .replace("                ", "");
    let blocks = read(&html);
    assert_eq!(blocks[0].text(), "Ada Lovelace <ada.lovelace@example.org<mailto:ada.lovelace@example.org>>");
    let address = "ada.lovelace@example.org".to_string();
    assert_eq!(links(&blocks), [(address.clone(), ADA.to_string(), true), (address, ADA.to_string(), true)]);
}

/// A footnote's number stands against the address before or after it, off the line: it is no part
/// of the address. Smaller text on the line still is, and so is bold text.
#[test]
fn a_superscript_or_a_subscript_is_no_part_of_an_address() {
    let page = pair("https://example.org/page", "https://example.org/page");
    for note in ["<sup>1</sup>", "<sub>1</sub>", "<sup><b>1</b></sup>", "<b><sup>1</sup></b>"] {
        assert_eq!(found(&format!("<p>See https://example.org/page{note} for more.</p>")), std::slice::from_ref(&page), "{note}");
        assert_eq!(found(&format!("<p>See https://example.org/<b>page</b>{note}</p>")), std::slice::from_ref(&page), "{note}");
        assert_eq!(found(&format!("<p>{note}https://example.org/page</p>")), std::slice::from_ref(&page), "{note}");
        assert_eq!(found(&format!("<p>{note}ada.lovelace@example.org</p>")), [pair("ada.lovelace@example.org", ADA)], "{note}");
    }
    let whole = [pair("https://example.org/page1", "https://example.org/page1")];
    assert_eq!(found("<p>See https://example.org/<b>page</b>1</p>"), whole);
    assert_eq!(found("<p>See https://example.org/page<small>1</small></p>"), whole);
    // An address in a superscript is one.
    assert_eq!(found("<p>Ada<sup>https://example.org/<b>page</b></sup></p>"), [page]);
}

/// A link must lead where its text reads as leading. Text raised so little that nobody sees it, or
/// raised in a way the display draws on the line all the same (as large as the text beside it, or
/// with no text on the line beside it), reads as one address with what is beside it.
#[test]
fn an_address_goes_on_through_text_that_is_not_seen_to_be_raised() {
    let shop = [pair("https://shop.com", "https://shop.com")];
    let ada = [pair("ada.lovelace@example.org", ADA)];
    for (open, close) in [
        ("<span style=\"vertical-align:0.02em\">", "</span>"),
        ("<span style=\"vertical-align:-1px\">", "</span>"),
        ("<sup style=\"vertical-align:baseline;font-size:100%\">", "</sup>"),
        ("<sup style=\"vertical-align:baseline\">", "</sup>"),
        ("<sup style=\"vertical-align:1px\">", "</sup>"),
        ("<sup style=\"font-size:100%\">", "</sup>"),
        ("<sup><span style=\"font-size:18px\">", "</span></sup>"),
        ("<sub style=\"font-size:12px\">", "</sub>"),
        ("<span style=\"vertical-align:40%\">", "</span>"),
        // Other looks, as before.
        ("<span style=\"font-size:10px\">", "</span>"),
        ("<span style=\"color:#fff\">", "</span>"),
        ("<span style=\"background-color:#ff0\">", "</span>"),
        ("<span style=\"font-family:Georgia\">", "</span>"),
        ("<b><i><u>", "</u></i></b>"),
    ] {
        assert_eq!(found(&format!("<p>https://shop.co{open}m{close}</p>")), shop, "{open}");
        assert_eq!(found(&format!("<p>ada.{open}lovelace@example.org{close}</p>")), ada, "{open}");
        assert_eq!(found(&format!("<p>{open}ada.{close}lovelace@example.org</p>")), ada, "{open}");
    }
    // Nothing on the line to tell the two from.
    assert_eq!(found("<p><sup>https://shop.co</sup><sub>m</sub></p>"), shop);
    // One small step after another ends it nowhere.
    let steps: String = "op.com".chars().enumerate().map(|(n, c)| format!("<span style=\"vertical-align:{}%\">{c}</span>", 10 * (n + 1))).collect();
    assert_eq!(found(&format!("<p>https://sh{steps}</p>")), shop);
    // Nothing seen in the superscript: no address either side is all of what is read.
    assert_eq!(found("<p>https://shop.co<sup>\u{200b}</sup>m</p>"), []);
    // A footnote's mark ends one in a heading and in small print too.
    for page in ["<h1>https://example.org/page<sup>1</sup></h1>", "<p style=\"font-size:12px\">https://example.org/page<sup>1</sup></p>"] {
        assert_eq!(found(page), [pair("https://example.org/page", "https://example.org/page")], "{page}");
    }
}

#[test]
fn a_link_across_styles_leaves_each_its_own() {
    let html = "<p>to <b>ada.love</b><i>lace@exam</i><span style=\"color:#c00000;background-color:#ffff00\">ple.org</span><s>, now</s></p>";
    let (before, after) = (parse(html), read(html));
    assert_eq!(links(&after), [("ada.lovelace@example.org".to_string(), ADA.to_string(), true)]);
    // The spans are the same: no text, look or place differs, and the comma isn't in the link.
    assert_eq!(undone(&after), before);
}

#[test]
fn code_and_preformatted_text_keep_their_look() {
    let blocks = read("<pre>  mail  ada.lovelace@example.org\n\thttps://example.org/a  </pre>");
    assert_eq!(blocks[0].kind, BlockKind::Preformatted);
    assert_eq!(blocks[0].text(), parse("<pre>  mail  ada.lovelace@example.org\n\thttps://example.org/a  </pre>")[0].text());
    let blocks = read("<p><code>get https://example.org/a</code></p>");
    assert!(blocks[0].spans.iter().all(|s| s.code && !s.underline && s.color.is_none()));
    assert_eq!(links(&blocks).len(), 1);
}

#[test]
fn the_senders_own_links_stay_as_they_are() {
    // The text of a link that names an address, its own or another; a link that MailCraft doesn't
    // follow is no link, and its text is text like any other.
    for html in [
        "<p><a href=\"https://parcel.example/x\">https://example.org/</a></p>",
        "<p>Go to <a href=\"https://example.org/\">https://example.org/</a> now</p>",
        "<p><a href=\"mailto:ada.lovelace@example.org\">ada.lovelace@example.org</a></p>",
        "<p><a href=\"https://parcel.example/x\"><b>https://</b>example<i>.org</i></a></p>",
    ] {
        assert_eq!(read(html), parse(html), "{html}");
        assert!(!links(&parse(html)).is_empty(), "{html}");
    }
    assert_eq!(found("<p><a href=\"javascript:alert(1)\">https://example.org/a</a></p>"), [pair("https://example.org/a", "https://example.org/a")]);
}

#[test]
fn an_address_that_runs_into_a_senders_link_is_left_alone() {
    for html in [
        // What is read is one address, part of which leads elsewhere.
        "<p>https://bank.example/<a href=\"https://parcel.example/x\">account</a></p>",
        "<p><a href=\"https://parcel.example/x\">https://ba</a>nk.example/account</p>",
        "<p>https://ba<a href=\"https://parcel.example/x\">nk.exam</a>ple/account</p>",
        "<p>ada.lovelace@example.co<a href=\"https://parcel.example/x\">m</a></p>",
        "<p>ada.lovelace@example<a href=\"https://parcel.example/x\">.org.uk</a></p>",
        "<p>ada.lovelace@example.org<a href=\"https://parcel.example/x\">.uk</a></p>",
        "<p><a href=\"https://parcel.example/x\">ada.</a>lovelace@example.org</p>",
        "<p><a href=\"https://parcel.example/x\">www.</a>example.org and <a href=\"https://parcel.example/x\">ada</a>@example.org</p>",
    ] {
        assert_eq!(read(html), parse(html), "{html}");
    }
    // One that only stands near a link is a link.
    assert_eq!(
        found("<p><a href=\"https://parcel.example/x\">Ada</a> (ada.lovelace@example.org), <a href=\"https://parcel.example/x\">more</a></p>"),
        [pair("ada.lovelace@example.org", ADA)]
    );
}

#[test]
fn an_address_never_crosses_a_break_a_picture_a_block_or_a_cell() {
    for html in [
        "<p>ada.lovelace@<br>example.org</p>",
        "<p>ada.lovelace@<img src=\"cid:a@example.org\" width=20 height=20>example.org</p>",
        "<p>ada.lovelace@</p><p>example.org</p>",
        "<div>ada.lovelace@</div><div>example.org</div>",
        "<ul><li>ada.lovelace@</li><li>example.org</li></ul>",
        "<table border=1><tr><td>ada.lovelace@</td><td>example.org</td></tr></table>",
        "<table border=1><tr><td>ada.lovelace</td></tr><tr><td>@example.org</td></tr></table>",
    ] {
        assert!(found(html).is_empty(), "{html}");
    }
    // A web address ends where the line does.
    assert_eq!(found("<p>https://example.org/a<br>b</p>"), [pair("https://example.org/a", "https://example.org/a")]);
}

#[test]
fn a_pictures_description_is_not_read() {
    let html = "<img src=\"cid:a@example.org\" width=20 height=20 alt=\"ada.lovelace@example.org\">";
    assert_eq!(read(html), parse(html));
}

#[test]
fn hidden_text_neither_shows_nor_helps() {
    for (html, links) in [
        // The address is hidden, or a part of it that what is shown can't do without.
        ("<p>Hello<span style=\"display:none\">ada.lovelace@example.org</span></p>", vec![]),
        ("<p>ada.lovelace<span style=\"display:none\">@example.org</span> is away</p>", vec![]),
        ("<p>ada.lovelace@<span style=\"font-size:0\">example.org</span></p>", vec![]),
        ("<table border=1><tr><td>a</td><td style=\"visibility:hidden\">ada.lovelace@example.org</td></tr></table>", vec![]),
        // What is shown is what the link goes to, not what is hidden in it.
        (
            "<p>ada.lovelace@example.co<span style=\"display:none\"> , </span>m</p>",
            vec![pair("ada.lovelace@example.com", "mailto:ada.lovelace@example.com")],
        ),
        ("<p>https://example.org/<span hidden>parcel</span>a</p>", vec![pair("https://example.org/a", "https://example.org/a")]),
    ] {
        let blocks = read(html);
        assert_eq!(blocks.iter().map(Block::text).collect::<Vec<_>>(), parse(html).iter().map(Block::text).collect::<Vec<_>>());
        assert_eq!(found(html), links, "{html}");
    }
}

#[test]
fn an_address_with_an_invisible_character_in_or_against_it_stays_text() {
    // Zero-width space and joiner, soft hyphen, word joiner, byte-order mark, combining grapheme
    // joiner, Hangul filler, variation selector, right-to-left mark.
    for c in ['\u{200b}', '\u{200d}', '\u{ad}', '\u{2060}', '\u{feff}', '\u{34f}', '\u{3164}', '\u{fe0f}', '\u{200f}'] {
        for text in [
            format!("ada.lovelace@example.co{c}m"),
            format!("ada.lovelace@example.co{c}{c}.uk"),
            format!("grace{c}ada.lovelace@example.org"),
            format!("https://bank{c}.example/"),
            format!("https://bank.example{c}/account"),
            format!("https://bank.example/a{c}ccount"),
        ] {
            assert!(found(&format!("<p>{text}</p>")).is_empty(), "{text:?}");
        }
        // With white space on its other side it parts nothing (mail in Hebrew and Arabic has marks there).
        assert_eq!(found(&format!("<p>to {c}ada.lovelace@example.org{c} now</p>")), [pair("ada.lovelace@example.org", ADA)], "{c:?}");
    }
}

#[test]
fn text_turned_round_has_no_links_made_in_it() {
    for c in ['\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'] {
        let html = format!("<p>https://example.org/a then {c}<b>gro.elpmaxe@ada.org</b> and https://example.org/b</p><p>www.example.org</p>");
        // Before it, and in the next paragraph, the text reads as it is written.
        assert_eq!(
            found(&html),
            [pair("https://example.org/a", "https://example.org/a"), pair("www.example.org", "https://www.example.org")],
            "{c:?}"
        );
    }
}

#[test]
fn only_what_the_safety_check_accepts_is_a_link() {
    for text in ["javascript:alert(1)", "file:///etc/passwd", "ftp://example.org", "https://", "www.a@.", "example.org", "\\\\server\\share", "ada@"]
    {
        assert!(found(&format!("<p>{text}</p>")).is_empty(), "{text}");
    }
}

/// The same words give the same links in an HTML message and in a plain-text one.
#[test]
fn a_message_of_html_links_what_a_plain_one_does() {
    let text = "See (https://example.org/a_(b)). Or www.example.org; ada@example.org, HTTP://EXAMPLE.ORG/x?y=1#z! No: a@b, http://.";
    let plain: Vec<_> = links(&text_blocks(text)).into_iter().map(|(text, url, _)| (text, url)).collect();
    assert_eq!(plain.len(), 4);
    assert_eq!(found(&format!("<p>{text}</p>")), plain);
}

#[test]
fn the_number_of_links_is_bounded() {
    let html = format!("<p>{}</p><p>https://example.org/last</p>", "a@example.org ".repeat(MAX_FOUND_LINKS + 50));
    let mut blocks = parse(&html);
    let before: Vec<usize> = blocks.iter().map(|b| b.spans.len()).collect();
    let added = link_addresses(&mut blocks);
    assert_eq!(blocks.iter().flat_map(|b| &b.spans).filter(|s| s.found).count(), MAX_FOUND_LINKS);
    // How many spans more there are than before.
    assert_eq!(blocks.iter().map(|b| b.spans.len()).sum::<usize>(), before.iter().sum::<usize>() + added);
    assert!(blocks[1].spans.iter().all(|s| s.link.is_none()));
}

/// An address that every letter gives another look names itself once a letter: what that repeats
/// stays a small multiple of the text.
#[test]
fn an_address_in_very_many_spans_does_not_multiply() {
    let address = format!("https://example.org/{}", "ab".repeat(1_000));
    let cut: String = address.chars().enumerate().map(|(i, c)| if i % 2 == 0 { format!("<b>{c}</b>") } else { c.to_string() }).collect();
    let html = format!("<p>{}</p>", format!("{cut} ").repeat(40));
    let mut blocks = parse(&html);
    link_addresses(&mut blocks);
    let repeated: usize = blocks[0].spans.iter().filter_map(|s| s.link.as_deref()).map(str::len).sum();
    assert!(repeated <= 2 * html.len() + 16 * 1024, "{repeated} from {}", html.len());
    // An ordinary address after them is still a link.
    assert_eq!(found(&format!("{html}<p>ada.lovelace@example.org</p>")).last(), Some(&pair("ada.lovelace@example.org", ADA)));
}

/// What `blocks` holds with the found links taken out again and the spans they cut joined.
fn undone(blocks: &[Block]) -> Vec<Block> {
    blocks
        .iter()
        .cloned()
        .map(|mut block| {
            if let BlockKind::Table(table) = &mut block.kind {
                for cell in table.rows.iter_mut().flat_map(|r| &mut r.cells) {
                    cell.blocks = undone(&cell.blocks);
                }
            }
            let mut spans: Vec<Span> = Vec::new();
            for mut span in std::mem::take(&mut block.spans) {
                if span.found {
                    (span.link, span.found) = (None, false);
                }
                span.cut = false;
                match spans.last_mut().filter(|last| Span { text: String::new(), ..(**last).clone() } == Span { text: String::new(), ..span.clone() })
                {
                    Some(last) => last.text.push_str(&span.text),
                    None => spans.push(span),
                }
            }
            block.spans = spans;
            block
        })
        .collect()
}

proptest::proptest! {
    /// Whatever the message, linking changes nothing but links: the text, its look and the
    /// sender's own links are what they were, and what is new is safe and leads where it says.
    #[test]
    fn linking_changes_nothing_else(
        s in "(<(/)?(p|b|i|a|br|span|pre|code|td|tr|table|div|img|li)( (href|style|src|alt)=\"(https://e\\.example/|cid:x|color:red|display:none|font-size:0|a@b\\.example)\")?>|https?://|www\\.|a|b\\.example|@|e\\.org|/|[ ,.<>()\n]|\u{200b}|\u{202e}|\u{2069}|\u{34f}|é){0,60}"
    ) {
        let before = parse(&s);
        let mut after = before.clone();
        let added = link_addresses(&mut after);
        proptest::prop_assert_eq!(undone(&after), undone(&before));
        proptest::prop_assert_eq!(spans(&after).len(), spans(&before).len() + added);
        // The parts of a span that was cut, joined, are the spans there were.
        let mut whole: Vec<String> = Vec::new();
        for span in spans(&after) {
            match whole.last_mut().filter(|_| span.cut) {
                Some(last) => last.push_str(&span.text),
                None => whole.push(span.text.clone()),
            }
        }
        proptest::prop_assert_eq!(whole, spans(&before).iter().map(|s| s.text.clone()).collect::<Vec<_>>());
        for span in spans(&after) {
            proptest::prop_assert!(!span.text.is_empty());
            proptest::prop_assert!(!span.found || span.link.as_deref().is_some_and(is_safe_url));
        }
        for (text, url, _) in links(&after).into_iter().filter(|(.., found)| *found) {
            // (Several side by side with one address, in paragraphs of their own, read as one here:
            // each says the address, with its `https://` or without.)
            let says = url.strip_prefix("mailto:").unwrap_or(&url);
            let bare = says.strip_prefix("https://").unwrap_or(says);
            proptest::prop_assert!(!bare.is_empty(), "{text:?} goes to {url:?}");
            let mut rest = text.as_str();
            while let Some(next) = rest.strip_prefix(says).or_else(|| rest.strip_prefix(bare)) {
                rest = next;
            }
            proptest::prop_assert!(rest.is_empty(), "{text:?} goes to {url:?}");
        }
        // Done again, nothing more is found.
        let once = after.clone();
        proptest::prop_assert_eq!(link_addresses(&mut after), 0);
        proptest::prop_assert_eq!(after, once);
    }

    /// A paragraph of nothing but text has the links a plain-text message has.
    #[test]
    fn plain_words_link_as_plain_text_does(s in "[a-c@.:/hw (),é-]{0,60}") {
        let mut blocks = vec![Block::new(BlockKind::Paragraph, vec![Span::plain(s.clone())])];
        link_addresses(&mut blocks);
        let ours: Vec<Span> = blocks[0].spans.iter().map(|s| Span { found: false, cut: false, ..s.clone() }).filter(|s| !s.text.is_empty()).collect();
        proptest::prop_assert_eq!(ours, autolink(&s));
    }
}

/// A mail address whose name reads like an escape (`%41` is an `A`) leads to that very address:
/// its percent sign is written as one, in both kinds of message.
#[test]
fn a_percent_sign_in_a_mail_address_stays_itself() {
    let (address, url) = ("ada%41b%@example.org", "mailto:ada%2541b%25@example.org");
    assert_eq!(found(&format!("<p>to {address}</p>")), [pair(address, url)]);
    assert_eq!(links(&text_blocks(&format!("to {address}"))), [(address.to_string(), url.to_string(), false)]);
    // The text still says where the link goes, so it isn't said twice.
    assert_eq!(super::to_text(&super::from_text(address)), address);
    // A web address is as it is written.
    assert_eq!(found("<p>https://example.org/a%41</p>"), [pair("https://example.org/a%41", "https://example.org/a%41")]);
}

/// The mail addresses made into links in `text`, as an HTML message and as a plain-text one
/// (which must agree), without their `mailto:`.
fn mail(text: &str) -> Vec<(String, String)> {
    let html = found(&format!("<p>{}</p>", super::escape(text)));
    let plain: Vec<_> = links(&text_blocks(text)).into_iter().map(|(text, url, _)| (text, url)).collect();
    assert_eq!(html, plain, "{text}");
    html.into_iter().map(|(text, url)| (text, url.strip_prefix("mailto:").unwrap_or(&url).to_string())).collect()
}

/// A name may have more in it than letters, digits and dots: its address is linked whole, never
/// from the last such character on, which is somebody else's.
#[test]
fn a_name_with_other_characters_in_it_is_linked_whole() {
    for (address, to) in [
        ("o'brien@example.org", "o'brien@example.org"),
        ("a!!b@example.org", "a!!b@example.org"),
        ("Pat.O'Brien-Lind+mail@example.org", "Pat.O'Brien-Lind+mail@example.org"),
        ("r&d@example.org", "r%26d@example.org"),
        ("c#dev@example.org", "c%23dev@example.org"),
        ("a!b@example.org", "a!b@example.org"),
        ("a$b@example.org", "a$b@example.org"),
        ("a^b@example.org", "a%5Eb@example.org"),
        ("a~b@example.org", "a~b@example.org"),
        ("rock'n'roll@example.org", "rock'n'roll@example.org"),
        ("_o'brien@example.org", "_o'brien@example.org"),
    ] {
        for text in [address.to_string(), format!("to {address}, now"), format!("<{address}>"), format!("'{address}'"), format!("{address}'s mail")] {
            assert_eq!(mail(&text), [pair(address, to)], "{text}");
        }
        assert_eq!(super::to_text(&super::from_text(address)), address);
    }
    assert_eq!(mail("a!!b@example.org!"), [pair("a!!b@example.org", "a!!b@example.org")]);
    assert_eq!(found("<p>to o'<b>brien</b>@example.org</p>"), [pair("o'brien@example.org", "mailto:o'brien@example.org")]);
}

/// What only stands around an address, or before it, is no part of it.
#[test]
fn quotes_and_marks_around_an_address_are_not_in_it() {
    let ada = [pair("ada@example.org", "ada@example.org")];
    for text in [
        "'ada@example.org'",
        "'ada@example.org",
        "*ada@example.org*",
        "**ada@example.org**",
        "`ada@example.org`",
        "{ada@example.org}",
        "|ada@example.org|",
        "/ada@example.org",
        "=ada@example.org",
        "~ada@example.org",
        "#ada@example.org",
        "- 'ada@example.org'",
        "to='ada@example.org'",
        "to=`ada@example.org`",
        "ada@example.org's",
        // Written without spaces between the words, as these scripts are.
        "\u{8bf7}\u{8054}\u{7cfb}ada@example.org",
        "ada@example.org\u{8bf7}",
    ] {
        assert_eq!(mail(text), ada, "{text}");
    }
    assert_eq!(mail("ada@example.org/bo@example.org"), [ada[0].clone(), pair("bo@example.org", "bo@example.org")]);
    assert_eq!(mail("'ada@example.org'&'bo@example.org'").len(), 2);
}

/// Where what stands before an address may be part of it or not, there is no link: one from there
/// on would be to somebody else.
#[test]
fn the_end_of_a_longer_address_is_no_link() {
    let long = format!("{}_ada@example.org", "a".repeat(64));
    for text in [
        "ada=example.net@example.org",
        "sales/ada@example.org",
        "a|b@example.org",
        "a?b@example.org",
        "a*b@example.org",
        "a`b@example.org",
        "a{b@example.org",
        "a}b@example.org",
        "{ada,bo}@example.org",
        "write'ada@example.org'",
        "'Ada'ada@example.org",
        "jos\u{e9}.garcia@example.org",
        "jose\u{301}.garcia@example.org",
        "jose\u{1ab0}.garcia@example.org",
        "mi\u{1c5}.garcia@example.org",
        "zo\u{eb}'s@example.org",
        "o'\u{200b}brien@example.org",
        "o''brien@example.org'",
        // Nor is the start of a longer domain.
        "ada@shop.fr\u{e9}d\u{e9}ric.example",
        "ada@a.shop.\u{e9}vian.example",
        "ada@shop.fre\u{301}.example",
        "ada@shop.fr\u{1ab0}.example",
        "ada@shop.fr\u{1c5}.example",
        long.as_str(),
    ] {
        assert_eq!(found(&format!("<p>{}</p>", super::escape(text))), [], "{text}");
    }
}

/// A letter with an accent of any of Unicode's blocks for them, or a titlecase letter, goes on with
/// the address as an accented letter does. A script without case, marks and all, does not.
#[test]
fn an_accent_or_a_titlecase_letter_goes_on_with_an_address() {
    for c in ["\u{301}", "\u{1ab0}", "\u{1dc4}", "\u{20d7}", "\u{fe26}", "\u{483}", "\u{1c5}", "\u{1f88}"] {
        assert_eq!(mail(&format!("ada@shop.fr{c}.example")), [], "{c:?}");
        assert_eq!(mail(&format!("jose{c}.garcia@example.org")), [], "{c:?}");
    }
    for before in ["\u{5199}", "\u{e17}\u{e35}\u{e48}", "\u{915}\u{93f}"] {
        assert_eq!(mail(&format!("{before}ada.lovelace@example.org")), [pair("ada.lovelace@example.org", "ada.lovelace@example.org")], "{before}");
    }
}

/// A sender's link that goes on with a domain leaves no link to a shorter one beside it.
#[test]
fn an_address_that_runs_into_a_link_is_no_link() {
    assert_eq!(found("<p>ada@shop.fr<a href=\"https://example.org/\">\u{e9}.example</a></p>"), []);
}

/// A sender's link whose text reads as an address, and whose own address is read as another, says
/// where it goes where links are written out.
#[test]
fn text_says_where_a_link_goes_when_its_text_does_not() {
    for (html, text) in [
        ("<a href=\"mailto:ada%41b@example.org\">ada%41b@example.org</a>", "ada%41b@example.org <mailto:ada%41b@example.org>"),
        ("<a href=\"mailto:ada#b@example.org\">ada#b@example.org</a>", "ada#b@example.org <mailto:ada#b@example.org>"),
        ("<a href=\"mailto:ada%2541b@example.org\">ada%41b@example.org</a>", "ada%41b@example.org"),
        ("<a href=\"mailto:o'brien@example.org\">o'brien@example.org</a>", "o'brien@example.org"),
        ("<a href=\"mailto:r&amp;d@example.org\">r&amp;d@example.org</a>", "r&d@example.org"),
        ("<a href=\"https://example.org/a%41\">https://example.org/a%41</a>", "https://example.org/a%41"),
    ] {
        assert_eq!(super::to_text(html), text);
    }
}

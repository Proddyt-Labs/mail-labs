// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message whose text goes on after a file: every text part is in the body, in order.
//!
//! The shape Exchange gives such a part (`ATT00001.htm`, a size and dates, marked `attachment`)
//! is from public descriptions of it, not checked on a real message. Synthetic mail only.
use proptest::prelude::*;

use crate::body_parts::{MAX_LAID_OUT, MAX_SEARCHED, Pieces, is_exchange_name};
use crate::{Attachment, Message, parse};

const DOCX: &str = "Content-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document; name=\"plan.docx\"\nContent-Disposition: attachment; filename=\"plan.docx\"\nContent-Transfer-Encoding: base64\n\nUEsDBA==";

/// A `multipart/<kind>` of `parts`, each its header and body.
fn multi(kind: &str, boundary: &str, parts: &[&str]) -> String {
    let parts: String = parts.iter().map(|p| format!("--{boundary}\n{p}\n")).collect();
    format!("Content-Type: multipart/{kind}; boundary={boundary}\n\n{parts}--{boundary}--\n")
}

fn read(entity: &str) -> Message {
    parse(format!("From: ada@example.org\nTo: bob@example.org\nSubject: Plans\nMIME-Version: 1.0\n{entity}").replace('\n', "\r\n").as_bytes())
}

fn html(text: &str) -> String {
    format!("Content-Type: text/html; charset=utf-8\n\n<html><head></head><body><div>{text}</div></body></html>")
}

fn plain(text: &str) -> String {
    format!("Content-Type: text/plain; charset=utf-8\n\n{text}")
}

/// A part as Exchange writes one that came without a name.
fn named(media_type: &str, name: &str, disposition: &str, body: &str) -> String {
    let disposition = match disposition {
        "" => String::new(),
        d => format!(
            "Content-Disposition: {d}; filename=\"{name}\"; size={};\n\tcreation-date=\"Mon, 28 Dec 2026 09:00:00 GMT\";\n\tmodification-date=\"Mon, 28 Dec 2026 09:00:00 GMT\"\n",
            body.len()
        ),
    };
    format!("Content-Type: {media_type}; name=\"{name}\"\nContent-Description: {name}\n{disposition}\n{body}")
}

fn names(m: &Message) -> Vec<&str> {
    m.attachments.iter().map(|a| a.name.as_str()).collect()
}

/// The words of the body as the reading pane shows it.
fn shown(m: &Message) -> String {
    let text = m.body.html.as_deref().map_or_else(|| m.body.text.clone(), mailcraft_html::to_text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn html_after_a_file_goes_on_with_the_body() {
    let m = read(&multi("mixed", "b", &[&html("First"), DOCX, &html("Second"), DOCX, &html("Third")]));
    assert_eq!(shown(&m), "First Second Third");
    assert_eq!(names(&m), ["plan.docx", "plan.docx"]);
}

#[test]
fn a_text_that_exchange_named_goes_on_with_the_body() {
    for disposition in ["attachment", "inline", ""] {
        let part = |name: &str, text: &str| named("text/html", name, disposition, &format!("<html><body><div>{text}</div></body></html>"));
        let m = read(&multi("mixed", "b", &[&html("First"), DOCX, &part("ATT00001.htm", "Second"), DOCX, &part("ATT00002.htm", "Third")]));
        assert_eq!(shown(&m), "First Second Third", "{disposition}");
        assert_eq!(m.body.text, "First\n\nSecond\n\nThird", "{disposition}");
        assert_eq!(names(&m), ["plan.docx", "plan.docx"], "{disposition}");

        // The same in plain text.
        let part = |name: &str, text: &str| named("text/plain", name, disposition, text);
        let m = read(&multi("mixed", "b", &[&plain("First"), DOCX, &part("ATT00001.txt", "Second"), DOCX, &part("ATT00002.txt", "Third")]));
        assert_eq!((m.body.text.as_str(), m.body.html.as_deref()), ("First\n\nSecond\n\nThird", None), "{disposition}");
        assert_eq!(names(&m), ["plan.docx", "plan.docx"], "{disposition}");
    }
    // After a body in two versions, as Exchange sends it.
    let both = multi("alternative", "a", &[&plain("First"), &html("First")]);
    let part = named("text/html", "ATT00001.htm", "attachment", "<html><body>Second</body></html>");
    let m = read(&multi("mixed", "b", &[&both, DOCX, &part]));
    assert_eq!((shown(&m).as_str(), m.body.text.as_str()), ("First Second", "First\n\nSecond"));
    assert_eq!(names(&m), ["plan.docx"]);
}

#[test]
fn plain_text_and_html_mixed_are_both_shown_in_their_order() {
    let m = read(&multi("mixed", "b", &[&plain("First"), DOCX, &html("Second"), DOCX, &plain("Third")]));
    assert_eq!((shown(&m).as_str(), m.body.text.as_str()), ("First Second Third", "First\n\nSecond\n\nThird"));
    let m = read(&multi("mixed", "b", &[&html("First"), DOCX, &plain("Second <b>not bold</b>"), DOCX, &html("Third")]));
    assert_eq!(shown(&m), "First Second <b>not bold</b> Third");
    // HTML with no element round it doesn't run on in the line before.
    let bare = |text: &str| format!("Content-Type: text/html\n\n{text}");
    let m = read(&multi("mixed", "b", &[&bare("First"), DOCX, &bare("Second")]));
    assert_eq!(m.body.text, "First\n\nSecond");
}

#[test]
fn a_text_file_somebody_attached_stays_a_file() {
    for (media_type, name, disposition) in [
        ("text/plain", "notes.txt", "attachment"),
        ("text/plain", "notes.txt", "inline"),
        ("text/plain", "notes.txt", ""),
        ("text/html", "page.html", "inline"),
        ("text/html", "ATTENDEES.htm", "attachment"),
        ("text/plain", "ATT0001.txt", "attachment"),
        ("text/plain", "ATT00001.htm", "attachment"),
        ("text/plain", "ATT00001-old.txt", "attachment"),
        ("text/csv", "ATT00001.csv", "attachment"),
        ("text/plain", "ATT00001.txt", "x-other"),
    ] {
        let m = read(&multi("mixed", "b", &[&plain("First"), DOCX, &named(media_type, name, disposition, "Mine")]));
        assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["plan.docx", name]), "{name} {disposition}");
        assert_eq!(m.attachments[1].data.as_slice(), b"Mine");
    }
    // Marked as a file, with no name.
    let m = read(&multi("mixed", "b", &[&plain("First"), "Content-Type: text/plain\nContent-Disposition: attachment\n\nMine"]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["attachment.txt"]));
}

#[test]
fn a_name_exchange_gives_counts_only_beside_the_text_it_goes_on_with() {
    let part = named("text/plain", "ATT00001.txt", "attachment", "Second");
    // Before any text, alone, a version of the body, beside a signature, in an attached message.
    let m = read(&multi("mixed", "b", &[&part, &plain("First")]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["ATT00001.txt"]));
    assert_eq!(names(&read(&part)), ["ATT00001.txt"]);
    let m = read(&multi("alternative", "b", &[&plain("First"), &part]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["ATT00001.txt"]));
    let m = read(&multi("signed", "b", &[&plain("First"), &part]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["ATT00001.txt"]));
    let inner = format!("Content-Type: message/rfc822\n\nSubject: Inner\n{}", multi("mixed", "i", &[&plain("Inner"), &part]));
    let m = read(&multi("mixed", "b", &[&plain("First"), &inner]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["Inner.eml"]));
    // Beside the text in another multipart than its own.
    let m = read(&multi("mixed", "b", &[&plain("First"), &multi("mixed", "i", &[DOCX, &part])]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["plan.docx", "ATT00001.txt"]));
}

#[test]
fn an_empty_part_exchange_made_is_neither_shown_nor_listed() {
    let blank = named("text/plain", "ATT00001.txt", "attachment", " \n\n");
    let line = named("text/html", "ATT00002.htm", "attachment", "<html><head><meta charset=utf-8></head><body><div><br>&nbsp;</div></body></html>");
    let m = read(&multi("mixed", "b", &[&html("First"), DOCX, &blank, &line]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("First", vec!["plan.docx"]));
    assert!(!m.body.html.unwrap().contains("<br>"));
    // One with a picture or hidden words is not empty; nor is a blank file somebody attached.
    let picture = named("text/html", "ATT00001.htm", "attachment", "<img src=\"cid:logo@example.org\">");
    let hidden = named("text/html", "ATT00002.htm", "attachment", "<p style=\"display:none\">Unseen</p>");
    let m = read(&multi("mixed", "b", &[&html("First"), &picture, &hidden, &named("text/plain", "empty.txt", "attachment", " ")]));
    assert!(m.body.html.as_deref().is_some_and(|h| h.contains("cid:logo@example.org")));
    assert_eq!((m.hidden_text.as_str(), names(&m)), ("Unseen", vec!["empty.txt"]));
}

#[test]
fn an_alternative_gives_one_version_and_the_rest_of_the_message_stays() {
    // Apple Mail: all the text in plain, or the HTML with the file between.
    let rich = multi("mixed", "m", &[&html("First"), DOCX, &html("Second")]);
    let m = read(&multi("alternative", "a", &[&plain("First\nSecond"), &rich]));
    assert_eq!((shown(&m).as_str(), m.body.text.as_str()), ("First Second", "First\nSecond"));
    // Text beside the HTML that the plain version doesn't have is in both.
    let rich = multi("mixed", "m", &[&html("First"), DOCX, &plain("A footer")]);
    let m = read(&multi("alternative", "a", &[&plain("First"), &rich]));
    assert_eq!((shown(&m).as_str(), m.body.text.as_str()), ("First A footer", "First\n\nA footer"));
    // Text before the alternative is no version of it.
    let both = multi("alternative", "a", &[&plain("Second"), &html("Second")]);
    let m = read(&multi("mixed", "b", &[&plain("First"), &both]));
    assert_eq!((shown(&m).as_str(), m.body.text.as_str()), ("First Second", "First\n\nSecond"));
    // A named text of the version that isn't shown is listed.
    let other = multi("mixed", "m", &[&plain("First"), &named("text/plain", "ATT00001.txt", "attachment", "Second")]);
    let m = read(&multi("alternative", "a", &[&other, &html("First")]));
    assert_eq!((shown(&m).as_str(), names(&m)), ("First", vec!["ATT00001.txt"]));
}

#[test]
fn a_part_the_body_cannot_show_is_listed_in_its_place() {
    // Taken in by what the part before left open, or hidden by its style sheet.
    for open in ["First<!-- not closed", "First<style>.x{display:none}</style><div class=x>", "First<textarea><!--"] {
        let first = format!("Content-Type: text/html\n\n{open}");
        let second = named("text/html", "ATT00001.htm", "attachment", "<div class=x>Second</div>");
        let m = read(&multi("mixed", "b", &[&first, DOCX, &second, DOCX]));
        let seen = shown(&m).contains("Second");
        assert!(seen || names(&m) == ["plan.docx", "ATT00001.htm", "plan.docx"], "{open}: {:?} {:?}", shown(&m), names(&m));
    }
    let m = read(&multi("mixed", "b", &["Content-Type: text/html\n\nFirst<!-- not closed", DOCX, &html("Second")]));
    assert_eq!(names(&m), ["plan.docx", "attachment.html"]);
    assert!(String::from_utf8_lossy(&m.attachments[1].data).contains("Second"));
    // Past the most that is read of a body.
    let long = "word ".repeat(mailcraft_html::MAX_INPUT / 5 + 10);
    for first in [plain(&long), html(&long)] {
        let m = read(&multi("mixed", "b", &[&first, &named("text/plain", "ATT00001.txt", "inline", "Second"), DOCX]));
        assert_eq!(names(&m), ["ATT00001.txt", "plan.docx"]);
    }
}

#[test]
fn a_part_exchange_named_that_is_longer_than_the_pane_reads_is_listed_too() {
    let words = "word ".repeat(mailcraft_html::MAX_INPUT / 5 + 10);
    let paragraphs = "<p>a</p>".repeat(mailcraft_html::MAX_BLOCKS + 10);
    let cells = format!("<table><tr><td>{paragraphs}</td></tr></table>");
    for body in [words.as_str(), &paragraphs, &cells] {
        let long = named("text/html", "ATT00001.htm", "attachment", &format!("{body}Tail"));
        // The one text there is, and the first of two.
        let m = read(&multi("mixed", "b", &[&plain(""), DOCX, &long]));
        assert!(shown(&m).len() > 10_000 && !shown(&m).contains("Tail"));
        assert_eq!(names(&m), ["plan.docx", "ATT00001.htm"]);
        let m = read(&multi("mixed", "b", &[&plain(""), &long, DOCX, &html("Last")]));
        assert_eq!(names(&m), ["ATT00001.htm", "plan.docx", "attachment.html"]);
    }
    let long = named("text/plain", "ATT00001.txt", "attachment", &"a\n\n".repeat(mailcraft_html::MAX_BLOCKS + 10));
    assert_eq!(names(&read(&multi("mixed", "b", &[&plain(""), &long]))), ["ATT00001.txt"]);
    // One of an ordinary length is not.
    let short = named("text/html", "ATT00001.htm", "attachment", "<p>Second</p>");
    let m = read(&multi("mixed", "b", &[&plain(""), &short]));
    assert_eq!((m.body.text.as_str(), names(&m)), ("Second", vec![]));
    // A plain text is cut where it is written in HTML: whole as a file, then.
    let m = read(&multi("mixed", "b", &[&plain(&words), &html("Second")]));
    assert_eq!(names(&m), ["attachment.txt", "attachment.html"]);
}

#[test]
fn words_that_another_part_hides_are_not_in_the_text() {
    let first = "Content-Type: text/html\n\nFirst<style>.x{display:none}</style>";
    let second = "Content-Type: text/html\n\n<p class=x>Unseen</p><p>Seen</p>";
    let both = multi("alternative", "a", &[&plain("Unseen\nSeen"), second]);
    for second in [second, &both] {
        let m = read(&multi("mixed", "b", &[first, second, &plain("Footer")]));
        assert_eq!(m.body.text, "First\n\nSeen\n\nFooter");
        assert_eq!((m.hidden_text.as_str(), names(&m)), ("Unseen", vec!["attachment.html"]));
    }
}

#[test]
fn the_blank_line_between_two_texts_counts_against_the_most_that_is_read() {
    let part = named("text/plain", "ATT00001.txt", "attachment", "!");
    for (short_by, want) in [(1, vec!["ATT00001.txt"]), (3, vec![])] {
        let m = read(&multi("mixed", "b", &[&plain(&"a".repeat(mailcraft_html::MAX_INPUT - short_by)), &part]));
        assert_eq!((names(&m), m.body.text.ends_with('!')), (want, short_by == 3));
        assert!(m.body.text.len() <= mailcraft_html::MAX_INPUT);
    }
}

#[test]
fn files_listed_from_two_versions_stay_in_their_order() {
    let version =
        |n: u8| multi("mixed", &format!("m{n}"), &[&plain("First"), &named("text/plain", &format!("ATT0000{n}.txt"), "attachment", "More")]);
    let m = read(&multi("alternative", "a", &[&version(1), &version(2), &html("First")]));
    assert_eq!(names(&m), ["ATT00001.txt", "ATT00002.txt"]);
}

#[test]
fn a_part_of_nothing_but_marks_is_not_lost() {
    let marks = named("text/html", "ATT00001.htm", "attachment", "<p>!!!</p>");
    let m = read(&multi("mixed", "b", &["Content-Type: text/html\n\nFirst<!--", &marks]));
    assert_eq!((shown(&m).as_str(), names(&m)), ("First", vec!["ATT00001.htm"]));
    let smile = named("text/plain", "ATT00001.txt", "attachment", "\u{1f642}");
    let m = read(&multi("mixed", "b", &["Content-Type: text/html\n\nFirst<!--", &smile]));
    assert_eq!(names(&m), ["ATT00001.txt"]);
    // The marks the pane adds itself, of a list or a quote left open, are no words of a part.
    let marks = named("text/html", "ATT00001.htm", "attachment", "<p>(Two) -</p><p>more!</p>");
    for open in ["<ol><li>First<li>", "<ul><li>First<li>", "<blockquote>First", "<table border=1><tr><td>First<td>"] {
        let m = read(&multi("mixed", "b", &[&format!("Content-Type: text/html\n\n{open}"), &marks]));
        assert!(shown(&m).contains("(Two) -") && names(&m).is_empty(), "{open}: {:?} {:?}", shown(&m), names(&m));
    }
}

#[test]
fn thousands_of_parts_are_read_quickly_and_none_is_lost() {
    // Each hidden by the first part's style sheet, before a long text that is shown.
    let hidden: Vec<String> =
        (0..5_000).map(|i| named("text/html", &format!("ATT{i:05}.htm"), "attachment", &format!("<p class=x>part{i}</p>"))).collect();
    let long = html(&"word ".repeat(200_000));
    let first = "Content-Type: text/html\n\n<style>.x{display:none}</style>First".to_string();
    let parts: Vec<&str> = [&first, &long].into_iter().chain(&hidden).map(String::as_str).collect();
    let started = std::time::Instant::now();
    let m = read(&multi("mixed", "b", &parts));
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
    assert!(m.parts_cut);
    assert_eq!(m.attachments.len(), 997);
    assert_eq!(names(&m)[..2], ["ATT00000.htm", "ATT00001.htm"]);
    // Shown ones, in plain text beside HTML.
    let small: Vec<String> = (0..5_000).map(|i| if i % 2 == 0 { plain(&format!("part{i}.")) } else { html(&format!("part{i}.")) }).collect();
    let m = read(&multi("mixed", "b", &small.iter().map(String::as_str).collect::<Vec<_>>()));
    assert!(m.parts_cut && m.attachments.is_empty());
    let want: Vec<String> = (0..999).map(|i| format!("part{i}.")).collect();
    assert_eq!(shown(&m), want.join(" "));
}

#[test]
fn looking_for_many_parts_in_a_long_text_is_bounded() {
    let small: Vec<String> = (0..900).map(|i| format!("part{i}.")).collect();
    let backwards: Vec<String> = small.iter().rev().cloned().collect();
    for (filler, parts, all_found) in [(5_000_000, &small, true), (5_000_000, &backwards, false), (5_000, &backwards, true)] {
        let said = format!("{}\n{}", "word ".repeat(filler / 5), small.join("\n"));
        // How much is read, counted.
        let mut pieces = Pieces::default();
        let file = || (0, Attachment::default());
        let start = pieces.enter();
        pieces.add(said.clone(), false, false, file());
        let plain_version = pieces.take_version();
        pieces.add("<p>word</p>".into(), true, false, file());
        for part in parts {
            pieces.add(part.clone(), false, false, file());
        }
        let rich = pieces.take_version();
        pieces.leave(start);
        pieces.choose(vec![plain_version, rich]);
        assert!(pieces.searched <= MAX_SEARCHED, "{filler}: {}", pieces.searched);
        // Nothing is lost. What is found isn't said twice, in whichever order the parts stand; what
        // there was no room to look for is.
        let rest: Vec<String> = std::iter::once(html("word")).chain(parts.iter().map(|p| plain(p))).collect();
        let rich = multi("mixed", "m", &rest.iter().map(String::as_str).collect::<Vec<_>>());
        let m = read(&multi("alternative", "a", &[&plain(&said), &rich]));
        assert!(m.body.text.starts_with(&said) && m.attachments.is_empty(), "{filler}");
        assert_eq!(m.body.text.len() == said.len(), all_found, "{filler}");
        let pane = shown(&m);
        assert!(parts.iter().all(|p| pane.contains(p.as_str())));
    }
}

#[test]
fn a_background_picture_that_another_part_takes_in_is_listed() {
    let sky = |src: &str| named("text/html", "ATT00001.htm", "attachment", &format!("<table><tr><td background=\"{src}\"></td></tr></table>"));
    for src in ["cid:sky@example.org", "data:image/png;base64,iVBORw0KGgo="] {
        let m = read(&multi("mixed", "b", &[&html("First"), &sky(src)]));
        assert!(names(&m).is_empty() && m.body.html.is_some_and(|h| h.contains(src)), "{src}");
    }
    for src in ["cid:sky@example.org", "data:image/png;base64,iVBORw0KGgo="] {
        let m = read(&multi("mixed", "b", &["Content-Type: text/html\n\nFirst<!--", &sky(src)]));
        assert_eq!(names(&m), ["ATT00001.htm"], "{src}");
    }
}

#[test]
fn hidden_words_that_another_part_takes_in_are_not_lost() {
    let secret = named("text/html", "ATT00001.htm", "attachment", "<p style=\"display:none\">Secret</p>");
    let m = read(&multi("mixed", "b", &[&html("First"), &secret]));
    assert!(names(&m).is_empty() && m.hidden_text.contains("Secret"));
    let m = read(&multi("mixed", "b", &["Content-Type: text/html\n\nFirst<!--", &secret]));
    assert!(!m.hidden_text.contains("Secret"));
    assert_eq!(names(&m), ["ATT00001.htm"]);
}

/// Words past the most the pane reads: the part they are in is listed, also when what is read of it
/// is white space alone, or it stands beside a plain version.
#[test]
fn a_part_whose_words_come_after_what_is_read_is_listed() {
    let spaces = " ".repeat(mailcraft_html::MAX_INPUT);
    let m = read(&multi("mixed", "b", &[&html("First"), &named("text/html", "ATT00001.htm", "attachment", &format!("{spaces}Tail"))]));
    assert_eq!(names(&m), ["ATT00001.htm"]);
    let rich = multi("mixed", "m", &[&html("First"), &named("text/plain", "ATT00001.txt", "attachment", &format!("{spaces}Tail"))]);
    let m = read(&multi("alternative", "a", &[&plain("First"), &rich]));
    assert_eq!(names(&m), ["ATT00001.txt"]);
    assert!(!m.body.text.contains("Tail"));
}

/// A picture written into a part isn't text: the pane reads that many bytes besides its pictures, and
/// so does what is joined.
#[test]
fn a_large_picture_written_into_a_part_does_not_make_its_text_too_long() {
    let picture = |text: &str| {
        let data = "iVBORw0KGgoA".repeat(mailcraft_html::MAX_INPUT / 12 + 40_000);
        format!("<div>{text}</div><img src=\"data:image/png;base64,{data}\">")
    };
    let long = "word ".repeat(mailcraft_html::MAX_INPUT / 5 + 10);
    let of_exchange = |text: &str| named("text/html", "ATT00001.htm", "attachment", &picture(text));
    for first in ["First", ""] {
        // Beside another part, by itself (the first shows nothing), and with one more after it.
        let m = read(&multi("mixed", "b", &[&plain(first), DOCX, &of_exchange("Second")]));
        assert_eq!((shown(&m), names(&m)), (format!("{first} Second").trim().to_string(), vec!["plan.docx"]));
        let m = read(&multi("mixed", "b", &[&plain(first), DOCX, &of_exchange("Second"), DOCX, &html("Third")]));
        assert_eq!((shown(&m), names(&m)), (format!("{first} Second Third").trim().to_string(), vec!["plan.docx", "plan.docx"]));
        // Too long without its picture, it is a file besides, as before.
        let m = read(&multi("mixed", "b", &[&plain(first), DOCX, &of_exchange(&long)]));
        assert_eq!(names(&m), ["plan.docx", "ATT00001.htm"]);
    }
}

#[test]
fn a_footer_is_not_taken_for_a_part_of_a_word() {
    let with = |said: &str| {
        let rich = multi("mixed", "m", &[&html(said), &plain("Maya")]);
        read(&multi("alternative", "a", &[&plain(said), &rich])).body.text
    };
    assert_eq!(with("Mayan ruins").trim_end(), "Mayan ruins\n\nMaya");
    assert_eq!(with("Written by Maya.").trim_end(), "Written by Maya.");
    assert_eq!(with("Mayan ruins, by Maya").trim_end(), "Mayan ruins, by Maya");
}

#[test]
fn a_footer_that_begins_inside_a_place_it_is_not_at_is_found() {
    let rich = multi("mixed", "m", &[&html("ba a a"), &plain("a a")]);
    let m = read(&multi("alternative", "a", &[&plain("ba a a"), &rich]));
    assert_eq!(m.body.text.trim_end(), "ba a a");
}

/// However often it stands inside words, the look for it comes to an end soon.
#[test]
fn a_footer_that_is_inside_every_word_is_looked_for_no_longer_than_is_allowed() {
    let said = "x".repeat(400_000);
    let rich = multi("mixed", "m", &[&html("First"), &plain(&"x".repeat(200_000))]);
    let begun = std::time::Instant::now();
    let m = read(&multi("alternative", "a", &[&plain(&said), &rich]));
    assert!(m.body.text.starts_with(&said) && m.body.text.len() > 600_000);
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
}

#[test]
fn hidden_words_that_another_parts_style_sheet_shows_are_there() {
    let first = "<style>.x{display:block!important}</style><p>First</p>";
    let secret = named("text/html", "ATT00001.htm", "attachment", "<p class=\"x\" style=\"display:none\">Secret</p>");
    let first = format!("Content-Type: text/html\n\n{first}");
    let m = read(&multi("mixed", "b", &[&first, &secret]));
    assert_eq!(shown(&m), "First Secret");
    assert!(names(&m).is_empty() && !m.hidden_text.contains("Secret"), "{:?}", names(&m));
    // The text of the message has them too, though a plain part has a text of its own.
    let m = read(&multi("mixed", "b", &[&first, &secret, &plain("Footer")]));
    assert_eq!(shown(&m), "First Secret Footer");
    assert_eq!(m.body.text.split_whitespace().collect::<Vec<_>>(), ["First", "Secret", "Footer"]);
    assert!(names(&m).is_empty() && m.hidden_text.trim().is_empty());
    // A plain version that has them already stays, with what only it says.
    let rich = multi("mixed", "m", &[&first, &secret]);
    let m = read(&multi("alternative", "a", &[&plain("First\nSecret\nhttps://example.org/reference"), &rich]));
    assert_eq!(shown(&m), "First Secret");
    assert!(m.body.text.contains("https://example.org/reference") && names(&m).is_empty(), "{:?}", m.body.text);
    // While they stay hidden, the text is the parts' own.
    let m = read(&multi("mixed", "b", &[&html("First"), &secret, &plain("Footer  x")]));
    assert!(m.body.text.contains("Footer  x") && !m.body.text.contains("Secret") && m.hidden_text.contains("Secret"));
}

#[test]
fn names_that_exchange_gives() {
    for (name, media_type) in [("ATT00001.htm", "text/html"), ("att00012.HTML", "text/html"), ("ATT1234567.txt", "text/plain")] {
        assert!(is_exchange_name(name, media_type), "{name}");
    }
    for name in [
        "",
        "ATT",
        "ATT.txt",
        "ATT1234.txt",
        "ATT00001",
        "ATT00001.txt.txt",
        "xATT00001.txt",
        "ATT0000a.txt",
        "\u{e9}\u{e9}00001.txt",
        "ATT00001.pdf",
    ] {
        assert!(!is_exchange_name(name, "text/plain"), "{name}");
    }
    assert!(!is_exchange_name("ATT00001.txt", "text/html") && !is_exchange_name("ATT00001.txt", "application/pdf"));
}

proptest! {
    /// Every word of every text part is in the body shown or in a listed file, each file is there
    /// once, in order, and the plain text has no word that the pane doesn't show.
    #[test]
    fn no_part_is_lost(parts in proptest::collection::vec((0u8..7, "[a-z]{1,8}", "(<p>|</p>|<!--|-->|<div>|</div>|<table>|<td>|<b>|<ol><li>|<blockquote>|<style>|</style>|<style>\\.x\\{display:none\\}</style>|x ){0,3}"), 1..8)) {
        let mut words = Vec::new();
        let parts: Vec<String> = parts
            .into_iter()
            .enumerate()
            .map(|(i, (kind, word, markup))| {
                // (`{i}q` is in this part alone.)
                let word = format!("{word}{i}q");
                words.push(word.clone());
                match kind {
                    0 | 1 => plain(&word),
                    2 => format!("Content-Type: text/html\n\n<p>{word}</p>{markup}"),
                    3 => format!("Content-Type: text/html\n\n<p class=x>{word}</p>"),
                    4 => named("text/plain", "ATT00001.txt", "attachment", &word),
                    5 => named("text/html", "ATT00002.htm", "inline", &word),
                    _ => named("text/plain", "notes.txt", "attachment", &word),
                }
            })
            .collect();
        let m = read(&multi("mixed", "b", &parts.iter().map(String::as_str).collect::<Vec<_>>()));
        let pane = shown(&m);
        let files: Vec<String> = m.attachments.iter().map(|a| String::from_utf8_lossy(&a.data).into_owned()).collect();
        let listed: Vec<Option<usize>> = files.iter().map(|f| (0..words.len()).find(|i| f.contains(&format!("{i}q")))).collect();
        prop_assert!(listed.iter().all(Option::is_some) && listed.windows(2).all(|w| w[0] < w[1]), "{:?} {:?}", listed, files);
        for (i, word) in words.iter().enumerate() {
            prop_assert!(pane.contains(word) || listed.contains(&Some(i)), "{} in {:?} {:?}", word, pane, names(&m));
            prop_assert!(pane.contains(word) || !m.body.text.contains(word), "{} in {:?}, not in {:?}", word, m.body.text, pane);
        }
    }
}

/// A part is laid out once for each look its `@media` gives it, so many small ones, or a few large
/// ones, could take minutes: what is laid out is counted, and a part past it is a file, unread.
#[test]
fn laying_out_many_parts_with_looks_of_their_own_is_bounded() {
    let sheet: String = (3..20).map(|w| format!("@media(max-width:{w}00px){{.w{w}{{color:red}}}}")).collect();
    for (count, words) in [(900, 1), (12, 300_000)] {
        let part = |i: usize| format!("<style>{sheet}</style><p class=z>part{i}. {}</p>", "word ".repeat(words));
        for is_named in [false, true] {
            let mut pieces = Pieces::default();
            for i in 0..count {
                pieces.add(part(i), true, is_named, (0, Attachment::default()));
            }
            let (_, all) = pieces.join();
            assert!(pieces.laid_out <= MAX_LAID_OUT, "{count}: {}", pieces.laid_out);
            // Nothing is lost: each is in the body or a file.
            let shown = all.unwrap().matches("<p class=z>").count();
            let listed = pieces.with_listed(Vec::new()).len();
            assert!(shown < count && shown + listed >= count, "{count}, named {is_named}: {shown} {listed}");
        }
    }
}

/// A part too long for the body is a file, and the short one after it is still shown.
#[test]
fn a_short_part_after_one_too_long_is_shown() {
    let long = named("text/html", "ATT00001.htm", "attachment", &"word ".repeat(450_000));
    let m = read(&multi("mixed", "b", &[&html("First."), &long, &html("Last.")]));
    assert!(shown(&m).ends_with("Last.") && shown(&m).starts_with("First."));
    assert_eq!(names(&m), ["ATT00001.htm"]);
}

/// A plain text that written as HTML is longer than the pane reads isn't shown to its end.
#[test]
fn a_plain_text_that_grows_too_long_as_html_is_listed_too() {
    let long = plain(&format!("{}TAIL", "&".repeat(500_000)));
    let m = read(&multi("mixed", "b", &[&long, &html("<p>Last</p>")]));
    assert!(!shown(&m).contains("TAIL"));
    assert!(m.attachments.iter().any(|file| file.data.ends_with(b"TAIL")), "{:?}", names(&m));
}

/// A picture behind a box is one however its attribute is spaced.
#[test]
fn a_part_of_a_background_picture_alone_is_not_empty() {
    for equals in ["=", " = ", "\n="] {
        let cell = format!("<table><tr><td background{equals}\"data:image/png;base64,iVBORw0KGgo=\"></td></tr></table>");
        let m = read(&multi("mixed", "b", &[&html("First"), &named("text/html", "ATT00001.htm", "attachment", &cell)]));
        let kept = m.body.html.as_deref().is_some_and(|h| h.contains("iVBORw0KGgo=")) || !m.attachments.is_empty();
        assert!(kept, "{equals:?}");
    }
}

/// A part whose style sheet hides a picture of the one before and shows another in its place: as
/// many pictures as before, and not the same ones.
#[test]
fn a_picture_that_another_part_hides_is_listed_though_as_many_are_shown() {
    let png = "data:image/png;base64,iVBORw0KGgo=";
    let gif = "data:image/gif;base64,R0lGODlh";
    let second = "<style>.old{display:none}.late{display:block}.box{background-image:url(cid:d@example.org)}</style><p>Second</p>\
                  <img src=\"cid:b@example.org\">";
    for first in [
        "<style>.late{display:none}</style><p>First</p><img class=old src=\"cid:a@example.org\"><img class=late src=\"cid:c@example.org\">"
            .to_string(),
        format!("<style>.late{{display:none}}</style><p>First</p><img class=old src=\"{png}\"><img class=late src=\"{gif}\">"),
        "<div class=box>First</div><img class=old src=\"cid:a@example.org\">".to_string(),
    ] {
        let m = read(&multi("mixed", "b", &[&html(&first), &named("text/html", "ATT00001.htm", "attachment", second)]));
        assert_eq!((shown(&m).contains("Second"), names(&m)), (true, vec!["attachment.html"]), "{first}");
    }
    // The same picture in two parts, each shown, is no loss.
    let logo = "<p>Words</p><img src=\"cid:a@example.org\">";
    let m = read(&multi("mixed", "b", &[&html(logo), &named("text/html", "ATT00001.htm", "attachment", logo)]));
    assert_eq!((shown(&m).matches("Words").count(), names(&m)), (2, vec![]));
}

/// A picture that only a narrow pane shows is one all the same.
#[test]
fn a_part_of_a_picture_for_a_narrow_pane_alone_is_not_empty() {
    let narrow = "<style>img{display:none}@media(max-width:600px){img{display:block}}</style><img src=\"cid:diagram@example.org\">";
    let m = read(&multi("mixed", "b", &[&html("First"), &named("text/html", "ATT00001.htm", "attachment", narrow)]));
    let kept = m.body.html.as_deref().is_some_and(|h| h.contains("cid:diagram@example.org")) || !m.attachments.is_empty();
    assert!(kept);
}

/// A plain footer inside two alternatives is in the text as it is in the HTML, once.
#[test]
fn a_footer_inside_two_alternatives_stays_in_the_text() {
    let within = multi("mixed", "c", &[&html("First"), &plain("Footer")]);
    for (inner, outer, text) in
        [("First", "First", "First Footer"), ("First Footer", "First", "First Footer"), ("First", "First Footer", "First Footer")]
    {
        let m = read(&multi("alternative", "a", &[&plain(outer), &multi("alternative", "b", &[&plain(inner), &within])]));
        let said = m.body.text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!((said.as_str(), shown(&m).as_str()), (text, "First Footer"), "{inner} / {outer}");
    }
}

/// What a part shows in a narrow pane alone, where another part has a style sheet that may hide it: the
/// part is listed as a file besides. Not where no other has one.
#[test]
fn a_part_that_looks_otherwise_in_a_narrow_pane_is_listed_beside_another_style_sheet() {
    let narrow = "<style>img{display:none}@media(max-width:600px){img{display:block}}</style><p>Second</p><img src=\"cid:diagram@example.org\">";
    let narrow = named("text/html", "ATT00001.htm", "attachment", narrow);
    let m = read(&multi("mixed", "b", &[&html("<style>img{display:none!important}</style>First"), &narrow]));
    assert_eq!((shown(&m).as_str(), names(&m)), ("First Second", vec!["ATT00001.htm"]));
    assert!(names(&read(&multi("mixed", "b", &[&html("First"), &narrow]))).is_empty());
}

/// A footer whose lines end elsewhere in the plain version is the same footer.
#[test]
fn a_footer_wrapped_otherwise_is_said_once() {
    let rich = multi("mixed", "m", &[&html("First"), &plain("A footer of\nsome words"), &plain("More")]);
    let m = read(&multi("alternative", "a", &[&plain("First\n\nA footer\nof some  words"), &rich]));
    assert_eq!(m.body.text.split_whitespace().collect::<Vec<_>>().join(" "), "First A footer of some words More");
    assert!(m.body.text.starts_with("First\n\nA footer\nof some  words"), "as it was written");
}

/// A part of a line across the pane, or of a coloured bar, shows something.
#[test]
fn a_part_of_a_bar_or_a_rule_alone_is_not_empty() {
    for bar in ["<div style=\"background-color:#ff0000;height:32px\"></div>", "<hr>"] {
        let m = read(&multi("mixed", "b", &[&html("First"), &named("text/html", "ATT00001.htm", "attachment", bar)]));
        assert!(m.body.html.as_deref().is_some_and(|h| h.contains(bar)) || !m.attachments.is_empty(), "{bar}");
    }
}

/// Words that another part's style sheet shows are in the text where they are shown: the plain version
/// without them, which has the same words elsewhere, is not what the message says.
#[test]
fn words_shown_by_another_part_are_in_the_text_in_their_place() {
    let hides = html("<style>.x{display:none}</style><p><span class=x>Do not </span>Approve it.</p><p>Do not archive.</p>");
    let first = multi("alternative", "a", &[&plain("Approve it.\nDo not archive."), &hides]);
    let m = read(&multi("mixed", "b", &[&first, &html("<style>.x{display:inline!important}</style><p>End</p>")]));
    let all = "Do not Approve it. Do not archive. End";
    assert_eq!((shown(&m).as_str(), m.body.text.split_whitespace().collect::<Vec<_>>().join(" ").as_str()), (all, all));
}

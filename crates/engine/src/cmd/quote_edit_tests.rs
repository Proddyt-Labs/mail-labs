// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Edit Original and Remove Original (#1006): the original a reply or forward in HTML carries
//! becomes text of the message, to be cut, copied and deleted in part as any other, or goes
//! whole; one step of the message's undo puts it back as it was carried.

use mailcraft_model::{Address, Attachment, Id, Message};
use serde_json::json;

use super::compose::QUOTE_MARK;
use super::quote_tests::{compose, run, session};
use crate::Session;

const THREAD: &str = "<html><body><p>Latest <b>news</b> first</p><img src=\"cid:logo@thread.example\" alt=\"logo\">\
<p>Older part of the thread</p><p>Oldest part with <a href=\"https://shop.example/\">a link</a></p></body></html>";

/// A message in HTML with a picture of its own in its text and a file beside it.
fn thread(s: &mut Session, html: &str, more: Vec<Attachment>) -> Id {
    let inbox = s.mailbox.inbox().unwrap();
    let account = s.mailbox.accounts[0].id;
    let logo = Attachment {
        content_id: "logo@thread.example".into(),
        inline: true,
        ..Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec())
    };
    let notes = Attachment::new("notes.pdf", "application/pdf", vec![1, 2, 3]);
    let mut attachments = vec![logo, notes];
    attachments.extend(more);
    let m = Message {
        account,
        folder: inbox,
        message_id: "thread.1@thread.example".into(),
        from: Address::new("Rowan Vale", "rowan@thread.example"),
        to: vec![Address::new("Avery Quinn", "avery@lumen.example")],
        subject: "Thread".into(),
        date: 1_791_000_000,
        body: mailcraft_model::Body {
            text: "Latest news first\n\nOlder part of the thread\n\nOldest part with a link".into(),
            html: Some(html.into()),
        },
        attachments,
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

/// Where `words` start and end in the text of the message being written, in characters.
fn span(s: &Session, words: &str) -> (usize, usize) {
    let plain = compose(s).body.plain();
    let at = plain.find(words).unwrap_or_else(|| panic!("{words}: {plain}"));
    let from = plain[..at].chars().count();
    (from, from + words.chars().count())
}

fn names(attachments: &[Attachment]) -> Vec<&str> {
    let mut names: Vec<&str> = attachments.iter().map(|a| a.name.as_str()).collect();
    names.sort_unstable();
    names
}

#[test]
fn a_reply_s_original_is_edited_as_text_and_part_of_it_deleted() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    let signature = compose(&s).body.text().signature();
    assert!(compose(&s).quote.is_some() && !compose(&s).body.plain().contains("Older part"));
    assert!(s.enabled("compose.editQuote") && s.enabled("compose.removeQuote"));

    run(&mut s, "compose.editQuote", json!({}));
    let c = compose(&s);
    assert!(c.quote.is_none());
    let plain = c.body.plain();
    for words in ["From:", "Rowan Vale", "Subject: Thread", "Latest news first", "Older part of the thread", "Oldest part with a link"] {
        assert!(plain.contains(words), "{words}: {plain}");
    }
    assert_eq!(c.body.text().signature(), signature, "none of the original joins the signature");
    assert_eq!(c.body.text().pictures().len(), 1, "its picture is a picture of the text");
    assert!(!s.enabled("compose.editQuote") && !s.enabled("compose.removeQuote"));

    let (from, to) = span(&s, "Older part of the thread");
    run(&mut s, "compose.delete", json!({"from": from, "to": to}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap().clone();
    let html = m.body.html.clone().unwrap();
    assert!(!html.contains(QUOTE_MARK) && !html.contains("Older part") && !m.body.text.contains("Older part"), "{html}");
    assert!(html.contains("Latest") && html.contains("Oldest part") && html.contains("href=\"https://shop.example/\""), "{html}");
    // Its picture still goes, in place, and the original's file doesn't.
    assert_eq!(m.attachments.iter().filter(|a| a.inline).count(), 1, "{:?}", names(&m.attachments));
    assert!(!m.attachments.iter().any(|a| a.name == "notes.pdf"));
}

#[test]
fn undo_puts_the_original_back_as_it_was_carried() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    run(&mut s, "compose.select", json!({"from": 0}));
    run(&mut s, "compose.type", json!({"text": "Thanks"}));
    let before = compose(&s).clone();

    run(&mut s, "compose.editQuote", json!({}));
    let edited = compose(&s).body.plain();
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(compose(&s).quote, before.quote);
    assert_eq!(compose(&s).body.plain(), before.body.plain());
    run(&mut s, "compose.redo", json!({}));
    assert!(compose(&s).quote.is_none());
    assert_eq!(compose(&s).body.plain(), edited);
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(compose(&s).quote, before.quote);
    // The step before it is the owner's typing, as it was.
    run(&mut s, "compose.undo", json!({}));
    assert!(!compose(&s).body.plain().contains("Thanks"));
    assert_eq!(compose(&s).quote, before.quote);
}

#[test]
fn remove_original_takes_it_out_whole_and_undo_brings_it_back() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    let before = compose(&s).clone();

    run(&mut s, "compose.removeQuote", json!({}));
    assert!(compose(&s).quote.is_none());
    assert_eq!(compose(&s).body.plain(), before.body.plain());
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(compose(&s).quote, before.quote);
    run(&mut s, "compose.redo", json!({}));
    assert!(compose(&s).quote.is_none());

    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap().clone();
    let html = m.body.html.clone().unwrap_or_default();
    assert!(!html.contains(QUOTE_MARK) && !html.contains("Older part") && !m.body.text.contains("Older part"), "{html}");
    assert!(m.attachments.is_empty(), "{:?}", names(&m.attachments));
}

#[test]
fn a_forward_s_pictures_become_the_text_s_and_its_files_stay() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.forward", json!({"id": id}));
    // A picture the original draws lives on the quote (#1632), not among the files.
    assert_eq!(names(&compose(&s).attachments), ["notes.pdf"]);
    assert_eq!(names(&compose(&s).quote.as_ref().unwrap().pictures), ["logo.png"]);

    run(&mut s, "compose.editQuote", json!({}));
    assert_eq!(names(&compose(&s).attachments), ["notes.pdf"], "the file stays; the picture is the text's now");
    assert_eq!(compose(&s).body.text().pictures().len(), 1);
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(names(&compose(&s).quote.as_ref().unwrap().pictures), ["logo.png"]);
    assert_eq!(names(&compose(&s).attachments), ["notes.pdf"]);
    run(&mut s, "compose.redo", json!({}));
    assert!(compose(&s).quote.is_none());
    assert_eq!(names(&compose(&s).attachments), ["notes.pdf"]);

    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap().clone();
    let pngs = m.attachments.iter().filter(|a| a.data.starts_with(b"\x89PNG")).count();
    assert_eq!(pngs, 1, "the picture goes once: {:?}", names(&m.attachments));
    assert!(m.attachments.iter().any(|a| a.name == "notes.pdf" && !a.inline));
}

#[test]
fn removing_a_forward_s_original_keeps_its_files_but_not_the_pictures_of_its_text() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.forward", json!({"id": id}));
    run(&mut s, "compose.removeQuote", json!({}));
    assert!(compose(&s).quote.is_none());
    assert_eq!(names(&compose(&s).attachments), ["notes.pdf"]);
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(names(&compose(&s).quote.as_ref().unwrap().pictures), ["logo.png"]);
    assert_eq!(names(&compose(&s).attachments), ["notes.pdf"]);
}

#[test]
fn removing_a_forward_s_original_keeps_a_file_that_shares_a_picture_s_content_id() {
    let mut s = session();
    // The HTML draws the first part of a Content-ID. A later part with the same id is a file.
    let copy = Attachment {
        content_id: "logo@thread.example".into(),
        inline: false,
        ..Attachment::new("logo-copy.png", "image/png", b"\x89PNG\r\n\x1a\ncopy".to_vec())
    };
    let id = thread(&mut s, THREAD, vec![copy]);
    run(&mut s, "mail.forward", json!({"id": id}));
    assert_eq!(names(&compose(&s).attachments), ["logo-copy.png", "notes.pdf"]);
    assert_eq!(names(&compose(&s).quote.as_ref().unwrap().pictures), ["logo.png"]);

    run(&mut s, "compose.removeQuote", json!({}));
    assert_eq!(names(&compose(&s).attachments), ["logo-copy.png", "notes.pdf"]);
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(names(&compose(&s).quote.as_ref().unwrap().pictures), ["logo.png"]);
    assert_eq!(names(&compose(&s).attachments), ["logo-copy.png", "notes.pdf"]);
    run(&mut s, "compose.redo", json!({}));
    assert!(compose(&s).quote.is_none());
    assert_eq!(names(&compose(&s).attachments), ["logo-copy.png", "notes.pdf"]);

    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap();
    assert!(m.attachments.iter().any(|a| a.name == "logo-copy.png"), "{:?}", names(&m.attachments));
    assert!(m.attachments.iter().any(|a| a.name == "notes.pdf"), "{:?}", names(&m.attachments));
}

#[test]
fn a_draft_keeps_the_original_as_it_was_edited() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    run(&mut s, "compose.editQuote", json!({}));
    let (from, to) = span(&s, "Older part of the thread");
    run(&mut s, "compose.delete", json!({"from": from, "to": to}));
    let d = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    run(&mut s, "compose.close", json!({}));
    run(&mut s, "mail.editDraft", json!({"id": d}));
    let c = compose(&s);
    assert!(c.quote.is_none());
    let plain = c.body.plain();
    assert!(plain.contains("Latest news first") && plain.contains("Oldest part") && !plain.contains("Older part"), "{plain}");
    assert_eq!(c.body.text().pictures().len(), 1);
}

#[test]
fn nothing_to_edit_without_an_original_in_html() {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    for id in ["compose.editQuote", "compose.removeQuote"] {
        assert!(!s.enabled(id), "{id}");
        assert!(s.run(id, &json!({})).is_err(), "{id}");
    }
    run(&mut s, "compose.close", json!({"discard": true}));
    let id = thread(&mut s, THREAD, Vec::new());
    s.mailbox.message_mut(id).unwrap().body.html = None;
    run(&mut s, "mail.reply", json!({"id": id}));
    assert!(compose(&s).quote.is_none() && compose(&s).body.plain().contains("Older part"), "a plain-text original is text already");
    assert!(s.run("compose.editQuote", &json!({})).is_err());
}

#[test]
fn an_original_too_large_to_take_in_whole_is_left_unchanged() {
    let mut s = session();
    // Past the block cap the read stops, so the tail would never be sent. One paragraph more
    // than the cap, and a marker in that tail.
    let mut html = "<p>x</p>".repeat(mailcraft_html::MAX_BLOCKS);
    html.push_str("<p>NOT-WHOLE</p>");
    let id = thread(&mut s, &format!("<html><body>{html}</body></html>"), Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    let before = compose(&s).clone();
    let err = s.run("compose.editQuote", &json!({}));
    assert!(err.is_err(), "{err:?}");
    assert_eq!(err.unwrap_err().to_string(), "the original is too large to edit as text");
    let c = compose(&s);
    assert_eq!(c.quote.as_ref().map(|q| q.html.as_str()), before.quote.as_ref().map(|q| q.html.as_str()));
    assert_eq!(names(&c.attachments), names(&before.attachments));
    assert_eq!(c.body.plain(), before.body.plain());
    assert_eq!(c.body.undo_len(), before.body.undo_len());
    assert_eq!(c.dirty, before.dirty);
    assert_eq!(c.pictures, before.pictures);
    assert_eq!(c.picture_seq, before.picture_seq);
}

#[test]
fn a_hostile_original_is_edited_without_hanging_or_copying_what_can_t_go() {
    let mut s = session();
    let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
    big.resize(6 * 1024 * 1024, 0);
    let big = Attachment { content_id: "big@thread.example".into(), inline: true, ..Attachment::new("big.png", "image/png", big) };
    let mut html = String::from("<html><body><p>Kept words</p>");
    for _ in 0..3000 {
        html.push_str("<img src=\"cid:missing@thread.example\"><img src=\"cid:big@thread.example\">");
    }
    html.push_str("<img src=\"cid:logo@thread.example\"></body></html>");
    let id = thread(&mut s, &html, vec![big]);
    run(&mut s, "mail.forward", json!({"id": id}));
    let answer = run(&mut s, "compose.editQuote", json!({}));
    let c = compose(&s);
    assert!(c.body.plain().contains("Kept words"));
    // The picture within the caps is the text's. The one over them cannot go there, and a forward
    // still sends it: it is among the files (#1632 had kept it only on the quote).
    assert_eq!(c.pictures.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["logo.png"]);
    assert!(c.attachments.iter().any(|a| a.name == "big.png"), "{:?}", names(&c.attachments));
    assert!(c.quote.is_none());
    assert!(answer["picturesLeftOut"].as_u64().unwrap_or(0) > 0, "{answer}");

    run(&mut s, "compose.undo", json!({}));
    let c = compose(&s);
    assert!(c.quote.as_ref().is_some_and(|q| q.pictures.iter().any(|a| a.name == "big.png")));
    assert!(!c.attachments.iter().any(|a| a.name == "big.png"), "{:?}", names(&c.attachments));

    run(&mut s, "compose.redo", json!({}));
    let c = compose(&s);
    assert!(c.quote.is_none());
    assert!(c.attachments.iter().any(|a| a.name == "big.png"), "{:?}", names(&c.attachments));
    assert_eq!(c.pictures.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["logo.png"]);
}

/// Opening a reply converts the original into body text without an edit: not dirty, no undo step,
/// and undo does not put the read-only original back. A forward's inline picture becomes a
/// picture of the text; its file stays, and a draft keeps that text without the quote mark.
#[test]
fn opening_edit_quote_puts_the_original_in_text_without_dirtying_or_adding_undo() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    assert!(compose(&s).quote.is_some() && !compose(&s).dirty);

    run(&mut s, "compose.editQuote", json!({"opening": true}));
    let plain = {
        let c = compose(&s);
        assert!(c.quote.is_none());
        assert!(!c.dirty);
        assert_eq!(c.body.undo_len(), 0);
        let plain = c.body.plain();
        for words in ["Latest news first", "Older part of the thread", "Oldest part with a link"] {
            assert!(plain.contains(words), "{words}: {plain}");
        }
        plain
    };
    let _ = s.run("compose.undo", &json!({}));
    assert!(compose(&s).quote.is_none());
    assert!(!compose(&s).dirty);
    assert_eq!(compose(&s).body.undo_len(), 0);
    assert_eq!(compose(&s).body.plain(), plain);

    run(&mut s, "compose.close", json!({"discard": true}));
    run(&mut s, "mail.forward", json!({"id": id}));
    // A picture the original draws lives on the quote (#1632), not among the files.
    assert_eq!(names(&compose(&s).attachments), ["notes.pdf"]);
    assert_eq!(names(&compose(&s).quote.as_ref().unwrap().pictures), ["logo.png"]);
    run(&mut s, "compose.editQuote", json!({"opening": true}));
    {
        let c = compose(&s);
        assert!(!c.dirty && c.quote.is_none());
        assert_eq!(c.body.undo_len(), 0);
        assert_eq!(names(&c.attachments), ["notes.pdf"], "the picture is the text's now, not a file too");
        assert_eq!(c.pictures.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["logo.png"]);
    }
    let d = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    let (html, text) = {
        let saved = s.mailbox.message(d).unwrap();
        (saved.body.html.clone().unwrap_or_default(), saved.body.text.clone())
    };
    assert!(!html.contains(QUOTE_MARK), "{html}");
    assert!(text.contains("Latest news first") && text.contains("Older part of the thread"), "{text}");
    run(&mut s, "compose.close", json!({}));
    run(&mut s, "mail.editDraft", json!({"id": d}));
    let c = compose(&s);
    assert!(c.quote.is_none());
    let plain = c.body.plain();
    assert!(plain.contains("Latest news first") && plain.contains("Older part of the thread") && !plain.contains(QUOTE_MARK), "{plain}");
}

/// Opening a forward folds the original in without an edit, and a picture past the caps still
/// goes with the message, as a file.
#[test]
fn opening_a_forward_keeps_an_over_cap_picture_as_a_file() {
    let mut s = session();
    let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
    big.resize(6 * 1024 * 1024, 0);
    let big = Attachment { content_id: "big@thread.example".into(), inline: true, ..Attachment::new("big.png", "image/png", big) };
    let html = "<html><body><p>Kept words</p><img src=\"cid:big@thread.example\"></body></html>";
    let id = thread(&mut s, html, vec![big]);
    run(&mut s, "mail.forward", json!({"id": id}));
    run(&mut s, "compose.editQuote", json!({"opening": true}));
    let c = compose(&s);
    assert!(!c.dirty && c.quote.is_none() && c.body.undo_len() == 0);
    assert!(c.attachments.iter().any(|a| a.name == "big.png"), "{:?}", names(&c.attachments));
    assert!(c.pictures.iter().all(|p| p.name != "big.png"));
}

/// Once the owner has typed, opening must not fold the original in: that would drop the undo
/// steps already taken. A value that is not true or false is refused too.
#[test]
fn opening_edit_quote_is_refused_once_the_message_was_edited() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    run(&mut s, "compose.select", json!({"from": 0}));
    run(&mut s, "compose.type", json!({"text": "Thanks"}));
    assert!(compose(&s).dirty && compose(&s).quote.is_some());
    assert!(compose(&s).body.undo_len() > 0);

    assert!(s.run("compose.editQuote", &json!({"opening": true})).is_err());
    assert!(compose(&s).quote.is_some());
    assert!(s.run("compose.editQuote", &json!({"opening": "yes"})).is_err());
    assert!(compose(&s).quote.is_some());
}

/// Save Draft clears the changed mark and leaves Redo. Opening must still refuse to fold the
/// original in: Redo then puts the typed text back, and the original is still carried below it.
#[test]
fn opening_edit_quote_is_refused_when_body_has_redo_history() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    run(&mut s, "compose.select", json!({"from": 0}));
    run(&mut s, "compose.type", json!({"text": "Thanks"}));
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(compose(&s).body.undo_len(), 0);
    assert!(compose(&s).body.can_redo());
    assert!(!compose(&s).body.plain().contains("Thanks"));

    run(&mut s, "compose.saveDraft", json!({}));
    {
        let c = compose(&s);
        assert!(!c.dirty);
        assert_eq!(c.body.undo_len(), 0);
        assert!(c.body.can_redo());
        assert!(c.quote.is_some());
    }

    let err = s.run("compose.editQuote", &json!({"opening": true}));
    assert!(err.is_err(), "{err:?}");
    assert!(compose(&s).quote.is_some());

    run(&mut s, "compose.redo", json!({}));
    let plain = compose(&s).body.plain();
    assert!(plain.contains("Thanks"), "{plain}");
    assert!(compose(&s).quote.is_some());
}

/// Opening has no undo, so a web picture that folding would drop leaves the original as it is.
/// With the original kept, a forward still sends that picture in the quoted HTML.
#[test]
fn opening_leaves_the_original_when_a_web_picture_would_be_lost() {
    let mut s = session();
    let html = "<html><body><p>The chart</p><img src=\"https://pics.example/chart.png\" alt=\"chart\"></body></html>";
    let id = thread(&mut s, html, Vec::new());
    run(&mut s, "mail.forward", json!({"id": id}));
    assert!(compose(&s).quote.as_ref().is_some_and(|q| q.html.contains("https://pics.example/chart.png")));
    let err = s.run("compose.editQuote", &json!({"opening": true}));
    assert!(err.is_err(), "{err:?}");
    assert_eq!(err.unwrap_err().to_string(), "a picture of the original would be left out");
    assert!(compose(&s).quote.is_some());
    assert!(!compose(&s).dirty);
    assert_eq!(compose(&s).body.undo_len(), 0);

    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let html = s.mailbox.message(sent).unwrap().body.html.clone().unwrap_or_default();
    assert!(html.contains("https://pics.example/chart.png"), "{html}");
    assert!(html.contains(QUOTE_MARK), "{html}");

    run(&mut s, "mail.reply", json!({"id": id}));
    assert!(s.run("compose.editQuote", &json!({"opening": true})).is_err());
    assert!(compose(&s).quote.is_some());
}

/// Text in `alt` that looks like `src=cid:…` is not a picture's source: opening still leaves
/// the original when the real `src` is a web picture.
#[test]
fn opening_does_not_credit_a_cid_written_in_another_attribute() {
    let mut s = session();
    let html = "<html><body><p>The chart</p><img alt=\"src=cid:logo@thread.example\" src=\"https://pics.example/chart.png\"></body></html>";
    let id = thread(&mut s, html, Vec::new());
    run(&mut s, "mail.forward", json!({"id": id}));
    let err = s.run("compose.editQuote", &json!({"opening": true}));
    assert!(err.is_err(), "{err:?}");
    assert_eq!(err.unwrap_err().to_string(), "a picture of the original would be left out");
    assert!(compose(&s).quote.as_ref().is_some_and(|q| q.html.contains("https://pics.example/chart.png")));
}

/// Content-IDs that differ only in letter case are different parts: a picture already in the
/// body must not credit the other part and hide a web picture that would be lost.
#[test]
fn opening_does_not_credit_a_cid_that_differs_only_in_case() {
    let mut s = session();
    let other = Attachment {
        content_id: "Logo@thread.example".into(),
        inline: true,
        ..Attachment::new("Logo.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec())
    };
    let html = "<html><body><p>The chart</p><img src=\"cid:Logo@thread.example\"><img src=\"https://pics.example/chart.png\"></body></html>";
    let id = thread(&mut s, html, vec![other]);
    run(&mut s, "mail.forward", json!({"id": id}));
    let err = s.run("compose.editQuote", &json!({"opening": true}));
    assert!(err.is_err(), "{err:?}");
    assert_eq!(err.unwrap_err().to_string(), "a picture of the original would be left out");
    assert!(compose(&s).quote.as_ref().is_some_and(|q| q.html.contains("https://pics.example/chart.png")));
}

/// Opening a Plain Text forward would put pictures in the body, which Plain Text send leaves out.
/// A reopened draft is clean, so the format check is what refuses it.
#[test]
fn opening_is_refused_on_a_plain_text_forward() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    run(&mut s, "mail.forward", json!({"id": id}));
    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    run(&mut s, "compose.formatPlain", json!({}));
    let draft = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    run(&mut s, "compose.close", json!({}));
    run(&mut s, "mail.editDraft", json!({"id": draft}));
    assert_eq!(compose(&s).format, crate::BodyFormat::Plain);
    assert!(!compose(&s).dirty);
    let err = s.run("compose.editQuote", &json!({"opening": true}));
    assert!(err.is_err(), "{err:?}");
    assert_eq!(err.unwrap_err().to_string(), "the message is plain text; switch it to HTML first");
    assert!(compose(&s).quote.is_some());
}

/// A draft an agent started keeps that on the saved message, including when close saves it.
/// Headless, the engine marks it: there is no window to do that afterwards.
#[test]
fn a_draft_an_agent_started_keeps_that_when_it_is_saved() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    s.agent = Some(vec![crate::agent::Class::Send]);
    run(&mut s, "mail.forward", json!({"id": id}));
    s.agent = None;
    assert!(compose(&s).agent_started);
    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    run(&mut s, "compose.close", json!({}));
    let draft = s.mailbox.messages.values().find(|m| m.draft && m.subject == "FW: Thread").map(|m| m.id).unwrap();
    assert!(s.mailbox.message(draft).unwrap().agent_started);
    run(&mut s, "mail.editDraft", json!({"id": draft}));
    assert!(compose(&s).agent_started);
    assert!(compose(&s).quote.is_some());
}

/// The CLI runs as the owner, with no agent allow list, and still marks a forward it starts.
#[test]
fn a_scripted_forward_keeps_that_when_it_is_saved() {
    let mut s = session();
    let id = thread(&mut s, THREAD, Vec::new());
    s.scripted = true;
    run(&mut s, "mail.forward", json!({"id": id}));
    s.scripted = false;
    assert!(compose(&s).agent_started);
    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    run(&mut s, "compose.close", json!({}));
    let draft = s.mailbox.messages.values().find(|m| m.draft && m.subject == "FW: Thread").map(|m| m.id).unwrap();
    assert!(s.mailbox.message(draft).unwrap().agent_started);
}

/// Content-IDs `a&b` and the literal `a&amp;b` are different parts. The picture's `src` is
/// written with the character reference, as HTML writes it: conversion and the retention
/// check must read the same id, or a web picture can be lost.
#[test]
fn opening_does_not_credit_a_cid_whose_character_reference_was_not_decoded() {
    let mut s = session();
    let real = Attachment { content_id: "a&b".into(), inline: true, ..Attachment::new("real.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec()) };
    let decoy = Attachment { content_id: "a&amp;b".into(), inline: true, ..Attachment::new("decoy.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec()) };
    let html = "<html><body><p>The chart</p><img src=\"cid:a&amp;b\"><img src=\"https://pics.example/chart.png\"></body></html>";
    let id = thread(&mut s, html, vec![real, decoy]);
    run(&mut s, "mail.forward", json!({"id": id}));
    let err = s.run("compose.editQuote", &json!({"opening": true}));
    assert!(err.is_err(), "{err:?}");
    assert_eq!(err.unwrap_err().to_string(), "a picture of the original would be left out");
    assert!(compose(&s).quote.as_ref().is_some_and(|q| q.html.contains("https://pics.example/chart.png")));
}

/// File › Options › Mail: edit the original in a reply or forward. Off unless the owner turns it on.
#[test]
fn edit_original_option_defaults_off_and_can_be_toggled() {
    let mut s = session();
    let res = run(&mut s, "file.options", json!({}));
    assert_eq!(res["editOriginal"], json!(false));
    let res = run(&mut s, "file.options", json!({"editOriginal": true}));
    assert_eq!(res["editOriginal"], json!(true));
    let res = run(&mut s, "file.options", json!({"editOriginal": false}));
    assert_eq!(res["editOriginal"], json!(false));
}

#[test]
fn a_forward_s_picture_the_text_can_t_take_goes_as_an_ordinary_file() {
    let mut s = session();
    let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
    big.resize(6 * 1024 * 1024, 0);
    let big = Attachment { content_id: "big@thread.example".into(), inline: true, ..Attachment::new("big.png", "image/png", big) };
    let html = "<html><body><p>Kept words</p><img src=\"cid:big@thread.example\"></body></html>";
    let id = thread(&mut s, html, vec![big]);
    run(&mut s, "mail.forward", json!({"id": id}));
    run(&mut s, "compose.editQuote", json!({}));
    let inline = compose(&s).attachments.iter().find(|a| a.name == "big.png").map(|a| a.inline);
    assert_eq!(inline, Some(false), "{:?}", names(&compose(&s).attachments));

    run(&mut s, "compose.undo", json!({}));
    let c = compose(&s);
    assert!(c.quote.as_ref().is_some_and(|q| q.pictures.iter().any(|a| a.name == "big.png")));
    assert!(!c.attachments.iter().any(|a| a.name == "big.png"), "{:?}", names(&c.attachments));

    run(&mut s, "compose.redo", json!({}));
    let inline = compose(&s).attachments.iter().find(|a| a.name == "big.png").map(|a| a.inline);
    assert_eq!(inline, Some(false), "{:?}", names(&compose(&s).attachments));

    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap();
    let sent_big = m.attachments.iter().find(|a| a.name == "big.png");
    assert!(sent_big.is_some_and(|a| !a.inline), "{:?}", names(&m.attachments));
}

/// Where the first table of the message being written stands, in characters.
fn first_table(s: &Session) -> usize {
    let text = compose(s).body.text();
    let mut at = 0;
    for (i, p) in text.paragraphs().iter().enumerate() {
        if i > 0 {
            at += 1;
        }
        for run in &p.runs {
            if run.table.is_some() {
                return at;
            }
            at += run.text.chars().count();
        }
    }
    panic!("no table in {}", compose(s).body.plain());
}

#[test]
fn a_cell_of_a_table_in_an_edited_original_takes_new_text() {
    let mut s = session();
    let html = "<html><body><p>Times</p><table border=\"1\"><tr><td>Mon</td><td>closed</td></tr>\
<tr><td>Tue</td><td>9-17</td></tr></table></body></html>";
    let id = thread(&mut s, html, Vec::new());
    run(&mut s, "mail.reply", json!({"id": id}));
    run(&mut s, "compose.editQuote", json!({}));
    let at = first_table(&s);
    run(&mut s, "compose.setTableCell", json!({"at": at, "row": 0, "cell": 1, "text": "open 9-12"}));
    let table = compose(&s).body.text().table_at(at).cloned().unwrap();
    assert_eq!(table.cell_text(0, 1).unwrap(), "open 9-12");
    assert_eq!(table.cell_text(1, 1).unwrap(), "9-17", "the other cells are as they were");
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(compose(&s).body.text().table_at(at).unwrap().cell_text(0, 1).unwrap(), "closed");
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Addresses an HTML message has as ordinary text are links where it is read (#3259): the reading
//! pane and a window of its own, not the original under a reply nor a preview; and the check of
//! links that go somewhere other than their text says goes on looking at the sender's alone.
//!
//! The people, hosts and addresses are invented.

use std::sync::Arc;

use mailcraft_engine::Session;
use mailcraft_model::{FolderKind, Mailbox, Message};
use serde_json::json;

use super::{NOW, Window, button, gap, html_message, in_frame, window};
use crate::reading::Place;
use crate::reading::copy_html::copied_html;
use crate::reading::layout::{ItemKind, PIECE_CHARS, TextLink};
use crate::reading::select::Point;
use crate::reading::view::{self, Doc};
use crate::reading::warnings::mismatched;
use crate::{MailApp, Services};

/// Each link of `doc`: its address, and whether MailCraft made it.
fn links(doc: &Doc) -> Vec<(String, bool)> {
    doc.blocks.iter().flat_map(|b| &b.spans).filter_map(|s| s.link.as_ref().map(|url| (url.to_string(), s.found))).collect()
}

fn mail(html: &str) -> Message {
    html_message(0, ("Ada Lovelace", "ada.lovelace@example.org"), "Links", html)
}

/// A window with one message, of `html`, open in the reading pane.
fn open(html: &str) -> (Window, u64) {
    let mut mailbox = Mailbox::with_local_account("Avery Quinn", "avery@lumen.example");
    let account = mailbox.accounts[0].id;
    let folder = mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let id = mailbox.add_message(Message { account, folder, ..mail(html) }).unwrap();
    let mut session = Session::at(mailbox, NOW, 0);
    session.run("folder.select", &json!({"id": folder})).unwrap();
    let mut app = MailApp::new(session, Services::default());
    app.autosave = false;
    let mut harness = window(app, (1280.0, 900.0));
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(4);
    (harness, id)
}

#[test]
fn a_message_that_is_read_has_them_and_one_being_written_does_not() {
    let html = "<p>See https://example.org/notes or <a href=\"https://lumen.example/\">Lumen</a></p>";
    let message = Arc::new(mail(html));
    let senders = [("https://lumen.example/".to_string(), false)];
    let all = [("https://example.org/notes".to_string(), true), senders[0].clone()];
    // In any order: the body made for one place is never taken for another with other links.
    for places in [[Place::Pane, Place::Quote, Place::Window(7), Place::Preview], [Place::Preview, Place::Window(7), Place::Quote, Place::Pane]] {
        in_frame(false, |ctx| {
            for place in places {
                let doc = view::doc(ctx, &message, place);
                let want: &[(String, bool)] = if matches!(place, Place::Pane | Place::Window(_)) { &all } else { &senders };
                assert_eq!(links(&doc), want, "{place:?}");
            }
        });
    }
}

/// Another look of a message, made for another width, has them too.
#[test]
fn every_look_of_a_message_has_them() {
    let html = "<style>.wide{display:none}@media (min-width:600px){.wide{display:block}.narrow{display:none}}</style>\
<p class=wide>https://example.org/wide</p><p class=narrow>https://example.org/narrow</p>";
    let message = Arc::new(mail(html));
    in_frame(false, |ctx| {
        for (width, want) in [(1_000.0, "https://example.org/wide"), (320.0, "https://example.org/narrow"), (1_000.0, "https://example.org/wide")] {
            let doc = view::doc_in(ctx, &message, Place::Pane, false, mailcraft_html::Env::for_pane(width, false));
            assert_eq!(links(&doc), [(want.to_string(), true)]);
        }
    });
}

#[test]
fn an_address_in_two_spans_opens_when_either_is_clicked() {
    let (mut harness, id) = open("<p><b>https://example.org/</b><i>notes</i> are here</p>");
    // In the bold part, in the italic one, and in the words after it.
    for (at, opens) in [(3, true), (22, true), (30, false)] {
        let on = gap(&harness, id, "https://", at) + egui::vec2(1.0, 0.0);
        harness.event(egui::Event::PointerMoved(on));
        harness.run_steps(2);
        assert_eq!(harness.output().platform_output.cursor_icon == egui::CursorIcon::PointingHand, opens, "{at}");
        let mut urls = Vec::new();
        for pressed in [true, false] {
            harness.event(button(on, egui::PointerButton::Primary, pressed, egui::Modifiers::NONE));
            harness.step();
            let asked = harness.output().platform_output.commands.clone();
            urls.extend(asked.into_iter().filter_map(|c| if let egui::OutputCommand::OpenUrl(open) = c { Some(open.url) } else { None }));
        }
        assert_eq!(urls, Vec::from_iter(opens.then(|| "https://example.org/notes".to_string())), "{at}");
        harness.run_steps(2);
    }
}

/// The links of the message `id` laid out in the pane.
fn laid_links(harness: &Window, id: u64) -> Vec<TextLink> {
    view::with_laid(&harness.ctx, Place::Pane, id, |laid| {
        laid.items.iter().filter_map(|i| if let ItemKind::Text(text) = &i.kind { Some(text.links.clone()) } else { None }).flatten().collect()
    })
    .unwrap()
}

#[test]
fn a_found_link_is_never_marked_and_the_senders_still_is() {
    // The sender's link says one place and goes to another; its real address stands in the text
    // too, where MailCraft's link says what it opens.
    let (mut harness, id) = open(
        "<p><a href=\"https://parcel.example/x\">bank.example/account</a> is not https://parcel.example/x</p><p>https://bank.example/account</p>",
    );
    let message = harness.state().session.mailbox.messages.get(&id).unwrap().clone();
    let flagged = mismatched(harness.state_mut(), &message);
    assert_eq!(flagged, ["https://parcel.example/x"]);
    let marked: Vec<_> = laid_links(&harness, id).iter().map(|link| (link.url.to_string(), view::is_flagged(link, &flagged))).collect();
    assert_eq!(
        marked,
        [
            ("https://parcel.example/x".to_string(), true),
            ("https://parcel.example/x".to_string(), false),
            ("https://bank.example/account".to_string(), false)
        ]
    );
}

#[test]
fn addresses_in_the_text_raise_no_warning_and_hide_none() {
    let (mut harness, id) = open("<p>www.example.org, https://lumen.example/a and ada.lovelace@example.org</p>");
    assert_eq!(laid_links(&harness, id).len(), 3);
    let message = harness.state().session.mailbox.messages.get(&id).unwrap().clone();
    assert!(mismatched(harness.state_mut(), &message).is_empty());
    // More addresses than the check looks at links, before the one link that deceives.
    let html = format!(
        "<p>{}</p><p><a href=\"https://parcel.example/x\">bank.example/account</a></p>",
        "https://example.org/a ".repeat(mailcraft_model::sender_warnings::MAX_LINKS + 10)
    );
    let (mut harness, id) = open(&html);
    let message = harness.state().session.mailbox.messages.get(&id).unwrap().clone();
    assert_eq!(mismatched(harness.state_mut(), &message), ["https://parcel.example/x"]);
}

/// A paragraph long enough to be laid out in parts has its addresses, and all its words.
#[test]
fn a_paragraph_cut_for_its_length_keeps_its_links_and_its_text() {
    let words = "some words and https://example.org/notes then ".repeat(PIECE_CHARS / 10);
    let message = Arc::new(mail(&format!("<p>{words}</p>")));
    in_frame(false, |ctx| {
        let (read, quoted) = (view::doc(ctx, &message, Place::Pane), view::doc(ctx, &message, Place::Quote));
        assert!(read.blocks.len() > 1);
        assert_eq!(read.blocks.iter().map(|b| b.text()).collect::<Vec<_>>(), quoted.blocks.iter().map(|b| b.text()).collect::<Vec<_>>());
        assert_eq!(links(&read).len(), mailcraft_html::MAX_FOUND_LINKS.min(PIECE_CHARS / 10));
        assert!(links(&quoted).is_empty());
    });
}

/// What is copied goes into mail the owner writes: it has the sender's links and look, and none of
/// the links MailCraft made to read by.
#[test]
fn a_copy_has_the_senders_links_alone() {
    let copy = |html: &str| {
        let (harness, id) = open(html);
        view::with_laid(&harness.ctx, Place::Pane, id, |laid| copied_html(laid, Point::START, Point::END)).unwrap()
    };
    assert_eq!(copy("<p>https://example.org/notes</p>"), None);
    let html = copy("<p>See <b>www.example.org</b> or <a href=\"https://lumen.example/\">Lumen</a></p>").unwrap();
    assert!(html.contains("<a href=\"https://lumen.example/\">Lumen</a>"), "{html}");
    assert_eq!(html.matches("<a ").count(), 1, "{html}");
    assert!(html.contains("<span style=\"font-weight:bold;\">www.example.org</span>"), "{html}");
}

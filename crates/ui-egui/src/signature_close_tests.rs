// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Closing MailCraft with a changed signature open in File › Signatures keeps the change, as
//! leaving the page does (#1746); one that can't be kept holds the first close and says why.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;

use crate::people_view::testing::{self, Window};

/// The window on the sample mailbox with `Standard` open in File › Signatures and "Dr " typed
/// before its text.
fn changed_signature() -> Window {
    let mut w = testing::window("view.mail");
    let _ = w.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    w.state_mut().execute("signature.set", json!({"name": "Standard", "text": "Avery Quinn"})).unwrap();
    w.state_mut().execute("ui.backstage", json!({"value": true, "page": "signatures"})).unwrap();
    w.state_mut().execute("signature.open", json!({"name": "Standard"})).unwrap();
    w.run_steps(3);
    w.state_mut().execute("compose.type", json!({"text": "Dr "})).unwrap();
    w.run_steps(2);
    assert!(w.state().session.signature_edit.as_ref().is_some_and(|e| e.dirty));
    w
}

fn kept_text(w: &Window) -> String {
    w.state().session.mailbox.signature("Standard").map(|s| s.plain()).unwrap_or_default()
}

#[test]
fn closing_with_the_signatures_page_open_keeps_the_change() {
    let mut w = changed_signature();
    assert!(!kept_text(&w).contains("Dr "), "not kept before the close");
    assert!(w.state_mut().close_requested(), "nothing to ask: it closes");
    assert!(kept_text(&w).contains("Dr Avery Quinn"), "kept: {}", kept_text(&w));
    assert!(w.state().session.signature_edit.as_ref().is_some_and(|e| !e.dirty));
}

#[test]
fn a_signature_that_cant_be_kept_holds_the_first_close_and_not_the_second() {
    let mut w = changed_signature();
    // Gone from the mailbox while it is open: `signature.save` refuses it.
    w.state_mut().session.mailbox.signatures.clear();
    w.state_mut().ui.backstage = false;
    assert!(!w.state_mut().close_requested(), "the first close is held");
    assert!(w.state().ui.backstage && w.state().ui.backstage_page == "signatures", "on the page that says why");
    assert!(w.state().signature_note.as_ref().is_some_and(|n| n.error));
    assert!(w.state_mut().close_requested(), "closing again leaves it");
}

/// File › Signatures with `Standard` open as HTML that shows a picture from a file, changed.
fn with_a_picture_from_a_file() -> Window {
    let mut w = changed_signature();
    w.state_mut().execute("signature.save", json!({})).unwrap();
    w.state_mut().execute("signature.html", json!({"html": "<p>Avery</p><img src=\"logo.png\">"})).unwrap();
    w.run_steps(2);
    w
}

fn note(w: &Window) -> String {
    w.state().signature_note.as_ref().filter(|n| n.error).map(|n| n.text.clone()).unwrap_or_default()
}

fn on_the_page(w: &Window) -> bool {
    w.state().ui.backstage && w.state().ui.backstage_page == "signatures"
}

/// #1652: Save says on the page why the signature can't be kept, and what was written stays.
#[test]
fn save_says_that_a_picture_is_a_file() {
    let mut w = with_a_picture_from_a_file();
    w.get_by_label("Save").click();
    w.run_steps(3);
    assert!(note(&w).contains("logo.png"), "{}", note(&w));
    assert!(w.state().session.signature_edit.as_ref().is_some_and(|e| e.dirty));
    assert!(w.state().session.mailbox.signature("Standard").unwrap().html().is_none(), "nothing was saved");
}

/// #1652: leaving the page doesn't throw away what can't be saved: the page comes back, saying
/// why, each time it is left with something new in it, and lets it go when left again as it is.
#[test]
fn leaving_the_page_with_a_picture_from_a_file_brings_it_back_once() {
    for page in [json!({"value": false}), json!({"value": true, "page": "info"})] {
        let mut w = with_a_picture_from_a_file();
        let leave = |w: &mut Window| {
            w.state_mut().execute("ui.backstage", page.clone()).unwrap();
            w.run_steps(3);
        };
        leave(&mut w);
        assert!(on_the_page(&w) && note(&w).contains("logo.png"), "{}", note(&w));
        w.state_mut().execute("signature.html", json!({"html": "<p>Avery Quinn</p><img src=\"logo.png\">"})).unwrap();
        w.run_steps(2);
        leave(&mut w);
        assert!(on_the_page(&w), "there is more to lose now");
        assert!(w.state().session.signature_edit.as_ref().is_some_and(|e| e.dirty));
        leave(&mut w);
        assert!(!on_the_page(&w) && w.state().session.signature_edit.is_none());
        assert!(kept_text(&w).contains("Dr Avery Quinn"), "the signature is as it was last saved");
    }
}

/// Put right after the page came back, it is saved as the page is left.
#[test]
fn a_signature_put_right_is_kept_when_the_page_is_left() {
    let mut w = with_a_picture_from_a_file();
    w.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
    w.run_steps(3);
    let right = "<p>Avery</p><img src=\"https://lumen.example/logo.png\">";
    w.state_mut().execute("signature.html", json!({"html": right})).unwrap();
    w.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
    w.run_steps(3);
    assert!(!on_the_page(&w));
    assert_eq!(w.state().session.mailbox.signature("Standard").unwrap().html(), Some(right));
}

/// Closing the window holds again for what was written since it was last held.
#[test]
fn closing_holds_again_for_more_changes() {
    let mut w = with_a_picture_from_a_file();
    assert!(!w.state_mut().close_requested());
    w.state_mut().execute("signature.html", json!({"html": "<p>Avery Quinn</p><img src=\"logo.png\">"})).unwrap();
    assert!(!w.state_mut().close_requested(), "there is more to lose now");
    assert!(w.state_mut().close_requested());
}

/// Told what leaving the page does, the owner hasn't been told what closing the window does, and
/// the other way round.
#[test]
fn leaving_the_page_and_closing_the_window_are_each_held_once() {
    let mut w = with_a_picture_from_a_file();
    w.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
    w.run_steps(3);
    assert!(on_the_page(&w) && note(&w).contains("Leave this page again"), "{}", note(&w));
    assert!(!w.state_mut().close_requested(), "nothing was said of closing");
    assert!(note(&w).contains("Close again"), "{}", note(&w));
    w.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
    w.run_steps(3);
    assert!(on_the_page(&w), "said of closing alone");
    assert!(w.state().session.signature_edit.as_ref().is_some_and(|e| e.dirty));
}

/// What was said of changes let go isn't said of the same changes made anew.
#[test]
fn the_same_changes_made_again_are_held_again() {
    let mut w = with_a_picture_from_a_file();
    for _ in 0..2 {
        for held in [true, false] {
            w.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
            w.run_steps(3);
            assert_eq!(on_the_page(&w), held);
        }
        w.state_mut().execute("ui.backstage", json!({"value": true, "page": "signatures"})).unwrap();
        w.state_mut().execute("signature.open", json!({"name": "Standard"})).unwrap();
        w.state_mut().execute("signature.html", json!({"html": "<p>Avery</p><img src=\"logo.png\">"})).unwrap();
        w.run_steps(2);
    }
}

/// Text that is too long to save is held again when more is typed after the page came back.
#[test]
fn more_text_in_a_signature_too_long_to_save_is_held_again() {
    let mut w = changed_signature();
    let leave = |w: &mut Window| {
        w.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
        w.run_steps(3);
        on_the_page(w)
    };
    w.state_mut().execute("compose.type", json!({"text": "a".repeat(mailcraft_model::signature::MAX_TEXT)})).unwrap();
    assert!(leave(&mut w), "it can't be saved");
    w.state_mut().execute("compose.type", json!({"text": " more"})).unwrap();
    assert!(leave(&mut w), "there is more to lose now");
    assert!(w.state().session.signature_edit.as_ref().unwrap().body.text().text().contains(" more"));
    assert!(!leave(&mut w));
}

/// So are details given since, which the HTML and the text don't show.
#[test]
fn details_given_since_are_held_too() {
    let mut w = changed_signature();
    // Made from details and then written by hand: details given now lay nothing out anew.
    w.state_mut().execute("signature.details", json!({"details": {"name": "Avery Quinn"}})).unwrap();
    w.state_mut().execute("signature.html", json!({"html": "<p>Dr Avery</p><img src=\"logo.png\">"})).unwrap();
    assert!(!w.state_mut().close_requested());
    w.state_mut().execute("signature.details", json!({"details": {"name": "Avery Quinn", "title": "Editor"}})).unwrap();
    let edit = w.state().session.signature_edit.as_ref().unwrap();
    assert!(edit.signature.html().is_some_and(|h| h.contains("logo.png")), "the owner's HTML stays");
    assert!(!w.state_mut().close_requested(), "there is more to lose now");
    assert!(w.state_mut().close_requested());
}

/// A close that already waited for the mailbox to be written doesn't come by itself once it is,
/// taken for the owner closing again.
#[test]
fn a_held_close_ends_the_wait_of_an_earlier_one() {
    let mut w = with_a_picture_from_a_file();
    w.state_mut().closing_after_save = Some(w.state().session.rev());
    assert!(!w.state_mut().close_requested());
    assert!(note(&w).contains("Close again"), "{}", note(&w));
    w.run_steps(5);
    assert!(w.state().closing_after_save.is_none() && !w.state().quit_requested, "only the owner closes it now");
    assert!(w.state().session.signature_edit.as_ref().is_some_and(|e| e.dirty));
    assert!(w.state_mut().close_requested());
}

/// An Open that waited for the mailbox to be written gives way to the close all the same: the
/// signature held would otherwise be saved into the mailbox opened over it.
#[test]
fn a_held_close_ends_the_wait_of_an_open() {
    let mut w = with_a_picture_from_a_file();
    w.state_mut().after_save = Some(("file.open".into(), json!({"path": "other.mailcraft"})));
    assert!(!w.state_mut().close_requested());
    assert!(note(&w).contains("Close again"), "{}", note(&w));
    assert!(w.state().after_save.is_none(), "it doesn't open any more");
    assert!(w.state().session.signature_edit.as_ref().is_some_and(|e| e.dirty));
}

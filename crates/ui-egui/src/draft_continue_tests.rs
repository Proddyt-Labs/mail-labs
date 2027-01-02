// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #651 in the window: a draft shown in the reading pane is marked Draft and has Continue editing
//! and Delete, not the ways to answer a received message; Enter on a selected draft opens it in the
//! composer; other mail has neither.

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use mailcraft_engine::Session;
use serde_json::json;

use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// The sample mailbox, in Drafts (`drafts`) or the Inbox, with the first message selected.
fn window(drafts: bool) -> Harness<'static, MailApp> {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    app.run("folder.select", json!({"kind": if drafts { "drafts" } else { "inbox" }})).unwrap();
    app.run("mail.first", json!({})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 700.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h
}

fn enter(h: &mut Harness<'static, MailApp>) {
    let m = egui::Modifiers::NONE;
    h.event(egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: m });
    h.step();
    h.event(egui::Event::Key { key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: m });
    h.run_steps(3);
}

#[test]
fn a_draft_in_the_reading_pane_is_marked_and_its_button_opens_it() {
    let mut h = window(true);
    assert!(h.state().hit.rect("draftTag", 0).is_some(), "Draft stands before the subject");
    assert!(h.state().session.compose.is_none());
    h.get_by_label("Continue editing").click();
    h.run_steps(4);
    assert!(h.state().session.compose.is_some(), "Continue editing opens the draft in the composer");
}

/// The button is ringed while it has the keyboard, and only then.
#[test]
fn continue_editing_shows_when_it_has_the_keyboard() {
    let mut h = window(true);
    let ring = crate::theme::Tokens::get(&h.ctx).focus_ring;
    let button = h.get_by_label("Continue editing").rect();
    let ringed = |h: &Harness<'static, MailApp>| {
        h.output().shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == ring && r.stroke.width > 0.0 && r.rect.contains_rect(button) && r.rect.width() < button.width() + 8.0)
        })
    };
    assert!(!ringed(&h));
    h.get_by_label("Continue editing").focus();
    h.run_steps(3);
    assert!(ringed(&h));
}

/// One whose last changes were lost with its content file (#3255): said over it in the reading
/// pane, and over the message being written once it is opened.
#[test]
fn a_draft_that_is_an_earlier_version_says_so_where_it_is_read_and_written() {
    const SAID: &str = "The text of this draft is an earlier version, from the server: what was written since was lost.";
    let mut h = window(true);
    assert!(h.query_by_label(SAID).is_none());
    let id = h.state().session.sel.messages[0];
    let m = h.state_mut().session.mailbox.message_mut(id).unwrap();
    m.server_draft.get_or_insert_with(Default::default).earlier = true;
    h.run_steps(4);
    assert!(h.query_by_label(SAID).is_some());
    h.get_by_label("Continue editing").click();
    h.run_steps(4);
    assert!(h.state().session.compose.is_some());
    assert!(h.query_by_label(SAID).is_some());
}

#[test]
fn continuing_a_draft_keeps_its_html_signature() {
    let mut h = window(false);
    let a = h.state_mut();
    let signature = "<table role='presentation' bgcolor='#c9e4ff'><tr><td>Avery Quinn</td></tr></table>";
    a.execute("signature.set", json!({"name": "Styled", "text": "Avery Quinn"})).unwrap();
    a.execute("signature.html", json!({"name": "Styled", "html": signature})).unwrap();
    a.execute("signature.defaults", json!({"new": "Styled"})).unwrap();
    a.run("mail.new", json!({"to": "kit@example.org", "subject": "Draft", "body": "Hello Kit"})).unwrap();
    let compose = a.session.compose.as_ref().unwrap();
    assert!(compose.signature_html_shown().is_some());
    let draft = a.run("compose.saveDraft", json!({})).unwrap()["draft"].as_u64().unwrap();
    a.run("compose.close", json!({})).unwrap();
    a.execute("signature.html", json!({"name": "Styled", "html": "<b>New default</b>"})).unwrap();
    a.run("folder.select", json!({"kind": "drafts"})).unwrap();
    a.run("mail.select", json!({"id": draft})).unwrap();
    h.run_steps(4);
    h.get_by_label("Continue editing").click();
    h.run_steps(4);

    let compose = h.state().session.compose.as_ref().unwrap();
    let shown = compose.signature_html_shown().expect("the saved HTML signature is shown below the editor");
    assert!(shown.contains("<table") && shown.contains("#c9e4ff") && shown.contains("Avery Quinn"), "{shown}");
    assert!(!shown.contains("New default"), "{shown}");
    assert!(h.state().hit.rect("composeSignature", 0).is_some());
}

#[test]
fn enter_on_a_selected_draft_opens_it() {
    let mut h = window(true);
    assert!(h.state().session.compose.is_none());
    enter(&mut h);
    assert!(h.state().session.compose.is_some());
}

#[test]
fn received_mail_has_no_bar_and_enter_does_not_compose() {
    let mut h = window(false);
    assert!(h.state().hit.rect("draftTag", 0).is_none());
    enter(&mut h);
    assert!(h.state().session.compose.is_none());
}

/// Every text the window draws.
fn drawn(h: &Harness<'static, MailApp>) -> Vec<String> {
    fn of(shape: &egui::Shape, into: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => into.push(text.galley.text().to_string()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| of(s, into)),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    h.output().shapes.iter().for_each(|s| of(&s.shape, &mut texts));
    texts
}

/// A saved reply in Drafts, selected, to somebody in To and in Cc.
fn reply_draft(width: f32) -> Harness<'static, MailApp> {
    let mut h = window(false);
    let a = h.state_mut();
    let id = a.session.selected_alone_now()[0];
    a.run("mail.reply", json!({"id": id})).unwrap();
    a.run("compose.set", json!({"to": "Kit Moss <kit@example.org>", "cc": "Ida Lund <ida@example.org>"})).unwrap();
    let draft = a.run("compose.saveDraft", json!({})).unwrap()["draft"].as_u64().unwrap();
    a.run("compose.close", json!({})).unwrap();
    a.run("folder.select", json!({"kind": "drafts"})).unwrap();
    a.run("mail.select", json!({"id": draft})).unwrap();
    h.set_size(egui::vec2(width, 700.0));
    h.run_steps(4);
    h
}

#[test]
fn a_draft_says_whom_it_is_from_and_to_in_full_and_offers_no_answer() {
    for width in [1280.0, 760.0] {
        let mut h = reply_draft(width);
        let texts = drawn(&h);
        let has = |what: &str| texts.iter().any(|t| t.contains(what));
        let own = h.state().session.mailbox.default_account().unwrap().address().email;
        for shown in ["From:", own.as_str(), "Kit Moss <kit@example.org>", "Ida Lund <ida@example.org>", "Continue editing"] {
            assert!(has(shown), "{width}: {shown}: {texts:?}");
        }
        let pane = h.state().hit.rect("draftTag", 0).expect("Draft before the subject");
        // (The ribbon has Reply too: only what stands beside the subject counts.)
        let beside = |label: &str| h.query_all_by_label(label).any(|n| n.rect().min.y >= pane.min.y - 60.0 && n.rect().min.x >= pane.min.x);
        assert!(beside("Delete"), "{width}");
        for gone in ["Reply", "Reply All", "Forward"] {
            assert!(!beside(gone), "{width}: {gone}");
        }
        // The conversation's other message, and not the draft itself.
        let draft = h.state().session.selected_alone_now()[0];
        assert!(h.state().hit.rect("conversationMessage", draft).is_none(), "{width}");
        let others = h.state_mut().session.conversation(draft);
        assert!(others.iter().any(|id| *id != draft && h.state().hit.rect("conversationMessage", *id).is_some()), "{width}");
    }
}

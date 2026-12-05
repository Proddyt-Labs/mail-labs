// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The attachment safety prompt reads from the right in Hebrew and is unchanged in English (#1683).

use egui::{PointerButton, Rect};
use egui_kittest::kittest::Queryable;
use mailcraft_model::Attachment;
use serde_json::json;

use crate::attachment_preview::Host;
use crate::i18n::{Lang, RestoreLanguage};
use crate::people_view::testing::{self, Window, click};
use crate::reading::attachment_key;

const A: u64 = 13;

/// The sample's message `A` holding one PDF, a preview helper that is never asked, the window in
/// `language`, and the prompt open.
fn prompt(language: &str) -> Window {
    prompt_in(language, "light")
}

fn prompt_in(language: &str, theme: &str) -> Window {
    let mut h = testing::window("view.mail");
    let app = h.state_mut();
    app.execute("ui.theme", json!({"value": theme})).unwrap();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    app.execute("ui.language", json!({"language": language})).unwrap();
    app.ui.attachment_previews = true;
    app.session.mailbox.message_mut(A).unwrap().attachments = vec![Attachment::new("notes.pdf", "application/pdf", b"%PDF-1.7 test".to_vec())];
    app.services.attachment_preview = Some(Host { pdf: true, images: false, render: Box::new(|_| std::sync::mpsc::channel().1) });
    app.run("mail.select", json!({"id": A})).unwrap();
    h.run_steps(9);
    let chip = h.state().hit.rect_in(0, "attachment", attachment_key(A, 0)).unwrap().center();
    click(&mut h, chip, PointerButton::Primary, 1);
    h.run_steps(30);
    h
}

fn rect(h: &Window, name: &str) -> Rect {
    h.state().hit.rect(name, A).unwrap_or_else(|| panic!("no {name}"))
}

/// Where the prompt's three kinds of part are: the icon, the notice's first line, the button, the checkbox's row.
fn parts(h: &Window, notice: &str, check: &str) -> (Rect, Rect, Rect, Rect) {
    (rect(h, "attachmentPreviewWarning"), h.get_by_label(notice).rect(), rect(h, "attachmentPreviewStart"), h.get_by_label(check).rect())
}

/// Shots of the prompt in both languages and themes when `MAILCRAFT_SHOTS_DIR` says where (as
/// the headless shots in `ui_shot` are taken).
#[test]
fn shots_of_the_prompt() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let _language = RestoreLanguage::hold();
    for (language, theme) in [("en", "light"), ("en", "dark"), ("he", "light"), ("he", "dark")] {
        let mut h = prompt_in(language, theme);
        h.render().unwrap().save(std::path::Path::new(&dir).join(format!("attachment-{language}-{theme}.png"))).unwrap();
    }
}

#[test]
fn english_keeps_the_icon_left_and_the_column_left_aligned() {
    let _language = RestoreLanguage::hold();
    let h = prompt("en");
    let (icon, text, button, check) = parts(&h, "Preview files only when you trust the sender.", "Ask before previewing this type of file");
    assert!(icon.max.x <= text.min.x, "icon {icon:?} left of the text {text:?}");
    assert!((button.min.x - text.min.x).abs() < 1.0, "the button starts where the text does: {button:?} {text:?}");
    assert!((check.min.x - text.min.x).abs() < 1.0, "the checkbox starts where the text does: {check:?} {text:?}");
}

#[test]
fn hebrew_puts_the_icon_at_the_right_and_mirrors_the_controls() {
    let _language = RestoreLanguage::hold();
    let h = prompt("he");
    assert_eq!(crate::i18n::current(), Lang::Hebrew);
    let (icon, text, button, check) =
        parts(&h, Lang::Hebrew.t("Preview files only when you trust the sender."), Lang::Hebrew.t("Ask before previewing this type of file"));
    assert!(icon.min.x >= text.max.x, "icon {icon:?} right of the text {text:?}");
    assert!(button.max.x <= icon.min.x && (button.max.x - text.max.x).abs() < 1.0, "the button ends where the text does: {button:?} {text:?}");
    assert!(check.max.x <= icon.min.x && (check.max.x - text.max.x).abs() < 1.0, "the checkbox ends where the text does: {check:?} {text:?}");
}

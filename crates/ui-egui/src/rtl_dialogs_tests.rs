// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dialogs and File pages that mirror in Hebrew (#1683) draw without a panic (egui refuses a
//! right-aligned layout over an unbounded width with a NaN rectangle) and stay inside the window.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;

use crate::i18n::RestoreLanguage;
use crate::people_view::testing::{self, Window};

fn window(language: &str, theme: &str) -> Window {
    let mut h = testing::window("view.mail");
    let app = h.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    app.execute("ui.language", json!({"language": language})).unwrap();
    app.execute("ui.theme", json!({"value": theme})).unwrap();
    app.run("mail.select", json!({"id": 13})).unwrap();
    h.run_steps(4);
    h
}

/// A dialog (`ui.dialog`) or a File page, and what to call its shot.
const SHOWN: [(&str, &str); 8] = [
    ("addReminder", "reminder"),
    ("folderProperties", "folder-properties"),
    ("viewSource", "view-source"),
    ("goToDate", "go-to-date"),
    ("about", "about-dialog"),
    ("page:info", "file-info"),
    ("page:options", "file-options"),
    ("page:about", "file-about"),
];

fn show(h: &mut Window, what: &str) {
    let app = h.state_mut();
    match what.strip_prefix("page:") {
        Some(page) => app.execute("ui.backstage", json!({"value": true, "page": page})).unwrap(),
        None if what == "viewSource" => app.run("ui.dialog", json!({"name": what, "id": 13})).unwrap(),
        None => app.run("ui.dialog", json!({"name": what})).unwrap(),
    };
    h.run_steps(8);
}

#[test]
fn hebrew_dialogs_and_pages_draw_inside_the_window() {
    let _language = RestoreLanguage::hold();
    for (what, name) in SHOWN {
        for theme in ["light", "dark"] {
            let mut h = window("he", theme);
            show(&mut h, what);
            let screen = h.ctx.content_rect();
            assert!(screen.is_finite() && screen.width() > 0.0, "{name}");
            if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
                h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}-he-{theme}.png"))).unwrap();
            }
        }
    }
}

/// Every other screen the layout touches: how to bring it up on a window that has the sample mailbox in front.
const MORE: [(&str, fn(&mut Window)); 16] = [
    ("advanced-search", |h| drop(h.state_mut().execute("ui.advancedSearch", json!({})))),
    ("find", |h| compose_dialog(h, "find")),
    ("replace", |h| compose_dialog(h, "replace")),
    ("symbol", |h| compose_dialog(h, "symbol")),
    ("check-names", |h| {
        compose(h);
        let app = h.state_mut();
        if let Some(compose) = app.session.compose_id() {
            let people =
                vec![json!({"name": "Ada Lovelace", "email": "ada@example.org"}), json!({"name": "Ada Byron", "email": "ada.b@example.org"})];
            app.dialog = Some(crate::dialogs::Dialog::NameChoice(Box::new(crate::check_names::NameChoice::sample(compose, "ada", people))));
        }
    }),
    ("automatic-replies", |h| {
        // An account that has them (a Microsoft 365 one, invented), or the dialog says why it won't open.
        let app = h.state_mut();
        let added = app.execute("account.add", json!({"email": "ada@example.org", "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"}));
        if let Some(owner) = added.ok().and_then(|a| a["id"].as_u64()) {
            let _ = app.run("ui.dialog", json!({"name": "automaticReplies", "account": owner}));
        }
    }),
    ("contributors", |h| drop(h.state_mut().run("ui.dialog", json!({"name": "contributors"})))),
    ("testers", |h| drop(h.state_mut().run("ui.dialog", json!({"name": "testers"})))),
    ("update-question", |h| h.state_mut().updates.asking = true),
    ("settings-notice", |h| h.state_mut().settings_unread = Some(crate::SettingsUnread::SetAside("ui.json.old".into()))),
    ("settings-notice-left", |h| h.state_mut().settings_unread = Some(crate::SettingsUnread::LeftInPlace)),
    ("page-open", |h| page(h, "open")),
    ("page-signatures", |h| page(h, "signatures")),
    ("options-scrolled", |h| {
        page(h, "options");
        h.hover_at(egui::pos2(700.0, 400.0));
        for _ in 0..40 {
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -6.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            });
            h.step();
        }
    }),
    ("date-picker", |h| {
        h.state_mut().run("ui.dialog", json!({"name": "task"})).unwrap();
        h.run_steps(6);
        if let Some(b) = h.query_all_by_label(tl!("Pick a date")).next() {
            b.click();
        }
    }),
    ("attachment-prompt", |h| {
        use mailcraft_model::Attachment;
        let app = h.state_mut();
        app.ui.attachment_previews = true;
        let Ok(m) = app.session.mailbox.message_mut(13) else { return };
        m.attachments = vec![Attachment::new("notes.pdf", "application/pdf", b"%PDF-1.7 test".to_vec())];
        app.services.attachment_preview =
            Some(crate::attachment_preview::Host { pdf: true, images: false, render: Box::new(|_| std::sync::mpsc::channel().1) });
        app.run("mail.select", json!({"id": 13})).unwrap();
        h.run_steps(9);
        if let Some(chip) = h.state().hit.rect_in(0, "attachment", crate::reading::attachment_key(13, 0)) {
            testing::click(h, chip.center(), egui::PointerButton::Primary, 1);
            h.run_steps(30);
        }
    }),
];

fn compose(h: &mut Window) {
    h.state_mut().execute("mail.new", json!({})).unwrap();
    h.run_steps(4);
}

fn compose_dialog(h: &mut Window, name: &str) {
    compose(h);
    h.state_mut().run("ui.dialog", json!({"name": name})).unwrap();
}

fn page(h: &mut Window, page: &str) {
    h.state_mut().execute("ui.backstage", json!({"value": true, "page": page})).unwrap();
}

/// Draws `setup`'s screen in `language` and `theme` at `size`, a few frames over, giving back the window.
fn drawn(language: &str, theme: &str, size: egui::Vec2, setup: fn(&mut Window)) -> Window {
    let mut h = window(language, theme);
    h.set_size(size);
    setup(&mut h);
    h.run_steps(10);
    let screen = h.ctx.content_rect();
    assert!(screen.is_finite() && screen.width() > 0.0);
    h
}

/// Whether the screen `name` came up (the ones that are dialogs, the prompt, the picker) as `drawn` asked.
fn shown_up(h: &Window, name: &str) -> bool {
    match name {
        "attachment-prompt" => h.state().hit.rect("attachmentPreviewWarning", 13).is_some(),
        "date-picker" => egui::Popup::is_any_open(&h.ctx),
        "update-question" => h.state().hit.rect("updateYes", 0).is_some(),
        "settings-notice" | "settings-notice-left" => h.state().hit.rect("settingsNoticeOk", 0).is_some(),
        "advanced-search" => h.state().hit.rect("advancedSearch", 0).is_some(),
        n if n.starts_with("page-") || n == "options-scrolled" => h.state().ui.backstage,
        "automatic-replies" => matches!(h.state().dialog, Some(crate::dialogs::Dialog::AutomaticReplies(_))),
        _ => h.state().dialog.is_some(),
    }
}

/// Every screen, in Hebrew, light and dark, at the usual width, at a phone's, and short.
#[test]
fn every_hebrew_screen_draws_without_a_panic() {
    let _language = RestoreLanguage::hold();
    for (name, setup) in MORE {
        for theme in ["light", "dark"] {
            for size in [egui::vec2(1280.0, 800.0), egui::vec2(320.0, 600.0), egui::vec2(120.0, 200.0), egui::vec2(1280.0, 250.0)] {
                let mut h = drawn("he", theme, size, setup);
                if size.x > 1000.0 && size.y > 500.0 {
                    assert!(shown_up(&h, name), "{name} is on screen");
                }
                if let (Ok(dir), true) = (std::env::var("MAILCRAFT_SHOTS_DIR"), size.x > 1000.0 && size.y > 500.0) {
                    h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}-he-{theme}.png"))).unwrap();
                }
            }
        }
    }
    for (what, name) in SHOWN {
        for size in [egui::vec2(320.0, 600.0), egui::vec2(120.0, 200.0)] {
            let mut h = window("he", "light");
            h.set_size(size);
            show(&mut h, what);
            assert!(h.ctx.content_rect().is_finite(), "{name}");
        }
    }
}

/// The same screens in English still draw (nothing there mirrors).
#[test]
fn every_english_screen_draws_at_a_narrow_width() {
    let _language = RestoreLanguage::hold();
    for (_, setup) in MORE {
        drawn("en", "light", egui::vec2(320.0, 600.0), setup);
    }
}

/// The English shots to compare with, when `MAILCRAFT_SHOTS_DIR` says where.
#[test]
fn english_shots() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let _language = RestoreLanguage::hold();
    for (what, name) in SHOWN {
        for theme in ["light", "dark"] {
            let mut h = window("en", theme);
            show(&mut h, what);
            h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}-en-{theme}.png"))).unwrap();
        }
    }
}

/// A wrapped Hebrew tile detail (#1683): every row ends at the origin, give or take a glyph's side bearing (unequal left-aligned rows are many pixels apart).
#[test]
fn a_wrapped_hebrew_detail_ends_every_row_at_the_right_edge() {
    let t = crate::theme::Tokens::light();
    let detail = "שלום עולם זה טקסט ארוך מאוד שנשבר לשתי שורות בגדלים שונים כדי לבדוק יישור";
    let ctx = egui::Context::default();
    let mut ends = vec![];
    let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
        let galley = ui.fonts_mut(|f| f.layout_job(crate::backstage::detail_job(detail, 200.0, &t, true)));
        ends = galley.rows.iter().map(|r| r.rect().max.x).collect();
    });
    frame.textures_delta.clear();
    assert!(ends.len() >= 2, "wraps: {ends:?}");
    assert!(ends.iter().all(|x| x.abs() < 1.0), "{ends:?}");
}

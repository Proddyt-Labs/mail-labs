// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A question whose yes deletes for good has a red button to go ahead, to stress that it can't be
//! undone (#3342); and Empty Folder on Deleted Items says which folders stay.

use egui::{Color32, Shape, vec2};
use egui_kittest::kittest::Queryable;
use mailcraft_model::{Account, AccountKind, FolderKind, Id, Message};
use serde_json::json;

use crate::MailApp;
use crate::dialogs::{Dialog, Question, confirmation};
use crate::people_view::testing;
use crate::theme::{Accent, DarkStyle, Tokens};

fn window() -> testing::Window {
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    w
}

fn account(app: &mut MailApp, kind: AccountKind) -> (Id, Id) {
    let mb = &mut app.session.mailbox;
    let id = mb.add_account(Account { email: "noor@example.org".into(), kind, ..Default::default() });
    (mb.folder_of_kind(id, FolderKind::Inbox).unwrap(), mb.folder_of_kind(id, FolderKind::Deleted).unwrap())
}

fn folder(app: &mut MailApp, parent: Id, name: &str) -> Id {
    let account = app.session.mailbox.folder(parent).unwrap().account;
    app.session.mailbox.add_folder(account, Some(parent), name).unwrap()
}

fn mail(app: &mut MailApp, folder: Id) -> Id {
    app.session.mailbox.add_message(Message { folder, subject: "Mail".into(), ..Default::default() }).unwrap()
}

fn ask(app: &MailApp, command: &str, params: serde_json::Value) -> Option<Question> {
    confirmation(app, command, &params)
}

#[test]
fn only_a_question_that_deletes_for_good_has_the_red_button() {
    let mut w = window();
    let app = w.state_mut();
    let (inbox, bin) = account(app, AccountKind::Local);
    let clients = folder(app, inbox, "Clients");
    let m = mail(app, clients);
    mail(app, bin);
    let contact = app.session.mailbox.contacts.keys().next().copied().unwrap();
    // Red: for good.
    assert!(ask(app, "mail.deletePermanently", json!({"id": m})).unwrap().permanent, "Delete Permanently");
    assert!(ask(app, "folder.empty", json!({"id": bin})).unwrap().permanent, "Empty Folder, Deleted Items");
    assert!(ask(app, "people.delete", json!({"id": contact})).unwrap().permanent, "Delete Contact");
    let kept = mail(app, bin);
    assert!(ask(app, "mail.delete", json!({"id": kept})).unwrap().permanent, "Delete in Deleted Items");
    for in_browser in [false, true] {
        assert!(crate::data_removal::question(in_browser, &[]).permanent, "Remove MailCraft's Data, in the browser {in_browser}");
    }
    // Not red: to Deleted Items, or not a deletion.
    let to_bin = ask(app, "folder.empty", json!({"id": clients})).unwrap();
    assert!(!to_bin.permanent, "Empty Folder to Deleted Items");
    assert!(!ask(app, "folder.delete", json!({"id": clients})).unwrap().permanent, "Delete Folder to Deleted Items");
    app.execute("folder.delete", json!({"id": clients})).unwrap();
    assert!(ask(app, "folder.delete", json!({"id": clients})).unwrap().permanent, "Delete Folder for good");
    let account = app.session.mailbox.folder(bin).unwrap().account;
    assert!(!ask(app, "account.remove", json!({"id": account})).unwrap().permanent, "Remove Account");
}

#[test]
fn the_label_on_the_red_button_reads_in_every_look() {
    let mut worst = (f32::MAX, String::new());
    let mut looks = Vec::new();
    for accent in Accent::ALL {
        for high in [false, true] {
            looks.push((format!("{} light {high}", accent.code()), Tokens::build(false, accent, high), high));
            looks.push((format!("{} classic light {high}", accent.code()), Tokens::build_classic(accent, None, high), high));
            looks.push((format!("{} dark {high}", accent.code()), Tokens::build(true, accent, high), high));
            looks.push((format!("{} blue dark {high}", accent.code()), Tokens::build_dark(DarkStyle::Blue, accent, high), high));
        }
    }
    for (name, t, high) in looks {
        let need = if high { 7.0 } else { 4.5 };
        for (state, fill) in [("rest", t.danger), ("hover", t.danger_hover)] {
            let got = ratio(t.on_danger, fill);
            if got < worst.0 {
                worst = (got, format!("{name} {state}"));
            }
            assert!(got >= need, "{name} {state}: {got:.2} needs {need}");
        }
    }
    println!("lowest contrast of the label on the red button: {:.2} ({})", worst.0, worst.1);
}

fn ratio(a: Color32, b: Color32) -> f32 {
    let l = |c: Color32| {
        let ch = |v: u8| {
            let c = f32::from(v) / 255.0;
            if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    };
    let (a, b) = (l(a), l(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn rects(shapes: &[Shape], out: &mut Vec<egui::epaint::RectShape>) {
    for s in shapes {
        match s {
            Shape::Rect(r) => out.push(r.clone()),
            Shape::Vec(v) => rects(v, out),
            _ => {}
        }
    }
}

fn drawn(h: &egui_kittest::Harness<'_, ()>) -> Vec<egui::epaint::RectShape> {
    let shapes: Vec<Shape> = h.output().shapes.iter().map(|c| c.shape.clone()).collect();
    let mut out = Vec::new();
    rects(&shapes, &mut out);
    out
}

/// The red button is as big as the ordinary one, is named for a screen reader, shows the keyboard's
/// focus clearly and is red under the pointer too.
#[test]
fn the_red_button_has_the_size_the_name_and_the_focus_of_a_button() {
    let sizes = std::cell::RefCell::new(Vec::new());
    let tokens = std::cell::RefCell::new(Tokens::light());
    let mut h = egui_kittest::Harness::builder().build_ui(|ui| {
        *tokens.borrow_mut() = Tokens::get(ui.ctx());
        let a = ui.add(egui::Button::new("Delete").min_size(vec2(72.0, 26.0)));
        let b = crate::widgets::danger_button(ui, "Delete", vec2(72.0, 26.0));
        *sizes.borrow_mut() = vec![a.rect.size(), b.rect.size()];
    });
    h.run();
    let sizes = sizes.borrow().clone();
    assert_eq!(sizes[0], sizes[1], "the same size");
    let t = *tokens.borrow();
    assert!(drawn(&h).iter().any(|r| r.fill == t.danger), "red at rest");
    // Named as a button, for the screen reader (two of them: the plain one and the red one).
    assert_eq!(h.get_all_by_label("Delete").count(), 2);
    // Focus: a ring of two points in the text's colour, outside the button, and a different fill from before.
    h.get_all_by_label("Delete").last().unwrap().focus();
    h.run();
    let ring = drawn(&h).into_iter().find(|r| r.stroke.width >= 2.0 && r.stroke.color == t.text);
    assert!(ring.is_some(), "a ring shows the keyboard is on it");
    // Under the pointer.
    let at = h.get_all_by_label("Delete").last().unwrap().rect().center();
    h.hover_at(at);
    h.run();
    assert!(drawn(&h).iter().any(|r| r.fill == t.danger_hover), "the hover is a red too");
}

/// Both layouts of the answers draw it, the stacked one with the red answer first; Cancel stays plain.
#[test]
fn both_layouts_draw_the_red_button_and_cancel_stays_plain() {
    let t = Tokens::light();
    for stacked in [false, true] {
        let mut w = window();
        let mut ask = Question::new("Delete Folder", "It will be permanently deleted.".into(), "Delete", serde_json::Value::Null).permanent();
        if stacked {
            ask = ask.or("Other way", json!({"a": 1})).or("Another way", json!({"b": 1}));
        }
        w.state_mut().dialog = Some(Dialog::Confirm { command: "folder.delete".into(), params: json!({}), ask: Box::new(ask) });
        // (Red once it answers.)
        w.run_steps(45);
        let shapes: Vec<Shape> = w.output().shapes.iter().map(|c| c.shape.clone()).collect();
        let mut all = Vec::new();
        rects(&shapes, &mut all);
        let action = w.state().hit.rect("questionAction", 0).expect("the action is drawn");
        let reds: Vec<_> = all.iter().filter(|r| r.fill == t.danger).collect();
        assert_eq!(reds.len(), 1, "stacked {stacked}: one red button");
        assert!(reds[0].rect.contains_rect(action.shrink(2.0)) || action.contains_rect(reds[0].rect.shrink(2.0)), "{stacked}: it is the action");
        let cancel = w.state().hit.rect("questionCancel", 0).expect("cancel");
        assert!(!all.iter().any(|r| r.fill == t.danger && r.rect.intersects(cancel)), "Cancel isn't red");
        assert_eq!(action.height(), if stacked { 28.0 } else { 26.0 }, "stacked {stacked}: the size stays");
    }
}

#[test]
fn the_keyboard_starts_where_it_did() {
    let mut w = window();
    let app = w.state_mut();
    let (inbox, bin) = account(app, AccountKind::Local);
    let m = mail(app, inbox);
    let clients = folder(app, bin, "Clients");
    assert!(ask(app, "mail.deletePermanently", json!({"id": m})).unwrap().focus_action, "Delete Permanently");
    assert!(!ask(app, "folder.delete", json!({"id": clients})).unwrap().focus_action, "Delete Folder");
    assert!(!ask(app, "folder.empty", json!({"id": bin})).unwrap().focus_action, "Empty Folder");
}

fn kept_archive(app: &mut MailApp, bin: Id, mails: usize) -> Id {
    let mb = &mut app.session.mailbox;
    let archive = mb.folder_of_kind(mb.folder(bin).unwrap().account, FolderKind::Archive).unwrap();
    mb.folder_mut(archive).unwrap().set_parent(Some(bin));
    for _ in 0..mails {
        mail(app, archive);
    }
    archive
}

#[test]
fn emptying_deleted_items_says_which_standard_folders_with_mail_stay() {
    let mut w = window();
    let app = w.state_mut();
    let (_, bin) = account(app, AccountKind::Local);
    let clients = folder(app, bin, "Clients");
    mail(app, clients);
    // An Archive without mail: nothing to say.
    let archive = kept_archive(app, bin, 0);
    let text = ask(app, "folder.empty", json!({"id": bin})).unwrap().text;
    assert_eq!(text, "Everything in \"Deleted Items\" will be permanently deleted: 1 message, 1 folder.");
    // With mail, after what is deleted.
    mail(app, archive);
    let text = ask(app, "folder.empty", json!({"id": bin})).unwrap().text;
    assert_eq!(text, "Everything in \"Deleted Items\" will be permanently deleted: 1 message, 1 folder. \"Archive\" and the mail in it stay.");
    // Another one that stays: one sentence each.
    let theirs = folder(app, bin, "Theirs");
    app.session.mailbox.folder_mut(theirs).unwrap().server = Some(mailcraft_model::ServerFolder { well_known: true, ..Default::default() });
    mail(app, theirs);
    let text = ask(app, "folder.empty", json!({"id": bin})).unwrap().text;
    assert!(text.ends_with("1 folder. \"Archive\" and the mail in it stay. \"Theirs\" and the mail in it stay."), "{text}");
    // Not on a question that goes to Deleted Items, nor on Delete Folder.
    let inbox = app.session.mailbox.folder_of_kind(app.session.mailbox.folder(bin).unwrap().account, FolderKind::Inbox).unwrap();
    mail(app, inbox);
    assert!(!ask(app, "folder.empty", json!({"id": inbox})).unwrap().text.contains("stay"));
    assert!(!ask(app, "folder.delete", json!({"id": clients})).unwrap().text.contains("stay"));
}

/// A shot of Empty Folder on Deleted Items with an Archive that stays, when `MAILCRAFT_SHOTS_DIR`
/// says where (no command puts a standard folder there: a server's listing does).
#[test]
fn shots_of_emptying_with_a_folder_that_stays() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    for theme in ["light", "dark"] {
        let mut w = window();
        w.state_mut().execute("ui.theme", json!({"value": theme})).unwrap();
        let app = w.state_mut();
        let (_, bin) = account(app, AccountKind::Local);
        let clients = folder(app, bin, "Clients");
        mail(app, clients);
        let archive = kept_archive(app, bin, 3);
        let _ = archive;
        app.execute("folder.select", json!({"id": bin})).unwrap();
        let ran = w.state_mut().run("folder.empty", json!({"id": bin})).unwrap();
        assert_eq!(ran["pending"], "confirm");
        w.run_steps(4);
        w.render().unwrap().save(std::path::Path::new(&dir).join(format!("red-empty-deleted-archive-{theme}.png"))).unwrap();
    }
}

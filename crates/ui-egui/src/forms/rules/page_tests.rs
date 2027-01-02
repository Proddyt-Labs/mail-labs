// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Rules dialog laid out as Outlook's list of rules (#566): a search by name, a rule opened
//! to show what it does, its menu, and the New rule page in the lists' place.

use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT as _, Queryable as _};

use super::*;
use crate::people_view::testing::key;
use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// A window with rules `names`, each marking mail with "x" in its subject read, and the Rules
/// dialog open.
fn window(names: &[&str]) -> Harness<'static, MailApp> {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    for name in names {
        let rule = json!({"name": name, "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]});
        app.execute("rules.add", rule).unwrap();
    }
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    h
}

/// Type `text` in the dialog's search field, in place of what is there: the window's own search
/// box is the other text field.
fn type_search(h: &mut Harness<'_, MailApp>, text: &str) {
    h.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().focus();
    h.run_steps(2);
    h.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().set_text_value_accesskit(text);
    h.run_steps(3);
}

fn names(h: &Harness<'_, MailApp>) -> Vec<String> {
    h.state().session.mailbox.rules.iter().map(|r| r.name.clone()).collect()
}

#[test]
fn the_search_shows_the_rules_by_name_and_a_rule_moves_among_them_all() {
    let mut h = window(&["Alpha", "Beta", "Gamma"]);
    assert!(h.query_by_label("Alpha").is_some() && h.query_by_label("Gamma").is_some());
    type_search(&mut h, "GAM");
    assert!(h.query_by_label("Alpha").is_none() && h.query_by_label("Beta").is_none());
    assert!(h.query_by_label("Gamma").is_some());
    // Gamma alone is shown, and still goes up past Beta, which the search leaves out; it can't go
    // down, being last.
    h.get_by_label("Move the rule Gamma down: it runs later").click();
    h.run_steps(3);
    assert_eq!(names(&h), ["Alpha", "Beta", "Gamma"]);
    h.get_by_label("Move the rule Gamma up: it runs earlier").click();
    h.run_steps(3);
    assert_eq!(names(&h), ["Alpha", "Gamma", "Beta"]);
    // A search nothing has.
    type_search(&mut h, "zzz");
    assert!(h.query_by_label("No rule here has that name.").is_some());
}

/// The search finds a rule by any part of its name, ignoring case and accents, as the folder
/// searches do: "Café news" by "cafe", "Straße" by "STRASSE".
#[test]
fn the_search_finds_a_name_whatever_its_case_and_accents() {
    let mut h = window(&["Café news", "Straße"]);
    type_search(&mut h, "cafe");
    assert!(h.query_by_label("Café news").is_some() && h.query_by_label("Straße").is_none());
    type_search(&mut h, "STRASSE");
    assert!(h.query_by_label("Straße").is_some() && h.query_by_label("Café news").is_none());
}

#[test]
fn a_rule_opened_says_what_it_does_and_its_menu_runs_and_deletes_it() {
    let mut h = window(&["Alpha", "Beta"]);
    assert!(h.query_by_label("subject contains \"x\"").is_none());
    // Its button, and its name, say to a screen reader whose it is and whether it is open.
    let open = |h: &Harness<'_, MailApp>, label: &str| h.get_by_label(label).accesskit_node().data().is_expanded();
    assert_eq!((open(&h, "What the rule Alpha does"), open(&h, "Alpha")), (Some(false), Some(false)));
    h.get_by_label("What the rule Alpha does").click();
    h.run_steps(3);
    assert_eq!((open(&h, "What the rule Alpha does"), open(&h, "Alpha")), (Some(true), Some(true)));
    assert!(h.query_by_label("subject contains \"x\"").is_some() && h.query_by_label("mark it as read").is_some());
    // The name opens and closes it too.
    h.get_by_label("Alpha").click();
    h.run_steps(3);
    assert!(h.query_by_label("mark it as read").is_none());
    // Its menu: run it now over the folder in view, delete it.
    h.get_by_label("More for the rule Alpha").click();
    h.run_steps(3);
    h.get_by_label("Run Rule Now").click();
    h.run_steps(3);
    assert!(h.query(By::new().label_contains("changed")).is_some());
    h.get_by_label("More for the rule Alpha").click();
    h.run_steps(3);
    h.get_by_label("Delete Rule").click();
    h.run_steps(3);
    h.run_steps(45);
    h.get_by_label("Delete").click();
    h.run_steps(3);
    assert_eq!(names(&h), ["Beta"]);
}

/// Delete Rule asks first, over the lists, as Outlook does: Cancel and Escape leave the rule and
/// the window as they were, and Delete deletes it (#786).
#[test]
fn delete_rule_asks_first() {
    let mut h = window(&["Alpha", "Beta"]);
    let ask = |h: &mut Harness<'_, MailApp>| {
        h.get_by_label("More for the rule Alpha").click();
        h.run_steps(3);
        h.get_by_label("Delete Rule").click();
        h.run_steps(3);
    };
    let asked = |h: &Harness<'_, MailApp>| h.query_by_label("The rule \"Alpha\" will be deleted.").is_some();
    let rules_open = |h: &Harness<'_, MailApp>| h.state().dialog.as_ref().map(crate::dialogs::Dialog::name) == Some("rules");
    ask(&mut h);
    assert!(asked(&h) && rules_open(&h));
    assert_eq!(names(&h), ["Alpha", "Beta"]);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!asked(&h) && rules_open(&h));
    assert_eq!(names(&h), ["Alpha", "Beta"]);
    // Escape answers the question alone: the window stays.
    ask(&mut h);
    assert!(asked(&h));
    key(&mut h, egui::Key::Escape);
    h.run_steps(3);
    assert!(!asked(&h) && rules_open(&h));
    assert_eq!(names(&h), ["Alpha", "Beta"]);
    ask(&mut h);
    h.run_steps(45);
    h.get_by_label("Delete").click();
    h.run_steps(3);
    assert!(!asked(&h) && rules_open(&h));
    assert_eq!(names(&h), ["Beta"]);
}

/// The question's Delete is red (#3440's button), and Cancel stays plain.
#[test]
fn delete_rules_question_has_the_red_button() {
    fn fills(shape: &egui::epaint::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
        match shape {
            egui::epaint::Shape::Rect(r) => out.push((r.rect, r.fill)),
            egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| fills(s, out)),
            _ => {}
        }
    }
    let mut h = window(&["Alpha"]);
    h.get_by_label("More for the rule Alpha").click();
    h.run_steps(3);
    h.get_by_label("Delete Rule").click();
    h.run_steps(45);
    let danger = crate::theme::Tokens::get(&h.ctx).danger;
    let mut drawn = Vec::new();
    h.output().shapes.iter().for_each(|c| fills(&c.shape, &mut drawn));
    let red = |at: egui::Pos2| drawn.iter().any(|(r, fill)| *fill == danger && r.contains(at));
    assert!(red(h.get_by_label("Delete").rect().center()));
    assert!(!red(h.get_by_label("Cancel").rect().center()));
}

/// A rule deleted elsewhere while its question is up (an agent, the server's answer): the
/// question goes, and its Delete can't reach another rule (#786).
#[test]
fn a_rule_gone_under_its_question_closes_it() {
    let mut h = window(&["Alpha", "Beta"]);
    h.get_by_label("More for the rule Alpha").click();
    h.run_steps(3);
    h.get_by_label("Delete Rule").click();
    h.run_steps(3);
    assert!(h.query_by_label("The rule \"Alpha\" will be deleted.").is_some());
    let alpha = h.state().session.mailbox.rules.iter().find(|r| r.name == "Alpha").unwrap().id;
    h.state_mut().execute("rules.remove", json!({"id": alpha})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("The rule \"Alpha\" will be deleted.").is_none() && h.query_by_label("Delete").is_none());
    assert_eq!(names(&h), ["Beta"]);
    assert_eq!(h.state().dialog.as_ref().map(crate::dialogs::Dialog::name), Some("rules"));
}

/// A rule's menu left open while the list changes under it (as a server's answer reorders it)
/// stays with its rule: Delete Rule deletes the rule whose menu was opened, not the one now in
/// its row (#786).
#[test]
fn a_rules_menu_stays_with_its_rule_when_the_list_changes_under_it() {
    let mut h = window(&["Alpha", "Beta", "Gamma"]);
    h.get_by_label("More for the rule Beta").click();
    h.run_steps(3);
    assert!(h.query_by_label("Delete Rule").is_some());
    let gamma = h.state().session.mailbox.rules.iter().find(|r| r.name == "Gamma").unwrap().id;
    h.state_mut().execute("rules.move", json!({"id": gamma, "direction": "up"})).unwrap();
    h.run_steps(3);
    assert_eq!(names(&h), ["Alpha", "Gamma", "Beta"]);
    h.get_by_label("Delete Rule").click();
    h.run_steps(3);
    assert!(h.query_by_label("The rule \"Beta\" will be deleted.").is_some());
    h.run_steps(45);
    h.get_by_label("Delete").click();
    h.run_steps(3);
    assert_eq!(names(&h), ["Alpha", "Gamma"]);
}

/// Enter on a rule's Move Up, twice, moves that rule up twice: the keyboard stays on the rule as
/// its row changes, not on the row's place, where the second Enter would move the rule now
/// there back down (#786).
#[test]
fn the_keyboard_stays_on_a_rule_as_it_moves() {
    let mut h = window(&["Alpha", "Beta", "Gamma"]);
    h.get_by_label("Move the rule Gamma up: it runs earlier").focus();
    h.run_steps(2);
    key(&mut h, egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(names(&h), ["Alpha", "Gamma", "Beta"]);
    key(&mut h, egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(names(&h), ["Gamma", "Alpha", "Beta"]);
}

#[test]
fn new_rule_takes_the_lists_place_and_cancel_makes_nothing() {
    let mut h = window(&["Alpha"]);
    assert!(h.query_by_label("Add Rule").is_none());
    h.get_by_label("New Rule").click();
    h.run_steps(3);
    // The page of the new rule, with its parts each in a box, and the lists gone.
    for said in ["Conditions", "Exceptions", "Actions", "Add Rule", "Cancel"] {
        assert!(h.query_by_label(said).is_some(), "{said}");
    }
    // (The page's title is New Rule too: the lists' button is what is gone.)
    let new_rule = || By::new().role(egui::accesskit::Role::Button).label("New Rule");
    assert!(h.query_by_label("Alpha").is_none() && h.query(new_rule()).is_none());
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.query_by_label("Alpha").is_some() && h.query_by_label("Add Rule").is_none());
    assert_eq!(names(&h), ["Alpha"]);
    assert_eq!(h.state().dialog.as_ref().map(crate::dialogs::Dialog::name), Some("rules"));
}

/// A rule's on/off switch has no text of its own: a screen reader is told which rule it runs, and
/// whether it is on.
#[test]
fn a_rules_switch_tells_a_screen_reader_which_rule_it_runs() {
    use egui::accesskit::{Role, Toggled};
    let mut h = window(&["Alpha", "Beta"]);
    let switch = |name: &str| format!("Run the rule {name} on mail as it arrives");
    let state = |h: &Harness<'_, MailApp>, name: &str| {
        let label = switch(name);
        h.get_by_role_and_label(Role::CheckBox, &label).accesskit_node().toggled()
    };
    assert_eq!((state(&h, "Alpha"), state(&h, "Beta")), (Some(Toggled::True), Some(Toggled::True)));
    let beta = switch("Beta");
    h.get_by_role_and_label(Role::CheckBox, &beta).click();
    h.run_steps(3);
    assert_eq!(h.state().session.mailbox.rules.iter().map(|r| r.enabled).collect::<Vec<_>>(), [true, false]);
    assert_eq!((state(&h, "Alpha"), state(&h, "Beta")), (Some(Toggled::True), Some(Toggled::False)));
}

/// Back on the lists after Add Rule, the search is let go of, so that the new rule shows; Cancel
/// keeps it.
#[test]
fn a_rule_added_shows_whatever_was_searched_for_and_cancel_keeps_the_search() {
    use crate::dialogs::Dialog;
    use crate::forms::Form;
    let mut h = window(&["Alpha", "Gamma"]);
    let query = |h: &Harness<'_, MailApp>| match &h.state().dialog {
        Some(Dialog::Form(Form::Rules(f))) => f.query.clone(),
        _ => panic!("the Rules dialog is open"),
    };
    type_search(&mut h, "gam");
    h.get_by_label("New Rule").click();
    h.run_steps(3);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(query(&h), "gam");
    assert!(h.query_by_label("Alpha").is_none() && h.query_by_label("Gamma").is_some());
    // A rule the search leaves out, added: the lists show it, and the others again.
    h.get_by_label("New Rule").click();
    h.run_steps(3);
    if let Some(Dialog::Form(Form::Rules(f))) = &mut h.state_mut().dialog {
        f.name = "Beta".into();
        f.conds = vec![Cond { kind: When::Subject, text: "invoice".into(), ..Default::default() }];
    }
    h.run_steps(3);
    h.get_by_label("Add Rule").click();
    h.run_steps(4);
    assert_eq!(names(&h), ["Alpha", "Gamma", "Beta"]);
    assert_eq!(query(&h), "");
    for name in ["Alpha", "Beta", "Gamma"] {
        assert!(h.query_by_label(name).is_some(), "{name}");
    }
}

#[test]
fn a_rule_the_server_locks_moves_with_its_arrows_as_any_rule_does() {
    let mut s = Session::at(Mailbox::default(), NOW, 0);
    let account = s.run("account.add", &json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let rule = |id: &str, name: &str, sequence: i32, locked: bool| {
        json!({"id": id, "name": name, "sequence": sequence, "enabled": true, "readOnly": locked,
               "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]})
    };
    let download = json!({"account": account, "email": "noor@example.org", "complete": true,
        "rules": [rule("a", "Alpha", 1, false), rule("b", "Locked", 2, true), rule("c", "Gamma", 3, false), rule("d", "Delta", 4, false)]});
    s.run("sync.applyRules", &json!({"download": download})).unwrap();
    let inbox = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    s.run("folder.select", &json!({"id": inbox})).unwrap();
    let mut app = MailApp::new(s, Services::default());
    app.autosave = false;
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    let order = |h: &Harness<'_, MailApp>| h.state().session.mailbox.rules.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
    let greyed =
        |h: &Harness<'_, MailApp>, label: &str| h.get_all_by_label_contains(label).map(|n| n.accesskit_node().is_disabled()).collect::<Vec<_>>();
    let (up, down) = (" up: it runs earlier", " down: it runs later");
    // Greyed only at the ends of the list, the locked rule's arrows too.
    assert_eq!(greyed(&h, up), [true, false, false, false]);
    assert_eq!(greyed(&h, down), [false, false, false, true]);
    // Down on the locked rule moves it down; then Alpha goes down, and the locked rule up past it.
    h.get_by_label("Move the rule Locked down: it runs later").click();
    h.run_steps(3);
    assert_eq!(order(&h), ["Alpha", "Gamma", "Locked", "Delta"]);
    assert!(h.state().dialog.as_ref().is_some_and(|d| d.name() == "rules"));
    // Its new place is told to the server, first.
    let ops = mailcraft_engine::cmd::rules_remote::rule_upload(&h.state().session.mailbox, account).unwrap().ops;
    assert!(ops.first().is_some_and(|op| op.id == "b" && op.locked && op.sequence == Some(3)), "{ops:?}");
    h.get_by_label("Move the rule Alpha down: it runs later").click();
    h.run_steps(3);
    assert_eq!(order(&h), ["Gamma", "Alpha", "Locked", "Delta"]);
    h.get_by_label("Move the rule Locked up: it runs earlier").click();
    h.run_steps(3);
    assert_eq!(order(&h), ["Gamma", "Locked", "Alpha", "Delta"]);
}

/// Escape on the New rule page goes back to the lists, as Cancel does; on the lists it closes the
/// dialog. Its window is one of its own (one the owner moves and sizes): Escape works the same
/// once a click in it made it the window the keys go to.
#[test]
fn escape_goes_back_from_the_new_rule_page_then_closes_the_rules() {
    for clicked in [false, true] {
        let mut h = window(&["Alpha"]);
        h.get_by_label("New Rule").click();
        h.run_steps(3);
        assert!(h.query_by_label("Add Rule").is_some());
        if clicked {
            let at = h.get_by_label("Conditions").rect().center();
            crate::people_view::testing::click(&mut h, egui::pos2(at.x, at.y), egui::PointerButton::Primary, 1);
            assert_eq!(crate::keys::active(&h.ctx), crate::dialogs::sized_layer("rules"));
        }
        key(&mut h, egui::Key::Escape);
        assert!(h.query_by_label("Add Rule").is_none() && h.query_by_label("Alpha").is_some(), "{clicked}: back on the lists");
        assert_eq!(h.state().dialog.as_ref().map(crate::dialogs::Dialog::name), Some("rules"), "{clicked}");
        key(&mut h, egui::Key::Escape);
        assert!(h.state().dialog.is_none(), "{clicked}");
        assert_eq!(names(&h), ["Alpha"]);
    }
}

/// The size the owner left the dialog at is the size it opens at, and opening it doesn't change
/// what is kept.
#[test]
fn the_rules_dialog_opens_at_the_size_it_was_left_at() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    (app.ui.rules_width, app.ui.rules_height) = (900.0, 700.0);
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(8);
    assert_eq!((h.state().ui.rules_width, h.state().ui.rules_height), (900.0, 700.0));
    // Its corner dragged 100 points right and 50 down: that is the size kept.
    let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
    // (No slanted lines are drawn there.)
    let near = egui::Rect::from_min_max(rect.max - egui::vec2(24.0, 24.0), rect.max);
    let line =
        |s: &egui::epaint::ClippedShape| matches!(&s.shape, egui::Shape::LineSegment { points, .. } if points.iter().all(|p| near.contains(*p)));
    assert!(!h.output().shapes.iter().any(line), "a resize handle is drawn");
    let corner = rect.max - egui::vec2(3.0, 3.0);
    h.input_mut().events.push(egui::Event::PointerMoved(corner));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: corner,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    for step in 1..=5 {
        h.input_mut().events.push(egui::Event::PointerMoved(corner + egui::vec2(20.0, 10.0) * step as f32));
        h.run_steps(2);
    }
    let end = corner + egui::vec2(100.0, 50.0);
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
    assert!((kept.0 - 1000.0).abs() <= 2.0 && (kept.1 - 750.0).abs() <= 2.0, "{kept:?}");
    // Dragged 40 points further and let go at once, in the next frame: the last step is kept too.
    let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
    let corner = rect.max - egui::vec2(3.0, 3.0);
    h.input_mut().events.push(egui::Event::PointerMoved(corner));
    h.run_steps(2);
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.input_mut().events.push(press(corner, true));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerMoved(corner + egui::vec2(20.0, 0.0)));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerMoved(corner + egui::vec2(40.0, 0.0)));
    h.run_steps(1);
    h.input_mut().events.push(press(corner + egui::vec2(40.0, 0.0), false));
    h.run_steps(4);
    let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
    assert!((kept.0 - 1040.0).abs() <= 2.0 && (kept.1 - 750.0).abs() <= 2.0, "{kept:?}");
    // Pressed, held still, one nudge of 20 points and let go: that one step is kept.
    let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
    let corner = rect.max - egui::vec2(3.0, 3.0);
    h.input_mut().events.push(egui::Event::PointerMoved(corner));
    h.run_steps(2);
    h.input_mut().events.push(press(corner, true));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::PointerMoved(corner + egui::vec2(20.0, 0.0)));
    h.run_steps(1);
    h.input_mut().events.push(press(corner + egui::vec2(20.0, 0.0), false));
    h.run_steps(4);
    let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
    assert!((kept.0 - 1060.0).abs() <= 2.0 && (kept.1 - 750.0).abs() <= 2.0, "{kept:?}");
    // Pressed and moved 6 points in one frame, let go in the next: those 6 points are kept too.
    let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
    let corner = rect.max - egui::vec2(3.0, 3.0);
    h.input_mut().events.push(egui::Event::PointerMoved(corner));
    h.run_steps(2);
    h.input_mut().events.push(press(corner, true));
    h.input_mut().events.push(egui::Event::PointerMoved(corner + egui::vec2(6.0, 0.0)));
    h.run_steps(1);
    h.input_mut().events.push(press(corner + egui::vec2(6.0, 0.0), false));
    h.run_steps(4);
    let shown = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap().size();
    let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
    assert!((kept.0 - shown.x).abs() <= 1.0 && (kept.1 - shown.y).abs() <= 1.0, "kept {kept:?}, shown {shown:?}");
    assert!(shown.x > 1062.0, "{shown:?}");
    // MailCraft's window made smaller while an edge is held, or in the frame it is let go: the size
    // that forces on the dialog is not kept.
    let before = kept;
    for (shrink_after_release, small) in [(false, egui::vec2(800.0, 600.0)), (true, egui::vec2(700.0, 500.0))] {
        h.set_size(egui::vec2(1280.0, 800.0));
        h.run_steps(4);
        let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
        assert!(rect.width() > small.x && rect.height() > small.y, "{rect:?}");
        let corner = rect.max - egui::vec2(3.0, 3.0);
        h.input_mut().events.push(egui::Event::PointerMoved(corner));
        h.run_steps(2);
        h.input_mut().events.push(press(corner, true));
        h.input_mut().events.push(egui::Event::PointerMoved(corner + egui::vec2(6.0, 0.0)));
        h.run_steps(1);
        if shrink_after_release {
            h.input_mut().events.push(press(corner + egui::vec2(6.0, 0.0), false));
        }
        h.set_size(small);
        h.run_steps(2);
        if !shrink_after_release {
            h.input_mut().events.push(press(corner + egui::vec2(6.0, 0.0), false));
        }
        h.run_steps(4);
        let shown = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap().size();
        assert!(shown.x <= small.x && shown.y <= small.y, "{shown:?}");
        let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
        assert!((kept.0 - before.0).abs() <= 1.0 && (kept.1 - before.1).abs() <= 1.0, "a size the window forced was kept: {kept:?}");
    }
}

#[test]
fn a_slow_drag_of_the_rules_dialogs_edge_is_kept() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    (app.ui.rules_width, app.ui.rules_height) = (900.0, 700.0);
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(8);
    // Its corner dragged right half a point a frame for 40 frames: the 20 points are kept.
    let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
    let corner = rect.max - egui::vec2(3.0, 3.0);
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.input_mut().events.push(egui::Event::PointerMoved(corner));
    h.run_steps(2);
    h.input_mut().events.push(press(corner, true));
    h.run_steps(2);
    for step in 1..=40 {
        h.input_mut().events.push(egui::Event::PointerMoved(corner + egui::vec2(0.5 * step as f32, 0.0)));
        h.run_steps(1);
    }
    h.input_mut().events.push(press(corner + egui::vec2(20.0, 0.0), false));
    h.run_steps(4);
    let shown = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap().size();
    let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
    assert!(shown.x > 915.0, "{shown:?}");
    assert!((kept.0 - shown.x).abs() <= 1.0 && (kept.1 - shown.y).abs() <= 1.0, "kept {kept:?}, shown {shown:?}");
}

#[test]
fn a_drag_of_one_side_of_the_rules_dialog_keeps_the_others_size() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    (app.ui.rules_width, app.ui.rules_height) = (900.0, 700.0);
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(800.0, 1000.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(8);
    // Made narrower to fit the window, its bottom edge dragged 40 points down: the height is kept,
    // and the width stays the owner's, not the one the window forced.
    let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
    assert!(rect.width() < 800.0, "{rect:?}");
    let edge = egui::pos2(rect.center().x, rect.max.y - 1.0);
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.input_mut().events.push(egui::Event::PointerMoved(edge));
    h.run_steps(2);
    h.input_mut().events.push(press(edge, true));
    h.run_steps(2);
    for step in 1..=4 {
        h.input_mut().events.push(egui::Event::PointerMoved(edge + egui::vec2(0.0, 10.0 * step as f32)));
        h.run_steps(2);
    }
    h.input_mut().events.push(press(edge + egui::vec2(0.0, 40.0), false));
    h.run_steps(4);
    let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
    assert!(kept.0 == 900.0 && (kept.1 - 740.0).abs() <= 2.0, "{kept:?}");
    // Its corner dragged 40 points down, wandering 3 points sideways on the way and back: the
    // width is still the owner's.
    let rect = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap();
    let corner = rect.max - egui::vec2(3.0, 3.0);
    h.input_mut().events.push(egui::Event::PointerMoved(corner));
    h.run_steps(2);
    h.input_mut().events.push(press(corner, true));
    h.run_steps(2);
    for offset in [egui::vec2(3.0, 10.0), egui::vec2(3.0, 20.0), egui::vec2(0.0, 30.0), egui::vec2(0.0, 40.0)] {
        h.input_mut().events.push(egui::Event::PointerMoved(corner + offset));
        h.run_steps(2);
    }
    h.input_mut().events.push(press(corner + egui::vec2(0.0, 40.0), false));
    h.run_steps(4);
    let kept = (h.state().ui.rules_width, h.state().ui.rules_height);
    assert!(kept.0 == 900.0 && (kept.1 - 780.0).abs() <= 2.0, "{kept:?}");
}

/// Opened in a window too small for the size it was left at, the dialog is made smaller to fit;
/// that size isn't the owner's, and isn't kept, neither then nor once the window grows.
#[test]
fn a_size_the_window_forces_on_the_rules_dialog_is_not_kept() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    (app.ui.rules_width, app.ui.rules_height) = (900.0, 700.0);
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(800.0, 600.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(8);
    let shown = h.ctx.memory(|m| m.area_rect(crate::dialogs::sized_layer("rules").id)).unwrap().size();
    assert!(shown.x < 800.0 && shown.y < 600.0, "made smaller to fit: {shown:?}");
    assert_eq!((h.state().ui.rules_width, h.state().ui.rules_height), (900.0, 700.0));
    h.set_size(egui::vec2(1280.0, 800.0));
    h.run_steps(8);
    assert_eq!((h.state().ui.rules_width, h.state().ui.rules_height), (900.0, 700.0), "the window grew, the owner made no size");
    h.set_size(egui::vec2(700.0, 500.0));
    h.run_steps(8);
    assert_eq!((h.state().ui.rules_width, h.state().ui.rules_height), (900.0, 700.0), "the window shrank, the owner made no size");
}

/// A click in the search box gives it the keyboard, and what is typed lands there: the dialog's
/// own window is the one that takes the keys while it is open.
#[test]
fn a_click_in_the_search_box_lets_the_owner_type_in_it() {
    let mut h = window(&["Alpha", "Beta"]);
    let field = h.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().rect().center();
    crate::people_view::testing::click(&mut h, egui::pos2(field.x, field.y), egui::PointerButton::Primary, 1);
    crate::people_view::testing::text(&mut h, "Bet");
    h.run_steps(3);
    assert!(h.query_by_label("Alpha").is_none() && h.query_by_label("Beta").is_some());
}

/// What a rule does is said in the window's language, in the list and in a rule opened there: its
/// conditions and exceptions, the words joining them, its actions with the folder a move goes to,
/// and the stop and the alert. The words it looks for stay as they are.
#[test]
fn a_rule_in_words_is_in_the_windows_language() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    let inbox = app.session.mailbox.folders.iter().find(|f| f.kind == mailcraft_model::FolderKind::Inbox).map(|f| f.id).unwrap();
    let rule = json!({
        "name": "Atlas",
        "conditions": [{"type": "subjectContains", "value": "Atlas"}, {"type": "hasAttachment"}],
        "exceptions": [{"type": "flagged"}, {"type": "toMe"}],
        "actions": [{"type": "moveTo", "value": inbox}, {"type": "markRead"}],
        "stop": true,
        "alert": true,
    });
    let id = app.execute("rules.add", rule).unwrap()["id"].as_u64().unwrap();
    let mb = &app.session.mailbox;
    let r = mb.rules.iter().find(|r| r.id == id).unwrap();
    let english = describe(mb, r);
    assert_eq!(
        english,
        "When subject contains \"Atlas\" and has an attachment, except if is flagged or my address is in To: move it to Inbox, mark it as read, show a desktop alert"
    );
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::Pseudo);
    let said = describe(mb, r);
    let parts = describe_parts(mb, r);
    crate::i18n::set_current(crate::i18n::Lang::English);
    assert_eq!(
        said,
        "Whén súbjéct cóntáíns \"Atlas\" ánd hás án áttáchmént, éxcépt íf ís flággéd ór my áddréss ís ín Tó: móvé ít tó Ínbóx, márk ít ás réád, shów á désktóp álért"
    );
    let parts: Vec<String> = parts.into_iter().map(|(label, said)| format!("{label}: {said}")).collect();
    assert_eq!(
        parts,
        [
            "Whén: súbjéct cóntáíns \"Atlas\" ánd hás án áttáchmént",
            "Éxcépt íf: ís flággéd ór my áddréss ís ín Tó",
            "Thén: móvé ít tó Ínbóx, márk ít ás réád",
            "Álsó: stóp prócéssíng móré rúlés, shów á désktóp álért",
        ]
    );
}

/// The rules for every account, from before a rule was for one account, are listed apart, under
/// All accounts in "Rules for", and not in an account's list (#566). There they are switched on
/// or off, moved and deleted; a new rule isn't made there. Once there are none, All accounts goes.
#[test]
fn rules_for_every_account_are_listed_apart_under_all_accounts() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    let rule = json!({"name": "Mine", "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]});
    app.execute("rules.add", rule).unwrap();
    let id = app.session.mailbox.alloc_id();
    let every = |id: Id, name: &str| Rule {
        id,
        name: name.into(),
        enabled: true,
        conditions: vec![mailcraft_model::Condition::HasAttachment],
        actions: vec![Action::MarkRead],
        ..Default::default()
    };
    app.session.mailbox.rules.push(every(id, "Old"));
    let second = app.session.mailbox.alloc_id();
    app.session.mailbox.rules.push(every(second, "Older"));
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    // The account's list: its own rule, and a word on when those of All accounts run.
    assert!(h.query_by_label("Mine").is_some());
    assert!(h.query_by_label("Old").is_none() && h.query_by_label("Older").is_none());
    assert!(h.query_by_label_contains("those of All accounts first, then these").is_some());
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run_steps(3);
    h.get_by_label("All accounts").click();
    h.run_steps(4);
    assert!(h.query_by_label("Mine").is_none());
    assert!(h.query_by_label("Old").is_some() && h.query_by_label("Older").is_some());
    assert!(h.query_by_label_contains("They run on the mail of every account: after a server's rules, before an account's own").is_some());
    // New Rule makes nothing here.
    h.get_by_label("New Rule").click();
    h.run_steps(3);
    assert!(h.query_by_label("Add Rule").is_none());
    // Older goes up past Old, among them alone.
    let ups = h.get_all_by_label_contains(" up: it runs earlier").collect::<Vec<_>>().len();
    assert_eq!(ups, 2);
    h.get_by_label("Move the rule Older up: it runs earlier").click();
    h.run_steps(3);
    let order: Vec<String> = h.state().session.mailbox.rules.iter().filter(|r| r.account == 0).map(|r| r.name.clone()).collect();
    assert_eq!(order, ["Older", "Old"]);
    // None left: All accounts goes, and the account's rules are shown.
    h.state_mut().execute("rules.remove", json!({"id": id})).unwrap();
    h.state_mut().execute("rules.remove", json!({"id": second})).unwrap();
    h.run_steps(4);
    assert!(h.query_by_label("Mine").is_some());
    assert!(h.query_by_label("All accounts").is_none());
}

/// With All accounts chosen, Run Rules Now runs the rules listed there, those for every account,
/// and leaves the account's own alone, which that list doesn't show (#786); its tip says so.
#[test]
fn run_rules_now_under_all_accounts_runs_the_rules_listed_there_alone() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    let rule = json!({"name": "Mine", "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]});
    app.execute("rules.add", rule).unwrap();
    let id = app.session.mailbox.alloc_id();
    app.session.mailbox.rules.push(Rule {
        id,
        name: "Old".into(),
        enabled: true,
        conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["x".into()])],
        actions: vec![Action::Flag],
        ..Default::default()
    });
    let inbox = app.session.mailbox.inbox().unwrap();
    let m = app.session.mailbox.add_message(mailcraft_model::Message { folder: inbox, subject: "x".into(), ..Default::default() }).unwrap();
    app.session.view.folder = inbox;
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run_steps(3);
    h.get_by_label("All accounts").click();
    h.run_steps(4);
    assert!(h.query_by_label("Old").is_some() && h.query_by_label("Mine").is_none());
    // Its tip says so.
    h.get_by_label("Run Rules Now").hover();
    h.run_steps(40);
    assert!(h.query_by_label_contains("Run the rules of All accounts that are switched on over Inbox").is_some());
    h.get_by_label("Run Rules Now").click();
    h.run_steps(3);
    let message = h.state().session.mailbox.message(m).unwrap().clone();
    assert_eq!(message.flag, mailcraft_model::FlagStatus::Flagged, "the rule listed ran");
    assert!(!message.read, "the account's own rule, not listed, ran too");
}

/// The window named open on a rule Edit Rule is greyed for (here an old one for every account, as
/// `ui.dialog` with `edit` can name it) opens on the lists, not on a page that can't save it.
#[test]
fn a_rule_edit_rule_is_greyed_for_opens_no_page() {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let id = s.mailbox.alloc_id();
    let every = Rule {
        id,
        name: "Old".into(),
        enabled: true,
        conditions: vec![mailcraft_model::Condition::HasAttachment],
        actions: vec![Action::MarkRead],
        ..Default::default()
    };
    s.mailbox.rules.push(every);
    let f = RulesForm::new(&s, &json!({"edit": id}));
    assert!(!f.is_editing() && !f.open);
}

/// A rule that went to be made on its server, with no answer yet, can't be changed before the
/// server says whether it made it (`rules.edit` refuses it): Edit Rule is greyed for it, and the
/// window named open on it opens no page. Once the answer is in, it is edited as any other.
#[test]
fn edit_rule_waits_for_the_servers_answer_to_a_new_rule() {
    let mut h = window(&["Alpha"]);
    let alpha = h.state().session.mailbox.rules.first().unwrap().id;
    h.state_mut().session.mailbox.rules.first_mut().unwrap().unanswered = true;
    h.run_steps(3);
    h.get_by_label("More for the rule Alpha").click();
    h.run_steps(3);
    let edit_greyed = |h: &Harness<'_, MailApp>| h.get_by_label("Edit Rule").accesskit_node().is_disabled();
    assert!(edit_greyed(&h));
    assert!(!RulesForm::new(&h.state().session, &json!({"edit": alpha})).is_editing());
    // The answer comes while the menu is open.
    h.state_mut().session.mailbox.rules.first_mut().unwrap().unanswered = false;
    h.run_steps(3);
    assert!(!edit_greyed(&h));
    assert!(RulesForm::new(&h.state().session, &json!({"edit": alpha})).is_editing());
}

/// With no account at all (a file MailCraft didn't make), a rule is listed with no All accounts,
/// nor a word about them, and New Rule makes more (#566).
#[test]
fn with_no_account_at_all_there_is_no_all_accounts() {
    let mut app = MailApp::new(Session::at(Mailbox::default(), NOW, 0), Services::default());
    app.autosave = false;
    let rule = json!({"name": "Early", "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]});
    app.execute("rules.add", rule).unwrap();
    assert_eq!(app.session.mailbox.rules[0].account, 0);
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    assert!(h.query_by_label("Early").is_some());
    assert!(h.query_by_label_contains("All accounts").is_none());
    h.get_by_label("New Rule").click();
    h.run_steps(3);
    assert!(h.query_by_label("Add Rule").is_some());
}

/// Two accounts, A's Inbox in view and B chosen in "Rules for": Run Rules Now runs B's rules over
/// B's Inbox, as Outlook runs the rules of the mailbox chosen, and its tip says whose Inbox; so
/// does a rule's Run Rule Now. With a folder of B's in view, they run over that folder (#786).
#[test]
fn run_rules_now_runs_the_chosen_accounts_rules_over_that_accounts_mail() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", "a@example.org"), NOW, 0), Services::default());
    app.autosave = false;
    let a = app.session.mailbox.accounts[0].id;
    let b = app.session.mailbox.add_account(mailcraft_model::Account { name: "Work".into(), email: "b@example.org".into(), ..Default::default() });
    for (account, name) in [(a, "Mine"), (b, "Theirs")] {
        let rule =
            json!({"name": name, "account": account, "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]});
        app.execute("rules.add", rule).unwrap();
    }
    let mb = &mut app.session.mailbox;
    let folder = |mb: &Mailbox, account, kind| mb.folder_of_kind(account, kind).unwrap();
    let (a_inbox, b_inbox, b_archive) = (folder(mb, a, FolderKind::Inbox), folder(mb, b, FolderKind::Inbox), folder(mb, b, FolderKind::Archive));
    let mut mail = |folder| mb.add_message(mailcraft_model::Message { folder, subject: "x".into(), ..Default::default() }).unwrap();
    let (in_a, in_b, archived) = (mail(a_inbox), mail(b_inbox), mail(b_archive));
    app.session.view.folder = a_inbox;
    app.execute("ui.dialog", json!({"name": "rules"})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    let read = |h: &Harness<'_, MailApp>, id: Id| h.state().session.mailbox.message(id).unwrap().read;
    assert!(h.query_by_label("Mine").is_some());
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run_steps(3);
    h.get_by_label("b@example.org").click();
    h.run_steps(4);
    assert!(h.query_by_label("Theirs").is_some() && h.query_by_label("Mine").is_none());
    // Its tip names the Inbox and whose it is.
    h.get_by_label("Run Rules Now").hover();
    h.run_steps(40);
    assert!(h.query_by_label_contains("over Inbox - b@example.org").is_some(), "the tip names B's Inbox");
    h.get_by_label("Run Rules Now").click();
    h.run_steps(3);
    assert!(read(&h, in_b), "B's rules ran over B's Inbox");
    assert!(!read(&h, in_a) && !read(&h, archived), "and over nothing else");
    // A rule's own Run Rule Now: the same Inbox.
    h.state_mut().session.mailbox.message_mut(in_b).unwrap().read = false;
    h.get_by_label("More for the rule Theirs").click();
    h.run_steps(3);
    h.get_by_label("Run Rule Now").hover();
    h.run_steps(40);
    assert!(h.query_by_label_contains("Run this rule over Inbox - b@example.org").is_some(), "the rule's tip names B's Inbox");
    h.get_by_label("Run Rule Now").click();
    h.run_steps(3);
    assert!(read(&h, in_b) && !read(&h, in_a) && !read(&h, archived));
    // A folder of B's in view: over that folder.
    h.state_mut().session.view.folder = b_archive;
    h.run_steps(3);
    h.get_by_label("Run Rules Now").click();
    h.run_steps(3);
    assert!(read(&h, archived) && !read(&h, in_a));
}

/// Rules that came with a mailbox file and are off run over the mail already here by the owner's hand
/// alone: a click the control channel sends on the window's own buttons runs none.
#[test]
fn an_injected_click_runs_no_rule_of_a_mailbox_file() {
    fn click(h: &mut Harness<'_, MailApp>, label: &str, injected: bool) {
        h.run_steps(6);
        if !injected {
            h.get_by_label(label).click();
            return h.run_steps(3);
        }
        let at = h.get_by_label(label).rect().center();
        let (req, _reply) = crate::ControlRequest::new("ui.click", json!({"x": at.x, "y": at.y}));
        let ctx = h.ctx.clone();
        let _ = crate::control::handle(h.state_mut(), &ctx, &req);
        for _ in 0..8 {
            let mut raw = std::mem::take(h.input_mut());
            h.state_mut().raw_input_hook(&mut raw);
            *h.input_mut() = raw;
            h.step();
        }
    }
    let mut h = window(&["Alpha"]);
    let s = &mut h.state_mut().session;
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.view.folder = folder;
    let id = s.mailbox.add_message(mailcraft_model::Message { folder, account, subject: "x".into(), ..Default::default() }).unwrap();
    s.mailbox.from_file.rules_off = true;
    s.mailbox_changed();
    for injected in [true, false] {
        for menu in [false, true] {
            h.state_mut().session.mailbox.message_mut(id).unwrap().read = false;
            h.state_mut().session.mailbox_changed();
            if menu {
                click(&mut h, "More for the rule Alpha", injected);
            }
            click(&mut h, if menu { "Run Rule Now" } else { "Run Rules Now" }, injected);
            let app = h.state();
            assert_eq!(app.session.mailbox.message(id).unwrap().read, !injected, "menu {menu}, injected {injected}: {:?}", app.status_msg);
            assert_eq!(h.query_by_label("Only you can let this go, by hand in the window").is_some(), injected, "menu {menu}");
        }
    }
}

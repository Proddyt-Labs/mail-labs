// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! View › Open in New Window (#287): the calendar and the contacts in windows of their own, each
//! with its own place and selection. (The windows are inside the main one here, as in a browser.)

use egui::{Key, Modifiers};
use mailcraft_engine::{CalView, Module, Session};
use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::dialogs::Dialog;
use crate::windows::{DialogOwner, MAX_WINDOWS};
use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Harness = egui_kittest::Harness<'static, MailApp>;

fn window() -> Harness {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(3);
    harness
}

fn run(h: &mut Harness, command: &str, params: Value) -> Value {
    let answer = h.state_mut().execute(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
    h.run_steps(3);
    answer
}

/// `view.newWindow`: the number of the window.
fn open(h: &mut Harness, module: &str) -> u64 {
    let answer = run(h, "view.newWindow", json!({"module": module}));
    assert_eq!(answer["module"], module);
    answer["window"].as_u64().expect("a window")
}

fn click(h: &mut Harness, pos: egui::Pos2) {
    press(h, pos, egui::PointerButton::Primary);
}

fn press(h: &mut Harness, pos: egui::Pos2, button: egui::PointerButton) {
    h.event(egui::Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
}

/// What `ui.inspect` says of the window.
fn says(h: &mut Harness, window: u64) -> Value {
    let ctx = h.ctx.clone();
    let all = crate::control::inspect(h.state_mut(), &ctx)["windows"].clone();
    all.as_array().unwrap().iter().find(|w| w["id"] == window).cloned().unwrap_or(Value::Null)
}

/// Where something drawn in a window is (`window` 0: the main one).
fn rect(h: &Harness, window: u64, kind: &str, id: Id) -> Option<egui::Rect> {
    h.state().hit.rect_in(window, kind, id)
}

/// An event with a block in the window, and a point in it.
fn an_event(h: &Harness, window: u64) -> (Id, egui::Pos2) {
    let mut all: Vec<Id> = h.state().session.mailbox.events.values().map(|e| e.id).collect();
    all.sort_unstable();
    let seen = |id| rect(h, window, "event", id).filter(|r| r.width() > 8.0 && r.height() > 8.0);
    let found = all.into_iter().find_map(|id| seen(id).map(|r| (id, r.left_top() + egui::vec2(5.0, 5.0))));
    found.expect("the sample's week has appointments")
}

#[test]
fn both_open_beside_mail() {
    let mut h = window();
    let mail = h.state().session.sel.messages.clone();
    let people = open(&mut h, "people");
    let calendar = open(&mut h, "calendar");
    assert_ne!(people, calendar);
    assert_eq!((h.state().session.view.module, h.state().session.sel.messages.clone()), (Module::Mail, mail));
    let (c, p) = (says(&mut h, calendar), says(&mut h, people));
    assert_eq!((&c["kind"], &c["module"], &c["title"]), (&json!("module"), &json!("calendar"), &json!("Calendar - MailCraft")));
    assert_eq!((&p["kind"], &p["module"], &p["title"]), (&json!("module"), &json!("people"), &json!("People - MailCraft")));
    // What each has is drawn in it, and the message list is still the main window's.
    an_event(&h, calendar);
    let contact = *h.state().session.mailbox.contacts.keys().find(|id| rect(&h, people, "contact", **id).is_some()).expect("contacts are listed");
    assert!(rect(&h, 0, "contact", contact).is_none());
    let listed: Vec<Id> = h.state_mut().session.rows().iter().map(|row| row.id).collect();
    assert!(listed.iter().any(|id| rect(&h, 0, "message", *id).is_some()));
    // Its title names the module alone, so it is the same with names and subjects left out of titles.
    h.state_mut().ui.private_titles = true;
    h.run_steps(2);
    assert_eq!(says(&mut h, calendar)["title"], "Calendar - MailCraft");
}

/// A right-click on Calendar or People where the modules are, down the edge or at the foot of the
/// pane, offers it; Mail and Tasks have no window of their own to offer.
#[test]
fn a_right_click_on_the_module_opens_it() {
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    const ITEM: &str = "Open in New Window";
    for (place, kind) in [("bar", "module"), ("foot", "moduleFoot")] {
        let mut h = window();
        run(&mut h, "ui.dismissReminder", json!({"all": true}));
        run(&mut h, "view.navigationBar", json!({"value": place}));
        for (n, module) in [(0, None), (1, Some("calendar")), (2, Some("people")), (3, None)] {
            let before = h.state().windows.len();
            let at = rect(&h, 0, kind, n).expect("the module's button").center();
            press(&mut h, at, egui::PointerButton::Secondary);
            let item = h.query_by_label_contains(ITEM).map(|item| item.accesskit_node().raw_bounds().expect("its place"));
            assert_eq!(item.is_some(), module.is_some(), "{place} {n}");
            let (Some(item), Some(module)) = (item, module) else { continue };
            click(&mut h, egui::pos2(((item.x0 + item.x1) / 2.0) as f32, ((item.y0 + item.y1) / 2.0) as f32));
            assert!(h.query_by_label_contains(ITEM).is_none(), "the menu is shut");
            assert_eq!(h.state().windows.len(), before + 1);
            let ctx = h.ctx.clone();
            let all = crate::control::inspect(h.state_mut(), &ctx)["windows"].clone();
            let window = all.as_array().unwrap().iter().find(|w| w["module"] == module).cloned().expect("its window");
            assert_eq!(h.state().session.view.module, Module::Mail, "the main window stays where it was");
            run(&mut h, "ui.closeWindow", json!({"window": window["id"]}));
        }
    }
}

#[test]
fn the_main_window_and_a_calendar_go_to_days_of_their_own() {
    let mut h = window();
    run(&mut h, "view.calendar", json!({}));
    run(&mut h, "view.month", json!({}));
    let w = open(&mut h, "calendar");
    let (start, view) = (says(&mut h, w)["date"].clone(), says(&mut h, w)["view"].clone());
    assert_eq!(view, "month");
    // The main window moves; the other stays.
    run(&mut h, "view.week", json!({}));
    run(&mut h, "view.next", json!({}));
    let main = h.state().session.view.date;
    assert_ne!(json!(main.iso()), start);
    let now = says(&mut h, w);
    assert_eq!((&now["view"], &now["date"]), (&view, &start));
    // The window moves, by its own date navigator; the main one stays.
    let at = rect(&h, w, "miniStep", 1).expect("a date navigator").center();
    click(&mut h, at);
    let day = (20_000..25_000).find(|id| rect(&h, w, "miniDay", *id).is_some()).expect("days in it");
    let at = rect(&h, w, "miniDay", day).unwrap().center();
    click(&mut h, at);
    assert_ne!(says(&mut h, w)["date"], start);
    assert_eq!((h.state().session.view.calendar, h.state().session.view.date), (CalView::Week, main));
    // And by the keyboard: Ctrl+Alt+1 (Cmd+Ctrl+1 on a Mac) is the Day view, of the window that has it.
    let mac = cfg!(target_os = "macos");
    h.key_press_modifiers(Modifiers { alt: !mac, ctrl: true, shift: false, mac_cmd: mac, command: true }, Key::Num1);
    h.run_steps(3);
    assert_eq!((says(&mut h, w)["view"].clone(), h.state().session.view.calendar), (json!("day"), CalView::Week));
}

#[test]
fn what_is_selected_in_one_is_not_in_the_other() {
    let mut h = window();
    let w = open(&mut h, "calendar");
    let (event, at) = an_event(&h, w);
    let mail = h.state().session.sel.messages.clone();
    click(&mut h, at);
    assert_eq!(says(&mut h, w)["event"], event);
    assert_eq!((h.state().session.sel.event, h.state().session.sel.messages.clone()), (None, mail));
    // Deleted from elsewhere, it is selected nowhere.
    run(&mut h, "calendar.delete", json!({"id": event, "scope": "series"}));
    assert_eq!(says(&mut h, w)["event"], Value::Null);
}

#[test]
fn a_contact_picked_in_people_leaves_the_main_windows_alone() {
    let mut h = window();
    run(&mut h, "view.people", json!({}));
    let main = h.state().session.sel.contact;
    let w = open(&mut h, "people");
    let ids: Vec<Id> = h.state().session.mailbox.contacts.keys().copied().collect();
    let (other, at) = ids.into_iter().filter(|id| Some(*id) != main).find_map(|id| rect(&h, w, "contact", id).map(|r| (id, r.center()))).unwrap();
    click(&mut h, at);
    assert_eq!(says(&mut h, w)["contact"], other);
    assert_eq!(h.state().session.sel.contact, main);
    // A search in the main window filters its own list.
    run(&mut h, "people.search", json!({"query": "nobody has this name"}));
    assert!(rect(&h, w, "contact", other).is_some(), "the window's list was filtered too");
}

#[test]
fn a_dialog_opened_in_it_acts_on_what_it_shows() {
    let mut h = window();
    let main = h.state().session.view.date;
    let w = open(&mut h, "calendar");
    let (_, at) = an_event(&h, w);
    click(&mut h, at);
    // Ctrl+G, Go to Date: its answer moves the window, not the main one.
    h.key_press_modifiers(Modifiers::COMMAND, Key::G);
    h.run_steps(3);
    assert!(h.state().dialog.is_some(), "Go to Date didn't open");
    assert_eq!(crate::windows::dialog_owner(h.state()), Some(DialogOwner::Module(w)));
    let Some(Dialog::GoToDate { text, .. }) = &mut h.state_mut().dialog else { panic!("another dialog") };
    *text = "2027-03-05".into();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    assert_eq!(says(&mut h, w)["date"], "2027-03-05");
    assert_eq!((h.state().session.view.module, h.state().session.view.date), (Module::Mail, main));
    // Its window closed under it, the dialog goes too.
    h.key_press_modifiers(Modifiers::COMMAND, Key::G);
    h.run_steps(3);
    assert!(h.state().dialog.is_some());
    run(&mut h, "ui.closeWindow", json!({"window": w}));
    assert!(h.state().dialog.is_none() && h.state().windows.is_empty());
}

#[test]
fn going_to_another_module_takes_the_main_window_there() {
    let mut h = window();
    let w = open(&mut h, "calendar");
    let (_, at) = an_event(&h, w);
    click(&mut h, at);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Num3);
    h.run_steps(3);
    assert_eq!((h.state().session.view.module, says(&mut h, w)["module"].clone()), (Module::People, json!("calendar")));
    an_event(&h, w);
}

/// Outlook's Folders view (#2727) is the main window's: a window opened from it shows its module,
/// and what is done in that window leaves the view alone unless it goes there.
#[test]
fn the_folders_view_stays_the_main_windows() {
    let mut h = window();
    run(&mut h, "view.folders", json!({}));
    let folders = |h: &Harness| (h.state().session.view.module, h.state().session.view.folder_list);
    let w = open(&mut h, "calendar");
    an_event(&h, w);
    assert_eq!(folders(&h), (Module::Mail, true), "opening and drawing it");
    run_in(&mut h, w, "view.calendar").unwrap();
    assert_eq!(folders(&h), (Module::Mail, true), "its own module");
    run_in(&mut h, w, "view.mail").unwrap();
    assert_eq!(folders(&h), (Module::Mail, false), "Mail");
    run_in(&mut h, w, "view.folders").unwrap();
    assert_eq!(folders(&h), (Module::Mail, true), "Folders");
    an_event(&h, w);
}

#[test]
fn closing() {
    let mut h = window();
    let w = open(&mut h, "calendar");
    let (_, at) = an_event(&h, w);
    click(&mut h, at);
    // Escape is the calendar's; Ctrl+W closes the window.
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_ne!(says(&mut h, w), Value::Null);
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(3);
    assert_eq!((says(&mut h, w), h.state().session.view.module), (Value::Null, Module::Mail));
    // Another mailbox closes them: what they showed was the old one's.
    open(&mut h, "people");
    h.state_mut().session.replace_mailbox(mailcraft_engine::sample::mailbox(NOW, 0), None);
    h.run_steps(3);
    assert!(h.state().windows.is_empty());
}

#[test]
fn there_is_a_bound() {
    let mut h = window();
    for _ in 0..MAX_WINDOWS {
        open(&mut h, "people");
    }
    assert!(h.state_mut().execute("view.newWindow", json!({})).is_err());
    // Another mailbox lets go of them, also when no frame is drawn meanwhile.
    h.state_mut().session.replace_mailbox(mailcraft_engine::sample::mailbox(NOW, 0), None);
    h.state_mut().execute("view.newWindow", json!({"module": "people"})).expect("there is room");
    assert_eq!(h.state().windows.len(), 1);
}

fn type_text(h: &mut Harness, text: &str) {
    h.event(egui::Event::Text(text.into()));
    h.run_steps(3);
}

/// Escape in People's own search box ends that search, and not the main window's of the mail.
#[test]
fn escape_in_its_search_leaves_the_mails() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    run(&mut h, "view.search", json!({"query": "invoice"}));
    let w = open(&mut h, "people");
    let at = rect(&h, w, "searchBox", 0).expect("its search box").center();
    click(&mut h, at);
    type_text(&mut h, "an");
    let searched = |h: &mut Harness| h.state_mut().windows.module(w).expect("the window").view.people_search.clone();
    assert_eq!(searched(&mut h), "an");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!((searched(&mut h).as_str(), h.state().session.view.search.as_str()), ("", "invoice"));
}

/// The days a calendar in a window of its own goes to are asked of a Microsoft account's server,
/// though the main window shows others: once, not over and over.
#[test]
fn its_days_are_asked_of_the_server() {
    let mut h = window();
    let server = crate::calendar_sync::testing::serve(h.state_mut());
    let account = crate::calendar_sync::testing::microsoft_account(h.state_mut());
    h.state_mut().session.driver.calendar.checked.insert(account, f64::MAX);
    let w = open(&mut h, "calendar");
    h.state_mut().session.driver.set_auto_sync(true);
    h.run_steps(6);
    let day = mailcraft_time::Date::new(2030, 1, 16).unwrap();
    h.state_mut().windows.module(w).expect("the window").view.date = day;
    h.state_mut().session.driver.calendar.by_hand.insert(account);
    h.run_steps(8);
    let at = mailcraft_time::DateTime::at_midnight(day).to_timestamp(0);
    let asked = || server.lock().unwrap().jobs.iter().filter(|job| job.calendar.is_some_and(|(from, to)| from <= at && at < to)).count();
    assert_eq!(asked(), 1, "{:?}", server.lock().unwrap().jobs);
    assert!(h.state().session.driver.calendar.by_hand.contains(&account), "the Favorites asked for by hand wait for the next full job");
    h.run_steps(8);
    assert_eq!(asked(), 1);
    // Another one on the same days doesn't ask again.
    let other = open(&mut h, "calendar");
    h.state_mut().windows.module(other).expect("the window").view.date = day;
    h.run_steps(8);
    assert_eq!(asked(), 1);
    assert_ne!(h.state().session.view.date, day, "the main window stays on its own days");
    // Nothing is asked once MailCraft's data has been removed from the computer.
    let jobs = server.lock().unwrap().jobs.len();
    h.state_mut().data_removed = true;
    h.state_mut().windows.module(w).expect("the window").view.date = mailcraft_time::Date::new(2031, 1, 16).unwrap();
    h.run_steps(8);
    assert_eq!(server.lock().unwrap().jobs.len(), jobs);
}

/// An agent that closes the window is held to the owner's yes when a form open in it has changes
/// that aren't saved; the yes closes both.
#[test]
fn an_agent_asks_before_it_closes_a_form_with_changes() {
    use crate::control::{ControlRequest, Outcome};
    let agent = |h: &mut Harness, w: u64| {
        // (That a no isn't asked about again at once: `agent_held_tests.rs`.)
        h.state_mut().said_no.clear();
        let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": "ui.closeWindow", "params": {"window": w}}));
        let asks = matches!(
            crate::control::handle(h.state_mut(), &egui::Context::default(), &req.from_agent(mailcraft_engine::agent::Class::ALL.to_vec())),
            Outcome::Pending
        );
        h.run_steps(3);
        asks
    };
    let form = |h: &mut Harness, w: u64, typed: bool| {
        let dialog = crate::dialogs::open_dialog(h.state_mut(), "contact", &json!({})).expect("the form");
        h.state_mut().set_dialog(Some(dialog));
        h.state_mut().windows.claim_dialog(DialogOwner::Module(w));
        h.run_steps(4);
        if typed {
            type_text(h, "Nadia");
        }
        let Some(Dialog::Form(form)) = &h.state().dialog else { panic!("no form") };
        assert_eq!(form.changed(), typed);
    };
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    // Nothing typed: nothing to ask about.
    let w = open(&mut h, "people");
    form(&mut h, w, false);
    assert!(!agent(&mut h, w));
    assert!(h.state().windows.is_empty() && h.state().dialog.is_none());
    for yes in [false, true] {
        let w = open(&mut h, "people");
        form(&mut h, w, true);
        assert!(agent(&mut h, w), "the owner is asked");
        assert!(h.state().dialog.is_some() && h.state().windows.len() == 1, "nothing closed meanwhile");
        crate::agent_gate::answer(h.state_mut(), yes);
        h.run_steps(3);
        assert_eq!((h.state().windows.is_empty(), h.state().dialog.is_none()), (yes, yes));
        if !yes {
            assert_eq!(crate::windows::dialog_owner(h.state()), Some(DialogOwner::Module(w)), "the form is still its window's");
            h.state_mut().set_dialog(None);
            run(&mut h, "ui.closeWindow", json!({"window": w}));
        }
    }
}

/// The numbers of the windows, the one in front last.
fn numbers(h: &mut Harness) -> Vec<u64> {
    let ctx = h.ctx.clone();
    let all = crate::control::inspect(h.state_mut(), &ctx)["windows"].clone();
    all.as_array().unwrap().iter().filter_map(|w| w["id"].as_u64()).collect()
}

/// A double-click in it on an appointment that has a window already brings that window forward,
/// and a time proposed for it goes into that window's fields.
#[test]
fn a_double_click_in_it_brings_the_appointments_window_forward() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    let lunch = h.state().session.mailbox.events.values().find(|e| e.title == "Lunch with Dev").expect("in the sample").id;
    let its = run(&mut h, "ui.openWindow", json!({"event": lunch}))["window"].as_u64().unwrap();
    let w = open(&mut h, "calendar");
    let at = rect(&h, w, "event", lunch).expect("it is in the week").left_top() + egui::vec2(5.0, 5.0);
    assert_eq!(numbers(&mut h), [its, w]);
    h.event(egui::Event::PointerMoved(at));
    h.step();
    for pressed in [true, false, true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
    assert_eq!(numbers(&mut h), [w, its]);

    let proposed = json!({"event": lunch, "proposed": {"start": "2026-10-20T10:00", "end": "2026-10-20T11:00"}});
    let answer = crate::windows::while_laid_out(h.state_mut(), |app| app.execute("ui.openWindow", proposed)).unwrap();
    assert_eq!((&answer["window"], &answer["already"]), (&json!(its), &json!(true)));
    h.run_steps(3);
    assert!(h.state_mut().windows.form_mut(its).expect("its form").changed());
    assert_eq!(numbers(&mut h), [w, its]);
}

/// New Appointment in it says why nothing opens when as many windows are open as there may be.
#[test]
fn new_appointment_in_it_is_refused_at_the_bound() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    for _ in 1..MAX_WINDOWS {
        open(&mut h, "people");
    }
    let w = open(&mut h, "calendar");
    h.state_mut().status_msg = None;
    let at = rect(&h, w, "ribbon", crate::ribbon::hit_id("newAppointment")).or_else(|| rect(&h, w, "ribbon", crate::ribbon::hit_id("calendar.new")));
    click(&mut h, at.expect("New Appointment").center());
    assert_eq!(h.state().windows.len(), MAX_WINDOWS);
    let said = h.state().status_msg.as_ref().map(|(text, _)| text.as_str());
    assert_eq!(said, Some("Too many windows are open: close one first"));
}

/// Run a command as a click in the window numbered `w` does.
fn run_in(h: &mut Harness, w: u64, command: &str) -> Result<Value, String> {
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    let mut module = super::ModuleWindow::new(app, Module::Calendar);
    std::mem::swap(app.windows.module(w).expect("the window"), &mut module);
    let answer = super::inside(app, &ctx, w, None, &mut module, |app| app.run(command, json!({})));
    std::mem::swap(app.windows.module(w).expect("the window"), &mut module);
    h.run_steps(3);
    answer
}

/// A form with changes in the main window isn't lost to a dialog that comes up from elsewhere (a
/// message's window, a script): the owner is asked, and the dialog comes up on their yes.
#[test]
fn a_dialog_asks_before_it_takes_a_forms_place() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    let typed = |h: &Harness| matches!(&h.state().dialog, Some(Dialog::Form(form)) if form.unsaved().is_some_and(|u| u["title"] == "Nadia"));
    let asks = |h: &Harness| rect(h, 0, "unsavedDiscard", 0);
    // Nothing typed: nothing to ask about.
    run(&mut h, "ui.dialog", json!({"name": "contact"}));
    run(&mut h, "ui.dialog", json!({"name": "goToDate"}));
    assert!(matches!(h.state().dialog, Some(Dialog::GoToDate { .. })) && asks(&h).is_none());

    run(&mut h, "ui.dialog", json!({"name": "contact"}));
    type_text(&mut h, "Nadia");
    assert!(typed(&h));
    for escape in [true, false] {
        run(&mut h, "ui.dialog", json!({"name": "goToDate"}));
        assert!(typed(&h) && asks(&h).is_some());
        // Enter isn't a yes, and doesn't reach the form under the question.
        h.key_press(Key::Enter);
        h.run_steps(3);
        assert!(typed(&h) && asks(&h).is_some());
        if escape {
            h.key_press(Key::Escape);
            h.run_steps(3);
        } else {
            let at = rect(&h, 0, "unsavedCancel", 0).unwrap().center();
            click(&mut h, at);
        }
        assert!(typed(&h) && asks(&h).is_none() && h.state().dialog_next.is_none());
    }
    type_text(&mut h, "!");
    assert!(!typed(&h), "the form has the keyboard again");
    run(&mut h, "ui.dialog", json!({"name": "goToDate"}));
    h.run_steps(45);
    let at = asks(&h).expect("the question").center();
    click(&mut h, at);
    assert!(matches!(h.state().dialog, Some(Dialog::GoToDate { .. })) && asks(&h).is_none());
}

/// A dialog that is open in the main window stays, whatever it is and whatever was typed in it: what
/// is done in a calendar of its own doesn't take its place, and says so.
#[test]
fn a_dialog_of_the_main_window_stays() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    let w = open(&mut h, "calendar");
    for name in ["rules", "categories", "account", "contact", "reportProblem"] {
        run(&mut h, "ui.dialog", json!({"name": name}));
        let opened = h.state().dialog.as_ref().unwrap_or_else(|| panic!("{name} didn't open")).name();
        h.state_mut().status_msg = None;
        assert!(run_in(&mut h, w, "view.goToDate").is_err(), "{name}");
        assert_eq!(h.state().dialog.as_ref().map(Dialog::name), Some(opened), "{name}");
        assert_eq!(crate::windows::dialog_owner(h.state()), None, "{name}");
        assert!(h.state().dialog_next.is_none() && h.state().status_msg.is_some(), "{name}");
        run(&mut h, "ui.closeDialog", json!({}));
    }
}

/// Nor does what the owner does in the main window take the place of a dialog in the calendar's.
#[test]
fn a_dialog_of_its_own_stays() {
    let mut h = window();
    let w = open(&mut h, "calendar");
    run_in(&mut h, w, "view.goToDate").unwrap();
    h.state_mut().windows.claim_dialog(DialogOwner::Module(w));
    let app = h.state_mut();
    app.by_hand = true;
    assert!(app.run("folder.new", json!({})).is_err(), "nothing waits for an answer");
    app.by_hand = false;
    assert!(matches!(app.dialog, Some(Dialog::GoToDate { .. })) && app.windows.dialog_front);
    assert_eq!(crate::windows::dialog_owner(app), Some(DialogOwner::Module(w)));
}

/// One dialog waits for a form to go: another is refused, and the first still gets its answer.
#[test]
fn a_second_dialog_does_not_push_out_the_one_that_waits() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    run(&mut h, "ui.dialog", json!({"name": "contact"}));
    type_text(&mut h, "Nadia");
    run(&mut h, "ui.dialog", json!({"name": "goToDate"}));
    assert!(h.state_mut().execute("ui.dialog", json!({"name": "folder"})).is_err());
    h.state_mut().set_dialog(Some(Dialog::Refused { text: String::new() }));
    assert!(matches!(h.state().dialog_next.as_ref().map(|n| &n.dialog), Some(Dialog::GoToDate { .. })));
}

/// The dialog that waits for the answer goes with the mailbox it was opened on: another one may
/// have the ids it names.
#[test]
fn a_dialog_that_waits_goes_with_its_mailbox() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    run(&mut h, "ui.dialog", json!({"name": "contact"}));
    type_text(&mut h, "Nadia");
    run(&mut h, "ui.dialog", json!({"name": "goToDate"}));
    assert!(h.state().dialog_next.is_some());
    h.state_mut().session.replace_mailbox(mailcraft_engine::sample::mailbox(NOW, 0), None);
    h.run_steps(3);
    assert!(h.state().dialog_next.is_none() && !matches!(h.state().dialog, Some(Dialog::GoToDate { .. })));
}

/// The owner's yes to an agent's command that then fails takes no form away, though another
/// dialog waits for its place.
#[test]
fn a_command_that_fails_after_the_yes_leaves_the_form() {
    use crate::control::{ControlRequest, Outcome};
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    let w = open(&mut h, "people");
    run(&mut h, "mail.new", json!({}));
    run(&mut h, "compose.popOut", json!({}));
    let dialog = crate::dialogs::open_dialog(h.state_mut(), "contact", &json!({})).expect("the form");
    h.state_mut().set_dialog(Some(dialog));
    h.state_mut().windows.claim_dialog(DialogOwner::Module(w));
    h.run_steps(4);
    type_text(&mut h, "Nadia");
    // (It doesn't say what becomes of the message being written.)
    let (req, answer) = ControlRequest::new("engine.execute", json!({"command": "ui.closeWindow", "params": {"all": true}}));
    let req = req.from_agent(mailcraft_engine::agent::Class::ALL.to_vec());
    assert!(matches!(crate::control::handle(h.state_mut(), &egui::Context::default(), &req), Outcome::Pending));
    // What the owner is asked first is answered first.
    run(&mut h, "ui.dialog", json!({"name": "goToDate"}));
    assert!(h.state().dialog_next.is_some() && h.state().windows.len() == 2);
    crate::agent_gate::answer(h.state_mut(), true);
    let answer = answer.try_recv().expect("an answer");
    assert!(answer["ok"] == false && answer.to_string().contains("the owner is being asked something"), "{answer}");
    // Nor does the same from a script.
    let failed = h.state_mut().execute("ui.closeWindow", json!({"all": true})).unwrap_err();
    assert!(failed.to_string().contains("say `save: true`"), "{failed}");
    h.run_steps(3);
    assert!(matches!(&h.state().dialog, Some(Dialog::Form(form)) if form.changed()), "the form stays");
    assert!(h.state().dialog_next.is_some() && h.state().windows.len() == 2);
}

/// One the control channel opened is known as its own, as any window is: it doesn't bring the main
/// window back from the tray (#2767). One the owner opened does.
#[test]
fn who_opened_it_is_kept() {
    let mut h = window();
    let owners = h.state_mut().run("view.newWindow", json!({"module": "calendar"})).unwrap()["window"].as_u64().unwrap();
    h.state_mut().driven = true;
    let agents = h.state_mut().run("view.newWindow", json!({"module": "people"})).unwrap()["window"].as_u64().unwrap();
    h.state_mut().driven = false;
    assert_eq!((h.state().windows.is_agents(owners), h.state().windows.is_agents(agents)), (false, true));
}

/// A contact's form with changes, open in the window numbered `w`.
fn typed_form(h: &mut Harness, w: u64) {
    let dialog = crate::dialogs::open_dialog(h.state_mut(), "contact", &json!({})).expect("the form");
    h.state_mut().set_dialog(Some(dialog));
    h.state_mut().windows.claim_dialog(DialogOwner::Module(w));
    h.run_steps(4);
    type_text(h, "Nadia");
    assert!(has_typed(h));
}

fn has_typed(h: &Harness) -> bool {
    matches!(&h.state().dialog, Some(Dialog::Form(form)) if form.unsaved().is_some_and(|u| u["title"] == "Nadia"))
}

/// File › New and File › Open wait while a dialog is open in such a window, whatever it is: another
/// mailbox would close the window, and take what was typed along without a question.
#[test]
fn another_mailbox_waits_for_a_dialog_in_it() {
    use crate::control::{ControlRequest, Outcome};
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    let w = open(&mut h, "calendar");
    let opening = h.state().session.openings();
    for name in ["reportProblem", "folder", "rules", "contact"] {
        let dialog = crate::dialogs::open_dialog(h.state_mut(), name, &json!({})).unwrap_or_else(|| panic!("no {name}"));
        h.state_mut().set_dialog(Some(dialog));
        h.state_mut().windows.claim_dialog(DialogOwner::Module(w));
        h.run_steps(3);
        let opened = h.state().dialog.as_ref().map(Dialog::name);
        for command in ["file.new", "file.open"] {
            h.state_mut().status_msg = None;
            assert!(h.state_mut().run(command, json!({})).is_err(), "{name}: {command}");
            assert_eq!(h.state().status_msg.as_ref().map(|(said, _)| said.as_str()), Some(crate::DIALOG_OPEN));
            assert!(h.state().windows.dialog_front, "its window comes forward");
            assert!(h.state_mut().execute(command, json!({"sample": true})).is_err(), "{name}: {command} by a script");
            let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": command, "params": {}}));
            let req = req.from_agent(mailcraft_engine::agent::Class::ALL.to_vec());
            assert!(!matches!(crate::control::handle(h.state_mut(), &egui::Context::default(), &req), Outcome::Pending), "{name}: by an agent");
            h.run_steps(3);
        }
        assert_eq!((h.state().dialog.as_ref().map(Dialog::name), h.state().windows.len()), (opened, 1), "{name}");
        assert_eq!(crate::windows::dialog_owner(h.state()), Some(DialogOwner::Module(w)), "{name}");
        assert_eq!(h.state().session.openings(), opening, "{name}");
        run(&mut h, "ui.closeDialog", json!({}));
    }
    run(&mut h, "file.new", json!({"sample": true}));
    assert!(h.state().windows.is_empty() && h.state().session.openings() != opening);
}

/// Another mailbox closes the window, and with it the form filled in for the one before (File › New
/// and File › Open wait for a form with changes: nothing typed is lost without a word).
#[test]
fn another_mailbox_closes_a_form_of_the_one_before() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    let w = open(&mut h, "people");
    typed_form(&mut h, w);
    h.state_mut().session.replace_mailbox(mailcraft_engine::sample::mailbox(NOW, 0), None);
    h.run_steps(3);
    assert!(h.state().windows.is_empty());
    assert!(h.state().dialog.is_none(), "the form goes");
}

/// So it does when a command runs before the next frame is drawn: that lets go of the window too.
#[test]
fn a_command_before_the_next_frame_closes_a_form_of_the_one_before() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    let w = open(&mut h, "people");
    typed_form(&mut h, w);
    h.state_mut().session.replace_mailbox(mailcraft_engine::sample::mailbox(NOW, 0), None);
    h.state_mut().execute("view.calendar", json!({})).expect("it runs");
    assert!(h.state().windows.is_empty());
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "the form goes");
}

/// The arrow keys are the active window's: People in a window behind it leaves them.
#[test]
fn the_arrows_move_in_the_active_window_alone() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    run(&mut h, "view.calendar", json!({}));
    let w = open(&mut h, "people");
    let chosen = |h: &mut Harness| h.state_mut().windows.module(w).expect("the window").sel.contact;
    let id = *h.state().session.mailbox.contacts.keys().find(|id| rect(&h, w, "contact", **id).is_some()).expect("contacts are listed");
    let at = rect(&h, w, "contact", id).unwrap().center();
    click(&mut h, at);
    let first = chosen(&mut h);
    assert!(first.is_some());
    h.key_press(Key::ArrowDown);
    h.run_steps(3);
    let next = chosen(&mut h);
    assert_ne!(next, first, "its own while it is active");
    // Somewhere of the main window that isn't under it.
    click(&mut h, egui::pos2(1590.0, 990.0));
    assert_eq!(crate::keys::active(&h.ctx), crate::keys::main_layer());
    h.key_press(Key::ArrowDown);
    h.run_steps(3);
    assert_eq!(chosen(&mut h), next);
}

/// People's search in a window of its own leaves what the main window's offers for the mail.
#[test]
fn its_search_leaves_the_mails_suggestions() {
    let mut h = window();
    run(&mut h, "ui.dismissReminder", json!({"all": true}));
    open(&mut h, "people");
    let at = rect(&h, 0, "searchBox", 0).expect("the search box").left_center() + egui::vec2(60.0, 0.0);
    click(&mut h, at);
    type_text(&mut h, "fro");
    h.run_steps(3);
    assert!(crate::search_suggest::Suggesting::is_open(&h.ctx), "from: is offered");
}

/// Its View tab has nothing that turns over or sorts the main window's messages.
#[test]
fn its_ribbon_leaves_the_message_lists_order() {
    for (module, arranges) in [(Module::People, true), (Module::Calendar, false)] {
        let mut h = window();
        h.state_mut().session.view.module = module;
        let tab = crate::ribbon::module_tab(h.state(), module, "View");
        let keys: Vec<&str> = tab.groups.iter().flat_map(|g| g.items.iter().map(|i| i.key)).collect();
        assert!(!keys.contains(&"view.reverseSort"), "{keys:?}");
        assert_eq!(keys.contains(&"arrangeBy"), arranges, "{keys:?}");
        assert!(tab.groups.iter().all(|g| !g.items.is_empty()));
    }
}

/// Dragged by its corner as small as it goes, the calendar's window and the contacts' keep the size
/// their module can be read at.
#[test]
fn a_modules_window_is_never_too_small_to_read() {
    for module in [Module::Calendar, Module::People] {
        let mut h = window();
        run(&mut h, "ui.dismissReminder", json!({"all": true}));
        let id = open(&mut h, if module == Module::People { "people" } else { "calendar" });
        let layer = crate::windows::embedded_layer(id).id;
        let size = |h: &Harness| h.ctx.memory(|m| m.area_rect(layer)).expect("the window");
        let corner = size(&h).max - egui::vec2(2.0, 2.0);
        h.event(egui::Event::PointerMoved(corner));
        h.step();
        h.event(egui::Event::PointerButton { pos: corner, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.step();
        h.event(egui::Event::PointerMoved(egui::pos2(10.0, 10.0)));
        h.run_steps(3);
        let [width, height] = crate::module_window::min_size(module);
        let shown = size(&h);
        assert!(shown.width() >= width && shown.height() >= height, "{module:?}: {shown:?}");
        assert!(shown.width() < width + 8.0, "{module:?} didn't shrink: {shown:?}");
    }
}

/// The panes stand clear of the window's edges, as they do in the main window.
#[test]
fn a_modules_panes_stand_clear_of_the_windows_edges() {
    for module in ["calendar", "people"] {
        let mut h = window();
        let id = open(&mut h, module);
        let whole = rect(&h, id, "moduleWindow", 0).expect("the window");
        let panes = rect(&h, id, "modulePanes", 0).expect("its panes");
        let margin = f32::from(crate::module_window::MARGIN);
        assert_eq!(
            (panes.left() - whole.left(), whole.right() - panes.right(), whole.bottom() - panes.bottom()),
            (margin, margin, margin),
            "{module}"
        );
        let side = rect(&h, id, "sidePane", 0).expect("the pane at the left");
        assert_eq!((side.left(), side.bottom()), (panes.left(), panes.bottom()), "{module}");
    }
}

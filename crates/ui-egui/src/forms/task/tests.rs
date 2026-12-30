// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The task form.

use super::*;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn session() -> Session {
    Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0)
}

fn task_id(s: &Session, title: &str) -> Id {
    s.mailbox.tasks.values().find(|t| t.title == title).map(|t| t.id).unwrap()
}

#[test]
fn a_new_task_sends_what_was_filled_in() {
    let mut s = session();
    let mut f = TaskForm::new(&s, &json!({"title": "Book flights", "due": "2026-10-20"}));
    assert_eq!((f.name(), f.title().as_str(), f.ready()), ("task", "New Task", true));
    assert_eq!(f.command(), ("tasks.new", json!({"title": "Book flights", "due": "2026-10-20"})));
    assert_eq!(f.completion(), None);
    f.start = "20261015".into();
    f.importance = Importance::High;
    f.notes = "Aisle seat".into();
    f.categories = vec!["Red category".into()];
    // A reminder with a day and no time is for the start of the working day.
    f.remind_date = "2026-10-19".into();
    assert_eq!(
        f.command().1,
        json!({"title": "Book flights", "due": "2026-10-20", "start": "2026-10-15", "importance": "high", "notes": "Aisle seat",
            "categories": ["Red category"], "reminder": "2026-10-19T08:00"})
    );
    f.remind_time = "5:30pm".into();
    assert_eq!(f.command().1["reminder"], "2026-10-19T17:30");
    let (command, params) = f.command();
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!(
        (t.title.as_str(), t.due, t.start, t.importance),
        ("Book flights", Date::new(2026, 10, 20), Date::new(2026, 10, 15), Importance::High)
    );
    assert_eq!(t.reminder.map(|r| s.local(r).iso()).as_deref(), Some("2026-10-19T17:30:00"));
    // Prefilled the other ways.
    let f = TaskForm::new(&s, &json!({"title": 5, "importance": "LOW", "notes": "n", "start": "2026-10-15"}));
    assert_eq!((f.title.as_str(), f.importance, f.ready()), ("", Importance::Low, false));
    assert_eq!(f.command().1, json!({"importance": "low", "notes": "n", "start": "2026-10-15"}));
}

#[test]
fn an_existing_task_fills_the_form_and_sends_its_changes() {
    let mut s = session();
    // Nothing selected and nothing named: no form.
    assert!(TaskForm::edit(&s, &json!({})).is_none());
    assert!(TaskForm::edit(&s, &json!({"id": 999_999})).is_none());
    let id = task_id(&s, "Review the Q4 roadmap draft");
    s.run("tasks.edit", &json!({"id": id, "reminder": "2026-10-15T09:30"})).unwrap();
    s.sel.task = Some(id);
    let mut f = TaskForm::edit(&s, &json!({})).unwrap();
    assert_eq!((f.name(), f.title().as_str(), f.id), ("editTask", "Task", Some(id)));
    assert_eq!(
        (f.title.as_str(), f.due.as_str(), f.start.as_str(), f.importance),
        ("Review the Q4 roadmap draft", "2026-10-14", "", Importance::High)
    );
    assert_eq!(
        (f.remind_date.as_str(), f.remind_time.as_str(), f.completed, f.notes.as_str()),
        ("2026-10-15", "9:30 AM", false, "Bring the Atlas estimate as a range.")
    );
    // Untouched, nothing is sent but which task it is, and it isn't completed.
    assert_eq!((f.command(), f.completion()), (("tasks.edit", json!({"id": id})), None));
    f.due.clear();
    f.remind_date.clear();
    f.remind_time.clear();
    f.importance = Importance::Normal;
    f.completed = true;
    assert_eq!(f.command().1, json!({"id": id, "due": null, "reminder": null, "importance": "normal"}));
    assert_eq!(f.completion(), Some(("tasks.complete", json!({"id": id, "value": true}))));
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let (command, params) = f.completion().unwrap();
    s.run(command, &params).unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.due, t.reminder, t.importance, t.is_complete()), (None, None, Importance::Normal, true));
    // A finished task opens ticked, and clearing the box reopens it.
    let done = task_id(&s, "Renew the studio domain");
    let mut f = TaskForm::edit(&s, &json!({"id": done})).unwrap();
    assert!(f.completed && f.completion().is_none());
    f.completed = false;
    assert_eq!(f.completion(), Some(("tasks.complete", json!({"id": done, "value": false}))));
}

#[test]
fn dates_and_reminders_are_checked_before_ok() {
    let s = session();
    let mut f = TaskForm::new(&s, &json!({"title": "x"}));
    assert!(f.ready());
    f.due = "next week".into();
    assert!(!f.ready());
    f.due = "2026-10-19".into();
    // A reminder time needs its day.
    f.remind_time = "9".into();
    assert!(!f.ready());
    f.remind_date = "2026-10-18".into();
    assert!(f.ready());
    assert_eq!(f.reminder(), json!("2026-10-18T09:00"));
    f.remind_time = "soon".into();
    assert!(!f.ready());
    assert_eq!(f.reminder(), json!("2026-10-18Tsoon"));
    f.title = "  ".into();
    f.remind_time.clear();
    assert!(!f.ready());
    // Next week starts on its Monday.
    let day = |d: u8| Date::new(2026, 10, d).unwrap();
    assert_eq!((next_week(day(14)), next_week(day(18)), next_week(day(19))), (day(19), day(19), day(26)));
}

#[test]
fn hostile_text_goes_through_without_harm() {
    let mut s = session();
    let junk = "\u{0}\u{202e}é\n".repeat(40_000);
    let mut f = TaskForm::new(&s, &json!({"title": junk, "due": junk, "start": junk, "notes": junk, "importance": junk}));
    assert!(!f.ready());
    f.remind_date.clone_from(&junk);
    f.remind_time.clone_from(&junk);
    f.categories = vec![junk.clone(); 20];
    // Dates that aren't dates go as typed, and the command refuses them.
    let (command, params) = f.command();
    assert!(s.run(command, &params).unwrap_err().to_string().contains("must be a date"));
    (f.due, f.start, f.remind_date, f.remind_time) = (String::new(), String::new(), String::new(), String::new());
    let (command, params) = f.command();
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    assert!(s.mailbox.task(id).unwrap().title.chars().count() <= 500);
}

/// A task due on Friday 2026-10-16 that repeats weekly, edited: its session, id and form.
fn repeating(rule: Value) -> (Session, Id, TaskForm) {
    let mut s = session();
    let id = s.run("tasks.new", &json!({"title": "Water the plants", "due": "2026-10-16", "recurrence": rule})).unwrap()["id"].as_u64().unwrap();
    let f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
    (s, id, f)
}

/// The dialog opened, changed by `change` and left with OK.
fn answer(f: &mut TaskForm, change: impl FnOnce(&mut RecurrenceDialog)) {
    f.open_recurrence();
    let mut dialog = f.recurrence.take().unwrap();
    change(&mut dialog);
    f.apply_recurrence(&dialog);
}

#[test]
fn a_new_task_repeats_as_the_dialog_says() {
    let mut s = session();
    let mut f = TaskForm::new(&s, &json!({"title": "Back up", "due": "2026-10-16"}));
    assert_eq!(f.recurrence_line(), None);
    // What it offers: every week, on the due date's own day.
    answer(&mut f, |_| {});
    assert_eq!(f.recurrence_line().as_deref(), Some("Every week on Friday, from Oct 16, 2026"));
    assert!(f.dirty());
    // Due another day before it is saved, the rule goes along.
    f.due = "2026-10-20".into();
    f.due_changed();
    assert_eq!(f.recurrence_line().as_deref(), Some("Every week on Tuesday, from Oct 20, 2026"));
    let (command, params) = f.command();
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.due, t.repeat.as_ref().map(|r| r.first)), (Date::new(2026, 10, 20), Date::new(2026, 10, 20)));
    // With no due date it starts today, a Wednesday.
    let mut f = TaskForm::new(&s, &json!({"title": "Stretch"}));
    answer(&mut f, |d| d.repeat.days = vec![mailcraft_time::Weekday::Thu]);
    assert_eq!(f.due, "2026-10-15");
}

#[test]
fn an_untouched_rule_is_not_sent() {
    let (mut s, id, mut f) = repeating(json!({"freq": "weekly", "byDay": ["fri"], "count": 5}));
    answer(&mut f, |_| {});
    assert!(!f.dirty() && !f.rule_changed());
    // Due another day, this one alone moves.
    f.due = "2026-10-18".into();
    f.due_changed();
    assert_eq!(f.command().1, json!({"id": id, "due": "2026-10-18"}));
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.due, t.repeat.as_ref().map(|r| r.day)), (Date::new(2026, 10, 18), Date::new(2026, 10, 16)));
}

#[test]
fn another_end_keeps_the_series_and_another_pattern_goes_on_from_the_due_date() {
    let (mut s, id, _) = repeating(json!({"freq": "monthly"}));
    // The second of the series, a month on.
    let next = s.run("tasks.complete", &json!({"id": id})).unwrap()["next"].as_u64().unwrap();
    let first = Date::new(2026, 10, 16);
    assert_eq!(s.mailbox.task(next).unwrap().due, Date::new(2026, 11, 16));
    let mut f = TaskForm::edit(&s, &json!({"id": next})).unwrap();
    answer(&mut f, |d| (d.repeat.ends, d.repeat.count) = (super::super::event::Ends::After, 6));
    let (command, params) = f.command();
    assert!(params.get("due").is_none(), "{params}");
    s.run(command, &params).unwrap();
    let repeat = s.mailbox.task(next).unwrap().repeat.clone().unwrap();
    assert_eq!((Some(repeat.first), Some(repeat.day), repeat.rule.count), (first, Date::new(2026, 11, 16), Some(6)));
    // Every other month: from the date it has come to, not from the one the series began on.
    let mut f = TaskForm::edit(&s, &json!({"id": next})).unwrap();
    answer(&mut f, |d| d.repeat.interval = 2);
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let t = s.mailbox.task(next).unwrap();
    assert_eq!((t.due, t.repeat.as_ref().map(|r| r.first)), (Date::new(2026, 11, 16), Date::new(2026, 11, 16)));
}

/// A task without a due date counts from today: its start and its reminder move as the command
/// alone moves them.
#[test]
fn a_task_without_a_due_date_that_begins_to_repeat_moves_as_the_command_moves_it() {
    let mut s = session();
    let today = s.today();
    let first = today.add_days(5);
    let day = |n: i64| today.add_days(n).iso();
    let new = json!({"title": "Plan", "start": day(-1), "reminder": format!("{}T08:30", day(0))});
    let [by_form, by_command] = [(); 2].map(|()| s.run("tasks.new", &new).unwrap()["id"].as_u64().unwrap());
    let mut f = TaskForm::edit(&s, &json!({"id": by_form})).unwrap();
    answer(&mut f, |d| d.repeat.days = vec![first.weekday()]);
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    s.run("tasks.edit", &json!({"id": by_command, "recurrence": params["recurrence"]})).unwrap();
    let dates = |id: Id| {
        let t = s.mailbox.task(id).unwrap();
        (t.start, t.due, t.reminder)
    };
    assert_eq!((dates(by_form).0, dates(by_form).1), (Some(today.add_days(4)), Some(first)));
    assert_eq!(dates(by_form), dates(by_command));
}

/// A day of the week switched off and on again is no other pattern.
#[test]
fn the_same_days_chosen_again_keep_the_series() {
    let (_, _, mut f) = repeating(json!({"freq": "weekly", "byDay": ["mon", "fri"]}));
    let first = f.first;
    assert!(first.is_some());
    answer(&mut f, |d| {
        d.repeat.days.rotate_left(1);
        d.repeat.ends = super::super::event::Ends::After;
        d.repeat.count = 5;
    });
    assert_eq!(f.first, first);
}

#[test]
fn the_same_rule_from_another_day_starts_again() {
    let (mut s, id, mut f) = repeating(json!({"freq": "daily", "interval": 3}));
    answer(&mut f, |d| d.start = "2026-10-20".into());
    assert!(f.dirty());
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.due, t.repeat.as_ref().map(|r| r.first)), (Date::new(2026, 10, 20), Date::new(2026, 10, 20)));
}

#[test]
fn a_rule_is_removed_and_only_an_open_task_here_can_have_one() {
    let (mut s, id, mut f) = repeating(json!({"freq": "daily"}));
    f.repeat = Repeat::default();
    assert_eq!(f.command().1, json!({"id": id, "recurrence": null}));
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    assert_eq!(s.mailbox.task(id).unwrap().repeat, None);
    s.run("tasks.complete", &json!({"id": id})).unwrap();
    let mut f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
    f.open_recurrence();
    assert!(!f.modal());
    let mut f = TaskForm::new(&s, &json!({"title": "x", "account": 7}));
    f.open_recurrence();
    assert!(!f.modal());
}

#[test]
fn start_and_reminder_come_along_when_the_dialog_moves_the_due_date() {
    let mut s = session();
    let task = json!({"title": "Pay the rent", "due": "2026-10-16", "start": "2026-10-15", "reminder": "2026-10-16T09:00"});
    let id = s.run("tasks.new", &task).unwrap()["id"].as_u64().unwrap();
    let mut f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
    answer(&mut f, |d| {
        d.repeat.freq = Some(mailcraft_model::Freq::Monthly);
        d.day = 31;
    });
    assert_eq!((f.due.as_str(), f.start.as_str(), f.remind_date.as_str()), ("2026-10-31", "2026-10-30", "2026-10-31"));
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.due, t.start), (Date::new(2026, 10, 31), Date::new(2026, 10, 30)));
    assert_eq!(t.reminder.map(|r| s.local(r).iso()).as_deref(), Some("2026-10-31T09:00:00"));
}

#[test]
fn another_end_keeps_a_series_whose_rule_names_no_day() {
    for rule in [json!({"freq": "weekly", "count": 5}), json!({"freq": "monthly", "nth": 3, "count": 5})] {
        let (mut s, id, _) = repeating(rule);
        let next = s.run("tasks.complete", &json!({"id": id})).unwrap()["next"].as_u64().unwrap();
        let mut f = TaskForm::edit(&s, &json!({"id": next})).unwrap();
        answer(&mut f, |d| d.repeat.count = 6);
        let (command, params) = f.command();
        s.run(command, &params).unwrap();
        let repeat = s.mailbox.task(next).unwrap().repeat.clone().unwrap();
        assert_eq!((Some(repeat.first), repeat.rule.count), (Date::new(2026, 10, 16), Some(6)));
    }
}

#[test]
fn a_due_date_typed_before_the_dialog_opens_stays() {
    let (_, _, mut f) = repeating(json!({"freq": "weekly", "byDay": ["fri"]}));
    f.due = "2026-10-20".into();
    f.due_changed();
    answer(&mut f, |d| (d.repeat.ends, d.repeat.count) = (super::super::event::Ends::After, 5));
    assert_eq!(f.due, "2026-10-20");
    assert_eq!(f.recurrence_line().as_deref(), Some("Every week on Tuesday, 5 times, from Oct 20, 2026"));
}

/// A day on the way to the one that is typed (2 October before 28 October) leaves the rule alone:
/// it follows once the field is left, or the task is saved from it.
#[test]
fn a_due_date_half_typed_leaves_the_rule_as_it_was_set() {
    use crate::people_view::testing::{self, Window};
    use egui_kittest::kittest::Queryable as _;
    fn form(h: &mut Window) -> &mut TaskForm {
        match &mut h.state_mut().dialog {
            Some(crate::dialogs::Dialog::Form(crate::forms::Form::Task(f))) => f,
            _ => panic!("no task form"),
        }
    }
    let shown = |day| crate::dates::numeric(Date::new(2026, 10, day).unwrap());
    let rule = |h: &mut Window| form(h).command().1["recurrence"]["nth"].clone();
    // (28 October 2026 is the fourth Wednesday and the last: which of the two was said is kept.)
    for (days, leave, nth) in [(vec![2, 28], true, 4), (vec![2], true, 1), (vec![2, 28], false, 4), (vec![2], false, 1)] {
        let mut h = testing::window("view.tasks");
        let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
        h.state_mut().execute("ui.dialog", json!({"name": "task", "title": "Typed", "due": "2026-10-28"})).unwrap();
        h.run_steps(3);
        form(&mut h).repeat = Repeat { freq: Some(mailcraft_model::Freq::Monthly), nth: Some(4), ..Default::default() };
        h.run_steps(2);
        h.get_all_by_value(&shown(28)).next().unwrap().click();
        h.run_steps(2);
        for day in &days {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.event(egui::Event::Text(shown(*day)));
            h.run_steps(2);
        }
        if leave {
            h.key_press(egui::Key::Tab);
            h.run_steps(3);
            assert_eq!(rule(&mut h), json!(nth), "{days:?}");
        } else {
            h.key_press(egui::Key::Enter);
            h.run_steps(3);
            let made = h.state().session.mailbox.tasks.values().find(|t| t.title == "Typed").expect("Enter saves it");
            assert_eq!(made.repeat.as_ref().unwrap().rule.nth, Some(nth), "{days:?}");
        }
    }
}

/// The start and the reminder stay as far before the due date, whatever is changed first.
#[test]
fn a_moved_due_date_and_then_another_pattern_bring_start_and_reminder_along() {
    let (mut s, id, _) = repeating(json!({"freq": "weekly", "byDay": ["fri"]}));
    s.run("tasks.edit", &json!({"id": id, "start": "2026-10-15", "reminder": "2026-10-16T09:00"})).unwrap();
    let saved = |s: &mut Session, f: &TaskForm| {
        let (command, params) = f.command();
        s.run(command, &params).unwrap();
        let t = s.mailbox.task(id).unwrap();
        (t.due.unwrap().iso(), t.start.unwrap().iso(), s.wall_at(t.reminder.unwrap()).iso())
    };
    let days = |due: &str, start: &str, reminder: &str| (due.to_string(), start.to_string(), format!("{reminder}T09:00:00"));
    let mut f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
    f.due = "2026-10-20".into();
    f.due_changed();
    answer(&mut f, |d| d.repeat.days = vec![mailcraft_time::Weekday::Thu]);
    assert_eq!(saved(&mut s, &f), days("2026-10-22", "2026-10-21", "2026-10-22"));
    // The due date alone.
    let mut f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
    f.due = "2026-10-26".into();
    f.due_changed();
    assert_eq!(saved(&mut s, &f), days("2026-10-26", "2026-10-25", "2026-10-26"));
}

/// The fields can't say a fifth Friday that is the last one, or two days of a month: another end
/// leaves the pattern as the task has it.
#[test]
fn another_end_leaves_a_pattern_the_fields_cannot_say() {
    for (due, rule, next) in [
        ("2026-10-30", json!({"freq": "monthly", "nth": 5, "byDay": ["fri"], "count": 3}), "2027-01-29"),
        ("2026-10-09", json!({"freq": "monthly", "nth": 2, "byDay": ["mon", "fri"], "count": 3}), "2026-11-09"),
    ] {
        let mut s = session();
        let id = s.run("tasks.new", &json!({"title": "Pay", "due": due, "recurrence": rule})).unwrap()["id"].as_u64().unwrap();
        let mut f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
        assert!(!f.dirty());
        answer(&mut f, |d| d.repeat.count = 4);
        let (command, params) = f.command();
        s.run(command, &params).unwrap();
        assert_eq!(s.mailbox.task(id).unwrap().repeat.as_ref().and_then(|r| r.rule.count), Some(4));
        let after = s.run("tasks.complete", &json!({"id": id})).unwrap()["next"].as_u64().unwrap();
        assert_eq!(s.mailbox.task(after).unwrap().due.map(Date::iso).as_deref(), Some(next));
    }
}

/// What the form shows is what is saved: a start and a reminder put back after the due date moved.
#[test]
fn a_start_and_a_reminder_put_back_stay_where_they_were() {
    let (mut s, id, _) = repeating(json!({"freq": "weekly", "byDay": ["fri"]}));
    s.run("tasks.edit", &json!({"id": id, "start": "2026-10-15", "reminder": "2026-10-16T09:00"})).unwrap();
    let mut f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
    f.due = "2026-10-20".into();
    f.due_changed();
    (f.start, f.remind_date) = ("2026-10-15".into(), "2026-10-16".into());
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.due, t.start), (Date::new(2026, 10, 20), Date::new(2026, 10, 15)));
    assert_eq!(s.wall_at(t.reminder.unwrap()).iso(), "2026-10-16T09:00:00");
    // The same when it no longer repeats, and nothing moves along in the form.
    let mut f = TaskForm::edit(&s, &json!({"id": id})).unwrap();
    f.repeat = Repeat::default();
    f.due = "2026-10-23".into();
    f.due_changed();
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.due, t.start, t.repeat.is_none()), (Date::new(2026, 10, 23), Date::new(2026, 10, 15), true));
    assert_eq!(s.wall_at(t.reminder.unwrap()).iso(), "2026-10-16T09:00:00");
}

#[test]
fn the_dialog_opens_for_no_task_named_wrongly() {
    let (s, id, _) = repeating(json!({"freq": "daily"}));
    let mut app = crate::MailApp::new(s, crate::Services::default());
    app.session.sel.task = Some(id);
    assert!(super::super::Form::open("taskRecurrence", &app, &json!({})).is_some());
    for wrong in [json!({"id": null}), json!({"id": "seven"})] {
        assert!(super::super::Form::open("taskRecurrence", &app, &wrong).is_none(), "{wrong}");
    }
    // And whoever asked is told so, not that a dialog is open.
    for wrong in [json!({"id": null}), json!({"id": "seven"}), json!({"id": 987_654})] {
        let said = app.run("tasks.recurrence", wrong.clone());
        assert!(said.is_err() && app.dialog.is_none(), "{wrong}: {said:?}");
    }
}

#[test]
fn a_new_task_for_an_account_leaves_the_rule_out() {
    let s = session();
    let mut f = TaskForm::new(&s, &json!({"title": "Back up", "due": "2026-10-16"}));
    answer(&mut f, |_| {});
    f.place = Some(7);
    assert!(f.command().1.get("recurrence").is_none());
    f.place = Some(0);
    assert!(f.command().1.get("recurrence").is_some());
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! People arranged by categories (#327).

use egui_kittest::Harness;
use serde_json::json;

use super::*;

/// Arranged by categories, as in Outlook: a contact is listed under each of its categories,
/// those with none first, and counts once.
#[test]
fn the_list_arranged_by_categories_is_headed_by_them() {
    let mut w = testing::window("view.people");
    let ctx = w.state().ctx.clone().unwrap();
    let ids: Vec<Id> = list_layout(w.state(), &ctx).rows.iter().map(|r| r.id).collect();
    for id in &ids {
        w.state_mut().session.mailbox.contact_mut(*id).unwrap().categories.clear();
    }
    for (id, names) in ids.iter().zip([vec!["Red category", "Blue category"], vec!["Green category"]]) {
        w.state_mut().session.mailbox.contact_mut(*id).unwrap().categories = names.into_iter().map(String::from).collect();
    }
    w.state_mut().execute("people.arrange", json!({"by": "categories"})).unwrap();
    let list = list_layout(w.state(), &ctx);
    let headings: Vec<String> = list.rows.iter().filter_map(|r| r.heading).map(|g| group_label(g, &list.names)).collect();
    // As Outlook lists them: a contact under each of its categories.
    assert_eq!(headings, ["No category", "Blue category", "Green category", "Red category"]);
    assert_eq!(list.rows.iter().filter(|r| r.id == ids[0]).map(|r| r.copy).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(listed(&list.layout), ids.len(), "a contact listed twice counts once");
    // Down from the contact's first row reaches its second, which is then the one selected.
    let first = list.rows.iter().position(|r| r.id == ids[0]).unwrap();
    let second = list.rows.iter().position(|r| r.id == ids[0] && r.copy == 1).unwrap();
    assert_eq!(list.neighbour_row(Some((ids[0], 0)), (second - first) as i64), Some((ids[0], 1)));
    assert_eq!(list.neighbour_row(Some((ids[0], 1)), 0), Some((ids[0], 1)));
    // It draws.
    w.run_steps(3);
}

/// The contacts under each category run by name, whatever other categories they have.
#[test]
fn under_each_category_contacts_are_by_name() {
    let mut w = testing::window("view.people");
    let ctx = w.state().ctx.clone().unwrap();
    let ids: Vec<Id> = list_layout(w.state(), &ctx).rows.iter().map(|r| r.id).collect();
    for id in &ids {
        w.state_mut().session.mailbox.contact_mut(*id).unwrap().categories.clear();
    }
    for (id, (first, last, names)) in
        ids.iter().zip([("Wen", "Zhao", vec!["Blue category", "Red category"]), ("Ada", "Brooks", vec!["Red category"])])
    {
        let c = w.state_mut().session.mailbox.contact_mut(*id).unwrap();
        (c.first, c.last) = (first.into(), last.into());
        c.categories = names.into_iter().map(String::from).collect();
    }
    w.state_mut().execute("people.arrange", json!({"by": "categories"})).unwrap();
    let list = list_layout(w.state(), &ctx);
    let mut heading = String::new();
    let mut red = Vec::new();
    for r in &list.rows {
        if let Some(g) = r.heading {
            heading = group_label(g, &list.names);
        }
        if heading == "Red category" {
            red.push(r.id);
        }
    }
    assert_eq!(red, [ids[1], ids[0]], "Brooks before Zhao");
}

/// The selected contact keeps its highlight when the row that had it goes: its categories change,
/// or the list is arranged by name again.
#[test]
fn the_selection_stays_on_a_row_when_its_row_goes() {
    let mut w = testing::window("view.people");
    let ctx = w.state().ctx.clone().unwrap();
    let id = list_layout(w.state(), &ctx).rows[0].id;
    w.state_mut().session.mailbox.contact_mut(id).unwrap().categories = vec!["Blue category".into(), "Red category".into()];
    w.state_mut().execute("people.arrange", json!({"by": "categories"})).unwrap();
    w.state_mut().execute("people.select", json!({"id": id})).unwrap();
    choose_copy(&ctx, PEOPLE_ROW, id, 1);
    w.run_steps(2);
    let highlighted = |w: &egui_kittest::Harness<'_, MailApp>| {
        let list = list_layout(w.state(), &ctx);
        list.rows
            .iter()
            .filter(|r| row_selected(&ctx, PEOPLE_ROW, w.state().session.sel.contact, (r.id, r.copy)))
            .map(|r| (r.id, r.copy))
            .collect::<Vec<_>>()
    };
    assert_eq!(highlighted(&w), [(id, 1)]);

    // Its second category taken away: its one row has the highlight.
    // As the owner does it, so the list sees the change.
    w.state_mut().execute("people.categorize", json!({"category": "Blue category", "value": false, "id": id})).unwrap();
    w.run_steps(2);
    assert_eq!(highlighted(&w), [(id, 0)]);

    // Arranged by name again, from its second row.
    w.state_mut().execute("people.categorize", json!({"category": "Blue category", "value": true, "id": id})).unwrap();
    w.run_steps(2);
    choose_copy(&ctx, PEOPLE_ROW, id, 1);
    w.state_mut().execute("people.arrange", json!({"by": "name"})).unwrap();
    w.run_steps(2);
    assert_eq!(highlighted(&w), [(id, 0)]);
}

/// A row of the same item under another category is a new selection to scroll to: Down from a
/// contact's last row under one category can reach its row under the next.
#[test]
fn another_row_of_the_same_item_is_scrolled_to() {
    // (the row selected each frame, what the list made of it)
    type Frames = (Vec<Option<(Id, u16)>>, Vec<bool>);
    let rows = vec![Some((7, 0)), Some((7, 0)), Some((7, 1)), Some((7, 1)), None];
    let mut w = egui_kittest::Harness::builder().build_ui_state(
        |ui, (rows, seen): &mut Frames| {
            if let Some(row) = rows.get(seen.len()).copied() {
                seen.push(selection_changed(ui, "test_list_seen", row));
            }
        },
        (rows, Vec::new()),
    );
    w.run_steps(5);
    assert_eq!(w.state().1, [true, false, true, false, true]);
}

/// The heading the first row of `id` is under.
fn heading_of(list: &PeopleList, id: Id) -> String {
    let mut heading = String::new();
    for r in &list.rows {
        if let Some(g) = r.heading {
            heading = group_label(g, &list.names);
        }
        if r.id == id {
            break;
        }
    }
    heading
}

/// Arranged by first name (#1702), each contact is under the first letter of its name as shown;
/// arranged by name, under its last name's.
#[test]
fn by_first_name_the_headings_are_the_first_names_letters() {
    let mut w = testing::window("view.people");
    w.state_mut().execute("people.arrange", json!({"by": "name"})).unwrap();
    let ctx = w.state().ctx.clone().unwrap();
    let ids: Vec<Id> = list_layout(w.state(), &ctx).rows.iter().map(|r| r.id).collect();
    for id in &ids {
        w.state_mut().session.mailbox.contact_mut(*id).unwrap().favorite = false;
    }
    // (A mark that shows nothing before a name isn't its first letter, #454.)
    for (id, (first, last)) in ids.iter().zip([("Aisha", "Rahman"), ("\u{202e}Ben", "Ahmad")]) {
        let c = w.state_mut().session.mailbox.contact_mut(*id).unwrap();
        (c.first, c.last, c.display_name) = (first.into(), last.into(), String::new());
    }
    w.state_mut().execute("people.arrange", json!({"by": "firstName"})).unwrap();
    let list = list_layout(w.state(), &ctx);
    assert_eq!((heading_of(&list, ids[0]), heading_of(&list, ids[1])), ("A".to_string(), "B".to_string()));
    w.state_mut().execute("people.arrange", json!({"by": "name"})).unwrap();
    let list = list_layout(w.state(), &ctx);
    assert_eq!((heading_of(&list, ids[0]), heading_of(&list, ids[1])), ("R".to_string(), "A".to_string()));
    w.run_steps(3);
}

/// Arranged by name, the rows show the surname first, as they are in order, and those that begin
/// with no letter come after Z; by first name, they show and follow the name as it is read.
#[test]
fn the_rows_show_the_names_in_the_order_they_are_in() {
    let mut w = testing::window_on(mailcraft_model::Mailbox::default(), "view.people");
    for (first, middle, last) in [("Tess", "", "(Harbour Lamps)"), ("Zoe", "Marie", "Adler"), ("Ben", "", "Zane"), ("Dot", "", "")] {
        w.state_mut().execute("people.new", json!({"first": first, "middle": middle, "last": last})).unwrap();
    }
    let ctx = w.ctx.clone();
    let rows = |w: &Harness<'static, MailApp>| -> Vec<(Option<String>, String)> {
        let list = list_layout(w.state(), &ctx);
        let sort = w.state().session.view.people_sort;
        let name = |id| row_name(w.state().session.mailbox.contact(id).unwrap(), sort);
        list.rows.iter().map(|r| (r.heading.map(|g| group_label(g, &list.names)), name(r.id))).collect()
    };
    w.state_mut().execute("people.arrange", json!({"by": "name"})).unwrap();
    let want = |rows: [(&str, &str); 4]| rows.map(|(h, n)| (Some(h.to_string()), n.to_string())).to_vec();
    assert_eq!(rows(&w), want([("A", "Adler, Zoe Marie"), ("D", "Dot"), ("Z", "Zane, Ben"), ("#", "(Harbour Lamps), Tess")]));
    w.state_mut().execute("people.arrange", json!({"by": "firstName"})).unwrap();
    assert_eq!(rows(&w), want([("B", "Ben Zane"), ("D", "Dot"), ("T", "Tess (Harbour Lamps)"), ("Z", "Zoe Marie Adler")]));
}

/// A part of a name that shows nothing leaves no comma behind, nor hides the name there is.
#[test]
fn a_name_whose_parts_show_nothing_is_the_name_there_is() {
    let row = |first: &str, last: &str| {
        let c = Contact { first: first.into(), last: last.into(), display_name: "Ada".into(), ..Contact::default() };
        row_name(&c, PeopleSort::Name)
    };
    assert_eq!(row("\u{202e}", "\u{202e}"), "Ada");
    assert_eq!(row("Tess", "\u{200b}"), "Ada");
    assert_eq!(row("\u{202e}", "Lamb"), "Lamb");
    assert_eq!(row("Tess", "Lamb"), "Lamb, Tess");
}

/// The rows run down to the line at the pane's foot, so that a row is there to click beside its
/// rounded corner; and scrolled to its end, the list leaves the last one above it.
#[test]
fn the_rows_run_to_the_foot_of_the_pane_and_the_last_ends_above_its_corner() {
    let mut w = testing::window("view.people");
    for n in 0..60 {
        w.state_mut().execute("people.new", json!({"first": "Sam", "last": format!("Lee {n:02}"), "email": format!("sam{n}@example.org")})).unwrap();
    }
    w.run_steps(3);
    let ctx = w.state().ctx.clone().unwrap();
    let ids: Vec<Id> = list_layout(w.state(), &ctx).rows.iter().map(|r| r.id).collect();
    // (A row well inside the list: the first drawn may be all but hidden above it.)
    let middle = ids.iter().filter_map(|id| w.state().hit.rect("contact", *id)).nth(5).unwrap().center();
    let wheel = |w: &mut Harness<'static, MailApp>, by: f32| {
        w.event(egui::Event::PointerMoved(middle));
        w.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, by),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        });
        // (Long enough for all of it: what is left of one turn would come off the next.)
        w.run_steps(150);
    };
    wheel(&mut w, -5_000.0);
    let end = w.state().hit.rect("contact", *ids.last().unwrap()).expect("the last row is in view").max.y;
    // (Back up among those of one letter, where no heading comes between two rows.)
    wheel(&mut w, 1_000.0);
    // Below where the last row ends, in the room of the corner, there is a row all the same.
    let foot = pos2(middle.x, end + 3.0);
    let there = ids.iter().copied().find(|id| w.state().hit.rect("contact", *id).is_some_and(|r| r.contains(foot))).expect("a row at the foot");
    for pressed in [true, false] {
        w.event(egui::Event::PointerMoved(foot));
        w.event(egui::Event::PointerButton { pos: foot, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        w.run_steps(2);
    }
    assert_eq!(w.state().session.sel.contact, Some(there));
}

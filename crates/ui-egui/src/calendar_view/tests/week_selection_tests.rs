// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

fn margin(rig: &Rig, date: Date) -> egui::Pos2 {
    rig.day("miniWeek", date).unwrap_or_else(|| panic!("missing week margin for {date:?}")).center()
}

#[test]
fn drag_week_rows_from_day_view() {
    let mut rig = Rig::sample();
    rig.run("view.day", json!({}));
    let first = d(2026, 10, 25);
    let last = d(2026, 11, 8);
    let (from, to) = (margin(&rig, last), margin(&rig, first));
    rig.drag(from, to);
    assert_eq!(rig.app.session.view.calendar, CalView::Day);
    rig.drop_at(to);
    assert_eq!((rig.app.session.view.calendar, rig.range()), (CalView::Month, (first, d(2026, 11, 14))));
    assert!(rig.day("day", first).unwrap().min.y < rig.day("day", last).unwrap().min.y);
    assert!(rig.day("day", d(2026, 11, 15)).is_none());
    rig.run("view.next", json!({}));
    assert_eq!(rig.range(), (d(2026, 11, 15), d(2026, 12, 5)));
    rig.run("view.previous", json!({}));
    assert_eq!(rig.range(), (first, d(2026, 11, 14)));
    rig.run("view.month", json!({}));
    assert_eq!(rig.range(), (d(2026, 9, 27), d(2026, 10, 31)));

    rig.run("file.options", json!({"weekStart": "mon"}));
    rig.run("view.day", json!({}));
    let (from, to) = (margin(&rig, d(2026, 10, 5)), margin(&rig, d(2026, 11, 23)));
    rig.drag(from, to);
    rig.drop_at(to);
    assert_eq!(rig.range(), (d(2026, 10, 5), d(2026, 11, 15)));
}

#[test]
fn each_week_count_in_both_directions_including_beyond_the_limit() {
    let mut rig = Rig::sample();
    for direction in [-1, 1] {
        for distance in 0..=6 {
            rig.run("view.day", json!({}));
            let anchor = d(2026, 11, 15);
            let target = anchor.add_days(7 * distance * direction);
            let from = margin(&rig, anchor);
            // Within one row, move horizontally far enough to trigger a real drag.
            let to = margin(&rig, target) + egui::vec2(12.0, 0.0);
            rig.drag(from, to);
            rig.drop_at(to);
            let end_row = anchor.add_days(7 * distance.min(5) * direction);
            assert_eq!(rig.range(), (anchor.min(end_row), anchor.max(end_row).add_days(6)), "{distance} weeks away, direction {direction}");
            assert_eq!(rig.app.session.view.calendar, if distance == 0 { CalView::Week } else { CalView::Month });
        }
    }
}

#[test]
fn escape_cancels_the_drag_and_a_new_gesture_still_works() {
    let mut rig = Rig::sample();
    rig.run("view.workWeek", json!({}));
    let original = rig.range();
    let first = d(2026, 10, 4);
    let last = d(2026, 10, 18);
    let (a, b) = (margin(&rig, first), margin(&rig, last));
    rig.drag(a, b);
    rig.key(egui::Key::Escape);
    rig.drop_at(b);
    assert_eq!((rig.app.session.view.calendar, rig.range()), (CalView::WorkWeek, original));
    rig.drag(a, b);
    // Outside the navigator, retain the last week under the pointer.
    rig.drop_at(egui::pos2(800.0, b.y));
    assert_eq!(rig.range(), (first, last.add_days(6)));
}

#[test]
fn both_halves_of_a_week_split_between_december_and_january_select_the_same_row() {
    let mut rig = Rig::sample();
    rig.run("view.goToDate", json!({"date": "2027-02-01"}));
    rig.run("view.goToDate", json!({"date": "2026-12-10"}));
    rig.run("view.weekNumbers", json!({"value": true}));
    for row in [d(2026, 12, 27), d(2027, 1, 1)] {
        let from = margin(&rig, row);
        let to = margin(&rig, d(2027, 1, 3));
        rig.drag(from, to);
        rig.drop_at(to);
        assert_eq!(rig.range(), (d(2026, 12, 27), d(2027, 1, 9)));
    }
}

/// #2832: the Month view and the date navigator begin their rows on the same day, whichever of the
/// seven it is, and number them alike.
#[test]
fn the_month_and_the_navigator_agree_on_every_first_day() {
    let mut rig = Rig::sample();
    rig.run("view.weekNumbers", json!({"value": true}));
    rig.run("view.month", json!({}));
    for day in Weekday::ALL {
        rig.run("file.options", json!({"weekStart": day.name()}));
        rig.frames(2);
        let first = rig.range().0;
        assert_eq!(first.weekday(), day);
        let second = first.add_days(7);
        let (a, b, below) = (rig.day("day", first).unwrap(), rig.day("day", first.add_days(6)).unwrap(), rig.day("day", second).unwrap());
        assert!(a.min.x < b.min.x && a.min.y == b.min.y && below.min.x == a.min.x && below.min.y > a.min.y, "{day:?}");
        assert!(rig.day("miniWeek", second).is_some(), "{day:?}: a row of the navigator begins there too");
    }
}

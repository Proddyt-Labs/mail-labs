// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Options › Calendar › Week starts on (#2832).

use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use mailcraft_time::Weekday;
use serde_json::json;

use crate::people_view::testing;

/// Each of the seven days can be chosen in the window.
#[test]
fn any_day_can_be_the_first_of_the_week() {
    let mut w = testing::window("view.mail");
    w.set_size(egui::vec2(1280.0, 4000.0));
    w.state_mut().execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
    w.run_steps(4);
    for day in Weekday::ALL {
        let now = w.state().session.prefs.week_start.name();
        w.get_all_by_role(Role::ComboBox)
            .find(|c| c.accesskit_node().value().as_deref() == Some(now))
            .expect("the choice, with the day in effect")
            .click();
        w.run_steps(3);
        w.get_all_by_label(day.name()).last().expect("the day is offered").click();
        w.run_steps(3);
        assert_eq!(w.state().session.prefs.week_start, day);
    }
}

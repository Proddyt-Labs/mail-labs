// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A category a rule puts on mail joins the list of categories, as one put on by hand does
//! (#2171), so that it can be given a colour. (Which list, and where mail is taken into another
//! account, has its tests in the model: `rule_categories_tests`.)

use mailcraft_model::{GREY_CATEGORY, Rgb};
use serde_json::{Value, json};

use crate::Session;

const NOW: i64 = 1_800_000_000;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap()
}

/// The sample mailbox with a rule kept here that gives `category` to mail with an "e" in its subject.
fn sample(category: &str) -> Session {
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let conditions = json!([{"type": "subjectContains", "value": "e"}]);
    let actions = json!([{"type": "categorize", "value": category}]);
    run(&mut s, "rules.add", json!({"name": "T", "conditions": conditions, "actions": actions, "server": false}));
    s
}

fn color(s: &mut Session, name: &str) -> Option<String> {
    let list = run(s, "category.list", json!({}));
    list["categories"].as_array().unwrap().iter().find(|c| c["name"] == name).map(|c| c["color"].as_str().unwrap().to_string())
}

#[test]
fn a_category_a_rule_makes_is_listed_and_takes_a_colour() {
    let mut s = sample("Rule Made");
    assert_eq!(color(&mut s, "Rule Made"), None);
    assert!(run(&mut s, "rules.run", json!({}))["matched"].as_u64().unwrap() > 0);
    assert_eq!(color(&mut s, "Rule Made"), Some(GREY_CATEGORY.hex()));

    run(&mut s, "category.set", json!({"name": "Rule Made", "color": "#2E8B57"}));
    let m = s.mailbox.messages.values().find(|m| m.has_category("Rule Made")).unwrap();
    assert_eq!(Some(s.mailbox.category_color_of(m.account, "Rule Made")), Rgb::parse("#2E8B57"));
    // Run again, it leaves the colour as it is.
    run(&mut s, "rules.run", json!({}));
    assert_eq!(color(&mut s, "Rule Made").as_deref(), Some("#2E8B57"));
}

#[test]
fn undoing_the_run_takes_the_name_off_the_list_and_redo_puts_it_back() {
    let mut s = sample("Rule Made");
    let before = s.mailbox.categories.clone();
    run(&mut s, "rules.run", json!({}));
    let carry = |s: &Session| s.mailbox.messages.values().filter(|m| m.has_category("Rule Made")).count();
    let carried = carry(&s);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((&s.mailbox.categories, carry(&s)), (&before, 0));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(carry(&s), carried);
    assert_eq!(color(&mut s, "Rule Made"), Some(GREY_CATEGORY.hex()));
}

/// Mail that all carries the name already, from before the rule's names were listed: nothing of
/// it changes, and the name is on the list, kept and undone as any change is.
#[test]
fn a_run_that_only_lists_the_name_is_a_step_too() {
    let mut s = sample("Rule Made");
    run(&mut s, "rules.run", json!({}));
    s.mailbox.categories.retain(|c| c.name != "Rule Made");
    let carried = |s: &Session| -> Vec<_> { s.mailbox.messages.values().map(|m| (m.id, m.categories.clone())).collect() };
    let before = carried(&s);
    assert_eq!(run(&mut s, "rules.run", json!({}))["matched"], 0);
    assert_eq!(color(&mut s, "Rule Made"), Some(GREY_CATEGORY.hex()));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(color(&mut s, "Rule Made"), None);
    assert_eq!(carried(&s), before, "the second run is what was undone, not the first");
}

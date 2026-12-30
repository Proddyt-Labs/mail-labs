// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! View › Open in New Window (#287): which module it asks the front end for.

use serde_json::json;

use crate::{Session, sample};

const NOW: i64 = 1_791_993_600;

#[test]
fn it_says_which_module_and_changes_nothing() {
    let mut s = Session::at(sample::mailbox(NOW, 0), NOW, 0);
    let (view, rev) = (s.view.clone(), s.rev());
    assert_eq!(s.run("view.newWindow", &json!({})).unwrap(), json!({"module": "calendar"}));
    assert_eq!(s.run("view.newWindow", &json!({"module": null})).unwrap(), json!({"module": "calendar"}));
    assert_eq!(s.run("view.newWindow", &json!({"module": "people"})).unwrap(), json!({"module": "people"}));
    assert_eq!((s.view.module, s.view.date, s.rev()), (view.module, view.date, rev));
    // In People, it is People unless another is asked for.
    s.run("view.people", &json!({})).unwrap();
    assert_eq!(s.run("view.newWindow", &json!({})).unwrap(), json!({"module": "people"}));
    assert_eq!(s.run("view.newWindow", &json!({"module": "calendar"})).unwrap(), json!({"module": "calendar"}));
}

#[test]
fn a_module_without_a_window_of_its_own_is_refused() {
    let mut s = Session::at(sample::mailbox(NOW, 0), NOW, 0);
    for module in [json!("mail"), json!("tasks"), json!(""), json!("no such"), json!(7), json!([]), json!({"module": "people"})] {
        assert!(s.run("view.newWindow", &json!({"module": module})).is_err(), "{module}");
    }
}

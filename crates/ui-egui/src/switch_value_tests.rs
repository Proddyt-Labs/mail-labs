// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A `ui.*` switch is turned over only when no `value` is given: a `null` is refused (#3071).

use mailcraft_engine::Session;
use mailcraft_model::Mailbox;
use serde_json::json;

use crate::{MailApp, Services};

#[test]
fn a_switch_refuses_a_null_value_and_stays_as_it_was() {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), 0, 0), Services::default());
    for id in ["ui.repliesInWindow", "ui.showBcc", "ui.showCc", "ui.attachmentPictures", "ui.lightCompose", "ui.showFormattingMarks"] {
        let turned = app.execute(id, json!({})).unwrap();
        assert!(app.execute(id, json!({"value": null})).is_err(), "{id}");
        let back = app.execute(id, json!({})).unwrap();
        assert_ne!(turned, back, "{id} stayed as it was: one turn each way");
    }
}

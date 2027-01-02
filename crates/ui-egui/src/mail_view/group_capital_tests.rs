// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A date group's heading stands alone, so it begins with a capital also in a language that
//! writes day names small inside a sentence.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;

use crate::people_view::testing;

#[test]
fn a_day_heading_begins_with_a_capital() {
    let _language = crate::i18n::RestoreLanguage::hold();
    for (language, heading) in [("fi", "Maanantai"), ("fr", "Lundi"), ("es", "Lunes"), ("pl", "Poniedziałek"), ("ka", "ორშაბათი")] {
        let mut w = testing::window("view.mail");
        w.state_mut().execute("ui.language", json!({"language": language})).unwrap();
        w.run_steps(3);
        // (Georgian has no capitals: what Unicode calls its upper case is for whole words.)
        assert!(w.query_by_label(heading).is_some(), "{language}: no {heading}");
    }
}

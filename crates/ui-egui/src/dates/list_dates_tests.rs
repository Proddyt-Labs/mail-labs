// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2868: the message list can say the whole date of each, always.

use mailcraft_engine::Session;
use serde_json::json;

use super::{list_date, mail_label};
use crate::i18n::{Lang, RestoreLanguage, set_current, set_region};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

#[test]
fn the_message_list_says_the_whole_date_when_the_owner_wants_it() {
    let _language = RestoreLanguage::hold();
    let mut s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let account = s.mailbox.accounts_in_order()[0].id;
    let ages = [0, 2 * 86_400, 30 * 86_400, 400 * 86_400];
    let mut said = |lang: Lang, dates: &str, clock: &str| {
        set_current(lang);
        set_region(None);
        s.run("file.options", &json!({"listDates": dates, "clock": clock})).unwrap();
        ages.map(|age| list_date(&s, account, NOW - age))
    };
    assert_eq!(said(Lang::English, "auto", "12"), ["4:00 PM", "Mon 4:00 PM", "Sep 14", "9/9/2025"]);
    assert_eq!(said(Lang::English, "date", "12"), ["10/14/2026", "10/12/2026", "9/14/2026", "9/9/2025"]);
    assert_eq!(said(Lang::English, "dateTime", "12")[0], "10/14/2026 4:00 PM");
    assert_eq!(said(Lang::German, "date", "24"), ["14.10.2026", "12.10.2026", "14.09.2026", "09.09.2025"]);
    assert_eq!(said(Lang::German, "dateTime", "24")[3], "09.09.2025 16:00");
    // The message list alone: other lists of mail stay as short as says it.
    assert_eq!(mail_label(&s, account, NOW), "16:00");
}

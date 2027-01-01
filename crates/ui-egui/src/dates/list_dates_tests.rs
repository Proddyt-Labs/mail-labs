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

#[test]
fn a_format_of_ones_own_is_every_rows_today_too() {
    let _language = RestoreLanguage::hold();
    set_current(Lang::German);
    set_region(None);
    let mut s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let account = s.mailbox.accounts_in_order()[0].id;
    s.run("file.options", &json!({"listDates": "custom", "listDateFormat": "dddd, d. MMMM HH:mm"})).unwrap();
    assert_eq!(list_date(&s, account, NOW), "Mittwoch, 14. Oktober 16:00");
    assert_eq!(list_date(&s, account, NOW - 30 * 86_400), "Montag, 14. September 16:00");
}

/// The letters' help of File › Options names `tt` by what `tt` writes, in every language.
#[test]
fn the_help_says_am_and_pm_as_the_list_writes_them() {
    const HELP: &str = "d, dd: day · ddd, dddd: the day's name · M, MM: month · MMM, MMMM: the month's name · yy, yyyy: year · h, hh: hour (1–12) · H, HH: hour (0–23) · mm: minutes · tt: AM or PM";
    for lang in Lang::available() {
        let help = lang.t(HELP);
        let said = help.split("tt: ").nth(1).unwrap_or_default();
        for hour in [0, 12] {
            let written = mailcraft_i18n::date::am_pm(&lang, hour);
            assert!(said.contains(written), "{lang:?}: {said:?} has no {written:?}");
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Finnish: its name in the picker, its locale, plural rule, and dates. A month inside a date is
//! in the partitive (*11. lokakuuta 2026*), alone in the nominative (*lokakuu 2026*): the month
//! names are nominative and the date patterns add the partitive ending, as every Finnish month
//! ends in *-kuu*.
use crate::Lang;
use crate::date::{Day, list_label, long, month_day, month_year, numeric, time};
use crate::plural::Rule;

#[test]
fn finnish_is_offered_by_its_own_name_and_chosen_for_its_locales() {
    assert!(Lang::available().contains(&Lang::Finnish));
    assert_eq!(Lang::Finnish.picker_name(), "Suomi (esikatselu)");
    assert_eq!(Lang::from_pref("auto", Some("fi_FI.UTF-8")), Lang::Finnish);
    assert_eq!(Lang::from_pref("auto", Some("fi-FI")), Lang::Finnish);
    assert_eq!(Lang::from_pref("fi", None), Lang::Finnish);
}

#[test]
fn finnish_plurals_and_dates() {
    let fi = Rule::from_header("nplurals=2; plural=(n != 1);");
    assert_eq!(fi, Rule::NotOne);
    assert_eq!(Lang::Finnish.tn(1, "{n} message", "{n} messages"), "{n} viesti");
    assert_eq!(Lang::Finnish.tn(5, "{n} message", "{n} messages"), "{n} viestiä");

    const SUN: Day = Day { year: 2026, month: 10, day: 11, weekday: 6 };
    const OLD: Day = Day { year: 2025, month: 10, day: 3, weekday: 4 };
    let c = Lang::Finnish.conventions();
    assert_eq!((c.twelve_hour, c.week_start, c.pad_numeric, c.day_first), (false, 0, false, true));
    let lang = Lang::Finnish;
    assert_eq!(
        (long(&lang, SUN), numeric(&lang, OLD), time(&lang, 21, 5, false)),
        ("sunnuntai 11. lokakuuta 2026".into(), "3.10.2025".into(), "21:05".into())
    );
    assert_eq!(month_year(&lang, 2026, 10), "lokakuu 2026");
    assert_eq!(month_day(&lang, 10, 3), "3. lokakuuta");
    assert_eq!(lang.t("{month} {first} – {last}, {year}"), "{first}.–{last}. {month}ta {year}");
    assert_eq!(list_label(&lang, SUN, 9, 30, 3, false, false), "su 09:30");
}

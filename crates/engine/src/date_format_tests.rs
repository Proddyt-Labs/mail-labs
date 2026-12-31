// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2868: the date format an owner types.

use mailcraft_i18n::{Lang, date::Dated};
use mailcraft_time::{Date, DateTime};
use proptest::prelude::*;

use crate::date_format::{DATE_FORMAT_DEFAULT, DATE_FORMAT_MAX, DateFormat, DateFormatError as E};

/// Saturday 2026-09-05 at `hour`:07: a day, month and hour of one digit.
fn at(hour: u8) -> DateTime {
    DateTime::new(Date::new(2026, 9, 5).unwrap(), hour, 7, 0).unwrap()
}

fn said(lang: Lang, format: &str, hour: u8) -> String {
    DateFormat::parse(format).unwrap().write(&Dated::new(lang, None), at(hour))
}

#[test]
fn each_letter_writes_its_part() {
    for (format, want) in [
        ("d/M/yy", "5/9/26"),
        ("dd.MM.yyyy", "05.09.2026"),
        ("ddd d MMM", "Sat 5 Sep"),
        ("dddd, MMMM d", "Saturday, September 5"),
        ("d MMM h:mm tt", "5 Sep 3:07 PM"),
        ("d MMM hh:mm", "5 Sep 03:07"),
        ("d MMM H:mm / HH", "5 Sep 15:07 / 15"),
        // Anything that is no letter of ours stands for itself, and so does text in quotes.
        ("yyyy年M月d日", "2026年9月5日"),
        ("'day' d \"of month\" M", "day 5 of month 9"),
        ("d MMM \"'\"yy", "5 Sep '26"),
        ("  d M  ", "5 9"),
    ] {
        assert_eq!(said(Lang::English, format, 15), want, "{format:?}");
    }
    // The 12-hour clock: midnight and noon are 12.
    assert_eq!(said(Lang::English, "d M h tt", 0), "5 9 12 AM");
    assert_eq!(said(Lang::English, "d M h tt", 12), "5 9 12 PM");
    assert_eq!(said(Lang::English, "d M H HH", 9), "5 9 9 09");
    assert_eq!(said(Lang::English, DATE_FORMAT_DEFAULT, 15), "5 Sep 2026");
}

#[test]
fn names_are_in_the_interface_language() {
    assert_eq!(said(Lang::German, "dddd, d. MMMM", 9), "Samstag, 5. September");
    let french = said(Lang::French, "dddd d MMMM", 9);
    assert!(french.starts_with("samedi 5 septembre"), "{french}");
}

#[test]
fn what_cannot_be_used_is_refused_for_its_reason() {
    let long = "d".repeat(DATE_FORMAT_MAX + 1);
    for (format, want) in [
        ("", E::Empty),
        ("   ", E::Empty),
        (long.as_str(), E::TooLong),
        ("d M\n", E::Character),
        ("d M\u{202e}", E::Character),
        ("d '\u{2066}' M", E::Character),
        ("d M\u{200d}", E::Character),
        ("d M\u{2028}", E::Character),
        ("d M\0", E::Character),
        ("d M q", E::Letters("q".into())),
        ("d M yyy", E::Letters("yyy".into())),
        ("d M y", E::Letters("y".into())),
        ("d M H:m", E::Letters("m".into())),
        ("d M t", E::Letters("t".into())),
        ("ddddd M", E::Letters("ddddd".into())),
        ("d MMMMM", E::Letters("MMMMM".into())),
        ("d M hhh", E::Letters("hhh".into())),
        ("d M 'open", E::Quote),
        ("HH:mm", E::NoDayMonth),
        ("MMMM yyyy", E::NoDayMonth),
        ("d yyyy", E::NoDayMonth),
        ("dddd MMMM", E::NoDayMonth),
        ("'d M'", E::NoDayMonth),
    ] {
        assert_eq!(DateFormat::parse(format).err(), Some(want), "{format:?}");
    }
    // The longest allowed, counted in characters.
    let fits = format!("d M {}", "é".repeat(DATE_FORMAT_MAX - 4));
    assert!(DateFormat::parse(&fits).is_ok());
}

proptest! {
    #[test]
    fn hostile_formats_never_panic(format in prop_oneof![
        any::<String>(),
        "[dMyhHmt'\" :./é\u{202e}\u{0}x-]{0,60}",
    ]) {
        if let Ok(parsed) = DateFormat::parse(&format) {
            prop_assert!(format.trim().chars().count() <= DATE_FORMAT_MAX);
            for lang in [Lang::English, Lang::German] {
                let text = parsed.write(&Dated::new(lang, None), at(23));
                prop_assert!(text.chars().count() <= DATE_FORMAT_MAX * 8, "{}", text);
                prop_assert!(!text.chars().any(char::is_control));
            }
        }
        let odd = DateTime::from_timestamp(i64::MAX, i32::MAX);
        let _ = DateFormat::parse(DATE_FORMAT_DEFAULT).map(|f| f.write(&Lang::English, odd));
    }
}

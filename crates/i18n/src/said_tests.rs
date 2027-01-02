// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Texts within texts, and words said as they are (#872).
use crate::{Arg, Lang, Text};

#[test]
fn a_text_within_a_text_is_said_in_the_language_and_english_reads_as_one_line() {
    let why = said!("the server doesn't take a password on this connection");
    let line = said!("Couldn't check for new mail: {why}", why = Arg::said(said!("sign-in failed: {reason}", reason = Arg::said(why))));
    assert_eq!(line.to_string(), "Couldn't check for new mail: sign-in failed: the server doesn't take a password on this connection");
    let pseudo = line.in_lang(Lang::Pseudo);
    assert!(pseudo.starts_with("Cóúldn't") && pseudo.contains("sígn-ín") && pseudo.contains("pásswórd"), "{pseudo}");
}

#[test]
fn verbatim_words_are_said_as_they_are_in_every_language() {
    let server = Text::verbatim("Basic authentication is disabled. {why}");
    assert!(server.is_verbatim());
    assert_eq!(server.to_string(), "Basic authentication is disabled. {why}");
    assert_eq!(server.in_lang(Lang::Pseudo), "Basic authentication is disabled. {why}");
    let line = said!("sign-in failed: {reason}", reason = Arg::said(server.clone()));
    assert_eq!(line.in_lang(Lang::Pseudo), "sígn-ín fáíléd: Basic authentication is disabled. {why}");
    assert_eq!(Text::from("as it is"), Text::verbatim("as it is"));
    assert_eq!(Text::from(String::from("as it is")), Text::verbatim("as it is"));
}

#[test]
fn plain_values_are_changed_all_the_way_down() {
    let line = said!(
        "{what}: {why}",
        what = "a secret here",
        why = Arg::said(said!("sign-in failed: {reason}", reason = Arg::said(Text::verbatim("no user with the password secret"))))
    );
    let blanked = line.map_plain(&|s: String| s.replace("secret", "***"));
    assert_eq!(blanked.to_string(), "a *** here: sign-in failed: no user with the password ***");
    assert!(!blanked.in_lang(Lang::Pseudo).contains("secret"));
}

#[test]
fn a_message_left_in_snoozed_names_the_folder_as_it_is_called() {
    let unclear = "'{subject}' is in the Snoozed folder without a time to come back: different messages have its Message-ID, so MailCraft can't tell which one you snoozed. Move it back yourself; you can then snooze it again.";
    let refused = "'{subject}' stays in the Snoozed folder: the server would not move it back, so it is no longer snoozed.";
    // (The whole word: "Adiados" is no folder called "Adiado".)
    let names = |lang: &Lang, text: &str| lang.t(text).split_once(lang.t("Snoozed")).is_some_and(|(_, rest)| !rest.starts_with(char::is_alphabetic));
    for text in [unclear, refused] {
        let wrong: Vec<_> = Lang::available().into_iter().filter(|lang| !names(lang, text)).map(Lang::code).collect();
        assert!(wrong.is_empty(), "{wrong:?}: {text}");
        assert_ne!(Lang::from_code("de").unwrap().t(text), text, "the text is the one the catalogues have");
    }
}

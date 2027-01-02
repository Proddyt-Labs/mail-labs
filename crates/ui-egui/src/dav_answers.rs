// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the owner is told of answers to meetings on a calendar server that were given up (#209), said
//! with the other changes a server didn't take ([`crate::MailApp::say_dav`]).

use mailcraft_model::{Id, Mailbox};
use serde_json::Value;

/// Before the account or its calendar server is put away: the answers the server may not have yet.
pub(crate) fn under_way(mailbox: &Mailbox, account: Id) -> Option<String> {
    let n = mailcraft_engine::cmd::dav_answers::under_way(mailbox, account);
    (n > 0).then(|| {
        tln!(
            n,
            "{n} answer to a meeting may not have reached the calendar server yet: look at the meeting there afterwards.",
            "{n} answers to meetings may not have reached the calendar server yet: look at the meetings there afterwards."
        )
    })
}

/// What is said after an answer to a meeting (`calendar.respond`) besides that it was given: an earlier one
/// was taken back from the Outbox, or the calendar server has it already and nothing was sent.
pub(crate) fn answered(told: &Value) -> Option<String> {
    let unsent =
        tl!("Your earlier answer to \"{title}\" was still in the Outbox. It was moved to Deleted Items and won't be sent. This can't be undone.");
    let perhaps = tl!(
        "Your earlier answer to \"{title}\" may have been sent, so the organizer may have it already. It was moved from the Outbox to Deleted Items. This can't be undone."
    );
    let mut said = Vec::new();
    for (key, text) in [("takenBack", unsent), ("mayHaveGone", perhaps)] {
        let titles = told.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        said.extend(titles.map(|title| crate::i18n::fmt(text, &[("title", &crate::people_view::one_line(title, 160))])));
    }
    if told.get("already").and_then(Value::as_bool) == Some(true) {
        let undelivered = given_up(told, false).pop();
        said.push(undelivered.unwrap_or_else(|| tl!("The calendar server has this answer already, so nothing was sent.").to_string()));
    }
    (!said.is_empty()).then(|| said.join(" "))
}

/// The answers a command gave up (`unanswered`, by title), a line each: not shown by the server, or gone
/// with the server's settings (`settings`); those that never left (`unsent`); and those the server has and
/// couldn't pass on (`undelivered`).
pub(crate) fn given_up(told: &Value, settings: bool) -> Vec<String> {
    let undelivered =
        tl!("The calendar server has your answer to \"{title}\", but says that it couldn't tell the organizer. Write to the organizer yourself.");
    let text = if settings {
        tl!(
            "The calendar server may not have your answer to \"{title}\": its settings were changed before that was known. Look at the meeting there and answer it if you need to."
        )
    } else {
        tl!(
            "The calendar server doesn't show your answer to \"{title}\": the meeting was changed there, or the answer wasn't taken. Look at the meeting and answer it again if you need to."
        )
    };
    let unsent = tl!(
        "Your answer to \"{title}\" wasn't sent: the meeting or the calendar server's settings were changed before it could go. Look at the meeting and answer it again if you need to."
    );
    let titles = |key: &str| told.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    let line = |text: &str, title: &str| crate::i18n::fmt(text, &[("title", &crate::people_view::one_line(title, 160))]);
    let lines = |key: &str, text: &str| titles(key).map(|title| line(text, title)).collect::<Vec<_>>();
    [lines("unanswered", text), lines("unsent", unsent), lines("undelivered", undelivered)].concat()
}

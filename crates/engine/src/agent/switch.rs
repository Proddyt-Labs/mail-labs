// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The commands that switch something on or off, and to the other side when their call has no
//! `value`. An agent's call is given that side before the owner is asked, so that the question says
//! it and the yes is for it, however the setting stands by then.

use serde_json::Value;

use crate::{Session, cmd, p};

/// Whether a command documented by `params` switches to the other side without a `value`.
pub fn is(params: &str) -> bool {
    params.split("\"value\"?: bool").skip(1).any(|rest| !rest.starts_with(" (default true") && !rest.starts_with(" (default: true"))
}

/// The side the engine's command `id` with `params` switches to without a `value`; `None` for one
/// not known here, which an agent has to say.
pub fn side(s: &Session, id: &str, params: &Value) -> Option<bool> {
    Some(match id {
        "compose.sign" => !cmd::signing::signs_now(s)?,
        "sync.offline" => !s.prefs.offline,
        "calendar.deleteAnsweredRequests" => !s.prefs.delete_answered_requests,
        "rules.enable" => !s.mailbox.rules.iter().find(|r| Some(r.id) == p::id(params, "id"))?.enabled,
        "tasks.complete" => cmd::tasks::completes(s, params).ok()?,
        "mail.categorize" => cmd::mail::categorizing(s, params).ok()?.2,
        "tasks.categorize" => cmd::tasks::categorizing(s, params).ok()?.3,
        "people.categorize" => cmd::people::categorizing(s, params).ok()?.3,
        "calendar.categorize" => cmd::calendar::categorizing(s, params).ok()?.3,
        "calendar.showCalendar" => !s.mailbox.calendar(p::id(params, "id")?)?.visible,
        "calendar.private" | "calendar.teamsMeeting" => cmd::calendar::switches(s, id, params).ok()?,
        _ => return None,
    })
}

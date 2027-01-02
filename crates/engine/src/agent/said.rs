// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a question says of a call's params. A command with a sentence of its own says some of them
//! in words: those listed here ([`WORDS`]). Every other one the call gives is added to the
//! sentence as it came ([`rest`]), so that a param nobody thought of, or one added later, is in
//! front of the owner rather than left out; and a command without a sentence shows its whole call.
//! Nothing is cut on the way: what is too long to read is refused ([`super::MAX_QUESTION`]).

use serde_json::Value;

use super::{clock, escaped, named, plain, quoted};
use crate::{Session, p};

/// Params said in words, or that say nothing of the call to the owner, whichever command has them:
/// what it acts on is named by its title; `send` is the class asked about, and whom it writes to is
/// named; the window adds `unsaved` (said after it) and the answers to its send warnings itself.
pub(super) const ALWAYS: &[&str] = &["id", "ids", "items", "compose", "send", "unsaved", "confirmed", "moveToBcc"];

/// By command, the params its own sentence says in words. (Tests hold each to it:
/// `said_tests.rs`.)
pub(super) const WORDS: &[(&str, &[&str])] = &[
    ("keys.import", &["address", "data"]),
    ("keys.remove", &["address", "fingerprint"]),
    ("compose.sendLater", &["at"]),
    ("compose.sign", &["value"]),
    ("compose.close", &["discard"]),
    ("mail.react", &["emoji"]),
    ("mail.setSendTime", &["at"]),
    ("mail.move", &["folder"]),
    ("mail.copy", &["folder"]),
    ("mail.unsubscribe", &[]),
    ("mail.categorize", &["category"]),
    ("mail.removeImportedDuplicates", &["folder", "preview"]),
    ("ui.unsubscribe", &["message"]),
    ("ui.unsubscribeMany", &["mail"]),
    ("file.import", &["folder", "data"]),
    ("file.new", &["discard"]),
    ("file.open", &["name", "data", "discard"]),
    ("account.setAutomaticReplies", &["account", "status", "start", "end", "internal", "external", "audience"]),
    ("account.add", ACCOUNT),
    ("account.edit", ACCOUNT_EDIT),
    ("account.addSharedMailbox", &["address"]),
    ("account.removeSharedMailbox", &["address"]),
    ("account.archive.hide", &["account"]),
    ("account.archive.show", &["account"]),
    ("account.setSenderAddresses", &["addresses"]),
    ("account.graphSwitch", &["account", "answer"]),
    ("ui.switchToGraph", &["account", "answer"]),
    ("ui.allowSync", &["account"]),
    ("ui.allowTasks", &["account"]),
    ("ui.allowRules", &["account"]),
    ("ui.allowAutomaticReplies", &["account"]),
    ("ui.allowSharedSend", &["account"]),
    ("ui.allowSharedCalendars", &["account"]),
    ("ui.eventWindow", &["do", "attendees"]),
    ("ui.dialog", &["name"]),
    ("calendar.new", MEETING),
    ("calendar.newMeeting", MEETING),
    ("people.meeting", MEETING),
    ("calendar.edit", &["attendees", "optional"]),
    ("calendar.forward", &["to"]),
    ("calendar.respond", &["message", "response"]),
    ("calendar.propose", &["message", "response"]),
    ("calendar.delete", &["scope", "occurrence", "decline"]),
    ("calendar.paste", &["start", "calendar", "cut"]),
    ("calendar.openShared", &["address"]),
    // (The host alone: the rest of an address may hold a secret.)
    ("calendar.subscribe", &["address"]),
    ("calendar.subscriptionSettings", &["address"]),
    ("calendar.removeShared", &["address"]),
    ("calendar.hideListedCopy", &["address", "hide"]),
    ("people.merge", &["keep", "others"]),
    ("people.moveToFolder", &["folder"]),
    ("people.categorize", &["category"]),
    ("tasks.new", &["account"]),
    ("tasks.categorize", &["category"]),
    ("category.set", &["name", "account"]),
    ("category.remove", &["name", "account"]),
    ("category.rename", &["from", "to", "account"]),
    ("category.addToOutlook", &["name", "account"]),
    ("view.timeZone", &["zone", "second"]),
    ("rules.add", RULE),
    ("rules.edit", RULE),
    ("rules.fromMessage", &["folder", "server"]),
    ("rules.run", &["folder", "everyAccount"]),
    ("rules.move", &["direction"]),
    ("rules.keepOnServer", &["account"]),
    ("rules.enable", &["value"]),
    ("junk.add", &["list", "entry", "account"]),
    ("junk.remove", &["list", "entry", "account"]),
];

const MEETING: &[&str] = &["title", "start", "attendees", "optional"];
const RULE: &[&str] = &["name", "conditions", "exceptions", "actions", "alert", "account", "server"];
/// (An account's servers and how it signs in are shown as they came too, beside the sentence: a
/// user name, a port or a path is said nowhere else.)
const ACCOUNT: &[&str] = &["email", "alwaysCc"];
const ACCOUNT_EDIT: &[&str] = &["alwaysCc"];
/// An account's sign-in, which [`super::sign_in_said`] says only what changes of: left out when
/// the sentence has the whole value ([`rest`]).
const SIGN_IN: &[&str] = &["clientId", "issuer", "authorizeUrl", "tokenUrl", "revokeUrl", "scopes"];

/// Whether the sentence of `id` says its param `key` in words.
pub fn in_words(id: &str, key: &str) -> bool {
    ALWAYS.contains(&key) || WORDS.iter().any(|(command, keys)| *command == id && keys.contains(&key))
}

/// Whether `value` is a secret by what it is called: said to be there, never what it is.
fn is_secret(key: &str, value: &Value) -> bool {
    let key = key.to_ascii_lowercase();
    !matches!(value, Value::Null | Value::Bool(_)) && ["password", "secret", "token"].iter().any(|name| key.ends_with(name))
}

/// The params as a question shows them: as they came, their times by the clock they are by
/// ([`clock::params_said`]), and a secret, wherever in them, said to be there alone.
pub(super) fn shown_params(s: &Session, id: &str, params: &Value) -> Value {
    fn hide(v: &mut Value) {
        match v {
            Value::Object(fields) => {
                for (key, value) in fields.iter_mut() {
                    if is_secret(key, value) { *value = NOT_SHOWN.into() } else { hide(value) }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(hide),
            _ => {}
        }
    }
    let mut shown = clock::params_said(s, id, params);
    hide(&mut shown);
    shown
}

const NOT_SHOWN: &str = "(not shown)";

/// `; with title “Review”, allDay true`: every param of the call that its sentence (`what`) doesn't
/// say in words, whole ([`shown_params`]). Nothing for none.
pub(super) fn rest(s: &Session, id: &str, params: &Value, what: &str) -> String {
    let Value::Object(given) = shown_params(s, id, params) else {
        // (Params that aren't an object name nothing a command reads.)
        return String::new();
    };
    let whole = |value: &Value| value.as_str().is_some_and(|text| !text.trim().is_empty() && what.contains(&plain(text)));
    let sign_in = |key: &str, value: &Value| matches!(id, "account.add" | "account.edit") && SIGN_IN.contains(&key) && whole(value);
    // (To which side a switch goes is said after it, by [`super::describe`].)
    let side = |key: &str, value: &Value| key == "value" && value.is_boolean();
    let left = given.iter().filter(|(key, value)| !in_words(id, key) && !sign_in(key, value) && !side(key, value));
    let said: Vec<String> = left.map(|(key, value)| one(s, key, value)).collect();
    if said.is_empty() { String::new() } else { format!("; with {}", said.join(", ")) }
}

/// The params only a window's commands have, of those whose question has a sentence of its own:
/// their documentation isn't here.
const WINDOW: &[&str] = &["freeBusy", "save"];

/// Whether `key` is a param some command has, by its documentation: written as a word of the
/// question's own. Any other is the agent's text, and is quoted.
fn is_documented(s: &Session, key: &str) -> bool {
    WINDOW.contains(&key) || is_word(key) && s.registry.all().iter().any(|c| c.params.contains(&format!("\"{key}\"")))
}

/// Whether a param's name is made as every command's are.
fn is_word(key: &str) -> bool {
    key.len() <= 40 && key.starts_with(|c: char| c.is_ascii_alphabetic()) && key.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The first param of a call whose name no command could have: text of the agent's own where the
/// question has the names of params.
pub(super) fn no_param(params: &Value) -> Option<&str> {
    params.as_object()?.keys().map(String::as_str).find(|key| !is_word(key))
}

fn one(s: &Session, key: &str, value: &Value) -> String {
    let name = if is_documented(s, key) { key.to_string() } else { quoted(key) };
    match (named::by_key(s, key, value), value) {
        (Some(named), _) => format!("{name} {named}"),
        (None, given) if is_secret(key, given) => format!("a {name} {NOT_SHOWN}"),
        (None, Value::String(text)) if text.trim().is_empty() => format!("an empty {name}"),
        (None, Value::String(text)) => format!("{name} {}", quoted(text)),
        (None, Value::Null) => format!("no {name}"),
        (None, other) => format!("{name} {}", escaped(&other.to_string())),
    }
}

/// Whom a call's list of addresses names, as the commands read it: `"a@x; b@y"`, or an array of
/// such. Each by its address, which is what is written to, and not by the name beside it, which
/// may be made to look like more addresses; what has none as it was typed.
pub(super) fn addresses(v: Option<&Value>) -> Vec<String> {
    let line = |text: &str| mailcraft_model::Address::parse_list(text);
    let named = match v {
        Some(Value::String(text)) => line(text),
        Some(Value::Array(each)) => each.iter().filter_map(Value::as_str).flat_map(line).collect(),
        _ => Vec::new(),
    };
    named.into_iter().map(|a| if a.email.trim().is_empty() { a.name } else { a.email }).filter(|a| !a.trim().is_empty()).collect()
}

/// What `account.setAutomaticReplies` does to what the server answers, read as the command reads
/// it: on or off, the replies it puts in, also when it puts them in for later, and who outside the
/// organisation gets one.
pub(super) fn automatic_replies(s: &Session, params: &Value, account: &str) -> String {
    use mailcraft_model::auto_replies::{AutoReplyStatus, ExternalAudience};
    let status = AutoReplyStatus::parse(p::str(params, "status").unwrap_or_default());
    let off = status == Some(AutoReplyStatus::Disabled);
    let mut out = if off {
        format!("turn off the automatic replies of {account}")
    } else {
        let when = if status == Some(AutoReplyStatus::Scheduled) { clock::replies_range(s, params) } else { String::new() };
        format!("have the server of {account} answer mail on the owner's behalf{when}")
    };
    let text_said = |text: &str| if text.trim().is_empty() { "nothing".to_string() } else { quoted(text) };
    for (key, whose) in [("internal", "inside the organisation"), ("external", "outside the organisation")] {
        match p::str(params, key) {
            Some(text) if off => out.push_str(&format!(", and keep as the reply {whose} for when they are on: {}", text_said(text))),
            Some(text) => out.push_str(&format!(", {key}: {}", text_said(text))),
            None if off => {}
            None => out.push_str(&format!(", {key}: the reply it has now")),
        }
    }
    let given = p::str(params, "audience");
    let audience = match given {
        Some(name) => ExternalAudience::parse(name),
        None if off => None,
        None => crate::cmd::auto_replies::known_audience(s, params),
    };
    out.push_str(match audience {
        Some(ExternalAudience::None) => "; nobody outside the organisation gets one",
        Some(ExternalAudience::ContactsOnly) => "; outside the organisation only the people in its contacts get one",
        Some(ExternalAudience::All) => "; everybody outside the organisation gets one too",
        None => "",
    });
    out
}

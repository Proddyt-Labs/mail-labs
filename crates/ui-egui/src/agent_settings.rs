// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent is given of the window's state by the methods the gate lets through unasked
//! (`ui.inspect`, `ui.alerts`, `app.status`): what is listed here, field by field at every level,
//! and nothing else.
//!
//! A new field of [`crate::UiState`], of the engine's preferences or of the view is left out until
//! somebody lists it. A setting is listed only beside a command that is safe for agents and sets
//! or shows it: one whose own command asks the owner, or is never an agent's, stays out, and so
//! does one with no command of its own. The owner's own scripts get everything.

use serde_json::{Value, json};

/// The fields of [`crate::UiState`], each with its command. (`options` and `view` have lists of
/// their own: [`OPTIONS`], [`VIEW`].)
pub(crate) const SETTINGS: &[(&str, &str)] = &[
    ("tab", "ui.tab"),
    ("backstage", "ui.backstage"),
    ("backstagePage", "ui.backstage"),
    ("ribbonCollapsed", "ui.collapseRibbon"),
    ("ribbonMode", "ui.ribbonMode"),
    ("showFormattingMarks", "ui.showFormattingMarks"),
    ("theme", "ui.theme"),
    ("highContrast", "ui.highContrast"),
    ("animations", "ui.animations"),
    ("accent", "ui.accent"),
    ("customAccent", "ui.accent"),
    ("darkStyle", "ui.darkStyle"),
    ("startView", "ui.startView"),
    ("lightMessages", "ui.lightMessages"),
    ("lightCompose", "ui.lightCompose"),
    ("checkSpellingAsYouType", "ui.spelling"),
    ("spellingLanguage", "ui.spelling"),
    ("spellingIgnoreUppercase", "ui.spelling"),
    ("spellingIgnoreNumbers", "ui.spelling"),
    ("showBcc", "ui.showBcc"),
    ("showCc", "ui.showCc"),
    ("interfaceSize", "ui.interfaceSize"),
    ("language", "ui.language"),
    ("collapsedFolders", "ui.toggleFolder"),
    ("pinFavorites", "ui.pinFavorites"),
    ("showAllAccounts", "ui.showAllAccounts"),
];

/// The engine's preferences (`options`), each with its command.
pub(crate) const OPTIONS: &[(&str, &str)] = &[
    ("columns", "view.columns"),
    ("previewLines", "view.previewLines"),
    ("showGroups", "view.groups"),
    ("oneLine", "view.oneLine"),
    ("olderByMonth", "view.olderByMonth"),
    ("tightSpacing", "view.density"),
    ("shadeRows", "view.shadeRows"),
    ("highlightUnread", "view.highlightUnread"),
    ("compactRows", "view.compactRows"),
    ("zoom", "view.zoom"),
    ("timeScale", "view.timeScale"),
    ("weekNumbers", "view.weekNumbers"),
    ("ownWorkHours", "view.workHours"),
    ("ownFavorites", "view.favorites"),
    ("timeZone", "view.timeZone"),
    ("secondZone", "view.timeZone"),
    ("zoneLabel", "view.timeZone"),
    ("secondZoneLabel", "view.timeZone"),
];

/// How the window is arranged and what it shows, which `view.inspect` (safe) answers too.
pub(crate) const VIEW: &[&str] = &[
    "module",
    "folder",
    "sort",
    "sortDescending",
    "thenBy",
    "conversations",
    "filter",
    "gmailTabs",
    "unified",
    "search",
    "scope",
    "readingPane",
    "folderPane",
    "navFoot",
    "calendar",
    "date",
    "days",
    "weeks",
    "inCalendar",
    "overlay",
    "overlayFront",
    "peopleSearch",
    "peopleSort",
    "taskFilter",
    "taskSort",
    "taskAccount",
    "tasksOnly",
    "peopleAccount",
    "peopleBook",
];

/// What of a field is given.
#[derive(Clone, Copy)]
enum Given {
    /// A word, a number, a switch, or a list of them; nothing that has fields of its own.
    Plain,
    /// These fields of it, or of each in a list of them.
    Of(&'static [(&'static str, Given)]),
    /// Settings, each beside its command; the field that has fields of its own, with them.
    Settings(&'static [(&'static str, &'static str)], &'static [(&'static str, Given)]),
    /// The view's fields ([`VIEW`]).
    View,
}

use Given::{Of, Plain, Settings, View};

/// The fields of `columns` (and its `items`); and in the view of `thenBy`, of the day, and of whose
/// items a list shows (`account`, where it is one account's).
const COLUMNS: &[(&str, Given)] = &[("enabled", Plain), ("items", Of(&[("column", Plain), ("width", Plain)]))];
const VIEW_FIELDS: &[(&str, Given)] = &[
    ("date", DAY),
    ("thenBy", Of(&[("by", Plain), ("descending", Plain)])),
    ("taskAccount", Of(&[("account", Plain)])),
    ("peopleAccount", Of(&[("account", Plain)])),
];

/// The rest of `ui.inspect`: what is on the screen, and what the window is doing. (Not `status`,
/// whose words may name a file or a server.)
const INSPECT: &[(&str, Given)] = &[
    ("ui", Settings(SETTINGS, &[("options", Settings(OPTIONS, &[("columns", Of(COLUMNS))])), ("view", View)])),
    ("view", View),
    (
        "selection",
        Of(&[
            ("messages", Plain),
            ("contact", Plain),
            ("event", Plain),
            ("eventDay", DAY),
            ("events", Of(&[("id", Plain), ("day", DAY)])),
            ("task", Plain),
            ("todoMessage", Plain),
            ("focusRow", Plain),
            ("anchorRow", Plain),
            ("whole", Plain),
        ]),
    ),
    ("composing", Plain),
    (
        "beingWritten",
        Of(&[("compose", Plain), ("current", Plain), ("window", Plain), ("pane", Plain), ("subject", Plain), ("mode", Plain), ("changed", Plain)]),
    ),
    ("dialog", Plain),
    ("panel", Plain),
    ("agentQuestion", Of(&[("command", Plain), ("needs", Plain), ("what", Plain)])),
    (
        "windows",
        Of(&[
            ("id", Plain),
            ("kind", Plain),
            ("message", Plain),
            ("event", Plain),
            ("contact", Plain),
            ("compose", Plain),
            ("module", Plain),
            ("view", Plain),
            ("date", Plain),
            ("form", Plain),
            ("title", Plain),
            ("embedded", Plain),
            ("tab", Plain),
            ("page", Plain),
            ("dirty", Plain),
            ("asking", Plain),
            ("behind", Plain),
            ("meeting", Plain),
            ("importance", Plain),
            ("online", Plain),
            ("joinUrl", Plain),
        ]),
    ),
    ("window", Plain),
    ("items", Of(&[("kind", Plain), ("id", Plain), ("rect", Plain), ("window", Plain)])),
    ("title", Plain),
    ("dirty", Plain),
    ("syncing", Plain),
    (
        "saving",
        Of(&[
            ("progress", Of(&[("stage", Plain), ("done", Plain), ("total", Plain), ("millis", Plain)])),
            ("closing", Plain),
            ("pending", Plain),
            // (Not why it failed, which may name a file.)
            ("last", Of(&[("command", Plain), ("ok", Plain)])),
        ]),
    ),
    ("opening", OPENING),
    ("mailboxEncryption", Plain),
    ("textSelection", Of(&[("window", Plain), ("message", Plain), ("in", Plain), ("chars", Plain), ("keys", Plain)])),
    ("perf", Of(&[("frameMs", Plain)])),
    // Where the keyboard is, not what was pressed.
    ("input", Of(&[("windowFocused", Plain), ("focus", Plain), ("bodyFocused", Plain)])),
];

/// A day.
const DAY: Given = Of(&[("year", Plain), ("month", Plain), ("day", Plain)]);

/// A mailbox being read in the background: how far it is, not the file's name.
const OPENING: Given = Of(&[("read", Plain), ("total", Plain)]);

/// `app.status`.
const STATUS: &[(&str, Given)] = &[("mailbox", Plain), ("opening", OPENING)];

/// `ui.alerts`: its two switches are settings the owner is asked about (`ui.desktopAlerts`).
const ALERTS: &[(&str, Given)] = &[
    ("available", Plain),
    ("trouble", Plain),
    ("shown", Of(&[("key", Plain), ("kind", Plain), ("title", Plain), ("body", Plain), ("opens", Plain), ("message", Plain), ("folder", Plain)])),
];

fn of(list: &[(&'static str, Given)], name: &str) -> Option<Given> {
    list.iter().find(|(field, _)| *field == name).map(|(_, given)| *given)
}

/// Only what `given` says of `value`.
fn keep(value: &mut Value, given: Given) {
    match value {
        Value::Array(all) => all.iter_mut().for_each(|one| keep(one, given)),
        Value::Object(fields) => {
            let listed = |name: &str| match given {
                Plain => None,
                Of(list) => of(list, name),
                Settings(list, nested) => of(nested, name).or_else(|| list.iter().any(|(field, _)| *field == name).then_some(Plain)),
                View => of(VIEW_FIELDS, name).or_else(|| VIEW.contains(&name).then_some(Plain)),
            };
            if matches!(given, Plain) {
                *value = Value::Null;
                return;
            }
            fields.retain(|name, field| listed(name).map(|given| keep(field, given)).is_some());
        }
        _ => {}
    }
}

/// `ui.inspect`'s answer (`all`) as an agent gets it. `pictured`: the window is on a page it is given
/// a picture of ([`crate::agent_pages`]); where the controls of any other are isn't said either.
pub(crate) fn inspected(mut all: Value, pictured: bool) -> Value {
    keep(&mut all, Of(INSPECT));
    if !pictured {
        all["items"] = json!([]);
    }
    // (The title of a message file's window is the subject of a message that isn't in the mailbox.)
    for window in all["windows"].as_array_mut().into_iter().flatten().filter(|w| w["kind"] == "file") {
        if let Some(fields) = window.as_object_mut() {
            fields.remove("title");
        }
    }
    all
}

/// `ui.alerts`' answer (`all`) as an agent gets it.
pub(crate) fn alerts(mut all: Value) -> Value {
    keep(&mut all, Of(ALERTS));
    all
}

/// `app.status`' answer (`all`) as an agent gets it.
pub(crate) fn status(mut all: Value) -> Value {
    keep(&mut all, Of(STATUS));
    all
}

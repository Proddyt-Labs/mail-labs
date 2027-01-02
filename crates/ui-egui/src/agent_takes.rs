// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a window's command takes when an agent's call names nothing: the first account that signs
//! in with Microsoft, the meeting selected, the message being read or its sender, and the side a switch goes to. It is put in the call before the
//! owner is asked, so that the question names it and the yes is for it, whatever is first or
//! selected by then.

use mailcraft_engine::{agent::switch, p};
use serde_json::{Value, json};

use crate::MailApp;

/// `params` with what `id` would take by itself. One that is given stays as it is (one that can't be
/// read is refused by [`mailcraft_engine::agent::check`]).
pub(crate) fn named(app: &MailApp, id: &str, mut params: Value) -> Value {
    if params.is_null() {
        params = json!({});
    }
    // (`12.0` is 12 to the question: the window reads the same.)
    if id.starts_with("ui.")
        && let Some(fields) = params.as_object_mut()
    {
        for key in ["account", "event", "message"] {
            if let Some(n) = fields.get(key).and_then(p::whole) {
                fields.insert(key.into(), json!(n));
            }
        }
    }
    let given = |key: &str| params.get(key).is_some_and(|v| !v.is_null());
    // (Whoever is trusted by name or by a message isn't the sender of the one being read.)
    if id == "ui.alwaysDownloadPictures" && ["sender", "domain", "message"].into_iter().any(given) {
        return params;
    }
    // (The window it closes, saves or sends, by what is in it; "all" says itself.)
    if matches!(id, "ui.eventWindow" | "ui.closeWindow")
        && let Some(fields) = params.as_object_mut()
    {
        fields.remove("title");
        if fields.get("all").and_then(Value::as_bool) != Some(true)
            && let Some(title) = crate::windows::window_title(app, id, &Value::Object(fields.clone()))
        {
            fields.insert("title".into(), json!(title));
        }
    }
    if let Some((key, taken)) = takes(app, id)
        && let Some(fields) = params.as_object_mut()
        && fields.get(key).is_none_or(Value::is_null)
    {
        fields.insert(key.into(), taken);
    }
    if params.get("value").is_none_or(Value::is_null)
        && is_switch(app, id)
        && let Some(on) = side(app, id).or_else(|| switch::side(&app.session, id, &params))
        && let Some(fields) = params.as_object_mut()
    {
        fields.insert("value".into(), json!(on));
    }
    params
}

/// Why the owner isn't asked about a switch whose call doesn't say to which side, which
/// [`named`] couldn't tell either.
pub(crate) fn no_side(app: &MailApp, id: &str, params: &Value) -> Option<String> {
    (is_switch(app, id) && !params.get("value").is_some_and(Value::is_boolean))
        .then(|| format!("`{id}` needs a `value`, true or false: the owner is asked about the one or the other"))
}

fn is_switch(app: &MailApp, id: &str) -> bool {
    let doc = app.session.registry.get(id).map(|c| c.params);
    doc.or_else(|| crate::UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| c.3)).is_some_and(switch::is)
}

/// The side a window's own switch goes to without a `value`.
fn side(app: &MailApp, id: &str) -> Option<bool> {
    let ui = &app.ui;
    let now = match id {
        "ui.rememberSignIn" => ui.remember_sign_in,
        "ui.downloadPicturesAutomatically" => ui.download_pictures,
        "ui.downloadPicturesFromContacts" => ui.download_pictures_from_contacts,
        "ui.keepPictures" => ui.keep_pictures,
        "ui.senderImages" => ui.sender_images,
        "ui.privateTitles" => ui.private_titles,
        "ui.closeToTray" => ui.close_to_tray,
        "ui.dockBadge" => ui.dock_badge,
        "ui.repliesInWindow" => ui.replies_in_window,
        "ui.attachmentPictures" => ui.attachment_pictures,
        "ui.removeTrackingCodes" => ui.remove_tracking_codes,
        "ui.updateCheck" => ui.update_check == crate::updates::UpdateCheck::On,
        "ui.updateInstall" => ui.update_install,
        _ => return None,
    };
    Some(!now)
}

/// The param that names it, and what the command takes without it, as the command finds it.
fn takes(app: &MailApp, id: &str) -> Option<(&'static str, Value)> {
    let s = &app.session;
    let (key, taken) = match id {
        "ui.alwaysDownloadPictures" => return Some(("sender", json!(s.mailbox.message(s.reading()?)?.from.email))),
        "ui.graphSwitch" | "ui.switchToGraph" => ("account", s.mailbox.each_account().find(|a| a.on_imap_with_microsoft())?.id),
        "ui.connectMicrosoft" | "ui.checkCalendar" => ("account", *s.microsoft_calendar_accounts().first()?),
        "ui.connectFavorites" => ("account", app.favorites_account(&Value::Null).ok()?),
        // (None while Add Account is at its sign-in: the page is for that one, and the question says so.)
        "ui.adminConsent" | "ui.signInAgain" => ("account", app.approval_account()?),
        "ui.joinMeeting" => ("event", s.sel.event?),
        "ui.downloadPictures" | "ui.retryPictures" => ("message", s.reading()?),
        _ => return None,
    };
    Some((key, json!(taken)))
}

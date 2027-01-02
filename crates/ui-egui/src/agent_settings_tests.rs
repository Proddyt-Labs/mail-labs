// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent's `ui.inspect` and `ui.alerts` say of the owner's settings: only those listed for
//! it. The owner's own scripts get all of them.

use mailcraft_engine::Session;
use serde_json::{Value, json};

use crate::control::{ControlRequest, Outcome, handle};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a
}

/// The answer to `method`, asked by an agent that was allowed nothing, or by the owner's script.
fn said(a: &mut MailApp, method: &str, agent: bool) -> Value {
    let (req, _rx) = ControlRequest::new(method, json!({}));
    let req = if agent { req.from_agent(Vec::new()) } else { req };
    match handle(a, &egui::Context::default(), &req) {
        Outcome::Done(v) => v["result"].clone(),
        _ => panic!("{method} is answered at once"),
    }
}

/// Settings whose own commands need the owner, or are never an agent's, with something in them.
fn filled() -> MailApp {
    let mut a = app();
    let word = |n: &str| format!("canary-{n}");
    a.ui.custom_dictionary = vec![word("dictionary")];
    a.ui.recent = vec![word("recent")];
    a.ui.picture_senders = vec![word("sender")];
    a.ui.picture_domains = vec![word("domain")];
    a.ui.remembered_keys = vec![word("key")];
    a.ui.dismissed_reminders = vec![word("reminder")];
    a.ui.collapsed_calendar_groups = vec![word("group")];
    a.ui.microsoft_client_id = word("microsoft");
    a.ui.google_client_id = word("google");
    a.ui.sealed = word("sealed");
    a.ui.sealed_aside = vec![word("aside")];
    a.ui.forget_sign_ins_in = vec![word("forget")];
    a.ui.update_skip = word("skip");
    a.ui.update_told = word("told");
    a.session.prefs.recent_searches = vec![word("search")];
    a.session.prefs.collapsed_groups = [(1, [word("collapsed")].into())].into();
    a.input_trail.push_back(word("trail"));
    a
}

#[test]
fn an_agent_is_given_no_setting_that_needs_the_owner() {
    let mut a = filled();
    let agents = said(&mut a, "ui.inspect", true);
    assert!(!agents.to_string().contains("canary-"), "{agents}");
    // The owner's own script gets them, as before.
    let owners = said(&mut a, "ui.inspect", false).to_string();
    for name in ["dictionary", "recent", "sender", "key", "search", "collapsed", "trail"] {
        assert!(owners.contains(&format!("canary-{name}")), "{name}");
    }
}

/// The whole of what is given, written out: a setting added to the list is added here too.
#[test]
fn what_an_agent_is_given_is_what_is_written_here() {
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>().join(" ");
    let mut a = filled();
    // (Those that are written only when they say something.)
    let p = &mut a.session.prefs;
    (p.one_line, p.tight_spacing, p.shade_rows, p.highlight_unread, p.compact_rows, p.older_by_month) = (true, true, true, true, true, true);
    (p.own_favorites, p.offline, p.undo_send_secs, p.read_delay) = (true, true, 10, 5);
    (p.time_zone, p.second_zone, p.zone_label, p.second_zone_label) = ("UTC".into(), "UTC".into(), "Here".into(), "There".into());
    p.recent_zones = vec!["UTC".into()];
    let agents = said(&mut a, "ui.inspect", true);
    assert_eq!(
        keys(&agents["ui"]),
        "accent animations backstage backstagePage checkSpellingAsYouType collapsedFolders customAccent darkStyle highContrast interfaceSize \
         language lightCompose lightMessages options pinFavorites ribbonCollapsed ribbonMode showAllAccounts showBcc showCc showFormattingMarks \
         spellingIgnoreNumbers spellingIgnoreUppercase spellingLanguage startView tab theme view"
    );
    assert_eq!(
        keys(&agents["ui"]["options"]),
        "columns compactRows highlightUnread olderByMonth oneLine ownFavorites ownWorkHours previewLines secondZone secondZoneLabel shadeRows \
         showGroups tightSpacing timeScale timeZone weekNumbers zoneLabel zoom"
    );
    assert_eq!(agents["ui"]["view"]["module"], agents["view"]["module"]);
    assert!(agents["input"].get("trail").is_none());
}

#[test]
fn the_alerts_switches_are_not_an_agents_to_read() {
    let mut a = app();
    let agents = said(&mut a, "ui.alerts", true);
    assert!(agents["shown"].is_array() && agents.get("newMail").is_none() && agents.get("reminders").is_none(), "{agents}");
    let owners = said(&mut a, "ui.alerts", false);
    assert!(owners["newMail"] == true && owners["reminders"] == true);
}

/// Every setting has a decision. What is given has a command that is safe for agents; a setting
/// that is new is in neither list, isn't given, and fails here until somebody says which it is.
#[test]
fn every_setting_given_has_a_safe_command_and_every_other_is_left_out() {
    use crate::agent_settings::{OPTIONS, SETTINGS, VIEW};
    use mailcraft_engine::agent::{Access, access};
    for (field, command) in SETTINGS.iter().chain(OPTIONS) {
        assert_eq!(access(command), Some(Access::Safe), "`{field}` is given to agents by `{command}`");
    }
    assert_eq!(access("view.inspect"), Some(Access::Safe));
    let a = filled();
    let all = serde_json::to_value(a.prefs()).unwrap();
    let undecided = |all: &Value, given: &[&str], left_out: &[&str]| {
        let all: Vec<String> = all.as_object().unwrap().keys().filter(|k| !given.contains(&k.as_str())).cloned().collect();
        all.into_iter().filter(|k| !left_out.contains(&k.as_str())).collect::<Vec<_>>()
    };
    let names = |list: &'static [(&str, &str)]| list.iter().map(|(field, _)| *field).collect::<Vec<_>>();
    assert_eq!(undecided(&all, &names(SETTINGS), LEFT_OUT), Vec::<String>::new());
    assert_eq!(undecided(&all["options"], &names(OPTIONS), OPTIONS_LEFT_OUT), Vec::<String>::new());
    assert_eq!(undecided(&all["view"], VIEW, &[]), Vec::<String>::new());
}

/// A state of the window with something in every list and every field that has fields of its own.
fn busy() -> MailApp {
    let mut a = filled();
    let run = |a: &mut MailApp, id: &str, p: Value| a.execute(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
    let message = a.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    let event = *a.session.mailbox.events.keys().next().unwrap();
    run(&mut a, "ui.openWindow", json!({"message": message}));
    run(&mut a, "ui.openWindow", json!({"event": event}));
    run(&mut a, "view.newWindow", json!({"module": "calendar"}));
    run(&mut a, "mail.new", json!({"subject": "Plans"}));
    run(&mut a, "calendar.select", json!({"id": event}));
    a.session.view.then_by = serde_json::from_value(json!([{"by": "subject", "descending": true}])).unwrap();
    a.session.view.people_account = mailcraft_model::AccountChoice::Account(1);
    a.session.view.task_account = mailcraft_model::AccountChoice::Account(1);
    a.session.prefs.columns.enabled = true;
    a.hit.add("message", message, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(10.0, 10.0)));
    a.after_save_outcome = Some(json!({"command": "file.open", "ok": false, "error": "canary-path"}));
    a.status("canary-status");
    a
}

/// A field nobody has listed isn't given, at whatever level it is added.
#[test]
fn a_field_nobody_listed_is_left_out() {
    fn add_everywhere(value: &mut Value) {
        match value {
            Value::Array(all) => all.iter_mut().for_each(add_everywhere),
            Value::Object(fields) => {
                fields.values_mut().for_each(add_everywhere);
                fields.insert("addedLater".into(), json!("canary-new"));
                fields.insert("addedLaterToo".into(), json!({"deeper": ["canary-new"]}));
            }
            _ => {}
        }
    }
    let mut a = busy();
    let mut all = crate::control::inspect(&mut a, &egui::Context::default());
    all["saving"]["progress"] = json!({"stage": "messages", "done": 1, "total": 2, "millis": 3});
    all["opening"] = json!({"name": "canary-file", "read": 1, "total": 2});
    all["agentQuestion"] = json!({"command": "mail.delete", "needs": "delete", "what": "delete"});
    all["textSelection"] = json!([{"window": null, "message": 1, "in": "body", "chars": 3, "keys": true}]);
    for at in ["windows", "beingWritten", "items"] {
        assert!(!all[at].as_array().unwrap().is_empty(), "{at} has something in it");
    }
    let as_it_was = crate::agent_settings::inspected(all.clone(), true);
    assert!(!as_it_was.to_string().contains("canary-"), "{as_it_was}");
    add_everywhere(&mut all);
    assert_eq!(crate::agent_settings::inspected(all, true), as_it_was);
    // A listed field that comes to have fields of its own gives none of them.
    let mut all = crate::control::inspect(&mut a, &egui::Context::default());
    all["ui"]["theme"] = json!({"name": "canary-new"});
    all["title"] = json!([{"name": "canary-new"}]);
    assert!(!crate::agent_settings::inspected(all, true).to_string().contains("canary-"));
    let mut shown = json!({"available": true, "trouble": null, "shown": [{"key": 1, "kind": "mail", "title": "a", "body": "b", "opens": "message", "message": 1, "folder": 2}]});
    let as_it_was = crate::agent_settings::alerts(shown.clone());
    assert_eq!(as_it_was, shown);
    add_everywhere(&mut shown);
    assert_eq!(crate::agent_settings::alerts(shown), as_it_was);
    let status =
        crate::agent_settings::status(json!({"mailbox": "open", "opening": {"name": "canary-file", "read": 1, "total": 2, "more": 3}, "more": 4}));
    assert_eq!(status, json!({"mailbox": "open", "opening": {"read": 1, "total": 2}}));
}

/// What is listed comes as the owner's script gets it, with the fields it has of its own.
#[test]
fn what_is_listed_is_given_whole() {
    let mut a = busy();
    let (agents, owners) = (said(&mut a, "ui.inspect", true), said(&mut a, "ui.inspect", false));
    for at in ["/view", "/selection", "/windows", "/beingWritten", "/items", "/ui/options/columns", "/ui/view", "/perf", "/textSelection"] {
        assert_eq!(agents.pointer(at), owners.pointer(at), "{at}");
    }
    assert_eq!(agents["view"]["thenBy"][0]["descending"], true);
    assert_eq!(agents["saving"]["last"], json!({"command": "file.open", "ok": false}));
    assert!(agents.get("status").is_none());
    // A message file's window is there, without the subject of what is in it.
    let mut all = json!({"windows": [{"id": 1, "kind": "file", "title": "canary"}, {"id": 2, "kind": "message", "title": "kept"}]});
    all = crate::agent_settings::inspected(all, true);
    assert_eq!(all["windows"], json!([{"id": 1, "kind": "file"}, {"id": 2, "kind": "message", "title": "kept"}]));
}

/// Settings an agent isn't given by `ui.inspect`: their own command asks the owner or is never an
/// agent's, or they have none, or they name people, places or files.
const LEFT_OUT: &[&str] = &[
    "alertNewMail",
    "alertReminders",
    "attachmentPictures",
    "attachmentPreviews",
    "attachmentPreviewWithoutWarning",
    "advancedFilters",
    "closeToTray",
    "closeToTrayNoticeSeen",
    "collapsedCalendarGroups",
    "confirmedMailboxes",
    "customDictionary",
    "dismissedReminders",
    "dockBadge",
    "downloadPictures",
    "downloadPicturesFromContacts",
    "folderPaneWidth",
    "forgetSignInsIn",
    "googleClientId",
    "heldTold",
    "importedKeys",
    "keepPictures",
    "listHeight",
    "listWidth",
    "microsoftClientId",
    "oldNamesEnded",
    "peopleAccountAddress",
    "pictureDomains",
    "pictureSenders",
    "privateTitles",
    "recent",
    "rememberSignIn",
    "rememberedKeys",
    "removeTrackingCodes",
    "repliesInWindow",
    "rulesHeight",
    "rulesWidth",
    "sealed",
    "sealedAside",
    "senderImages",
    "settingsKeyDeclined",
    "signInsBound",
    "signatureFiles",
    "softwareTold",
    "swipeLeft",
    "swipeRight",
    "syncPanelHeight",
    "syncPanelWidth",
    "taskAccountAddress",
    "updateAsked",
    "updateCheck",
    "updateChecked",
    "updateInstall",
    "updateInstallTold",
    "updateSkip",
    "updateTold",
    "window",
    "windowPlaces",
    // Given in part, each by a list of its own.
    "options",
    "view",
];

/// The engine's preferences an agent isn't given: those of `file.options` and other commands that
/// ask the owner, and those that have a command of their own to be read with.
const OPTIONS_LEFT_OUT: &[&str] = &[
    "afterRemoval",
    "autoCapitalize",
    "autoLists",
    "clockChosen",
    "collapsedGroupKeys",
    "defaultReminder",
    "deleteAnsweredRequests",
    "editOriginal",
    "listDateFormat",
    "listDates",
    "mailboxHours",
    "markReadOnOpen",
    "offline",
    "quoteOnReply",
    "readDelay",
    "recentSearches",
    "recentZones",
    "syncLimit",
    "syncMinutes",
    "twelveHour",
    "undoSendSecs",
    "weekStart",
    "weekStartChosen",
    "workDays",
    "workEnd",
    "workStart",
];

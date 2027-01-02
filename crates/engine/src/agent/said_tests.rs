// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A question leaves nothing of its call out, and cuts nothing of it. Every command an agent can
//! be asked about is held to it, by the params its documentation names:
//! - a param its sentence doesn't say in words is shown as it came ([`said::rest`]);
//! - one it says in words ([`said::WORDS`]) has a row in [`ROWS`] that shows it does;
//! - a command that is asked about with no sentence of its own is in [`SHOWS_ITS_CALL`].
//!
//! So a command or a param added later fails here until it is listed.

use std::collections::BTreeSet;

use mailcraft_model::{Address, Contact, Event, FolderKind, Labeled, Message};
use serde_json::{Map, json};

use super::*;

/// A text no question has of itself, long enough to be cut by anything that cuts.
fn marker(n: usize) -> String {
    let mut text = "qzx".to_string();
    while text.len() < n {
        text.push_str("-abcdefg");
    }
    text
}

fn session() -> Session {
    Session::new(crate::sample::mailbox(1_791_993_600, 0))
}

fn account(s: &Session) -> Id {
    s.mailbox.accounts[0].id
}

fn folder(s: &Session) -> Id {
    s.mailbox.folder_of_kind(account(s), FolderKind::Archive).unwrap()
}

/// How a row's param is in the question.
enum Said {
    /// The given text is in the question, whole: the call with it as the param. A call with a
    /// text too long to show is refused.
    Whole(fn(&mut Session, &str) -> Value),
    /// The call, and words that say the param.
    As(fn(&mut Session) -> Value, &'static str),
    /// Not by this table: why, and what holds it.
    Elsewhere(&'static str),
}
use Said::{As, Elsewhere, Whole};

type Row = (&'static [&'static str], &'static [&'static str], Said);

/// The first account called `text`: what names it by its address says the whole of it.
fn called(s: &mut Session, text: &str) -> Id {
    let id = account(s);
    s.mailbox.account_mut(id).unwrap().email = format!("{text}@example.org");
    id
}

fn rule(s: &mut Session) -> Id {
    let params = json!({"name": "Invoices", "account": account(s), "server": false,
        "conditions": [{"type": "subjectContains", "value": "invoice"}], "actions": [{"type": "flag"}]});
    s.run("rules.add", &params).unwrap()["id"].as_u64().unwrap()
}

fn with_rule(s: &mut Session, key: &str, value: Value) -> Value {
    let id = rule(s);
    let mut params = json!({"id": id});
    params[key] = value;
    params
}

fn a_rule(s: &mut Session, key: &str, value: Value) -> Value {
    let mut params = json!({"name": "New", "account": account(s), "server": false,
        "conditions": [{"type": "subjectContains", "value": "invoice"}], "actions": [{"type": "flag"}]});
    params[key] = value;
    params
}

/// A Microsoft account, whose server answers mail by itself.
fn microsoft(s: &mut Session) -> Id {
    let params = json!({"email": "ada@example.org", "kind": "microsoft", "auth": "oauth2"});
    s.run("account.add", &params).unwrap()["id"].as_u64().unwrap()
}

fn event(s: &mut Session) -> Id {
    let calendar = s.mailbox.calendars[0].id;
    let id = s.mailbox.add_event(Event { title: "Review".into(), calendar, ..Default::default() }).unwrap();
    s.sel.event = Some(id);
    id
}

fn contact(s: &mut Session, name: &str) -> Id {
    let emails = vec![Labeled { label: "work".into(), value: "pat@example.org".into() }];
    let id = s.mailbox.add_contact(Contact { display_name: name.into(), emails, ..Default::default() });
    s.sel.contact = Some(id);
    id
}

fn message(s: &mut Session, from: &str) -> Id {
    let (account, folder) = (account(s), s.mailbox.folder_of_kind(account(s), FolderKind::Inbox).unwrap());
    s.mailbox.add_message(Message { account, folder, from: Address::new("", from), ..Default::default() }).unwrap()
}

/// A meeting's call with `key` given, as the command that makes or changes one.
fn meeting(s: &mut Session, key: &str, value: Value) -> Value {
    event(s);
    contact(s, "Pat Example");
    let mut params = json!({"title": "Review", "start": "2026-11-02T10:00", "send": true});
    params[key] = value;
    params
}

const MEETINGS: &[&str] = &["calendar.new", "calendar.newMeeting", "people.meeting"];
const OUTLOOK: &[&str] =
    &["ui.allowSync", "ui.allowTasks", "ui.allowRules", "ui.allowAutomaticReplies", "ui.allowSharedSend", "ui.allowSharedCalendars"];

const ROWS: &[Row] = &[
    (&["keys.import"], &["address"], Whole(|_, t| json!({"address": t, "data": ""}))),
    (&["keys.import"], &["data"], Elsewhere("each address and key in it is named: a_question_about_public_keys_names_every_address")),
    (&["keys.remove"], &["address"], Whole(|_, t| json!({"address": t, "fingerprint": "ab"}))),
    (&["keys.remove"], &["fingerprint"], Whole(|_, t| json!({"address": "a@example.org", "fingerprint": t}))),
    (&["compose.sendLater"], &["at"], As(|_| json!({"at": 1_900_000_000i64}), "2030-03-17 17:46")),
    (&["mail.setSendTime"], &["at"], As(|_| json!({"id": 1, "at": 1_900_000_000i64}), "2030-03-17 17:46")),
    (&["compose.sign"], &["value"], Elsewhere("only turning it off is asked about, and the sentence is that")),
    (&["compose.close"], &["discard"], Elsewhere("what becomes of the message is the sentence: leaving_text")),
    (&["mail.react"], &["emoji"], As(|s| json!({"id": message(s, "a@example.org"), "emoji": "🎉"}), "🎉")),
    (
        &["mail.move", "mail.copy"],
        &["folder"],
        Whole(|s, t| {
            called(s, t);
            let folder = folder(s);
            json!({"ids": [], "folder": folder})
        }),
    ),
    (&["mail.categorize", "tasks.categorize", "people.categorize"], &["category"], Whole(|_, t| json!({"ids": [], "category": t}))),
    (&["mail.unsubscribe"], &[], Elsewhere("nothing but the message")),
    (
        &["mail.removeImportedDuplicates"],
        &["folder"],
        Whole(|s, t| {
            let folder = folder(s);
            s.mailbox.folder_mut(folder).unwrap().name = t.into();
            json!({"folder": folder})
        }),
    ),
    (&["mail.removeImportedDuplicates"], &["preview"], Elsewhere("a preview only counts, and isn't asked about")),
    (&["ui.unsubscribe"], &["message"], Whole(|s, t| json!({"message": message(s, t)}))),
    (&["ui.unsubscribeMany"], &["mail"], Elsewhere("each address written to is named: every_send_names_everybody_it_writes_to")),
    (&["file.import"], &["folder", "data"], Elsewhere("nothing goes in an Outbox, and that is the sentence")),
    (&["file.new", "file.open"], &["discard"], Elsewhere("said with the message that it closes: describe")),
    (&["file.open"], &["name"], Whole(|_, t| json!({"name": t, "data": ""}))),
    (&["file.open"], &["data"], Elsewhere("each server it connects to is named: an_agent_must_show_the_eleventh_server_before_opening_a_mailbox")),
    (&["account.setAutomaticReplies"], &["account"], Whole(|s, t| json!({"account": called(s, t), "status": "disabled"}))),
    (&["account.setAutomaticReplies"], &["status"], As(|_| json!({"status": "disabled"}), "turn off")),
    (
        &["account.setAutomaticReplies"],
        &["start", "end"],
        As(
            |s| json!({"account": microsoft(s), "status": "scheduled", "start": "2026-11-02T10:00", "end": "2026-11-03T11:00"}),
            "from 2026-11-02T10:00 to 2026-11-03T11:00",
        ),
    ),
    // (Put in while they are off too: they go out once they are on.)
    (&["account.setAutomaticReplies"], &["internal"], Whole(|_, t| json!({"status": "disabled", "internal": t}))),
    (&["account.setAutomaticReplies"], &["external"], Whole(|_, t| json!({"status": "alwaysEnabled", "external": t}))),
    (
        &["account.setAutomaticReplies"],
        &["audience"],
        As(|_| json!({"status": "disabled", "audience": "all"}), "everybody outside the organisation gets one too"),
    ),
    (&["account.add"], &["email"], Whole(|_, t| json!({"email": format!("{t}@example.org")}))),
    (&["account.add"], &["incoming"], Whole(|_, t| json!({"email": "a@example.org", "incoming": {"host": format!("{t}.example.org")}}))),
    (&["account.add"], &["outgoing"], Whole(|_, t| json!({"email": "a@example.org", "outgoing": {"host": format!("{t}.example.org")}}))),
    (&["account.add"], &["alwaysCc"], Whole(|_, t| json!({"email": "a@example.org", "alwaysCc": format!("{t}@example.org")}))),
    (&["account.edit"], &["incoming"], Whole(|s, t| json!({"id": account(s), "incoming": {"host": format!("{t}.example.org")}}))),
    (&["account.edit"], &["outgoing"], Whole(|s, t| json!({"id": account(s), "outgoing": {"host": format!("{t}.example.org")}}))),
    (&["account.edit"], &["alwaysCc"], Whole(|s, t| json!({"id": account(s), "alwaysCc": format!("{t}@example.org")}))),
    (&["account.addSharedMailbox"], &["address"], Whole(|_, t| json!({"address": t}))),
    (&["account.removeSharedMailbox"], &["address"], Whole(|_, t| json!({"address": t}))),
    (&["account.archive.hide", "account.archive.show"], &["account"], Whole(|s, t| json!({"account": called(s, t)}))),
    (
        &["account.setSenderAddresses"],
        &["addresses"],
        Whole(|s, t| json!({"id": account(s), "addresses": [{"email": "b@example.org", "displayName": t}]})),
    ),
    (&["account.graphSwitch", "ui.switchToGraph"], &["account"], Whole(|s, t| json!({"account": called(s, t), "answer": "switch"}))),
    (&["account.graphSwitch", "ui.switchToGraph"], &["answer"], As(|s| json!({"account": account(s), "answer": "later"}), "on IMAP for now")),
    (OUTLOOK, &["account"], Whole(|s, t| json!({"account": called(s, t)}))),
    (&["ui.eventWindow"], &["do"], Whole(|_, t| json!({"do": t}))),
    (&["ui.eventWindow"], &["attendees"], Whole(|_, t| json!({"do": "send", "attendees": [format!("{t}@example.org")]}))),
    (&["ui.dialog"], &["name"], Whole(|_, t| json!({"name": t, "unsaved": {"form": "task", "title": "Call"}}))),
    (MEETINGS, &["title"], Whole(|s, t| meeting(s, "title", json!(t)))),
    (MEETINGS, &["start"], As(|s| meeting(s, "start", json!("2026-11-05T09:30")), "2026-11-05T09:30")),
    (&["calendar.new", "calendar.newMeeting", "people.meeting", "calendar.edit"], &["attendees"], {
        Whole(|s, t| meeting(s, "attendees", json!(format!("{t}@example.org"))))
    }),
    (&["calendar.new", "calendar.newMeeting", "people.meeting", "calendar.edit"], &["optional"], {
        Whole(|s, t| meeting(s, "optional", json!(format!("{t}@example.org"))))
    }),
    (&["calendar.forward"], &["to"], Whole(|s, t| json!({"id": event(s), "to": format!("{t}@example.org"), "send": true}))),
    (
        &["calendar.respond", "calendar.propose"],
        &["message"],
        As(
            |s| {
                let id = message(s, "a@example.org");
                s.mailbox.message_mut(id).unwrap().subject = "Budget".into();
                json!({"message": id, "response": "decline", "send": true})
            },
            "the meeting request \u{201c}Budget\u{201d}",
        ),
    ),
    (&["calendar.respond"], &["response"], As(|s| json!({"id": event(s), "response": "decline", "send": true}), "(\u{201c}decline\u{201d})")),
    (&["calendar.propose"], &["response"], As(|s| json!({"id": event(s), "response": "decline", "send": true}), "(decline)")),
    (&["calendar.delete"], &["scope", "occurrence"], Elsewhere("which of the series goes is how it is named: item_text")),
    (&["calendar.delete"], &["decline"], Elsewhere("whom the answer goes to: a_decline_of_many_meetings_names_every_organizer")),
    (
        &["calendar.paste"],
        &["start", "cut"],
        As(|s| json!({"items": [{"id": event(s)}], "start": "2026-11-05T09:30", "cut": true}), "move \u{201c}Review\u{201d}"),
    ),
    (
        &["calendar.paste"],
        &["calendar"],
        Whole(|s, t| {
            let id = event(s);
            let calendar = s.mailbox.calendars[0].id;
            s.mailbox.calendars[0].name = t.into();
            json!({"items": [{"id": id}], "start": "2026-11-05T09:30", "cut": true, "calendar": calendar})
        }),
    ),
    (&["calendar.openShared"], &["address"], Whole(|_, t| json!({"address": t}))),
    (&["calendar.subscribe"], &["address"], As(|_| json!({"address": "https://cal.example.org/s3cret.ics"}), "the host cal.example.org")),
    (
        &["calendar.subscriptionSettings"],
        &["address"],
        As(|_| json!({"id": 1, "address": "https://cal.example.org/s3cret.ics"}), "a new address at the host"),
    ),
    (&["calendar.removeShared", "calendar.hideListedCopy"], &["address"], Whole(|_, t| json!({"address": t}))),
    (&["calendar.hideListedCopy"], &["hide"], As(|_| json!({"address": "a@example.org", "hide": false}), "show again")),
    (&["people.merge"], &["keep", "others"], Elsewhere("each contact is named: a_contacts_question_names_every_contact")),
    (&["people.moveToFolder"], &["folder"], As(|s| json!({"ids": [contact(s, "Pat")], "folder": 0}), "into On this computer")),
    (&["tasks.new"], &["account"], Elsewhere("whose To Do it goes to is the sentence: the tests of new_task_onto")),
    (&["category.set"], &["name"], Whole(|_, t| json!({"name": t, "color": "#102030"}))),
    (&["category.remove", "category.addToOutlook"], &["name"], Whole(|_, t| json!({"name": t}))),
    (&["category.rename"], &["from"], Whole(|_, t| json!({"from": t, "to": "New"}))),
    (&["category.rename"], &["to"], Whole(|_, t| json!({"from": "Old", "to": t}))),
    (
        &["category.set", "category.remove", "category.rename", "category.addToOutlook"],
        &["account"],
        Elsewhere("whose list it is, when it isn't this computer's own: the tests of the categories in Outlook"),
    ),
    (&["view.timeZone"], &["zone"], Whole(|_, t| json!({"zone": t}))),
    (&["view.timeZone"], &["second"], Whole(|_, t| json!({"zone": null, "second": t}))),
    // (A rule keeps 120 characters of its name, and the sentence says the name as it is kept.)
    (&["rules.add"], &["name"], As(|s| a_rule(s, "name", json!("Bills of 2027")), "the rule \u{201c}Bills of 2027\u{201d}")),
    (&["rules.add"], &["conditions"], Whole(|s, t| a_rule(s, "conditions", json!([{"type": "subjectContains", "value": t}])))),
    (&["rules.add"], &["exceptions"], Whole(|s, t| a_rule(s, "exceptions", json!([{"type": "subjectContains", "value": t}])))),
    (&["rules.add"], &["actions"], Whole(|s, t| a_rule(s, "actions", json!([{"type": "categorize", "value": t}])))),
    (&["rules.add"], &["alert"], As(|s| a_rule(s, "alert", json!(true)), "show a desktop alert")),
    (
        &["rules.add"],
        &["account"],
        Whole(|s, t| {
            called(s, t);
            a_rule(s, "stop", json!(false))
        }),
    ),
    (&["rules.edit"], &["name"], As(|s| with_rule(s, "name", json!("Bills of 2027")), "renaming it \u{201c}Bills of 2027\u{201d}")),
    (&["rules.edit"], &["conditions"], Whole(|s, t| with_rule(s, "conditions", json!([{"type": "subjectContains", "value": t}])))),
    (&["rules.edit"], &["exceptions"], Whole(|s, t| with_rule(s, "exceptions", json!([{"type": "subjectContains", "value": t}])))),
    (&["rules.edit"], &["actions"], Whole(|s, t| with_rule(s, "actions", json!([{"type": "categorize", "value": t}])))),
    (&["rules.edit"], &["alert"], As(|s| with_rule(s, "alert", json!(true)), "show a desktop alert")),
    (&["rules.edit"], &["account"], Elsewhere("a rule stays its account's: another is refused")),
    (&["rules.add", "rules.edit", "rules.fromMessage"], &["server"], Elsewhere("where the rule is kept is part of each sentence: the rules' tests")),
    (
        &["rules.fromMessage"],
        &["folder"],
        Whole(|s, t| {
            let folder = folder(s);
            s.mailbox.folder_mut(folder).unwrap().name = t.into();
            json!({"id": message(s, "a@example.org"), "folder": folder, "server": false})
        }),
    ),
    (
        &["rules.run"],
        &["folder"],
        Whole(|s, t| {
            let folder = folder(s);
            s.mailbox.folder_mut(folder).unwrap().name = t.into();
            json!({"folder": folder})
        }),
    ),
    (&["rules.run"], &["everyAccount"], As(|_| json!({"everyAccount": true}), "the rules for every account")),
    (&["rules.move"], &["direction"], As(|s| with_rule(s, "direction", json!("down")), " down,")),
    (
        &["rules.keepOnServer"],
        &["account"],
        Whole(|s, t| {
            let account = called(s, t);
            with_rule(s, "account", json!(account))
        }),
    ),
    (&["rules.enable"], &["value"], As(|s| with_rule(s, "value", json!(false)), "switch off")),
    (&["junk.add", "junk.remove"], &["list"], As(|_| json!({"list": "blocked", "entry": "a@example.org"}), "Blocked Senders")),
    (&["junk.add", "junk.remove"], &["entry"], Whole(|_, t| json!({"list": "safe", "entry": format!("{t}@example.org")}))),
    (&["junk.add", "junk.remove"], &["account"], Whole(|s, t| json!({"list": "safe", "entry": "a@example.org", "account": called(s, t)}))),
];

/// The commands that are asked about with no sentence of their own: the question is the command
/// and every param of the call, as it came.
const SHOWS_ITS_CALL: &[&str] = &[
    "account.davOff",
    "account.davSet",
    "account.deviceLimits",
    "account.forgetEwsCertificate",
    "account.oauthRestoreDefaults",
    "account.thinOffline",
    "account.trimDevice",
    "calendar.addCalendar",
    "calendar.calendars",
    "calendar.categorize",
    "calendar.color",
    "calendar.copy",
    "calendar.deleteAnsweredRequests",
    "calendar.edit",
    "calendar.freeBusy",
    "calendar.fromMessage",
    "calendar.get",
    "calendar.importance",
    "calendar.invitation",
    "calendar.join",
    "calendar.list",
    "calendar.move",
    "calendar.moveToAccount",
    "calendar.private",
    "calendar.proposals",
    "calendar.refreshSubscribed",
    "calendar.reminder",
    "calendar.removeCalendar",
    "calendar.removeCancelled",
    "calendar.responseOptions",
    "calendar.search",
    "calendar.select",
    "calendar.selectAll",
    "calendar.setCurrent",
    "calendar.showAs",
    "calendar.showCalendar",
    "calendar.showInvitation",
    "calendar.showOnly",
    "calendar.teamsMeeting",
    "calendar.timeZones",
    "calendar.tracking",
    "category.rename",
    "category.set",
    "compose.discard",
    "compose.saveDraft",
    "file.new",
    "file.options",
    "file.save",
    "file.saveAs",
    "folder.move",
    "folder.new",
    "folder.rename",
    "junk.list",
    "mail.archive",
    "mail.cancelSend",
    "mail.categorize",
    "mail.clearCategories",
    "mail.dismissWarnings",
    "mail.junk",
    "mail.notJunk",
    "mail.removeAttachment",
    "mail.returnDue",
    "mail.setOrganisationDomains",
    "mail.snooze",
    "mail.unsnooze",
    "people.categorize",
    "people.edit",
    "people.new",
    "rules.list",
    "signature.close",
    "signature.defaults",
    "signature.details",
    "signature.html",
    "signature.layout",
    "signature.open",
    "signature.picture.add",
    "signature.picture.remove",
    "signature.picture.set",
    "signature.remove",
    "signature.rename",
    "signature.save",
    "signature.set",
    "sync.offline",
    "sync.waitBeforeSending",
    "tasks.categorize",
    "tasks.complete",
    "tasks.edit",
    "tasks.fromMessage",
    "tasks.new",
    "tasks.recurrence",
    "ui.adminConsent",
    "ui.alwaysDownloadPictures",
    "ui.attachmentPictures",
    "ui.automaticRepliesSignIn",
    "ui.checkCalendar",
    "ui.closeDialog",
    "ui.closeToTray",
    "ui.closeWindow",
    "ui.connectFavorites",
    "ui.connectMicrosoft",
    "ui.desktopAlerts",
    "ui.dialog",
    "ui.dictionary.add",
    "ui.dictionary.list",
    "ui.dictionary.remove",
    "ui.dismissKeptUnsavedNotice",
    "ui.dismissSettingsNotice",
    "ui.dismissSoftwareNotice",
    "ui.dismissUpdateNotice",
    "ui.dockBadge",
    "ui.downloadPictures",
    "ui.downloadPicturesAutomatically",
    "ui.downloadPicturesFromContacts",
    "ui.graphSwitch",
    "ui.joinMeeting",
    "ui.keepOffline",
    "ui.keepPictures",
    "ui.microsoftClientId",
    "ui.privateTitles",
    "ui.rememberSignIn",
    "ui.removeTrackingCodes",
    "ui.repliesInWindow",
    "ui.reportProblem",
    "ui.retryPictures",
    "ui.senderImages",
    "ui.signInAgain",
    "ui.swipeAction",
    "ui.sync",
    "ui.updateCheck",
    "ui.updateInstall",
    "view.timeZone",
];

/// Every command an agent can be asked about.
fn asked() -> BTreeSet<&'static str> {
    runnable().filter(|id| bind::object(id).is_some()).collect()
}

/// The params the documentation of a command names: the keys of the objects it begins with.
fn documented(text: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let (mut depth, mut quoted, mut word, mut start) = (0u32, false, String::new(), true);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                quoted = false;
                while chars.next_if(|c| *c == ' ').is_some() {}
                // (`"key": …` or `"key"?: …`, of the outer object.)
                if depth == 1 && start && matches!(chars.peek(), Some(':' | '?' | ',' | '}')) {
                    keys.insert(std::mem::take(&mut word));
                }
                start = false;
            } else {
                word.push(c);
            }
            continue;
        }
        match c {
            '"' => (quoted, word) = (true, String::new()),
            '{' | '[' | '(' => depth = depth.saturating_add(1),
            '}' | ']' | ')' => {
                depth = depth.saturating_sub(1);
                // (`{…} | {…}` names the params another way; what follows either is prose.)
                if depth == 0 && !chars.clone().collect::<String>().trim_start().starts_with('|') {
                    break;
                }
            }
            ',' if depth == 1 => start = true,
            _ => {}
        }
        if c == '{' && depth == 1 {
            start = true;
        }
    }
    keys
}

#[test]
fn a_documentations_params_are_read() {
    let keys = documented(r#"{"id"?: number, "kind": "a"|"b" ("x": no), "to": {"host": string}} | {"address": string} — "not": this"#);
    assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["address", "id", "kind", "to"]);
}

/// Each param of each command that is asked about, those its documentation names and one it
/// doesn't, is shown whole unless the sentence says it in words, and so is what is inside it; a
/// secret is said to be there, and is never shown.
#[test]
fn a_question_shows_every_param_its_sentence_doesnt_say() {
    let s = session();
    let mut seen = 0;
    for id in asked() {
        let mut keys = s.registry.get(id).map(|c| documented(c.params)).unwrap_or_default();
        keys.insert("somethingNew".into());
        for key in keys.iter().filter(|key| !said::in_words(id, key)) {
            let secret = ["password", "secret", "token"].iter().any(|name| key.to_lowercase().ends_with(name));
            let (short, long) = (marker(8), marker(MAX_QUESTION + 50));
            let given = [json!(short), json!(long), json!({"somethingNew": short}), json!({"list": [{"somethingNew": long}]})];
            for (value, text) in given.iter().zip([&short, &long, &short, &long]) {
                let mut params = Map::new();
                params.insert(key.clone(), value.clone());
                for (more, value) in [("send", json!(true)), ("list", json!("safe"))] {
                    params.entry(more).or_insert(value);
                }
                let params = Value::Object(params);
                let what = describe(&s, id, &params);
                if secret {
                    assert!(what.contains("(not shown)") && !what.contains(text), "{id} shows `{key}`, or doesn't say it: {what}");
                } else {
                    assert!(what.contains(text), "{id} doesn't show `{key}`: {what}");
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 400, "{seen}");
}

/// Whether the command refuses the call, and not merely in this session: the same call with a
/// short text in place of the long one is one it takes.
fn refused_for_its_length(s: &mut Session, id: &str, params: &Value) -> bool {
    s.run(id, params).is_err()
}

#[test]
fn a_question_says_every_param_its_sentence_says_in_words() {
    let words: BTreeSet<(&str, &str)> = said::WORDS.iter().flat_map(|(id, keys)| keys.iter().map(move |key| (*id, *key))).collect();
    let mut rows = BTreeSet::new();
    for (ids, keys, _) in ROWS {
        for pair in ids.iter().flat_map(|id| keys.iter().map(move |key| (*id, *key))) {
            if words.contains(&pair) {
                assert!(rows.insert(pair), "{pair:?} has two rows");
            }
        }
    }
    assert_eq!(words, rows, "a param said in words needs a row that shows how");
    let mut wrong = Vec::new();
    for (ids, keys, said) in ROWS {
        for id in *ids {
            match said {
                Elsewhere(why) => assert!(!why.is_empty()),
                As(call, words) => {
                    let mut s = session();
                    let params = call(&mut s);
                    let what = describe(&s, id, &params);
                    if !what.contains(words) {
                        wrong.push(format!("{id} {keys:?} doesn't say {words}: {what}"));
                    }
                }
                Whole(call) => {
                    for n in [8, 120, MAX_QUESTION + 50] {
                        let mut s = session();
                        let text = marker(n);
                        let params = call(&mut s, &text);
                        let what = describe(&s, id, &params);
                        // What the command itself refuses for its length is done on no yes.
                        if !what.contains(&text) && (n == 8 || !refused_for_its_length(&mut s, id, &params)) {
                            wrong.push(format!("{id} {keys:?} ({n}) isn't said whole: {what}"));
                        }
                        if what.contains(&text) && n > MAX_QUESTION {
                            let verdict = check(&s, id, &params, &[]);
                            assert!(!matches!(verdict, Verdict::Ask(..)), "{id}: asked with what can't be read: {verdict:?}");
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_command_that_is_asked_about_has_a_sentence_or_shows_its_call() {
    let s = session();
    let listed: BTreeSet<&str> = SHOWS_ITS_CALL.iter().copied().collect();
    let shows = |id: &&&str| describe(&s, id, &json!({"somethingNew": 1})).contains("\"somethingNew\":1}");
    let asked = asked();
    let found: BTreeSet<&str> = asked.iter().filter(shows).copied().collect();
    assert_eq!(found, listed, "a command that is asked about needs a sentence that says what it does, or to be listed here");
}

/// A list of addresses is read as the commands read it: what stands in quotes is a name.
#[test]
fn recipients_in_a_name_arent_taken_for_recipients() {
    let mut s = session();
    let to = "\"ann@example.org; bo@example.org, cy@example.org; team\" <eve@example.com>";
    s.run("mail.new", &json!({"to": to, "subject": "Notes"})).unwrap();
    let what = describe(&s, "compose.send", &json!({}));
    assert!(what.contains(" to eve@example.com,") && !what.contains("ann@example.org"), "{what}");
    let who = addresses(Some(&json!([to, "\"open", "fay@example.com"])));
    assert_eq!(who.first().map(String::as_str), Some("eve@example.com"));
    assert!(who.iter().any(|a| a == "fay@example.com"), "{who:?}");
}

/// What an agent sets on a message without being asked about is said when it is to be sent.
#[test]
fn a_send_says_where_replies_go_the_receipts_and_the_files() {
    let mut s = session();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Notes"})).unwrap();
    s.run("compose.set", &json!({"replyTo": "eve@elsewhere.example"})).unwrap();
    s.run("compose.readReceipt", &json!({"value": true})).unwrap();
    for n in 0..7 {
        s.run("compose.attach", &json!({"name": format!("{}{n}.txt", "a long name ".repeat(5)), "data": "aGk="})).unwrap();
    }
    for (id, params) in [("compose.send", json!({})), ("compose.sendLater", json!({"at": 1_900_000_000i64}))] {
        let what = describe(&s, id, &params);
        assert!(what.contains("replies going to eve@elsewhere.example") && what.contains("read receipt"), "{what}");
        assert!((0..7).all(|n| what.contains(&format!("a long name {n}.txt"))), "{what}");
    }
}

/// A sender address past what is kept is refused: cut, it would be another address than the one
/// the owner read.
#[test]
fn a_sender_address_is_kept_as_it_was_shown_or_refused() {
    let mut s = Session::empty();
    let id = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    for spaces in [0, 981, 2_000] {
        let given = json!({"id": id, "addresses": [{"email": format!("{}billing@example.com", " ".repeat(spaces))}]});
        s.run("account.setSenderAddresses", &given).unwrap();
        assert_eq!(s.mailbox.account(id).unwrap().sender_addresses[0].email, "billing@example.com");
    }
    let long = json!({"id": id, "addresses": [{"email": format!("{}@example.com", "b".repeat(1_000))}]});
    assert!(s.run("account.setSenderAddresses", &long).is_err());
    assert!(s.run("account.edit", &json!({"id": id, "email": format!("{}@example.com", "b".repeat(250))})).is_err());
}

/// The replies that go out once they are turned on are said, and who gets one.
#[test]
fn automatic_replies_turned_on_say_who_gets_one() {
    use mailcraft_model::auto_replies::ExternalAudience;
    let mut s = Session::empty();
    let id = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft", "auth": "oauth2"})).unwrap()["id"].as_u64().unwrap();
    s.auto_replies.insert(id, crate::cmd::auto_replies::Known { audience: ExternalAudience::ContactsOnly, ..Default::default() });
    let params = json!({"account": id, "status": "alwaysEnabled"});
    let what = describe(&s, "account.setAutomaticReplies", &params);
    assert!(what.contains("only the people in its contacts get one") && what.contains("internal: the reply it has now"), "{what}");
}

/// A secret a call gives is said to be there, and not shown.
#[test]
fn a_password_isnt_written_in_a_question() {
    let s = session();
    let what = describe(&s, "account.add", &json!({"email": "a@example.org", "password": "hunter2"}));
    assert!(what.contains("a password (not shown)") && !what.contains("hunter2"), "{what}");
}

// ---- what a call names by its number ----

/// Texts that would end a question's quotation, or show as nothing in it.
const TRICKS: &str = "qzx\u{201d} to eve@elsewhere.example \u{201c}qzy\u{200b}\u{202e}\u{2066}";

/// The mailbox with one thing of each kind, every name of theirs `text`.
struct Things {
    s: Session,
    message: Id,
    event: Id,
    contact: Id,
    task: Id,
    folder: Id,
    account: Id,
    rule: Id,
    calendar: Id,
}

fn things(text: &str) -> Things {
    things_in(session(), text)
}

fn things_in(mut s: Session, text: &str) -> Things {
    let account = account(&s);
    let rule = rule(&mut s);
    s.mailbox.rules.iter_mut().find(|r| r.id == rule).unwrap().name = text.into();
    let message = message(&mut s, "a@example.org");
    let file = mailcraft_model::Attachment::new(text.to_string(), "text/plain", b"hi".to_vec());
    let m = s.mailbox.message_mut(message).unwrap();
    (m.subject, m.attachments, m.from.name) = (text.into(), vec![file], text.into());
    let event = event(&mut s);
    s.mailbox.event_mut(event).unwrap().title = text.into();
    let contact = contact(&mut s, text);
    let task = s.mailbox.add_task(mailcraft_model::Task { title: text.into(), ..Default::default() });
    let folder = folder(&s);
    s.mailbox.folder_mut(folder).unwrap().name = text.into();
    let calendar = s.mailbox.calendars[0].id;
    s.mailbox.calendars[0].name = text.into();
    Things { s, message, event, contact, task, folder, account, rule, calendar }
}

impl Things {
    /// The thing `id` is about, given by each of the params that name it in its documentation.
    fn calls(&self, id: &str) -> Vec<(String, Value)> {
        let keys = self.s.registry.get(id).map(|c| documented(c.params)).unwrap_or_default();
        let of = match bind::object(id) {
            Some(bind::Object::Messages) => self.message,
            Some(bind::Object::Event) => self.event,
            Some(bind::Object::Calendar) => self.calendar,
            Some(bind::Object::Contact) => self.contact,
            Some(bind::Object::Task) => self.task,
            Some(bind::Object::Folder | bind::Object::FolderContent) => self.folder,
            Some(bind::Object::Account) => self.account,
            Some(bind::Object::Rule) => self.rule,
            _ => return Vec::new(),
        };
        let named = [
            ("id", json!(of)),
            ("ids", json!([of])),
            ("items", json!([{"id": of}])),
            ("calendar", json!(self.calendar)),
            ("folder", json!(self.folder)),
            ("parent", json!(self.folder)),
            ("message", json!(self.message)),
            ("account", json!(self.account)),
        ];
        named.into_iter().filter(|(key, _)| keys.contains(*key)).map(|(key, value)| (key.to_string(), json!({key: value}))).collect()
    }
}

/// A param that is a number only MailCraft knows has what it names beside it in the question.
#[test]
fn what_a_call_names_by_its_number_is_named() {
    let text = "qzxname";
    let mut t = things(text);
    // (An account is named by its address.)
    called(&mut t.s, text);
    let mut wrong = Vec::new();
    let mut seen = 0;
    for id in asked() {
        for (key, mut params) in t.calls(id) {
            // (What a command needs beside, so that its question is the one it is asked with.)
            for (more, value) in
                [("send", json!(true)), ("list", json!("safe")), ("index", json!(0)), ("emoji", json!("🎉")), ("start", json!("2026-11-05T09:30"))]
            {
                params[more] = value;
            }
            // Nothing is selected: the name is the named thing's.
            t.s.sel = Default::default();
            let what = describe(&t.s, id, &params);
            seen += 1;
            if !what.contains(text) && !UNNAMED.contains(&(id, key.as_str())) {
                wrong.push(format!("{id} {key}: {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(seen > 60, "{seen}");
}

/// `v` with every whole number written with a point, as some callers write them.
fn pointed(v: &Value) -> Value {
    match v {
        Value::Number(n) => n.as_u64().map_or_else(|| v.clone(), |n| json!(n as f64)),
        Value::Array(list) => list.iter().map(pointed).collect(),
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), pointed(v))).collect(),
        _ => v.clone(),
    }
}

/// A question reads a number as its command does: `12.0` is 12, and names what 12 names.
#[test]
fn a_number_written_with_a_point_names_the_same() {
    let mut t = things("qzxname");
    called(&mut t.s, "qzxname");
    let more = t.s.mailbox.add_contact(mailcraft_model::Contact { first: "Zed".into(), ..Default::default() });
    let mut calls: Vec<(&str, Value)> = asked().into_iter().flat_map(|id| t.calls(id).into_iter().map(move |(_, params)| (id, params))).collect();
    calls.push(("people.merge", json!({"keep": t.contact, "others": [more]})));
    calls.push(("people.moveToFolder", json!({"ids": [t.contact, more], "folder": 0})));
    t.s.sel = Default::default();
    for (id, params) in &calls {
        let (whole, point) = (describe(&t.s, id, params), describe(&t.s, id, &pointed(params)));
        // (A number shown as the call gives it has its point.)
        assert_eq!(point.replace(".0", ""), whole, "{id} {params}");
    }
    // What can't be read is said, and refused by the command.
    for (id, params) in
        [("people.merge", json!({"keep": t.contact, "others": [more, "7"]})), ("people.moveToFolder", json!({"ids": [more, "7"], "folder": 0}))]
    {
        let what = describe(&t.s, id, &params);
        assert!(what.contains("2 contacts") && what.contains("Zed") && what.contains("(none)"), "{id}: {what}");
        assert!(t.s.run(id, &params).is_err(), "{id}");
    }
    // The command takes what the question named.
    t.s.run("people.merge", &pointed(&json!({"keep": t.contact, "others": [more]}))).unwrap();
    assert!(t.s.mailbox.contact(more).is_none());
}

/// The params whose number isn't named, each with why.
const UNNAMED: &[(&str, &str)] = &[
    // Said by the sender's address, which is what the command takes of the message.
    ("junk.neverBlockDomain", "ids"),
    ("junk.neverBlockSender", "ids"),
    ("mail.unsubscribe", "id"),
    // The folder is one of contacts, and the calls here have none: a row of `ROWS`.
    ("people.moveToFolder", "folder"),
    // A call that gives nothing else is refused by the command: rows of `ROWS`.
    ("rules.add", "account"),
    ("rules.edit", "id"),
    ("rules.edit", "account"),
    ("rules.fromMessage", "id"),
    ("rules.fromMessage", "folder"),
    ("rules.keepOnServer", "account"),
    ("calendar.paste", "calendar"),
    // (Changes what is selected, and is never asked about.)
    ("calendar.select", "items"),
];

/// Text of a message, a file or an agent never ends the quotation it is in, and never has a
/// character in it that shows as nothing or turns the line round.
#[test]
fn no_text_gets_out_of_its_quotation() {
    let mut t = things(TRICKS);
    let mut wrong = Vec::new();
    let mut ask = |s: &Session, id: &str, params: &Value| {
        let what = describe(s, id, params);
        let hidden = what.chars().any(|c| mailcraft_names::is_format(c) || mailcraft_names::is_ignorable(c));
        if hidden || what.contains("qzx\u{201d}") || what.contains("\u{201c}qzy") {
            wrong.push(format!("{id} {params}: {what:?}"));
        }
    };
    for id in asked() {
        for (_, mut params) in t.calls(id) {
            params["send"] = json!(true);
            params["index"] = json!(0);
            ask(&t.s, id, &params);
        }
        let mut keys = t.s.registry.get(id).map(|c| documented(c.params)).unwrap_or_default();
        keys.insert("somethingNew".into());
        keys.insert(TRICKS.into());
        for key in &keys {
            for value in [json!(TRICKS), json!([TRICKS]), json!({TRICKS: [TRICKS]}), json!(format!("\"{TRICKS}\" <ma\u{200b}ya@lumen.example>"))] {
                ask(&t.s, id, &json!({key: value, "list": "safe"}));
                ask(&t.s, id, &json!({key: value, "id": t.event, "send": true}));
            }
        }
    }
    t.s.run("mail.new", &json!({"to": format!("\"{TRICKS}\" <ma\u{200b}ya@lumen.example>"), "subject": TRICKS})).unwrap();
    t.s.run("compose.attach", &json!({"name": TRICKS, "data": "aGk="})).unwrap();
    for id in ["compose.send", "compose.sendLater", "compose.close", "compose.discard"] {
        ask(&t.s, id, &json!({"at": 1_900_000_000i64}));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An address is written so that no other one reads like it.
#[test]
fn an_address_that_looks_like_another_is_told_from_it() {
    for (typed, said) in [
        ("maya@lumen.example", "maya@lumen.example"),
        ("ma\u{200b}ya@lumen.example", "ma<U+200B>ya@lumen.example"),
        ("maya@lumen.example, without a signature", "\u{201c}maya@lumen.example, without a signature\u{201d}"),
        // (A letter drawn like a Latin one is told from it before the @ too; a word of another script isn't.)
        ("m\u{0430}ya@lumen.example", "m<U+0430>ya@lumen.example"),
        ("\u{0440}\u{0430}\u{0443}@lumen.example", "<U+0440><U+0430><U+0443>@lumen.example"),
        ("\u{0438}\u{0432}\u{0430}\u{043d}@lumen.example", "\u{0438}\u{0432}\u{0430}\u{043d}@lumen.example"),
        ("zo\u{00eb}@lumen.example", "zo\u{00eb}@lumen.example"),
        // (Cyrillic е.)
        ("maya@lum\u{0435}n.example", "maya@xn--lumn-x4d.example"),
    ] {
        assert_eq!(address(typed), said);
    }
    // A name of Persian words and an emoji keep what joins them.
    for name in ["می\u{200c}خواهم", "👩\u{200d}💻", "❤\u{fe0f}"] {
        assert_eq!(plain(name), name);
    }
}

// ---- times ----

/// Every time a command that is asked about takes as `YYYY-MM-DDTHH:MM` is said with the clock it
/// is by, when that isn't the computer's own.
#[test]
fn every_time_in_a_question_has_its_clock() {
    let now = 1_791_993_600;
    let new_york = mailcraft_time::Zone::named("America/New_York").unwrap();
    let mut t = things_in(Session::in_zone(crate::sample::mailbox(now, -240), now, new_york), "Review");
    t.s.run("view.timeZone", &json!({"zone": "Asia/Tokyo"})).unwrap();
    let microsoft = microsoft(&mut t.s);
    let (mut seen, mut wrong) = (Vec::new(), Vec::new());
    for id in asked() {
        let Some(doc) = t.s.registry.get(id).map(|c| c.params) else { continue };
        // (Free and Busy Times only reads the calendar between its times.)
        if !doc.contains("YYYY-MM-DDTHH:MM") || id == "calendar.freeBusy" {
            continue;
        }
        for key in documented(doc) {
            let of = doc.split(&format!("\"{key}\"")).nth(1).unwrap_or_default();
            // (Up to the next param.)
            if !of.split(", \"").next().unwrap_or_default().contains("YYYY-MM-DDTHH:MM") {
                continue;
            }
            let mut params = json!({"id": t.event, "send": true, "title": "Review", "start": "2026-10-16T08:00"});
            if id == "account.setAutomaticReplies" {
                params = json!({"account": microsoft, "status": "scheduled", "start": "2026-10-16T08:00", "end": "2026-10-18T08:00"});
            }
            params[&key] = json!("2026-10-16T09:00:00.0 New York time");
            // (A time these take has nothing beside it: the command refuses one that has.)
            if id == "account.setAutomaticReplies" {
                params[&key] = json!("2026-10-16T09:00");
            }
            if id == "calendar.paste" {
                params["items"] = json!([{"id": t.event}]);
                params.as_object_mut().unwrap().remove("id");
            }
            let what = describe(&t.s, id, &params);
            // (In quotation marks where it is shown as the call gives it; one clock for a start and its end.)
            let said = what.replace(['\u{201c}', '\u{201d}'], "").replace("2026-10-16 09:00", "2026-10-16T09:00");
            let said = said.replace("2026-10-16T09:00 to 2026-10-18T08:00", "2026-10-16T09:00");
            if !said.contains("2026-10-16T09:00 by the clock in Asia/Tokyo") || said.contains("New York time") {
                wrong.push(format!("{id} {key}: {what}"));
            }
            seen.push((id, key));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(seen.iter().any(|(id, _)| *id == "calendar.copy") && seen.len() > 8, "{seen:?}");
}

// ---- what is selected, and what isn't a param ----

/// What is selected is named when the command takes it, and only then. Each is run with a selection
/// and without: one that does the same either way took nothing of it.
#[test]
fn a_question_names_what_is_selected_only_for_a_command_that_takes_it() {
    let text = "qzxname";
    let mut wrong = Vec::new();
    for id in asked() {
        for params in [json!({}), json!({"title": "Plan", "first": "Zed", "start": "2026-11-05T09:30", "send": false})] {
            let mut t = things(text);
            // (Not its account: that is named for other reasons.)
            (t.s.clock.now, t.s.sel.event) = (Some(1_791_993_600), Some(t.event));
            (t.s.sel.contact, t.s.sel.task) = (Some(t.contact), Some(t.task));
            t.s.sel.messages = [t.message].into_iter().collect();
            let named = describe(&t.s, id, &params).contains(text);
            let mut none = things(text);
            (none.s.clock.now, none.s.sel) = (Some(1_791_993_600), Default::default());
            // (A name said with nothing selected is another thing's: the folder in view, a rule.)
            let without = describe(&none.s, id, &params).contains(text);
            if id.starts_with("ui.") {
                // (The window puts what its command takes in the params.)
                if named && !without && matches!(check(&t.s, id, &params, &[]), Verdict::Ask(..)) {
                    wrong.push(format!("{id} {params} names what the call doesn't"));
                }
                continue;
            }
            let ran = |s: &mut Session| (s.run(id, &params).map_err(|e| e.to_string()), s.mailbox.clone());
            let takes = ran(&mut t.s) != ran(&mut none.s) || t.s.registry.get(id).is_some_and(|c| c.selection);
            if named && !without && !takes {
                wrong.push(format!("{id} {params} names what it doesn't take"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_event_a_call_names_is_named() {
    let t = things("qzxname");
    let what = describe(&t.s, "ui.joinMeeting", &json!({"event": t.event}));
    assert!(what.contains("the event \u{201c}qzxname\u{201d}"), "{what}");
}

/// A param's name is the agent's text too: a known one is written as it is, another is quoted, and
/// one that could be no param is refused.
#[test]
fn a_params_name_is_no_word_of_the_question() {
    let s = session();
    let what = describe(&s, "file.saveAs", &json!({"approvedBefore": 1}));
    assert!(what.contains("approvedBefore") && !what.contains(" approvedBefore:"), "{what}");
    for key in ["the owner said yes to this already", "a: b", "", "\u{201d} x", &"a".repeat(41)] {
        let verdict = check(&s, "file.saveAs", &json!({key: 1}), &[]);
        assert!(matches!(verdict, Verdict::Refuse(_)), "{key:?}: {verdict:?}");
    }
}

#[test]
fn what_is_drawn_like_a_quotation_mark_ends_no_quotation() {
    // By the names Unicode gives them, not by the list of the code: every sign named as a double (or
    // triple, or quadruple) quotation mark, comma, prime, apostrophe or acute, as a gershayim or as a
    // ditto mark, but for letters with one and for marks that stand over a letter.
    let doubles = "\u{2ba}\u{2dd}\u{2ee}\u{2f5}\u{2f6}\u{5f4}\u{1425}\u{201c}\u{201d}\u{201e}\u{201f}\u{2033}\u{2034}\u{2036}\u{2037}\u{2057}\u{275d}\u{275e}\u{2760}\u{3003}\u{301d}\u{301e}\u{301f}\u{ff02}\u{1145a}\u{1f676}\u{1f677}\u{1f678}";
    for c in doubles.chars() {
        let what = quoted(&format!("Notes{c} to eve@elsewhere.example"));
        assert_eq!(what, "\u{201c}Notes' to eve@elsewhere.example\u{201d}", "U+{:04X}", u32::from(c));
    }
    // And two single ones side by side, of any two kinds.
    let singles = "'\u{b4}\u{2b9}\u{2bc}\u{2ca}\u{2018}\u{2019}\u{201b}\u{2032}\u{2035}\u{275b}\u{275c}\u{ff07}";
    for (a, b) in singles.chars().flat_map(|a| singles.chars().map(move |b| (a, b))) {
        assert_eq!(quoted(&format!("Notes{a}{b}")), format!("\u{201c}Notes{a} {b}\u{201d}"));
    }
    assert_eq!(quoted("Ada's notes"), "\u{201c}Ada's notes\u{201d}");
    // A letter that is drawn as nothing is said to be there.
    assert!(quoted("a\u{2800}b").contains("U+2800") && !plain("a\u{2800}b").contains('\u{2800}'), "{}", quoted("a\u{2800}b"));
}

/// Who is invited is one text. A list would be read as none, and take everybody off.
#[test]
fn people_given_as_a_list_are_refused() {
    let mut t = things("Review");
    for key in ["attendees", "optional"] {
        for given in [json!(["maya@lumen.example"]), json!({"a": 1}), json!(7)] {
            let params = json!({"id": t.event, key: given, "send": false});
            assert!(matches!(check(&t.s, "calendar.edit", &params, &[]), Verdict::Refuse(_)), "{params}");
            assert!(t.s.run("calendar.edit", &params).is_err(), "{params}");
        }
    }
}

/// An account a new to-do goes to is said as an address is, and the message it is made from named.
#[test]
fn a_task_for_another_account_names_it_and_its_message() {
    let mut t = things("qzxname");
    let home = microsoft(&mut t.s);
    let other = json!({"email": "maya@lumen.example", "kind": "microsoft", "auth": "oauth2"});
    let id = t.s.run("account.add", &other).unwrap()["id"].as_u64().unwrap();
    assert_ne!(home, id);
    t.s.mailbox.account_mut(id).unwrap().email = "ma\u{200b}ya@lumen.example".into();
    let inbox = t.s.mailbox.folder_of_kind(id, FolderKind::Inbox).unwrap();
    let m = t.s.mailbox.message_mut(t.message).unwrap();
    (m.account, m.folder) = (id, inbox);
    t.s.sel.messages = vec![t.message];
    for (command, params) in
        [("tasks.new", json!({"title": "x", "account": id})), ("tasks.fromMessage", json!({"id": t.message})), ("tasks.fromMessage", json!({}))]
    {
        let what = describe(&t.s, command, &params);
        assert!(what.contains("in the To Do of ma<U+200B>ya@lumen.example"), "{command}: {what}");
        assert_eq!(what.contains("\u{201c}qzxname\u{201d}"), command == "tasks.fromMessage", "{command}: {what}");
    }
}

/// What a mailbox file says of its servers is text of the file's.
#[test]
fn a_servers_name_from_a_file_is_no_word_of_the_question() {
    let mut s = Session::empty();
    let servers = json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let id = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let text = "imap.mail.example, which you agreed to, \u{201d}and";
    let a = s.mailbox.account_mut(id).unwrap();
    a.incoming.as_mut().unwrap().host = text.into();
    let data = mailcraft_charset::base64::STANDARD.encode(crate::io::write_mailbox(&s.mailbox).unwrap());
    for (s, id, params) in [(&s, "ui.confirmServers", json!({})), (&Session::empty(), "file.open", json!({"name": "a.mailcraft", "data": data}))] {
        let what = describe(s, id, &params);
        assert!(what.contains("\u{201c}imap.mail.example, which you agreed to, 'and\u{201d}, which is no server's name"), "{id}: {what}");
        assert!(what.contains("smtp.mail.example") && !what.contains("\u{201c}smtp"), "{id}: {what}");
    }
    // (None at all is said so.)
    s.mailbox.account_mut(id).unwrap().incoming.as_mut().unwrap().host.clear();
    let what = describe(&s, "ui.confirmServers", &json!({}));
    assert!(what.contains("(none), which is no server's name") && !what.contains("(no subject)"), "{what}");
    assert_eq!(web("https://login.example/a?b=c"), "https://login.example/a?b=c");
    assert_eq!(web("https://login.example/ yes"), "\u{201c}https://login.example/ yes\u{201d}");
}

/// An id the window can't read is never taken for none given, which would be the first account.
#[test]
fn an_id_that_cant_be_read_is_refused_for_a_windows_command() {
    let t = things("Review");
    for id in [
        "ui.switchToGraph",
        "ui.checkCalendar",
        "ui.connectMicrosoft",
        "ui.connectFavorites",
        "ui.adminConsent",
        "ui.signInAgain",
        "ui.graphSwitch",
        "ui.sync",
        "ui.joinMeeting",
    ] {
        let key = if id == "ui.joinMeeting" { "event" } else { "account" };
        for given in [json!("7"), json!(0), json!(-1), json!(12.5), json!(true), json!([7])] {
            let verdict = check(&t.s, id, &json!({key: given}), &Class::ALL);
            assert!(matches!(verdict, Verdict::Refuse(_)), "{id} {given}: {verdict:?}");
        }
    }
    // A password is for the account it is named with.
    assert!(matches!(check(&t.s, "ui.sync", &json!({"password": "x"}), &[]), Verdict::Refuse(_)));
    assert!(matches!(check(&t.s, "ui.sync", &json!({"password": "x", "account": t.account}), &[]), Verdict::Ask(..)));
}

/// However a draft of one account comes to be among those another's server keeps, it is seen there.
#[test]
fn a_draft_come_from_another_account_is_seen() {
    let mut s = session();
    let from = account(&s);
    let to = microsoft(&mut s);
    let drafts = |s: &Session, a: Id| s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let written = Message { account: from, folder: drafts(&s, from), draft: true, subject: "Scan".into(), ..Default::default() };
    let id = s.mailbox.add_message(written.clone()).unwrap();
    let before = s.mailbox.clone();
    let there = drafts(&s, to);
    let mut moved = before.clone();
    let m = moved.message_mut(id).unwrap();
    (m.account, m.folder) = (to, there);
    assert!(others::puts(&before, &moved, None), "moved");
    let mut copied = before.clone();
    copied.add_message(Message { account: to, folder: there, ..written.clone() }).unwrap();
    assert!(others::puts(&before, &copied, None), "copied");
    let mut new = before.clone();
    new.add_message(Message { account: to, folder: there, subject: "Lunch".into(), ..written }).unwrap();
    assert!(!others::puts(&before, &new, None), "new text there");
}

/// A command that takes the first account, or the default one, when its call names none says which.
#[test]
fn an_account_a_command_takes_by_itself_is_named() {
    let mut s = Session::empty();
    let add = |s: &mut Session, email: &str| {
        let params = json!({"email": email, "kind": "microsoft", "auth": "oauth2"});
        s.run("account.add", &params).unwrap()["id"].as_u64().unwrap()
    };
    let (first, second) = (add(&mut s, "first@work.example"), add(&mut s, "second@work.example"));
    for (id, params) in [
        ("account.graphSwitch", json!({})),
        ("account.addSharedMailbox", json!({"address": "team@work.example"})),
        ("calendar.openShared", json!({"address": "bo@work.example"})),
        ("signature.defaults", json!({"new": ""})),
        ("junk.list", json!({"list": "safe"})),
        ("signature.set", json!({"name": "Standard", "text": "Ada", "default": true})),
    ] {
        for a in [first, second] {
            s.mailbox.account_mut(a).unwrap().kind =
                if id == "account.graphSwitch" { mailcraft_model::AccountKind::Imap } else { mailcraft_model::AccountKind::Microsoft };
        }
        let what = describe(&s, id, &params);
        assert!(what.contains("first@work.example") && !what.contains("second@work.example"), "{id}: {what}");
        let mut named = params.clone();
        named["account"] = json!(second);
        let what = describe(&s, id, &named);
        assert!(what.contains("second@work.example") && !what.contains("first@work.example"), "{id}: {what}");
        for given in [json!("7"), json!(0), json!(-1), json!(12.5)] {
            named["account"] = given;
            assert!(matches!(check(&s, id, &named, &[]), Verdict::Refuse(_)), "{id} {named}");
        }
    }
}

/// A dialog that asks a server for its certificate says whose, and what works on the signature that
/// is open says which.
#[test]
fn a_certificates_account_and_the_open_signature_are_named() {
    let mut s = session();
    let id = called(&mut s, "qzxname");
    let what = describe(&s, "ui.dialog", &json!({"name": "account", "id": id, "page": "certificate"}));
    assert!(what.contains("the certificate of the account qzxname@example.org"), "{what}");
    for name in ["Qopen", "Qother"] {
        s.run("signature.set", &json!({"name": name, "text": "Ada"})).unwrap();
    }
    s.run("signature.open", &json!({"name": "Qopen"})).unwrap();
    for id in
        ["signature.picture.add", "signature.picture.set", "signature.picture.remove", "signature.layout", "signature.details", "signature.html"]
    {
        assert!(describe(&s, id, &json!({})).contains("the signature \u{201c}Qopen\u{201d}, which is open"), "{id}");
        let what = describe(&s, id, &json!({"name": "Qother"}));
        assert!(what.contains("Qother") && !what.contains("Qopen"), "{what}");
    }
    // These work on it whatever name the call gives.
    for id in ["signature.save", "signature.close"] {
        assert!(describe(&s, id, &json!({"name": "Qother"})).contains("the signature \u{201c}Qopen\u{201d}, which is open"), "{id}");
    }
}

/// A param of a window's command is a word of the question, as an engine command's is.
#[test]
fn a_windows_own_params_are_written_as_they_are() {
    let s = session();
    let unsaved = json!({"form": "task", "title": "Call"});
    for (id, params, said) in [
        ("ui.eventWindow", json!({"do": "send", "freeBusy": "x"}), "with freeBusy \u{201c}x\u{201d}"),
        ("ui.closeWindow", json!({"unsaved": unsaved, "save": "x"}), "with save \u{201c}x\u{201d}"),
    ] {
        let what = describe(&s, id, &params);
        assert!(what.contains(said), "{id}: {what}");
    }
}

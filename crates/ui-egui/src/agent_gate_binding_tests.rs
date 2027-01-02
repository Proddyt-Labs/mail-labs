// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's yes to an agent's question reaches what the question showed, and nothing else
//! (AU3-24, AU3-25, AU3-23, AU3-20): one row for every command an agent can be asked about, and
//! the cases that were reproduced.

use std::collections::BTreeSet;
use std::sync::mpsc::Receiver;

use mailcraft_engine::Session;
use mailcraft_engine::agent::{self, Access};
use mailcraft_model::{FolderKind, Id};
use serde_json::{Value, json};

use crate::agent_gate::answer;
use crate::control::{ControlRequest, Outcome};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    a
}

/// `command` from a script of the owner's.
fn script(a: &mut MailApp, command: &str, params: Value) -> Value {
    let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
    match crate::control::handle(a, &egui::Context::default(), &req) {
        Outcome::Done(v) => v,
        _ => panic!("{command} is answered at once"),
    }
}

/// `command` sent by an agent that was allowed nothing in advance: its answer, when it has one.
fn agent(a: &mut MailApp, command: &str, params: Value) -> (Option<Value>, Receiver<Value>) {
    let (req, rx) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
    let out = crate::control::handle(a, &egui::Context::default(), &req.from_agent(Vec::new()));
    (if let Outcome::Done(v) = out { Some(v) } else { None }, rx)
}

/// The sample's ids that the rows name.
struct Ids {
    account: Id,
    inbox: Id,
    deleted: Id,
    outbox: Id,
    message: Id,
    other: Id,
    binned: Id,
    contact: Id,
    contact2: Id,
    task: Id,
    task2: Id,
    event: Id,
    event2: Id,
    paste_event: Id,
    rule: Id,
    calendar: Id,
}

fn ids(a: &MailApp) -> Ids {
    let mb = &a.session.mailbox;
    let account = mb.accounts[0].id;
    let kind = |k| mb.folder_of_kind(account, k).unwrap();
    let (inbox, deleted) = (kind(FolderKind::Inbox), kind(FolderKind::Deleted));
    let mut inboxed = mb.messages.values().filter(|m| m.folder == inbox).map(|m| m.id);
    let (message, other) = (inboxed.next().unwrap(), inboxed.next().unwrap());
    let contacts: Vec<Id> = mb.contacts.keys().copied().take(2).collect();
    let tasks: Vec<Id> = mb.tasks.keys().copied().take(2).collect();
    let events: Vec<Id> = mb.events.keys().copied().take(2).collect();
    Ids {
        account,
        inbox,
        deleted,
        outbox: kind(FolderKind::Outbox),
        message,
        other,
        binned: mb.messages.values().find(|m| m.folder == deleted).unwrap().id,
        contact: contacts[0],
        contact2: contacts[1],
        task: tasks[0],
        task2: tasks[1],
        event: events[0],
        event2: events[1],
        paste_event: mb.events.values().find(|e| e.recurrence.is_none()).expect("the sample has an ordinary appointment for paste").id,
        rule: mb.rules[0].id,
        calendar: mb.calendars.first().map(|c| c.id).unwrap_or(0),
    }
}

/// `text` with the sample's ids put in for `$name`, as JSON.
fn params(text: &str, i: &Ids) -> Value {
    let mut t = text.to_string();
    for (k, v) in [
        ("$account", i.account),
        ("$inbox", i.inbox),
        ("$deleted", i.deleted),
        ("$outbox", i.outbox),
        ("$message", i.message),
        ("$other", i.other),
        ("$book", BOOK),
        ("$binned", i.binned),
        ("$contact2", i.contact2),
        ("$contact", i.contact),
        ("$task", i.task),
        ("$event", i.event),
        ("$pasteEvent", i.paste_event),
        ("$rule", i.rule),
        ("$calendar", i.calendar),
    ] {
        t = t.replace(k, &v.to_string());
    }
    serde_json::from_str(&t).unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// What the owner does first, for a row whose question needs it.
#[derive(Clone, Copy)]
enum Setup {
    None,
    /// A message being written, with recipients and an attachment, that the owner wrote in.
    Writing,
    /// [`Setup::Writing`], from an account that always Digitally signs (#30): it would go signed.
    Signed,
    /// A meeting in a window of its own.
    Meeting,
    /// A message in a window of its own.
    Window,
    /// A folder of the owner's, in view.
    Folder,
    /// A change to the Safe Senders to undo, or (`true`) to redo.
    Step(bool),
    /// The account signs in with Microsoft, and the selected to-do is in its To Do list shared
    /// with other people, with a category.
    Shared,
    /// The calendar shown in London's zone, and a rule here that reads the days mail came by it
    /// and moves that mail onto another account's server.
    Days,
    /// The account is a Microsoft account whose list of categories is kept in step with
    /// Outlook's, and MailCraft may change it there; the first contact is the account's (#661).
    Synced,
    /// The account is an IMAP account on a server that says of no folder that it is the account's
    /// own, so that whatever is filed is put where others may read it.
    Theirs,
    /// [`Setup::Theirs`], with the message snoozed and its time come.
    TheirsDue,
    /// [`Setup::Theirs`], with a message being written.
    TheirsWriting,
    /// [`Setup::Theirs`], with a message sent that waits its seconds in the Outbox.
    TheirsSent,
    /// The account is a shared mailbox, whose members read its folders' names, the categories of
    /// its mail and its contacts; the message has a category.
    Team,
    /// The account's server keeps its contacts, the first contact among them.
    Served,
}

/// The folder of [`Setup::Theirs`] and [`Setup::Team`] made here, by its name (`$folder`).
const MADE: &str = "Made here";

/// The contacts folder of [`Setup::Team`] (`$book`).
const BOOK: Id = 9_000_001;

/// One row for every command an agent can be asked about: its params in the sample mailbox and
/// what the owner does first. (The commands of the calendar that write to people when `send` is
/// true have a row each too, [`rows`].)
const ROWS: &[(&str, &str, Setup)] = &[
    // Send.
    ("compose.send", "{}", Setup::Writing),
    ("compose.sendLater", r#"{"at": 1900000000}"#, Setup::Writing),
    // Turning Sign off for a message that would go Digitally signed (#30).
    ("compose.sign", r#"{"value": false}"#, Setup::Signed),
    ("mail.setSendTime", r#"{"id": $message, "at": 1900000000}"#, Setup::None),
    ("account.setAutomaticReplies", r#"{"status": "disabled"}"#, Setup::None),
    ("mail.sendAgain", r#"{"id": $message}"#, Setup::None),
    ("mail.react", r#"{"id": $message, "emoji": "👍"}"#, Setup::None),
    ("ui.downloadPictures", "{}", Setup::None),
    ("ui.unsubscribe", "{}", Setup::None),
    ("ui.unsubscribeMany", r#"{"ids": [$message]}"#, Setup::None),
    ("mail.unsubscribe", r#"{"send": true}"#, Setup::None),
    ("ui.retryPictures", "{}", Setup::None),
    ("ui.joinMeeting", r#"{"event": $event}"#, Setup::None),
    ("ui.reportProblem", r#"{"what": "x"}"#, Setup::None),
    ("category.addToOutlook", r#"{"name": "Purple category", "account": $account}"#, Setup::None),
    // Delete.
    ("mail.deletePermanently", r#"{"ids": [$message]}"#, Setup::None),
    ("mail.removeAttachment", r#"{"id": $message, "index": 0}"#, Setup::None),
    ("folder.delete", "{}", Setup::Folder),
    ("folder.empty", r#"{"id": $deleted}"#, Setup::None),
    ("mail.removeImportedDuplicates", "{}", Setup::None),
    ("people.delete", "{}", Setup::None),
    ("people.merge", r#"{"keep": $contact, "others": [$contact2]}"#, Setup::None),
    ("people.moveToFolder", r#"{"ids": [$contact], "folder": 0}"#, Setup::None),
    ("tasks.delete", "{}", Setup::None),
    ("category.remove", r#"{"name": "Purple category"}"#, Setup::None),
    ("compose.discard", "{}", Setup::Writing),
    ("ui.closeWindow", "{}", Setup::Window),
    // Accounts.
    ("account.add", r#"{"email": "bo@example.org", "incoming": {"host": "imap.example.org"}}"#, Setup::None),
    ("account.edit", r#"{"id": $account, "name": "X"}"#, Setup::None),
    ("account.remove", r#"{"id": $account}"#, Setup::None),
    ("account.forgetEwsCertificate", r#"{"id": $account}"#, Setup::None),
    ("account.oauthRestoreDefaults", r#"{"id": $account}"#, Setup::None),
    ("account.davSet", r#"{"id": $account, "calendarHomes": ["https://dav.example.org/cal/"]}"#, Setup::None),
    ("account.davOff", r#"{"id": $account}"#, Setup::None),
    ("account.graphSwitch", r#"{"account": $account}"#, Setup::None),
    ("account.addSharedMailbox", r#"{"address": "shared@example.org"}"#, Setup::None),
    ("account.archive.hide", r#"{"account": $account}"#, Setup::None),
    ("account.archive.show", r#"{"account": $account}"#, Setup::None),
    ("account.removeSharedMailbox", r#"{"address": "shared@example.org"}"#, Setup::None),
    ("account.setSenderAddresses", r#"{"id": $account, "addresses": [{"email": "help@example.org"}]}"#, Setup::None),
    ("account.thinOffline", r#"{"account": $account}"#, Setup::None),
    ("account.deviceLimits", r#"{"storage": 1073741824}"#, Setup::None),
    ("account.trimDevice", "{}", Setup::None),
    ("ui.keepOffline", "{}", Setup::None),
    ("ui.connectMicrosoft", "{}", Setup::None),
    ("ui.automaticRepliesSignIn", r#"{"account": $account}"#, Setup::None),
    ("ui.connectFavorites", "{}", Setup::None),
    ("ui.allowSharedSend", r#"{"account": $account, "confirmed": true}"#, Setup::None),
    ("ui.allowSharedCalendars", r#"{"account": $account, "confirmed": true}"#, Setup::None),
    ("ui.allowTasks", r#"{"account": $account, "confirmed": true}"#, Setup::None),
    // Proddyt Labs fork: Google Tasks.
    ("ui.connectGoogleTasks", r#"{"account": $account, "confirmed": true}"#, Setup::None),
    ("tasks.linkGoogle", r#"{"account": $account, "linked": false}"#, Setup::None),
    // Proddyt Labs fork: Google Keep (the sign-in is typed in the window; nothing here takes one).
    ("ui.connectGoogleKeep", r#"{"account": $account}"#, Setup::None),
    ("ui.disconnectGoogleKeep", r#"{"account": $account}"#, Setup::None),
    ("keep.link", r#"{"account": $account, "linked": false}"#, Setup::None),
    ("notes.deleteForever", r#"{"id": 1}"#, Setup::None),
    ("ui.allowRules", r#"{"account": $account, "confirmed": true}"#, Setup::None),
    ("ui.allowAutomaticReplies", r#"{"account": $account, "confirmed": true}"#, Setup::None),
    ("ui.allowSync", r#"{"account": $account, "confirmed": true}"#, Setup::None),
    ("ui.adminConsent", "{}", Setup::None),
    ("ui.signInAgain", "{}", Setup::None),
    ("ui.microsoftClientId", r#"{"value": "x"}"#, Setup::None),
    ("ui.rememberSignIn", "{}", Setup::None),
    ("ui.graphSwitch", "{}", Setup::None),
    ("ui.switchToGraph", "{}", Setup::None),
    ("ui.confirmServers", "{}", Setup::None),
    ("ui.sync", r#"{"account": $account, "password": "x"}"#, Setup::None),
    // Calendars.
    ("calendar.removeCalendar", r#"{"id": $calendar}"#, Setup::None),
    ("calendar.unsubscribe", r#"{"id": $calendar}"#, Setup::None),
    ("calendar.openShared", r#"{"address": "x@example.org"}"#, Setup::None),
    ("calendar.removeShared", r#"{"address": "x@example.org"}"#, Setup::None),
    ("calendar.subscribe", r#"{"address": "https://cal.example.org/private/token/x.ics"}"#, Setup::None),
    ("calendar.unsubscribe", r#"{"id": $calendar}"#, Setup::None),
    ("calendar.subscriptionSettings", r#"{"id": $calendar, "intervalMinutes": 30}"#, Setup::None),
    ("calendar.hideListedCopy", r#"{"address": "x@example.org"}"#, Setup::None),
    ("calendar.moveToAccount", r#"{"send": true}"#, Setup::Synced),
    ("ui.checkCalendar", "{}", Setup::None),
    ("calendar.forward", r#"{"to": "x@example.org"}"#, Setup::None),
    ("calendar.propose", "{}", Setup::None),
    ("calendar.delete", "{}", Setup::None),
    ("calendar.deleteAnsweredRequests", "{}", Setup::None),
    // Unlike the older calendar commands, paste never borrows its source or time from focus.
    ("calendar.paste", r#"{"items": [{"id": $pasteEvent}], "start": "2026-12-02T09:00", "send": true}"#, Setup::None),
    ("people.meeting", r#"{"send": true}"#, Setup::None),
    // The mailbox file.
    ("file.new", "{}", Setup::None),
    ("file.open", r#"{"data": "e30=", "name": "x.mailcraft"}"#, Setup::None),
    ("file.save", "{}", Setup::None),
    ("file.saveAs", "{}", Setup::None),
    // Options, rules, junk, signatures.
    ("mail.dismissWarnings", r#"{"ids": [$message]}"#, Setup::None),
    ("mail.setOrganisationDomains", r#"{"domains": ["corvid.example"]}"#, Setup::None),
    ("file.options", "{}", Setup::None),
    ("sync.offline", "{}", Setup::None),
    ("sync.waitBeforeSending", r#"{"seconds": 10}"#, Setup::None),
    ("rules.add", r#"{"name": "x"}"#, Setup::None),
    ("rules.remove", r#"{"id": $rule}"#, Setup::None),
    ("rules.enable", r#"{"id": $rule}"#, Setup::None),
    ("rules.list", "{}", Setup::None),
    ("rules.run", "{}", Setup::None),
    ("rules.fromMessage", "{}", Setup::None),
    ("rules.move", r#"{"id": $rule}"#, Setup::None),
    ("rules.keepOnServer", r#"{"id": $rule}"#, Setup::None),
    ("rules.edit", r#"{"id": $rule}"#, Setup::None),
    ("junk.blockSender", "{}", Setup::None),
    ("junk.neverBlockSender", "{}", Setup::None),
    ("junk.neverBlockDomain", "{}", Setup::None),
    ("junk.add", r#"{"list": "safe", "entry": "a@example.org"}"#, Setup::None),
    ("junk.remove", r#"{"list": "safe", "entry": "a@example.org"}"#, Setup::None),
    ("junk.list", r#"{"list": "safe"}"#, Setup::None),
    ("keys.import", r#"{"data": "AAAA"}"#, Setup::None),
    ("keys.remove", r#"{"address": "a@example.org", "fingerprint": "00"}"#, Setup::None),
    // The custom dictionary (File › Options › Spelling). A yes is refused once the window has
    // changed, so remove never needs the word to be there already.
    ("ui.dictionary.add", r#"{"word": "colour"}"#, Setup::None),
    ("ui.dictionary.remove", r#"{"word": "colour"}"#, Setup::None),
    ("ui.dictionary.list", "{}", Setup::None),
    ("signature.set", r#"{"name": "x", "text": "y"}"#, Setup::None),
    ("signature.remove", r#"{"name": "Standard"}"#, Setup::None),
    ("signature.rename", r#"{"from": "Standard", "to": "y"}"#, Setup::None),
    ("signature.defaults", "{}", Setup::None),
    ("signature.picture.add", "{}", Setup::None),
    ("signature.picture.set", "{}", Setup::None),
    ("signature.picture.remove", "{}", Setup::None),
    ("signature.layout", "{}", Setup::None),
    ("signature.details", "{}", Setup::None),
    ("signature.html", "{}", Setup::None),
    ("signature.open", "{}", Setup::None),
    ("signature.save", "{}", Setup::None),
    ("signature.close", "{}", Setup::None),
    ("ui.alwaysDownloadPictures", "{}", Setup::None),
    ("ui.downloadPicturesAutomatically", "{}", Setup::None),
    ("ui.downloadPicturesFromContacts", "{}", Setup::None),
    ("ui.keepPictures", "{}", Setup::None),
    ("ui.senderImages", "{}", Setup::None),
    ("ui.desktopAlerts", r#"{"newMail": true}"#, Setup::None),
    ("ui.privateTitles", r#"{"value": true}"#, Setup::None),
    ("ui.closeToTray", r#"{"value": true}"#, Setup::None),
    ("ui.dockBadge", r#"{"value": false}"#, Setup::None),
    ("ui.repliesInWindow", "{}", Setup::None),
    ("ui.attachmentPictures", "{}", Setup::None),
    ("ui.removeTrackingCodes", "{}", Setup::None),
    ("ui.swipeAction", r#"{"direction": "left", "action": "archive"}"#, Setup::None),
    ("ui.updateCheck", "{}", Setup::None),
    ("ui.updateInstall", "{}", Setup::None),
    ("ui.dismissUpdateNotice", "{}", Setup::None),
    ("ui.dismissSettingsNotice", "{}", Setup::None),
    ("ui.dismissKeptUnsavedNotice", "{}", Setup::None),
    ("ui.dismissSoftwareNotice", "{}", Setup::None),
    // What is asked about only now and then (`agent::classify`).
    ("edit.undo", "{}", Setup::Step(false)),
    ("edit.redo", "{}", Setup::Step(true)),
    ("ui.eventWindow", r#"{"do": "send"}"#, Setup::Meeting),
    ("mail.move", r#"{"ids": [$message], "folder": $outbox}"#, Setup::None),
    ("mail.copy", r#"{"ids": [$message], "folder": $outbox}"#, Setup::None),
    ("mail.delete", r#"{"ids": [$binned]}"#, Setup::None),
    ("file.import", r#"{"data": "U3ViamVjdDogeA0KDQp5DQo=", "name": "x.eml", "folder": $outbox}"#, Setup::None),
    ("compose.close", "{}", Setup::Writing),
    ("ui.dialog", r#"{"name": "accountSettings", "page": "certificate"}"#, Setup::None),
    // To Do that a Microsoft account keeps, and a list of it shared with other people.
    ("tasks.edit", r#"{"title": "x"}"#, Setup::Shared),
    ("tasks.recurrence", r#"{"recurrence": null}"#, Setup::Shared),
    ("tasks.complete", "{}", Setup::Shared),
    ("tasks.categorize", r#"{"category": "Red category"}"#, Setup::Shared),
    ("tasks.setStatus", r#"{"status": "inProgress"}"#, Setup::Shared),
    ("tasks.new", r#"{"title": "x", "account": $account}"#, Setup::Shared),
    ("tasks.fromMessage", "{}", Setup::Shared),
    ("category.rename", r#"{"from": "Shared", "to": "y"}"#, Setup::Shared),
    ("view.timeZone", r#"{"zone": "Asia/Tokyo"}"#, Setup::Days),
    // A category made in Outlook (#661).
    ("category.set", r##"{"name": "Travel", "color": "#2E8B57", "account": $account}"##, Setup::Synced),
    ("mail.categorize", r#"{"ids": [$message], "category": "Travel"}"#, Setup::Synced),
    ("people.categorize", r#"{"id": $contact, "category": "Travel"}"#, Setup::Synced),
    // What is put where other people read it within one account.
    ("mail.archive", r#"{"ids": [$message]}"#, Setup::Theirs),
    ("mail.junk", r#"{"ids": [$message]}"#, Setup::Theirs),
    ("mail.notJunk", r#"{"ids": [$binned]}"#, Setup::Theirs),
    ("mail.snooze", r#"{"ids": [$message], "until": 1900000000}"#, Setup::TheirsDue),
    ("mail.unsnooze", r#"{"ids": [$other]}"#, Setup::TheirsDue),
    ("mail.returnDue", "{}", Setup::TheirsDue),
    ("mail.replyAndDelete", r#"{"id": $message}"#, Setup::Theirs),
    ("mail.cancelSend", r#"{"id": $message}"#, Setup::Theirs),
    ("compose.undoSend", "{}", Setup::TheirsSent),
    ("compose.saveDraft", "{}", Setup::TheirsWriting),
    ("folder.move", r#"{"id": $folder, "parent": $deleted}"#, Setup::Theirs),
    ("folder.new", r#"{"name": "Payroll", "account": $account}"#, Setup::Team),
    ("folder.rename", r#"{"id": $folder, "name": "Payroll"}"#, Setup::Team),
    ("mail.clearCategories", r#"{"ids": [$message]}"#, Setup::Team),
    ("people.new", r#"{"displayName": "Helpdesk", "folder": $book}"#, Setup::Team),
    ("people.edit", r#"{"id": $contact, "displayName": "Helpdesk"}"#, Setup::Team),
    // A contact an account's server keeps.
    ("people.edit", r#"{"email": "mallory@example.org"}"#, Setup::Served),
    ("people.new", r#"{"first": "Mallory", "email": "mallory@example.org"}"#, Setup::Served),
];

/// Asked about only for a dialog with changes the owner hasn't saved, which a test can't fill in
/// here: its question is bound as every other's, and the table holds its place.
const NOT_IN_THE_SAMPLE: &[&str] = &["ui.closeDialog"];

/// Every row: [`ROWS`], and each command of the calendar asked about when it writes to people.
fn rows(a: &MailApp) -> Vec<(String, String, Setup)> {
    let mut rows: Vec<(String, String, Setup)> = ROWS.iter().map(|(id, p, s)| (id.to_string(), p.to_string(), *s)).collect();
    for c in a.session.registry.all() {
        if c.id.starts_with("calendar.") && agent::access(c.id) == Some(Access::Safe) && !rows.iter().any(|r| r.0 == c.id) {
            let params = match c.id {
                "calendar.categorize" => r#"{"send": true, "category": "Travel"}"#,
                "calendar.showCalendar" => r#"{"send": true, "id": $calendar}"#,
                _ => r#"{"send": true}"#,
            };
            rows.push((c.id.to_string(), params.to_string(), Setup::None));
        }
    }
    rows
}

/// Every command an agent may be asked about: each one with a class that needs the owner, and
/// each one said to be about something ([`agent::bind::object`]), which those asked about only
/// now and then are.
fn asked_about(a: &MailApp) -> BTreeSet<String> {
    let ids = a.session.registry.all().iter().map(|c| c.id).chain(crate::UI_COMMANDS.iter().map(|c| c.0));
    ids.filter(|id| matches!(agent::access(id), Some(Access::Owner(_) | Access::Asked(_))) || agent::bind::object(id).is_some())
        .map(str::to_string)
        .collect()
}

#[test]
fn every_command_an_agent_is_asked_about_says_what_it_is_about_and_has_a_row() {
    let a = app();
    let unbound: Vec<String> = asked_about(&a).into_iter().filter(|id| agent::bind::object(id).is_none()).collect();
    assert!(unbound.is_empty(), "say what these are about in agent::bind::object: {unbound:?}");
    let mut have: BTreeSet<String> = rows(&a).into_iter().map(|r| r.0).collect();
    have.extend(NOT_IN_THE_SAMPLE.iter().map(|s| s.to_string()));
    let want = asked_about(&a);
    let missing: Vec<&String> = want.difference(&have).collect();
    let extra: Vec<&String> = have.difference(&want).collect();
    assert!(missing.is_empty(), "give these a row in ROWS: {missing:?}");
    assert!(extra.is_empty(), "these rows are for commands an agent isn't asked about: {extra:?}");
}

#[test]
fn a_command_that_isnt_said_to_be_about_anything_is_never_asked_about() {
    // Not a command of the program: refused before it is classed. And no command of the program
    // asks without saying what it is about (the test above).
    let a = app();
    for id in asked_about(&a) {
        assert!(agent::bind::object(&id).is_some(), "{id}");
    }
}

fn set_up(a: &mut MailApp, setup: Setup, i: &Ids) {
    match setup {
        Setup::None => {}
        Setup::Writing => {
            a.execute("mail.new", json!({"to": "alice@example.org", "subject": "Audit lunch"})).unwrap();
            a.execute("compose.attach", json!({"name": "notes.txt", "data": "AAAA"})).unwrap();
        }
        Setup::Signed => {
            // (The sample's account is a local one, which signs nothing.)
            a.session.mailbox.accounts[0].kind = mailcraft_model::AccountKind::Imap;
            let key = json!({"format": "smime", "fingerprint": "AB".repeat(32), "label": "Ada"});
            a.execute("account.setSigning", json!({"account": i.account, "key": key, "always": true})).unwrap();
            set_up(a, Setup::Writing, i);
        }
        Setup::Meeting => {
            a.execute("ui.openWindow", json!({"new": "meeting", "title": "Review", "attendees": "alice@example.org"})).unwrap();
        }
        Setup::Window => {
            a.execute("ui.openWindow", json!({"message": i.message})).unwrap();
        }
        Setup::Folder => {
            let made = a.execute("folder.new", json!({"name": "Old", "parent": i.inbox})).unwrap();
            let id = made["id"].as_u64().unwrap();
            a.execute("folder.select", json!({"id": id})).unwrap();
        }
        Setup::Shared => {
            let mb = &mut a.session.mailbox;
            mb.accounts[0].oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() });
            mb.shared_task_lists.insert(i.account, ["L1".to_string()].into());
            let t = mb.task_mut(i.task).unwrap();
            t.origin.account = i.account;
            t.origin.id = "t1".to_string();
            t.list = "L1".to_string();
            t.categories = vec!["Shared".to_string()];
        }
        Setup::Days => {
            a.session.clock.offset = None;
            a.session.clock.zone = mailcraft_time::Zone::named("Europe/London");
            a.execute("view.timeZone", json!({"zone": "Europe/London"})).unwrap();
            let other = a.execute("account.add", json!({"email": "elsewhere@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
            let there = a.session.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
            let rule = json!({"name": "Old news", "account": i.account, "server": false,
                "conditions": [{"type": "receivedBetween", "value": {"to": "2026-01-01"}}], "actions": [{"type": "moveTo", "value": there}]});
            a.execute("rules.add", rule).unwrap();
        }
        Setup::Synced => {
            let mb = &mut a.session.mailbox;
            mb.accounts[0].kind = mailcraft_model::AccountKind::Microsoft;
            mb.accounts[0].oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() });
            mb.contact_mut(i.contact).unwrap().origin.account = i.account;
            let (id, origin) = (mb.alloc_id(), mailcraft_model::remote::Origin { account: i.account, ..Default::default() });
            mb.calendars.push(mailcraft_model::Calendar {
                id,
                name: "On the server".into(),
                origin,
                rights: mailcraft_model::Rights::Edit,
                ..Default::default()
            });
            let red = mailcraft_model::Category { name: "Red category".into(), color: mailcraft_model::outlook_colors::OUTLOOK_COLORS[0] };
            let email = mb.accounts[0].email.clone();
            let download = mailcraft_model::remote::CategoriesDownload { account: i.account, email, categories: vec![red], complete: true };
            a.session.run("sync.applyCategories", &json!({"download": download})).unwrap();
            a.session.run("sync.categoryWrites", &json!({"account": i.account, "allowed": true})).unwrap();
        }
        Setup::Theirs => {
            let mb = &mut a.session.mailbox;
            mb.accounts[0].kind = mailcraft_model::AccountKind::Imap;
            let made = mb.add_folder(i.account, None, MADE).unwrap();
            for f in mb.folders.iter_mut().filter(|f| f.account == i.account && f.kind != FolderKind::Outbox && f.id != made) {
                (f.remote, f.theirs) = (f.name.clone(), Some(true));
            }
        }
        Setup::TheirsDue => {
            // (Its Snoozed folder, one the server has.)
            a.execute("mail.snooze", json!({"ids": [i.other], "until": NOW + 60})).unwrap();
            a.session.clock.now = Some(NOW + 3600);
            set_up(a, Setup::Theirs, i);
        }
        Setup::TheirsWriting => {
            set_up(a, Setup::Theirs, i);
            set_up(a, Setup::Writing, i);
        }
        Setup::TheirsSent => {
            set_up(a, Setup::TheirsWriting, i);
            a.session.prefs.undo_send_secs = 60;
            a.session.run("compose.send", &json!({"confirmed": true})).unwrap();
        }
        Setup::Team => {
            let mb = &mut a.session.mailbox;
            mb.add_folder(i.account, None, MADE).unwrap();
            mb.accounts[0].kind = mailcraft_model::AccountKind::Microsoft;
            mb.accounts[0].shared_of = Some(i.account);
            mb.message_mut(i.message).unwrap().categories = vec!["Red category".into()];
            let book = mailcraft_model::contact_sync::ContactFolder {
                id: BOOK,
                account: i.account,
                name: "Contacts".into(),
                writable: true,
                ..Default::default()
            };
            mb.contact_folders.push(book);
            let c = mb.contact_mut(i.contact).unwrap();
            (c.folder, c.origin.account) = (BOOK, i.account);
        }
        Setup::Served => {
            let mb = &mut a.session.mailbox;
            mb.accounts[0].kind = mailcraft_model::AccountKind::Microsoft;
            mb.accounts[0].oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() });
            let folder = mb.add_contact_folder(mailcraft_model::contact_sync::ContactFolder::main(i.account)).unwrap();
            let c = mb.contact_mut(i.contact).unwrap();
            c.folder = folder;
            c.origin = mailcraft_model::remote::Origin { account: i.account, id: "c1".into(), ..Default::default() };
            // (A new contact goes to the account People shows.)
            a.execute("view.peopleAccount", json!({"value": i.account})).unwrap();
        }
        Setup::Step(redo) => {
            a.execute("junk.add", json!({"list": "safe", "entry": "z@example.org"})).unwrap();
            if redo {
                a.execute("edit.undo", json!({})).unwrap();
            }
        }
    }
}

/// What a script of the owner's does while the question is up (an agent can't): it selects other
/// things, puts another message in view, writes to the message being written and opens a meeting in a
/// window.
fn meanwhile(a: &mut MailApp, i: &Ids) {
    for (command, params) in [
        ("mail.select", json!({"id": i.other})),
        ("people.select", json!({"id": i.contact2})),
        ("tasks.select", json!({"id": i.task2})),
        ("calendar.select", json!({"id": i.event2})),
        ("compose.set", json!({"to": "mallory@example.org", "bcc": "eve@example.org"})),
        ("ui.openWindow", json!({"new": "meeting", "title": "Other", "attendees": "mallory@example.org"})),
        ("folder.select", json!({"id": i.inbox})),
    ] {
        assert_eq!(agent(a, command, params.clone()).0.unwrap()["ok"], false, "{command}: an agent only reads meanwhile");
        script(a, command, params);
    }
}

#[test]
fn a_yes_reaches_nothing_but_what_the_question_showed_for_every_command() {
    let mut not_asked = Vec::new();
    let mut reached = Vec::new();
    let mut a = app();
    for (id, text, setup) in rows(&a) {
        a = app();
        let i = ids(&a);
        // The selection the commands without an object fall back on, as the owner left it.
        for (command, p) in [
            ("mail.select", json!({"id": i.message})),
            ("people.select", json!({"id": i.contact})),
            ("tasks.select", json!({"id": i.task})),
            ("calendar.select", json!({"id": i.event})),
        ] {
            a.execute(command, p).unwrap();
        }
        set_up(&mut a, setup, &i);
        let made = a.session.mailbox.folders.iter().find(|f| f.name == MADE).map_or(0, |f| f.id);
        let (now, rx) = agent(&mut a, &id, params(&text.replace("$folder", &made.to_string()), &i));
        if now.is_some() || a.asking.is_empty() {
            not_asked.push(format!("{id}: {now:?}"));
            continue;
        }
        // (The paste is pinned to the item it names: only that item is changed meanwhile, so that a
        // refusal can't come from the window's other state instead.)
        if id != "calendar.paste" {
            meanwhile(&mut a, &i);
        }
        if id == "calendar.paste" {
            // An explicitly pinned paste intentionally survives unrelated selection changes.
            // Change its actual named source instead; retain the same all-or-nothing assertion.
            a.execute("calendar.edit", json!({"id": i.paste_event, "title": "Changed while awaiting consent"})).unwrap();
        }
        let before = a.session.mailbox.clone();
        // The question the agent asked first is the one on screen.
        answer(&mut a, true);
        let r = rx.try_recv().unwrap();
        let refused = r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("changed since the owner was asked"));
        if !refused || a.session.mailbox != before {
            reached.push(format!("{id}: {r}"));
        }
    }
    assert!(not_asked.is_empty(), "these weren't asked about in the sample (give them params or a setup): {not_asked:#?}");
    assert!(reached.is_empty(), "a yes reached what the question didn't show: {reached:#?}");
}

/// The control for the paste row above: the same question, nothing changed meanwhile, and the
/// owner's yes makes the copy (CodeRabbit on #1665, agent_gate_binding_tests.rs:418).
#[test]
fn an_agents_paste_whose_source_nobody_changed_goes_through_on_the_owners_yes() {
    let mut a = app();
    let i = ids(&a);
    let title = a.session.mailbox.event(i.paste_event).map(|event| event.title.clone()).unwrap();
    let copies = |a: &MailApp| a.session.mailbox.events.values().filter(|event| event.title == title).count();
    let before = copies(&a);
    let (now, rx) = agent(&mut a, "calendar.paste", json!({"items": [{"id": i.paste_event}], "start": "2026-12-02T09:00", "send": true}));
    assert!(now.is_none() && !a.asking.is_empty(), "the paste is asked about: {now:?}");
    answer(&mut a, true);
    let r = rx.try_recv().unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(copies(&a), before + 1, "the copy was made");
}

/// What a server would tell the owner's other devices of an agent's making:
/// the owner's yes does it, once, and reaches no contact or message changed since the question.
#[test]
fn a_yes_to_a_change_a_server_keeps_does_what_was_shown() {
    for changed in [false, true] {
        let mut a = app();
        let i = ids(&a);
        set_up(&mut a, Setup::Served, &i);
        let (now, rx) = agent(&mut a, "people.edit", json!({"id": i.contact, "email": "mallory@example.org"}));
        assert!(now.is_none() && !a.asking.is_empty(), "asked: {now:?}");
        if changed {
            a.execute("people.edit", json!({"id": i.contact, "displayName": "Somebody Else"})).unwrap();
        }
        answer(&mut a, true);
        let r = rx.try_recv().unwrap();
        assert_eq!(r["ok"], !changed, "{r}");
        assert_eq!(a.session.mailbox.contact(i.contact).unwrap().has_email("mallory@example.org"), !changed);

        let sent = a.session.mailbox.folder_of_kind(i.account, FolderKind::Sent).unwrap();
        let (now, rx) = agent(&mut a, "mail.move", json!({"ids": [i.message], "folder": sent}));
        assert!(now.is_none() && !a.asking.is_empty(), "asked: {now:?}");
        if changed {
            a.session.mailbox.message_mut(i.message).unwrap().cc.push(mailcraft_model::Address::new("", "mallory@example.org"));
        }
        answer(&mut a, true);
        let r = rx.try_recv().unwrap();
        assert_eq!(r["ok"], !changed, "{r}");
        assert_eq!(a.session.mailbox.message(i.message).unwrap().folder == sent, !changed);
    }
}

#[test]
fn deleted_items_emptied_with_messages_moved_in_meanwhile_takes_only_those_shown() {
    let mut a = app();
    let i = ids(&a);
    let shown: Vec<Id> = a.session.mailbox.messages_in(i.deleted).map(|m| m.id).collect();
    assert!(!shown.is_empty());
    let (now, rx) = agent(&mut a, "folder.empty", json!({"id": i.deleted}));
    assert!(now.is_none(), "asked: {now:?}");
    let moved: Vec<Id> = a.session.mailbox.messages_in(i.inbox).map(|m| m.id).take(3).collect();
    let r = script(&mut a, "mail.move", json!({"ids": moved, "folder": i.deleted}));
    assert_eq!(r["ok"], true, "the owner's move runs at once: nothing is locked: {r}");
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert!(shown.iter().all(|m| a.session.mailbox.message(*m).is_none()), "what was shown is gone");
    assert!(moved.iter().all(|m| a.session.mailbox.message(*m).is_some_and(|m| m.folder == i.deleted)), "what came since stays");
}

#[test]
fn deleted_items_emptied_as_shown_takes_everything_in_it() {
    let mut a = app();
    let i = ids(&a);
    let (_, rx) = agent(&mut a, "folder.empty", json!({"id": i.deleted}));
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert_eq!(a.session.mailbox.count(i.deleted), 0);
}

/// #3363: only what goes for good is called so, and a yes to a move is none to a deletion.
#[test]
fn an_agent_emptying_an_ordinary_folder_is_described_as_a_move() {
    let mut a = app();
    let i = ids(&a);
    let old = a.execute("folder.new", json!({"name": "Old", "parent": i.inbox})).unwrap()["id"].as_u64().unwrap();
    a.execute("mail.move", json!({"ids": [i.message], "folder": old})).unwrap();
    let (now, rx) = agent(&mut a, "folder.empty", json!({"id": old}));
    assert!(now.is_none(), "still asked about: {now:?}");
    assert_eq!(a.asking.front().unwrap().what, "move the 1 message in “Old” to Deleted Items");
    // Moved into Deleted Items meanwhile, its mail would go for good: that wasn't asked.
    a.session.mailbox.move_folder(old, Some(i.deleted)).unwrap();
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert!(a.session.mailbox.message(i.message).is_some());
    let (_, rx) = agent(&mut a, "folder.empty", json!({"id": i.deleted}));
    let what = a.asking.front().unwrap().what.clone();
    assert!(what.starts_with("permanently empty “Deleted Items” and the ") && what.ends_with(" and 1 folder in it"), "{what}");
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert!(a.session.mailbox.folder(old).is_none());
}

#[test]
fn folder_delete_questions_match_the_move_and_permanent_delete() {
    let _restore = crate::i18n::RestoreLanguage::hold();
    let mut a = app();
    let i = ids(&a);
    let folder = a.execute("folder.new", json!({"name": "Old", "parent": i.inbox})).unwrap()["id"].as_u64().unwrap();

    let (now, rx) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert_eq!(a.asking.front().unwrap().what, "move the folder “Old” and the 0 messages in it to Deleted Items");
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert_eq!(a.session.mailbox.folder(folder).unwrap().parent, Some(i.deleted));

    a.run("ui.language", json!({"language": "de"})).unwrap();
    let (now, rx) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert_eq!(a.asking.front().unwrap().what, "den Ordner “Old” und die 0 darin enthaltenen Nachrichten endgültig löschen");
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert!(a.session.mailbox.folder(folder).is_none());
}

#[test]
fn deleting_server_backed_exchange_folders_is_described_as_recoverable() {
    for has_deleted_items in [true, false] {
        let mut a = app();
        let account = a
            .execute(
                "account.add",
                json!({
                    "email": "owner@exchange.example.org",
                    "kind": "exchange",
                    "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}
                }),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let mb = &mut a.session.mailbox;
        let deleted = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
        let parent = if has_deleted_items {
            Some(deleted)
        } else {
            mb.remove_folders(&[deleted]);
            None
        };
        let folder = mb.add_folder(account, parent, "Projects").unwrap();
        mb.folder_mut(folder).unwrap().server = Some(mailcraft_model::ServerFolder { id: "exchange-folder".into(), ..Default::default() });
        mb.add_message(mailcraft_model::Message {
            account,
            folder,
            server: Some(mailcraft_model::sync::ServerMessage { id: "copy".into(), folder: "exchange-folder".into(), ..Default::default() }),
            subject: "Example".into(),
            ..Default::default()
        })
        .unwrap();

        let (now, rx) = agent(&mut a, "folder.delete", json!({"id": folder}));
        assert!(now.is_none(), "{now:?}");
        assert_eq!(
            a.asking.front().unwrap().what,
            "delete the folder “Projects” and the 1 message in it and request a recoverable deletion on Exchange"
        );
        answer(&mut a, true);
        assert_eq!(rx.try_recv().unwrap()["ok"], true);
        assert!(a.session.mailbox.folder(folder).is_none());
        assert!(a.session.mailbox.queued.iter().any(
            |change| matches!(change, mailcraft_model::Queued::DeleteFolder { account: a, id, .. } if *a == account && id == "exchange-folder")
        ));
    }
}

#[test]
fn exchange_folder_delete_warns_of_a_permanent_deletion_when_any_copy_is_missing() {
    for case in ["local message", "local subfolder", "server copy outside the subtree"] {
        let mut a = app();
        let account = a
            .execute(
                "account.add",
                json!({
                    "email": "owner@exchange.example.org",
                    "kind": "exchange",
                    "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}
                }),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let mb = &mut a.session.mailbox;
        let deleted = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
        let folder = mb.add_folder(account, Some(deleted), "Projects").unwrap();
        let child = mb.add_folder(account, Some(folder), "Archive").unwrap();
        mb.folder_mut(folder).unwrap().server = Some(mailcraft_model::ServerFolder { id: "projects".into(), ..Default::default() });
        if case != "local subfolder" {
            mb.folder_mut(child).unwrap().server = Some(mailcraft_model::ServerFolder { id: "archive".into(), ..Default::default() });
        }
        let count = if case == "local subfolder" {
            "0 messages"
        } else {
            let server = (case == "server copy outside the subtree").then(|| mailcraft_model::sync::ServerMessage {
                id: "copy".into(),
                folder: "elsewhere".into(),
                ..Default::default()
            });
            mb.add_message(mailcraft_model::Message { account, folder: child, server, subject: "Example".into(), ..Default::default() }).unwrap();
            "1 message"
        };

        let (now, _) = agent(&mut a, "folder.delete", json!({"id": folder}));
        assert!(now.is_none(), "{case}: {now:?}");
        assert_eq!(a.asking.front().unwrap().what, format!("permanently delete the folder “Projects” and the {count} in it"), "{case}");
    }
}

#[test]
fn consent_to_move_a_folder_to_deleted_items_cannot_delete_it_permanently() {
    let mut a = app();
    let i = ids(&a);
    let folder = a.execute("folder.new", json!({"name": "Old", "parent": i.inbox})).unwrap()["id"].as_u64().unwrap();

    let (now, rx) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert!(a.asking.front().unwrap().what.ends_with("to Deleted Items"));
    assert!(!a.session.mailbox.delete_folder(folder).unwrap());
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert_eq!(a.session.mailbox.folder(folder).unwrap().parent, Some(i.deleted));
}

#[test]
fn a_folder_deleted_with_messages_moved_into_it_meanwhile_isnt_deleted() {
    let mut a = app();
    let i = ids(&a);
    let made = a.execute("folder.new", json!({"name": "Old", "parent": i.inbox})).unwrap()["id"].as_u64().unwrap();
    let (now, rx) = agent(&mut a, "folder.delete", json!({"id": made}));
    assert!(now.is_none());
    script(&mut a, "mail.move", json!({"ids": [i.message], "folder": made}));
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert!(a.session.mailbox.folder(made).is_some());
    assert_eq!(a.session.mailbox.message(i.message).unwrap().folder, made);
}

#[test]
fn deleted_items_emptied_with_a_folder_moved_in_meanwhile_keeps_that_folder() {
    let mut a = app();
    let i = ids(&a);
    let keep = a.execute("folder.new", json!({"name": "Keep", "parent": i.inbox})).unwrap()["id"].as_u64().unwrap();
    let (now, rx) = agent(&mut a, "folder.empty", json!({"id": i.deleted}));
    assert!(now.is_none(), "asked: {now:?}");
    assert_eq!(script(&mut a, "folder.move", json!({"id": keep, "parent": i.deleted}))["ok"], true);
    assert_eq!(a.session.mailbox.folder(keep).unwrap().parent, Some(i.deleted));
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert!(a.session.mailbox.folder(keep).is_some(), "a folder that wasn't shown stays");
}

#[test]
fn a_folder_deleted_with_a_folder_moved_into_it_meanwhile_isnt_deleted() {
    let mut a = app();
    let i = ids(&a);
    let old = a.execute("folder.new", json!({"name": "Old", "parent": i.inbox})).unwrap()["id"].as_u64().unwrap();
    let keep = a.execute("folder.new", json!({"name": "Keep", "parent": i.inbox})).unwrap()["id"].as_u64().unwrap();
    // In Deleted Items, deleting it is for good (and is sent to the server).
    a.execute("folder.delete", json!({"id": old})).unwrap();
    assert_eq!(a.session.mailbox.folder(old).unwrap().parent, Some(i.deleted));
    let (now, rx) = agent(&mut a, "folder.delete", json!({"id": old}));
    assert!(now.is_none());
    assert_eq!(script(&mut a, "folder.move", json!({"id": keep, "parent": old}))["ok"], true);
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert!(a.session.mailbox.folder(old).is_some());
    assert_eq!(a.session.mailbox.folder(keep).unwrap().parent, Some(old));
}

#[test]
fn a_contact_deleted_from_the_selection_is_the_one_shown_or_none() {
    let mut a = app();
    let i = ids(&a);
    a.execute("people.select", json!({"id": i.contact})).unwrap();
    let (_, rx) = agent(&mut a, "people.delete", json!({}));
    script(&mut a, "people.select", json!({"id": i.contact2}));
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert!(a.session.mailbox.contacts.contains_key(&i.contact) && a.session.mailbox.contacts.contains_key(&i.contact2));
    // As shown: that one goes.
    let (_, rx) = agent(&mut a, "people.delete", json!({}));
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert!(!a.session.mailbox.contacts.contains_key(&i.contact2) && a.session.mailbox.contacts.contains_key(&i.contact));
}

#[test]
fn a_sender_put_on_the_safe_senders_is_the_one_shown() {
    let mut a = app();
    let i = ids(&a);
    a.execute("mail.select", json!({"id": i.message})).unwrap();
    let (_, rx) = agent(&mut a, "junk.neverBlockSender", json!({}));
    script(&mut a, "mail.select", json!({"id": i.other}));
    let before = a.session.mailbox.clone();
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert!(a.session.mailbox == before, "no list changed");
}

#[test]
fn rules_run_over_the_folder_shown() {
    let mut a = app();
    let i = ids(&a);
    a.execute("folder.select", json!({"id": i.inbox})).unwrap();
    let (_, rx) = agent(&mut a, "rules.run", json!({}));
    script(&mut a, "folder.select", json!({"id": i.deleted}));
    let before = a.session.mailbox.clone();
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    assert!(a.session.mailbox == before);
}

/// Mail in the Outbox or Sent Items with this subject.
fn sent(a: &MailApp, subject: &str) -> Vec<mailcraft_model::Message> {
    let out: Vec<Id> = a.session.mailbox.folders.iter().filter(|f| matches!(f.kind, FolderKind::Outbox | FolderKind::Sent)).map(|f| f.id).collect();
    a.session.mailbox.messages.values().filter(|m| out.contains(&m.folder) && m.subject == subject).map(|m| (**m).clone()).collect()
}

#[test]
fn a_message_sent_is_the_one_the_question_showed_whole() {
    // Whatever changed in it while the question was up, shown in the question or not (the
    // thirteenth recipient, Reply-To, the text), nothing is sent.
    let changes: [(&str, Value); 6] = [
        ("compose.set", json!({"to": "mallory@example.org"})),
        ("compose.set", json!({"bcc": "eve@example.org"})),
        ("compose.replyTo", json!({"value": "eve@example.org"})),
        ("compose.attach", json!({"name": "id_ed25519", "data": "AAAA"})),
        ("compose.type", json!({"text": " and more"})),
        ("compose.highImportance", json!({})),
    ];
    for (command, p) in changes {
        let mut a = app();
        agent_writes(&mut a);
        let (now, rx) = agent(&mut a, "compose.send", json!({}));
        assert!(now.is_none(), "asked");
        let r = script(&mut a, command, p.clone());
        assert_eq!(r["ok"], true, "{command} runs at once: {r}");
        answer(&mut a, true);
        assert_eq!(rx.try_recv().unwrap()["ok"], false, "{command} {p}");
        assert!(sent(&a, "Audit lunch").is_empty(), "{command} {p}: nothing sent");
    }
    // Unchanged, it goes.
    let mut a = app();
    agent_writes(&mut a);
    let (_, rx) = agent(&mut a, "compose.send", json!({}));
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert_eq!(sent(&a, "Audit lunch").len(), 1);
}

/// A message the agent itself writes, with a recipient and an attachment: the agent may change it
/// (one the owner wrote in is the owner's until it is closed).
fn agent_writes(a: &mut MailApp) {
    let (r, _) = agent(a, "mail.new", json!({"to": "alice@example.org", "subject": "Audit lunch"}));
    assert_eq!(r.unwrap()["ok"], true);
    let (r, _) = agent(a, "compose.attach", json!({"name": "notes.txt", "data": "AAAA"}));
    assert_eq!(r.unwrap()["ok"], true);
}

#[test]
fn a_meeting_sent_is_the_one_in_the_window_the_question_named() {
    let mut a = app();
    let i = ids(&a);
    set_up(&mut a, Setup::Meeting, &i);
    let (now, rx) = agent(&mut a, "ui.eventWindow", json!({"do": "send"}));
    assert!(now.is_none(), "asked");
    assert!(a.asking.front().unwrap().what.contains("alice@example.org"));
    // (Opened by a script of the owner's: an agent can't while they are asked.)
    let r = a.execute("ui.openWindow", json!({"new": "meeting", "title": "Other", "attendees": "mallory@example.org"}));
    let second = r.unwrap()["window"].as_u64().unwrap();
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false);
    for w in 1..=second {
        assert!(!crate::windows::told(&a, w), "window {w} isn't told to send");
    }
    // Asked about the one in front, unchanged, it is told.
    let (_, rx) = agent(&mut a, "ui.eventWindow", json!({"do": "send"}));
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert!(crate::windows::told(&a, second));
}

#[test]
fn a_yes_to_a_server_change_does_not_reach_a_server_changed_since_it_was_asked() {
    // The home is moved while the owner is asked about pinning a certificate. The question's text
    // names none of what that changed, and the pin must not go onto the other server.
    let mut a = app();
    a.session.dav_enabled = true;
    let account =
        a.execute("account.add", json!({"email": "bo@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/"]})).unwrap();
    let (now, second) = agent(&mut a, "account.davSet", json!({"id": account, "trusted": "ab".repeat(32)}));
    assert!(now.is_none());
    let moved = script(&mut a, "account.davSet", json!({"id": account, "calendarHomes": ["https://other.example.org/cal/"]}));
    assert_eq!(moved["ok"], true);
    answer(&mut a, true);
    let r = second.try_recv().unwrap();
    assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("changed since the owner was asked")), "{r}");
    let dav = a.session.mailbox.account(account).unwrap().dav.clone().unwrap();
    assert_eq!((dav.trusted.as_str(), dav.calendar_homes[0].as_str()), ("", "https://other.example.org/cal/"));
}

#[test]
fn a_yes_to_a_server_change_does_not_reach_another_login_when_none_is_named() {
    // With no user name of its own the server is signed in to as the account's address: changing
    // that address while a question is up changes who the pin and homes are for.
    let mut a = app();
    a.session.dav_enabled = true;
    let account =
        a.execute("account.add", json!({"email": "bo@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/"]})).unwrap();
    let (now, rx) = agent(&mut a, "account.davSet", json!({"id": account, "trusted": "ab".repeat(32)}));
    assert!(now.is_none());
    a.execute("account.edit", json!({"id": account, "email": "other@example.org"})).unwrap();
    answer(&mut a, true);
    let r = rx.try_recv().unwrap();
    assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("changed since the owner was asked")), "{r}");
    assert_eq!(a.session.mailbox.account(account).unwrap().dav.as_ref().unwrap().trusted, "");
}

#[test]
fn a_yes_that_clears_the_user_name_does_not_reach_another_address() {
    // The request asks for no user name, so it would sign in as the account's address: an address
    // changed while the question is up changes what was approved, though the stored name didn't.
    let mut a = app();
    a.session.dav_enabled = true;
    let account =
        a.execute("account.add", json!({"email": "bo@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/"], "username": "bo"})).unwrap();
    let (now, rx) = agent(&mut a, "account.davSet", json!({"id": account, "username": ""}));
    assert!(now.is_none());
    a.execute("account.edit", json!({"id": account, "email": "other@example.org"})).unwrap();
    answer(&mut a, true);
    let r = rx.try_recv().unwrap();
    assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("changed since the owner was asked")), "{r}");
    assert_eq!(a.session.mailbox.account(account).unwrap().dav.as_ref().unwrap().username, "bo");
}

/// A synthetic Exchange message whose server copy is inside the folder being deleted.
fn exchange_delete_fixture(draft: bool) -> (MailApp, Id, Id, Id) {
    let mut a = app();
    let account = a
        .execute(
            "account.add",
            json!({
                "email": "owner@exchange.example.org",
                "kind": "exchange",
                "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let mb = &mut a.session.mailbox;
    let deleted = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
    let folder = mb.add_folder(account, Some(deleted), "Projects").unwrap();
    mb.folder_mut(folder).unwrap().server = Some(mailcraft_model::ServerFolder { id: "projects".into(), ..Default::default() });
    let message = mb
        .add_message(mailcraft_model::Message {
            account,
            folder,
            draft,
            server: Some(mailcraft_model::sync::ServerMessage { id: "copy".into(), folder: "projects".into(), ..Default::default() }),
            subject: "Example".into(),
            body: mailcraft_model::Body { text: "Server version".into(), html: None },
            ..Default::default()
        })
        .unwrap();
    (a, account, folder, message)
}

#[test]
fn an_exchange_copy_marked_gone_does_not_make_folder_deletion_recoverable() {
    let (mut a, _, folder, message) = exchange_delete_fixture(false);
    a.session.mailbox.message_mut(message).unwrap().server.as_mut().unwrap().gone = true;
    let (now, _) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert_eq!(a.asking.front().unwrap().what, "permanently delete the folder “Projects” and the 1 message in it");
}

#[test]
fn a_recoverable_folder_delete_approval_expires_when_an_exchange_copy_goes_missing() {
    let (mut a, _, folder, message) = exchange_delete_fixture(false);
    let (now, rx) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert!(a.asking.front().unwrap().what.contains("request a recoverable deletion"));
    a.session.mailbox.message_mut(message).unwrap().server.as_mut().unwrap().gone = true;
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], false, "the old approval cannot authorize permanent loss");
    assert!(a.session.mailbox.folder(folder).is_some());
    assert!(a.session.mailbox.message(message).is_some());
}

#[test]
fn exchange_folder_deletion_is_recoverable_after_an_unchanged_draft_is_saved_again() {
    let (mut a, _, folder, message) = exchange_delete_fixture(true);
    a.execute("mail.editDraft", json!({"id": message})).unwrap();
    a.execute("compose.saveDraft", json!({})).unwrap();
    a.execute("compose.close", json!({})).unwrap();
    a.session.mailbox.move_messages(&[message], folder).unwrap();

    let saved = a.session.mailbox.message(message).unwrap();
    assert!(saved.server.as_ref().is_some_and(|copy| copy.folder == "projects" && !copy.gone));
    let draft = saved.server_draft.as_ref().unwrap();
    assert!(draft.pending);
    assert_eq!(draft.synced.as_ref(), Some(&mailcraft_model::sync::DraftState::of(saved)));

    let (now, _) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert_eq!(a.asking.front().unwrap().what, "delete the folder “Projects” and the 1 message in it and request a recoverable deletion on Exchange");
}

#[test]
fn exchange_folder_deletion_warns_when_a_server_draft_has_a_saved_send_delay() {
    let (mut a, _, folder, message) = exchange_delete_fixture(true);
    let at = a.session.now() + 600;
    a.execute("mail.editDraft", json!({"id": message})).unwrap();
    a.execute("compose.delay", json!({"at": at})).unwrap();
    a.execute("compose.saveDraft", json!({})).unwrap();
    a.execute("compose.close", json!({})).unwrap();
    a.session.mailbox.move_messages(&[message], folder).unwrap();

    let saved = a.session.mailbox.message(message).unwrap();
    assert_eq!(saved.send_at, Some(at));
    assert!(saved.server.as_ref().is_some_and(|copy| copy.folder == "projects" && !copy.gone));
    let draft = saved.server_draft.as_ref().unwrap();
    assert!(draft.pending);
    assert_eq!(draft.synced.as_ref(), Some(&mailcraft_model::sync::DraftState::of(saved)));

    let (now, _) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert_eq!(a.asking.front().unwrap().what, "permanently delete the folder “Projects” and the 1 message in it");
}

#[test]
fn exchange_folder_deletion_warns_when_a_server_draft_has_unsent_edits() {
    let (mut a, account, folder, message) = exchange_delete_fixture(true);
    let (now, _) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert!(a.asking.front().unwrap().what.contains("request a recoverable deletion"));
    answer(&mut a, false);
    // (That a no isn't asked about again at once: `agent_held_tests.rs`.)
    a.said_no.clear();

    a.execute("mail.editDraft", json!({"id": message})).unwrap();
    a.execute("compose.set", json!({"body": "Edited version"})).unwrap();
    a.execute("compose.saveDraft", json!({})).unwrap();
    a.execute("compose.close", json!({})).unwrap();
    a.session.mailbox.move_messages(&[message], folder).unwrap();
    let saved = a.session.mailbox.message(message).unwrap();
    assert_eq!(saved.folder, folder);
    assert!(saved.body.text.contains("Edited version"));
    assert!(saved.server.as_ref().is_some_and(|copy| copy.folder == "projects" && !copy.gone));
    assert!(saved.server_draft.as_ref().is_some_and(|draft| draft.pending));
    let (now, rx) = agent(&mut a, "folder.delete", json!({"id": folder}));
    assert!(now.is_none());
    assert_eq!(a.asking.front().unwrap().what, "permanently delete the folder “Projects” and the 1 message in it");
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert!(a.session.mailbox.message(message).is_none());
    assert!(
        a.session
            .mailbox
            .queued
            .iter()
            .any(|change| matches!(change, mailcraft_model::Queued::DeleteFolder { account: a, id, .. } if *a == account && id == "projects"))
    );
}

/// The window on a computer in New York, whose zone the calendar follows.
fn in_new_york() -> MailApp {
    let mut a = app();
    a.session.clock.offset = None;
    a.session.clock.zone = mailcraft_time::Zone::named("America/New_York");
    a.follow_zone();
    a
}

fn planning() -> Value {
    json!({"title": "Planning", "start": "2026-10-16T09:00", "end": "2026-10-16T10:00", "attendees": "maya@lumen.example", "send": true})
}

fn starts(a: &MailApp, title: &str) -> Option<String> {
    a.session.mailbox.events.values().find(|e| e.title == title).map(|e| e.start.iso())
}

/// The calendar's zone is changed without a question, and the owner approved
/// 9:00 for a meeting at 20:00 the day before. The question names the clock.
#[test]
fn a_meeting_asked_for_by_another_zones_clock_is_shown_with_it() {
    let mut a = in_new_york();
    let (now, _) = agent(&mut a, "view.timeZone", json!({"zone": "Asia/Tokyo"}));
    assert_eq!(now.map(|v| v["ok"].clone()), Some(json!(true)));
    let (now, rx) = agent(&mut a, "calendar.newMeeting", planning());
    assert!(now.is_none());
    assert_eq!(
        a.asking.front().map(|q| q.what.as_str()),
        Some(
            "New Meeting: the new event \u{201c}Planning\u{201d} at 2026-10-16T09:00 by the clock in Asia/Tokyo, and write to 1 person (maya@lumen.example); it goes into the calendar \u{201c}Calendar\u{201d} (id 9, on this computer); with end \u{201c}2026-10-16T10:00 by the clock in Asia/Tokyo\u{201d}"
        )
    );
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    let _ = agent(&mut a, "view.timeZone", json!({"zone": null}));
    assert_eq!(starts(&a, "Planning").as_deref(), Some("2026-10-15T20:00:00"));
}

/// A yes is by the zones the question was asked by: the owner can choose another for the calendar while the
/// question is up, and the computer can be carried to another zone, seen by a frame or not.
#[test]
fn a_yes_makes_no_meeting_once_a_time_zone_changed() {
    let changes: [fn(&mut MailApp); 3] = [
        |a| {
            a.execute("view.timeZone", json!({"zone": "Asia/Tokyo"})).unwrap();
        },
        |a| a.session.clock.zone = mailcraft_time::Zone::named("America/Los_Angeles"),
        |a| {
            a.session.clock.zone = mailcraft_time::Zone::named("America/Los_Angeles");
            a.follow_zone();
        },
    ];
    for change in changes {
        let mut a = in_new_york();
        let (now, rx) = agent(&mut a, "calendar.newMeeting", planning());
        assert!(now.is_none());
        change(&mut a);
        answer(&mut a, true);
        let r = rx.try_recv().unwrap();
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains("time zone") && e.contains("Ask the owner again")), "{r}");
        assert_eq!(starts(&a, "Planning"), None);
    }
}

/// Nor does an agent change the zone under its own question: it only reads while one is up, and the
/// meeting is made by the clock the question named.
#[test]
fn an_agent_changes_no_time_zone_while_its_question_is_up() {
    let mut a = in_new_york();
    let (now, rx) = agent(&mut a, "calendar.newMeeting", planning());
    assert!(now.is_none());
    let (zone, asked) = (a.session.zone_key(), a.asking.front().unwrap().what.clone());
    let (now, _) = agent(&mut a, "view.timeZone", json!({"zone": "Asia/Tokyo"}));
    assert_eq!(now.map(|v| v["ok"].clone()), Some(json!(false)));
    assert_eq!((a.session.zone_key(), a.asking.len()), (zone, 1));
    assert_eq!(a.asking.front().unwrap().what, asked);
    answer(&mut a, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true);
    assert_eq!(starts(&a, "Planning").as_deref(), Some("2026-10-16T09:00:00"));
}

/// A yes is checked and run by one zone, and the calendar follows the computer's again after it.
#[test]
fn the_calendar_still_follows_the_computer_after_a_yes() {
    let mut a = in_new_york();
    a.session.clock.zone = None;
    a.follow_zone();
    for (yes, title) in [(true, "Planning"), (false, "Review")] {
        let mut params = planning();
        params["title"] = json!(title);
        let (now, rx) = agent(&mut a, "calendar.newMeeting", params);
        assert!(now.is_none());
        answer(&mut a, yes);
        assert_eq!(rx.try_recv().unwrap()["ok"], yes);
        assert_eq!((starts(&a, title).is_some(), a.session.clock.zone), (yes, None));
    }
}

/// What each command that is asked about takes when its call doesn't name it: the word its question
/// has for it ([`named_things`]). `-`: it takes nothing of the kind, or is refused, as the reason says.
const TAKES: &[(&str, &str)] = &[
    ("compose.sign", "Audit lunch"),
    ("account.setAutomaticReplies", "qaccount@"),
    ("mail.sendAgain", "-"),
    ("mail.react", "-"),
    ("ui.downloadPictures", "Qmessage"),
    ("ui.alwaysDownloadPictures", "qsender@"),
    ("ui.unsubscribe", "qsender@"),
    ("ui.unsubscribeMany", "-"),
    ("mail.unsubscribe", "qsender@"),
    ("ui.retryPictures", "Qmessage"),
    ("ui.joinMeeting", "Qevent"),
    ("ui.reportProblem", "- what is reported is in the call"),
    ("mail.deletePermanently", "-"),
    ("mail.removeAttachment", "-"),
    ("folder.delete", "Old"),
    ("folder.empty", "Inbox"),
    ("mail.removeImportedDuplicates", "every folder"),
    ("people.delete", "Qcontact"),
    ("people.moveToFolder", "Qcontact"),
    ("tasks.delete", "Qtask"),
    ("category.remove", "- the category is in the call, and is taken off every account's mail"),
    ("compose.discard", "Audit lunch"),
    ("ui.closeWindow", "Qmessage"),
    ("account.add", "- makes an account"),
    ("account.graphSwitch", "qaccount@"),
    ("account.addSharedMailbox", "qaccount@"),
    ("account.removeSharedMailbox", "- found by its address, whichever account it was opened under"),
    ("account.setSenderAddresses", "qaccount@"),
    ("account.thinOffline", "every account"),
    ("ui.connectMicrosoft", "qaccount@"),
    ("ui.connectFavorites", "qaccount@"),
    ("ui.adminConsent", "qaccount@"),
    ("ui.signInAgain", "qaccount@"),
    ("ui.graphSwitch", "qaccount@"),
    ("ui.switchToGraph", "qaccount@"),
    ("ui.sync", "-"),
    ("calendar.openShared", "qaccount@"),
    ("calendar.removeShared", "- found by its address, whichever account it was opened under"),
    ("calendar.subscribe", "- makes a calendar"),
    ("calendar.moveToAccount", "from this computer"),
    ("ui.checkCalendar", "qaccount@"),
    ("calendar.forward", "Qevent"),
    ("calendar.propose", "Qevent"),
    ("calendar.delete", "Qevent"),
    ("calendar.paste", "in calendar \u{201c}Calendar\u{201d}"),
    ("people.meeting", "maya@lumen.example"),
    ("mail.dismissWarnings", "Qmessage"),
    ("sync.offline", "- the whole program"),
    ("rules.add", "- refused without conditions; with them it says the account: the rules' tests"),
    ("rules.list", "- lists every rule"),
    ("rules.run", "Inbox"),
    ("rules.fromMessage", "- refused without a folder; with one it says the sender: the rules' tests"),
    ("rules.keepOnServer", "qaccount@"),
    ("rules.edit", "qaccount@"),
    ("junk.blockSender", "qsender@"),
    ("junk.neverBlockSender", "qsender@"),
    ("junk.neverBlockDomain", "@example.org"),
    ("junk.add", "qaccount@"),
    ("junk.remove", "qaccount@"),
    ("junk.list", "qaccount@"),
    ("signature.set", "- an account only with `default`, which the engine's test has"),
    ("signature.defaults", "qaccount@"),
    ("signature.picture.add", "Qsignature"),
    ("signature.details", "Qsignature"),
    ("signature.html", "Qsignature"),
    ("signature.save", "Qsignature"),
    ("edit.undo", "Signatures"),
    ("edit.redo", "-"),
    ("ui.eventWindow", "Review"),
    ("mail.move", "-"),
    ("mail.copy", "-"),
    ("mail.delete", "-"),
    ("file.import", "-"),
    ("compose.close", "Audit lunch"),
    ("ui.dialog", "- without an account it is Add Account's own"),
    ("tasks.edit", "Qtask"),
    ("tasks.recurrence", "Qtask"),
    ("tasks.complete", "Qtask"),
    ("tasks.categorize", "Qtask"),
    ("tasks.new", "-"),
    ("tasks.fromMessage", "Qmessage"),
    ("category.rename", "- the category is in the call"),
    ("category.set", "-"),
    ("mail.categorize", "Qmessage"),
    ("people.categorize", "Qcontact"),
    ("mail.archive", "-"),
    ("mail.junk", "-"),
    ("mail.notJunk", "-"),
    ("mail.snooze", "-"),
    ("mail.unsnooze", "-"),
    ("mail.replyAndDelete", "-"),
    ("compose.saveDraft", "Audit lunch"),
    ("folder.move", "-"),
    ("folder.new", "qaccount@"),
    ("folder.rename", "Inbox"),
    ("mail.clearCategories", "Qmessage"),
    ("people.new", "-"),
    ("people.edit", "Qcontact"),
    ("calendar.new", "calendar \u{201c}Calendar\u{201d}"),
    ("calendar.newMeeting", "calendar \u{201c}Calendar\u{201d}"),
    ("calendar.categorize", "Qevent"),
    ("calendar.edit", "Qevent"),
    ("calendar.move", "Qevent"),
    ("calendar.respond", "Qevent"),
    ("calendar.importance", "Qevent"),
    ("calendar.responseOptions", "Qevent"),
    ("calendar.teamsMeeting", "Qevent"),
];

/// The things a call may leave out.
const THINGS: &[&str] =
    &["account", "event", "message", "id", "ids", "items", "calendar", "folder", "name", "window", "compose", "sender", "domain", "keep"];

/// Whether the command may take something its call doesn't name, by its documentation: it leaves out
/// what it is about, says what it takes then, or documents nothing.
fn takes_by_itself(doc: &str, selection: bool) -> bool {
    selection || doc.is_empty() || doc == "{}" || doc.contains("default: the ") || THINGS.iter().any(|k| doc.contains(&format!("\"{k}\"?")))
}

/// Everything that can be selected, open or first, named so that a question shows which it is.
fn named_things(a: &mut MailApp, i: &Ids) {
    let mb = &mut a.session.mailbox;
    mb.account_mut(i.account).unwrap().email = "qaccount@example.org".into();
    for m in [i.message, i.binned] {
        let m = mb.message_mut(m).unwrap();
        (m.subject, m.from.email) = ("Qmessage".into(), "qsender@example.org".into());
    }
    let c = mb.contact_mut(i.contact).unwrap();
    (c.first, c.last, c.display_name) = ("Qcontact".into(), String::new(), String::new());
    mb.task_mut(i.task).unwrap().title = "Qtask".into();
    mb.event_mut(i.event).unwrap().title = "Qevent".into();
}

/// To which side a question says a switch goes.
fn said_side(what: &str) -> Option<bool> {
    let says = |words: &[&str]| words.iter().any(|w| what.contains(w));
    match (says(&["switched on", "switch on", "put the category"]), says(&["switched off", "switch off", "turn Sign off", "take the category"])) {
        (on, off) if on != off => Some(on),
        _ => None,
    }
}

/// Every command that is asked about and that its documentation lets switch to the other side: its
/// question says which side that is, and once it is there, the other one.
#[test]
fn a_question_says_to_which_side_a_switch_goes() {
    let (mut wrong, mut seen) = (Vec::new(), BTreeSet::new());
    for (id, text, setup) in rows(&app()) {
        let mut a = app();
        let doc = a.session.registry.get(&id).map(|c| c.params).or_else(|| crate::UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| c.3)).unwrap();
        if !agent::switch::is(doc) || !seen.insert(id.clone()) {
            continue;
        }
        let i = ids(&a);
        for (command, p) in [("tasks.select", i.task), ("calendar.select", i.event)] {
            a.execute(command, json!({"id": p})).unwrap();
        }
        set_up(&mut a, setup, &i);
        let mut call = params(&text.replace("$folder", "1"), &i);
        call.as_object_mut().unwrap().remove("value");
        let (now, _rx) = agent(&mut a, &id, call.clone());
        let Some(asked) = a.asking.pop_front() else {
            wrong.push(format!("{id}: not asked, answered {now:?}"));
            continue;
        };
        let side = said_side(&asked.what);
        // As the command reads it: switched there, the other side is next. (Two that this copy and
        // the sample's calendar refuse are put there by hand.)
        let on = side == Some(true);
        call["value"] = json!(on);
        let set = match id.as_str() {
            "ui.updateInstall" => Ok(json!(a.ui.update_install = on)),
            "calendar.teamsMeeting" => Ok(json!(a.session.mailbox.event_mut(i.event).unwrap().online = on.then(Default::default))),
            _ => a.execute(&id, call.clone()),
        };
        call.as_object_mut().unwrap().remove("value");
        let _ = agent(&mut a, &id, call);
        let next = a.asking.pop_front().map(|q| q.what);
        // (Signing a message again, and taking a category off, need no yes.)
        let other =
            next.as_deref().and_then(said_side).or(matches!(id.as_str(), "compose.sign" | "mail.categorize" | "people.categorize").then_some(!on));
        if side.is_none() || set.is_err() || other != Some(!on) {
            wrong.push(format!("{id}: asked {:?}, set {set:?}, then {next:?}", asked.what));
        }
    }
    assert!(seen.len() > 20, "{seen:?}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The yes is for the side the question said, also when the owner has switched it there meanwhile.
#[test]
fn a_switch_goes_to_the_side_the_owner_was_asked_about() {
    for id in ["ui.downloadPicturesAutomatically", "ui.rememberSignIn", "calendar.deleteAnsweredRequests"] {
        let mut a = app();
        let (_, rx) = agent(&mut a, id, json!({}));
        let side = said_side(&a.asking.front().unwrap().what).unwrap();
        a.execute(id, json!({"value": side})).unwrap();
        answer(&mut a, true);
        assert_eq!(rx.try_recv().unwrap()["ok"], true, "{id}");
        let _ = agent(&mut a, id, json!({}));
        assert_eq!(said_side(&a.asking.front().unwrap().what), Some(!side), "{id}: it is where the owner said");
    }
}

/// One whose side nobody can tell, or whose `value` is no side, is not asked about.
#[test]
fn a_switch_without_a_side_is_refused() {
    for value in ["on", "false"] {
        let mut a = app();
        let (now, _rx) = agent(&mut a, "ui.keepPictures", json!({"value": value}));
        assert!(a.asking.is_empty());
        assert!(now.unwrap()["error"].as_str().unwrap().contains("needs a `value`"));
    }
}

/// Every command that is asked about, of the window and of the engine, run without what it is about:
/// its question names what it takes then. One added later fails until it is in [`TAKES`].
#[test]
fn a_question_names_what_its_command_takes_by_itself() {
    let listed: std::collections::BTreeMap<&str, &str> = TAKES.iter().copied().collect();
    assert_eq!(listed.len(), TAKES.len());
    let (mut wrong, mut seen) = (Vec::new(), BTreeSet::new());
    let mut a = app();
    for (id, text, setup) in rows(&a) {
        let doc = a.session.registry.get(&id).map(|c| (c.params, c.selection));
        let (doc, selection) = doc.or_else(|| crate::UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| (c.3, false))).unwrap();
        // (One that reads no `send` is asked about for the `send` of its row alone.)
        let only_read = id.starts_with("calendar.") && text == r#"{"send": true}"# && !doc.contains("\"send\"");
        if only_read || !takes_by_itself(doc, selection) || !seen.insert(id.clone()) {
            continue;
        }
        a = app();
        let i = ids(&a);
        for (command, p) in [("mail.select", i.message), ("people.select", i.contact), ("tasks.select", i.task), ("calendar.select", i.event)] {
            a.execute(command, json!({"id": p})).unwrap();
        }
        // (An account these take.)
        named_things(&mut a, &i);
        let microsoft = matches!(setup, Setup::None) && doc.contains("\"account\"?") && !id.starts_with("junk.");
        set_up(&mut a, if microsoft { Setup::Synced } else { setup }, &i);
        if matches!(id.as_str(), "account.graphSwitch" | "ui.graphSwitch" | "ui.switchToGraph") {
            a.session.mailbox.account_mut(i.account).unwrap().kind = mailcraft_model::AccountKind::Imap;
        }
        a.execute("signature.set", json!({"name": "Qsignature", "text": "Ada"})).unwrap();
        a.execute("signature.open", json!({"name": "Qsignature"})).unwrap();
        let mut call = params(&text.replace("$folder", "1"), &i);
        for key in THINGS {
            // (The address of what it makes isn't what it takes.)
            if doc.contains(&format!("\"{key}\"?")) || (*key == "id" && selection) {
                call.as_object_mut().unwrap().remove(*key);
            }
        }
        let (now, _rx) = agent(&mut a, &id, call);
        let what = a.asking.front().map(|q| q.what.clone());
        match (listed.get(id.as_str()), what) {
            (Some(name), Some(what)) if *name != "-" && what.contains(name) => {}
            (Some(&"-"), None) => {}
            (Some(reason), what) if reason.starts_with("- ") && !what.as_ref().is_some_and(|w| w.contains('Q')) => {}
            (said, what) => wrong.push(format!("{id}: TAKES says {said:?}, asked {what:?}, answered {now:?}")),
        }
    }
    let gone: Vec<&&str> = listed.keys().filter(|id| !seen.contains(**id)).collect();
    assert!(wrong.is_empty() && gone.is_empty(), "{gone:?}\n{}", wrong.join("\n"));
}

/// `v` with every whole number in it written another way.
fn rewritten(v: &Value, how: &dyn Fn(u64) -> Value) -> Value {
    match v {
        Value::Number(n) => n.as_u64().map_or_else(|| v.clone(), how),
        Value::Array(all) => all.iter().map(|x| rewritten(x, how)).collect(),
        Value::Object(all) => Value::Object(all.iter().map(|(k, x)| (k.clone(), rewritten(x, how))).collect()),
        _ => v.clone(),
    }
}

fn prepared(setup: Setup) -> (MailApp, Ids) {
    let mut a = app();
    let i = ids(&a);
    for (command, p) in [
        ("mail.select", json!({"id": i.message})),
        ("people.select", json!({"id": i.contact})),
        ("tasks.select", json!({"id": i.task})),
        ("calendar.select", json!({"id": i.event})),
    ] {
        a.execute(command, p).unwrap();
    }
    set_up(&mut a, setup, &i);
    (a, i)
}

/// The commands read `12.0` as 12: so does the gate, nested too, and its question is the same one. A number as
/// text, or null, names nothing that the gate didn't see: nothing is done with it unasked.
#[test]
fn a_number_is_judged_as_the_command_reads_it() {
    let question = |a: &MailApp| a.asking.front().map(|q| (q.id.clone(), q.class, q.what.clone(), q.params.clone()));
    let mut wrong = Vec::new();
    let all = rows(&app());
    for (id, text, setup) in all {
        let (mut plain, i) = prepared(setup);
        let made = plain.session.mailbox.folders.iter().find(|f| f.name == MADE).map_or(0, |f| f.id);
        assert!(made != 0 || !text.contains("$folder"), "{id}: its folder isn't there");
        let p = params(&text.replace("$folder", &made.to_string()), &i);
        agent(&mut plain, &id, p.clone());
        let (mut a, _) = prepared(setup);
        agent(&mut a, &id, rewritten(&p, &|n| json!(n as f64)));
        if question(&plain).is_none() || question(&a) != question(&plain) {
            wrong.push(format!("{id} with 12.0: {:?}, not {:?}", question(&a), question(&plain)));
        }
        let (plain, a) = (prepared(setup).0, prepared(setup).0);
        for allow in [Vec::new(), agent::Class::ALL.to_vec()] {
            let verdict = |a: &MailApp, p: &Value| format!("{:?}", agent::check(&a.session, &id, p, &allow));
            if verdict(&plain, &p) != verdict(&a, &rewritten(&p, &|n| json!(n as f64))) {
                wrong.push(format!("{id}: the engine's verdict"));
            }
        }
        for how in [&(|n: u64| json!(n.to_string())) as &dyn Fn(u64) -> Value, &|_| Value::Null] {
            let other = rewritten(&p, how);
            if other == p {
                continue;
            }
            let (mut a, _) = prepared(setup);
            let (now, _) = agent(&mut a, &id, other.clone());
            // (These then mean the folder in view, this computer's own list and its own contacts, which need no yes.)
            let here = |c: &mailcraft_model::Contact| c.origin.account == 0 && c.origin.id.is_empty() && a.session.mailbox.contact_changes.is_empty();
            let elsewhere = matches!(id.as_str(), "file.import" | "category.set" | "people.new")
                && (id != "people.new" || a.session.mailbox.contacts.values().filter(|c| c.name() == "Helpdesk").all(|c| here(c)))
                && a.session.mailbox.messages_in(i.outbox).count() == plain.session.mailbox.messages_in(i.outbox).count()
                && a.session.mailbox.categories.iter().any(|c| c.name == "Travel") == (id == "category.set");
            if !elsewhere && now.as_ref().is_some_and(|v| v["ok"] == true) {
                wrong.push(format!("{id} ran unasked with {other}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A folder that is null is none at all, to the command and to the gate: a new contact then goes where one goes
/// that names none, unasked on this computer, asked about where a server keeps it or other people read it.
#[test]
fn a_new_contact_for_a_null_folder_is_judged_as_one_that_names_none() {
    let asked = |setup, params: Value| {
        let (mut a, _) = prepared(setup);
        let (now, _) = agent(&mut a, "people.new", params);
        assert_eq!(now.is_none(), a.asking.len() == 1);
        a.asking.front().map(|q| (q.class, q.what.clone()))
    };
    for (setup, asks) in [(Setup::None, false), (Setup::Served, true)] {
        let none = asked(setup, json!({"displayName": "Helpdesk"}));
        assert_eq!(none.is_some(), asks);
        let null = asked(setup, json!({"displayName": "Helpdesk", "folder": null}));
        assert_eq!(null.map(|(class, _)| class), none.map(|(class, _)| class));
    }
}

/// A message the owner wrote in, named by `12.0`, isn't thrown away with its window unasked.
#[test]
fn a_message_named_by_a_decimal_is_asked_about_too() {
    let mut a = app();
    a.execute("mail.new", json!({"to": "alice@example.org", "subject": "The owner's", "window": true})).unwrap();
    a.execute("compose.set", json!({"body": "Written"})).unwrap();
    let id = a.session.all_composing().next().unwrap().id;
    a.session.composing_by_id_mut(id).unwrap().owner_changed = true;
    let (now, _) = agent(&mut a, "ui.closeWindow", json!({"compose": id as f64, "discard": true}));
    assert!(now.is_none() && a.asking.len() == 1, "{now:?}");
    assert!(a.session.composing_by_id(id).is_some());
}

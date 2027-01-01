// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account's calendar and contacts servers (CalDAV and CardDAV, #209, spec C4): the settings
//! ([`DavServer`], `Account::dav`) and the commands that set and clear them, and the host's side of
//! a synchronisation ([`super::dav_sync`]).
//!
//! The engine asks nothing of any server. `account.davSet` checks the settings as text, as
//! `account.edit` does an Exchange server's, and keeps them; nothing is sent until a host with
//! sockets is asked to look, which it does only for what these settings name. The password is
//! never a setting: the window holds it, per origin ([`DavServer::origins`]), and never lends one
//! origin's to another.
//!
//! A preview ([`Session::dav_enabled`]): on in the desktop app unless it is started with
//! `MAILCRAFT_DAV=0`, off everywhere else. What the owner changes is sent only where the owner said
//! so for the account, in the window and by no command ([`answer_sending`];
//! [`Session::sends_calendar_changes`], [`Session::sends_contact_changes`]). `MAILCRAFT_DAV=read` sends nothing for any.

use mailcraft_model::{Account, DavSaid, DavServer, Id};
use serde_json::{Value, json};

use super::{bad, fail};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("account.davSet", "Calendar and Contacts Server", "File › Info", set)
            .params(r#"{"id": number (an account), "calendarHomes"?: [string] (the https:// addresses of its CalDAV homes, at most 8), "contactHomes"?: [string] (its CardDAV homes), "username"?: string (the name that signs in; empty: the account's address), "trusted"?: string (the SHA-256 fingerprint of the one certificate trusted for these servers besides the system's), "separatePassword"?: bool (the password for them is not the account's own)} — keeps where the account's calendars and contacts are. Checked as text only: https, no user name in an address, not Microsoft's or Google's; nothing is sent. The password is never a setting: it is held per origin, and never borrowed from another. Another user name or certificate, or a home taken away, is another server: what was read from the old one is forgotten (of a home taken away, only what was in it). Refused while changes made here wait to be sent to what would be forgotten, unless "discard"?: true says they needn't be: what was changed in an appointment or contact is then kept on this computer. Whether changes made here are sent there is the owner's answer in the window, which no command gives: a server named here gets none until then. Can't be undone, and nothing before it can. Answers {"id", "origins": number, "changedServer": bool, "lost": [title] (events whose change still waited for what is forgotten, kept on this computer), "notDeleted": [title] (events deleted here, whole or on a day, that the server had not been told of and still has), "messages": [string] (what became of contact changes the server had not been told of, and each appointment, not in "lost", that is kept on this computer because its deletion was undone after it may have reached the server), "unanswered": [title] (meetings whose answer went to the server and wasn't seen there yet: it was given up), "unsent": [title] (meetings whose answer was given up before it went)}"#)
            .when(switched_on),
        CommandSpec::new("account.davOff", "Stop Using Calendar and Contacts Server", "File › Info", off)
            .params(r#"{"id": number (an account), "discard"?: bool} — forgets where the account's calendars and contacts server is and what was kept of its collections; nothing is sent and nothing is removed from the server. Refused while changes made here wait to be sent there, unless "discard" says they needn't be: what was changed in an appointment or contact is then kept on this computer. Can't be undone, and nothing before it can. Answers {"id", "off": bool (the account had one), "lost": [title] (events whose change still waited for it, kept on this computer), "notDeleted": [title] (events deleted here, whole or on a day, that it still has), "messages": [string] (what became of contact changes the server had not been told of, and each appointment, not in "lost", that is kept on this computer because its deletion was undone after it may have reached the server), "unanswered": [title] (meetings whose answer went to the server and wasn't seen there yet: it was given up), "unsent": [title] (meetings whose answer was given up before it went)}"#),
    ]
}

/// Why the feature is out of reach, when it is: the host didn't switch it on.
pub(super) fn switched_on(s: &Session) -> Option<&'static str> {
    if s.dav_enabled { None } else { Some("isn't switched on yet") }
}

/// Whether an account may have calendar and contacts servers of its own
/// ([`Account::may_have_dav`]). The window asks the same before it offers them.
pub fn may_have(a: &Account) -> bool {
    a.may_have_dav()
}

/// The list of addresses a command's `key` holds, over `before`, or an error naming it.
fn homes(v: &Value, key: &str, before: &[String]) -> Result<Vec<String>, CmdError> {
    match v.get(key) {
        None => Ok(before.to_vec()),
        Some(Value::Array(list)) => {
            if list.len() > DavServer::MAX_HOMES {
                return Err(bad(format!("`{key}` has at most {} addresses", DavServer::MAX_HOMES)));
            }
            let mut homes: Vec<String> = Vec::new();
            for entry in list {
                let Value::String(address) = entry else { return Err(bad(format!("`{key}` is a list of strings"))) };
                let address = address.trim().to_string();
                if !homes.contains(&address) {
                    homes.push(address);
                }
            }
            Ok(homes)
        }
        Some(_) => Err(bad(format!("`{key}` is a list of strings"))),
    }
}

/// The account's settings as `account.davSet` was asked to have them, beside those it has.
struct Asked {
    before: Option<DavServer>,
    server: DavServer,
    /// It is another server, or place on one.
    changed: bool,
    /// The collections that go from here with the old one.
    old_collections: Vec<String>,
}

/// How many changes made here still wait for what `account.davSet` asked as `v` would forget: the
/// window asks the owner about them first. (None for what the command refuses anyway.)
pub fn would_drop(s: &Session, v: &Value) -> usize {
    let Ok(asked) = asked_for(s, v) else { return 0 };
    let Some(id) = p::id(v, "id").filter(|_| asked.changed) else { return 0 };
    let (events, contacts) = super::dav_sync::waiting(s, id, Some(&asked.old_collections));
    events.saturating_add(contacts)
}

fn asked_for(s: &Session, v: &Value) -> Result<Asked, CmdError> {
    let id = p::req_id(v, "id")?;
    let account = s.mailbox.account(id).ok_or_else(|| failed!("no account with id {id}", id))?;
    if !may_have(account) {
        return Err(fail(
            "this account has no calendar and contacts server of its own: a Microsoft account keeps its calendars through Microsoft, and a shared mailbox follows its owner's",
        ));
    }
    let before = account.dav.clone();
    let mut server = before.clone().unwrap_or_default();
    server.calendar_homes = homes(v, "calendarHomes", &server.calendar_homes)?;
    server.contact_homes = homes(v, "contactHomes", &server.contact_homes)?;
    for (key, field) in [("username", &mut server.username), ("trusted", &mut server.trusted)] {
        match v.get(key) {
            None => {}
            Some(Value::String(text)) => *field = text.trim().to_string(),
            Some(_) => return Err(bad(format!("`{key}` is a string"))),
        }
    }
    match v.get("separatePassword") {
        None => {}
        Some(Value::Bool(separate)) => server.separate_password = *separate,
        Some(_) => return Err(bad("`separatePassword` is true or false")),
    }
    // (An Exchange server account's mail password never goes to these servers: they always have
    // their own, whatever was asked, #1971; nor does a token, a JMAP account's bearer one, #1014,
    // or an OAuth sign-in's, #2408.)
    if account.mail_secret_never_to_dav() {
        server.separate_password = true;
    }
    if let Some((setting, why)) = server.problem() {
        let name = match setting {
            "homes" => "`calendarHomes` and `contactHomes`",
            "username" => "`username`",
            _ => "`trusted`",
        };
        return Err(bad(format!("{name} {why}")));
    }
    // Another server is another place: what the old one said of its collections is not the new
    // one's. (A change of the password flag alone is no other server.)
    let changed = before.as_ref().is_some_and(|was| was.is_another_server(&server));
    let mut old_collections = before.as_ref().map(|was| was.left_by(&server)).unwrap_or_default();
    if let Some(was) = &before {
        let books = super::dav_contacts::books_here(&s.mailbox, id);
        old_collections.extend(books.into_iter().filter(|href| was.leaves(&server, href, true)));
        let calendars = super::dav_sync::calendars_here(&s.mailbox, id);
        old_collections.extend(calendars.into_iter().filter(|href| was.leaves(&server, href, false)));
    }
    server.collections.retain(|c| !old_collections.contains(&c.href));
    Ok(Asked { before, server, changed, old_collections })
}

fn set(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::req_id(v, "id")?;
    let Asked { before, mut server, changed, old_collections } = asked_for(s, v)?;
    if changed {
        refuse_waiting(s, id, Some(&old_collections), v)?;
    }
    // What the owner said of sending changes was for the servers there were: one in their place, or
    // one more beside them, gets nothing until the owner says so ([`answer_sending`]).
    // Nor does an answer about calendars go for contacts, or the other way round.
    let answers = |contacts: bool| before.as_ref().is_some_and(|was| was.answers_for(&server, contacts));
    let (calendars, contacts) = (answers(false), answers(true));
    server.send_calendars = server.send_calendars.filter(|_| calendars);
    server.send_contacts = server.send_contacts.filter(|_| contacts);
    server.no_answer_without_a_home();
    if changed {
        server.own = Default::default();
    }
    let origins = server.origins().len();
    let unsent = super::dav_contacts::unsent(&s.mailbox, id, &old_collections);
    let (unsent_answers, unanswered) = super::dav_answers::unsettled(&s.mailbox, id, &old_collections);
    s.mailbox.account_mut(id)?.dav = Some(server);
    let ended = if changed { super::dav_sync::forget_account(s, id, &old_collections) } else { Default::default() };
    super::dav_contacts::rights_follow(s, id);
    s.dirty = true;
    let mut messages = ended.messages;
    messages.extend(super::dav_contacts::unsent_lines(&s.mailbox, &unsent));
    Ok(
        json!({"id": id, "origins": origins, "changedServer": changed, "lost": ended.kept, "notDeleted": ended.dropped, "messages": messages, "unanswered": unanswered, "unsent": unsent_answers}),
    )
}

/// Refuses to forget what changes made here still wait for (the collections `of`; none: all the
/// account's), unless the caller says they may go.
fn refuse_waiting(s: &Session, id: Id, of: Option<&[String]>, v: &Value) -> Result<(), CmdError> {
    let (events, contacts) = super::dav_sync::waiting(s, id, of);
    let n = events.saturating_add(contacts);
    if n == 0 || p::opt_bool(v, "discard")?.unwrap_or(false) {
        return Ok(());
    }
    Err(failed!(
        "Changes made here still wait to be sent to these servers ({n}): send them first, or say \"discard\": true to stop without sending them.",
        n
    ))
}

/// The owner's answer to whether what is changed here in the account's calendars, and in its
/// address books, is sent to their servers from now on; `None` leaves that one as it was. No
/// command gives it: a host takes it from the owner's own hand alone, never from a script or an
/// agent. Off, they can only be read here; what waits stays, and goes should it be turned on again, but
/// for answers to meetings: those end with it, and their titles are answered. (Kept through an undo:
/// [`crate::undo`].)
pub fn answer_sending(s: &mut Session, id: Id, calendars: Option<bool>, contacts: Option<bool>) -> Result<Vec<String>, CmdError> {
    // (An answer that waits without a yes was given under another one, or came in a file: a new yes
    // isn't for it, and the question before it doesn't name it.)
    let mut ended = super::dav_answers::without_yes(s, id);
    let account = s.mailbox.account_mut(id).map_err(|_| failed!("no account with id {id}", id))?;
    let dav = account.dav.as_mut().ok_or_else(|| fail("this account has no calendar and contacts server"))?;
    let was = (dav.send_calendars, dav.send_contacts);
    (dav.send_calendars, dav.send_contacts) = (calendars.or(was.0), contacts.or(was.1));
    dav.no_answer_without_a_home();
    if (dav.send_calendars, dav.send_contacts) != was {
        super::dav_contacts::rights_follow(s, id);
        s.dirty = true;
        // (Whether the server tells organizers answers is asked only with a yes: now, not in an hour.)
        s.dav_listed.remove(&id);
        s.mailbox_changed();
    }
    ended.extend(super::dav_answers::without_yes(s, id));
    Ok(ended)
}

/// The most accounts, lines of each and characters of a line kept of what the owner was told.
const SAID: (usize, usize, usize) = (50, 60, 1_000);

/// Keeps `lines` with the mailbox, after those kept before for the account (the oldest go first),
/// until [`forget_said`]: the owner may close MailCraft before reading them.
pub fn keep_said(s: &mut Session, account: Id, lines: &[String]) {
    let kept = &mut s.mailbox.dav_said;
    let at = kept.iter().position(|said| said.account == account).unwrap_or_else(|| {
        kept.push(DavSaid { account, ..Default::default() });
        kept.len().saturating_sub(1)
    });
    if let Some(said) = kept.get_mut(at) {
        said.lines.extend(lines.iter().map(|line| line.chars().take(SAID.2).collect::<String>()));
        said.lines.drain(..said.lines.len().saturating_sub(SAID.1));
    }
    kept.drain(..kept.len().saturating_sub(SAID.0));
    s.mailbox_changed();
}

/// What is kept of each account, bounded whatever the file holds.
pub fn said_before(s: &Session) -> Vec<(Id, Vec<String>)> {
    let line = |line: &String| line.chars().take(SAID.2).collect::<String>();
    let of = |said: &DavSaid| (said.account, said.lines.iter().take(SAID.1).map(line).collect());
    s.mailbox.dav_said.iter().filter(|said| s.mailbox.account(said.account).is_some()).take(SAID.0).map(of).collect()
}

/// The owner cleared them.
pub fn forget_said(s: &mut Session) {
    if !s.mailbox.dav_said.is_empty() {
        s.mailbox.dav_said.clear();
        s.mailbox_changed();
    }
}

fn off(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::req_id(v, "id")?;
    refuse_waiting(s, id, None, v)?;
    let books = super::dav_contacts::books_here(&s.mailbox, id);
    let calendars = super::dav_sync::calendars_here(&s.mailbox, id);
    let account = s.mailbox.account_mut(id).map_err(|_| failed!("no account with id {id}", id))?;
    let old = account.dav.take();
    let had = old.is_some();
    let mut ended = super::dav_sync::Ended::default();
    let mut messages = Vec::new();
    let (mut unsent_answers, mut unanswered) = (Vec::new(), Vec::new());
    if let Some(old) = old {
        let collections: Vec<String> = old.collections.iter().map(|c| c.href.clone()).chain(books).chain(calendars).collect();
        let unsent = super::dav_contacts::unsent(&s.mailbox, id, &collections);
        (unsent_answers, unanswered) = super::dav_answers::unsettled(&s.mailbox, id, &collections);
        ended = super::dav_sync::forget_account(s, id, &collections);
        messages = std::mem::take(&mut ended.messages);
        messages.extend(super::dav_contacts::unsent_lines(&s.mailbox, &unsent));
        s.dirty = true;
    }
    Ok(
        json!({"id": id, "off": had, "lost": ended.kept, "notDeleted": ended.dropped, "messages": messages, "unanswered": unanswered, "unsent": unsent_answers}),
    )
}

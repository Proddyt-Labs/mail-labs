// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox kept in step through Exchange Web Services: what a run is asked to do and what it
//! brings back (#252).
//!
//! **Shapes only for now**: nothing speaks the protocol yet, and a run that is asked for answers
//! that it is not built. The shapes are here so that the pieces can be built against them one at a
//! time, as an account's kind and settings ([`crate::AccountKind::Exchange`],
//! [`crate::EwsServer`]) are.
//!
//! The counterpart of [`JmapMailRequest`](super::JmapMailRequest) and
//! [`GraphMailRequest`](super::GraphMailRequest), beside them rather than bent into them. Plain
//! data: the engine builds an [`EwsMailRequest`] and takes in an [`EwsMailResult`] (both pure), and
//! a host with sockets does the talking in between, usually as a task that hands the answer over in
//! pieces. An Exchange server account's folders and messages are known to its server by the ids it
//! hands out ([`crate::AccountKind::server_ids`]); what carries no Graph meaning is used again
//! instead of being copied: [`FolderChange`], [`MessageChange`], [`DraftUp`], [`SendUp`],
//! [`PlaceUp`], [`GraphFolder`], [`GraphMessage`], [`GraphProgress`] and, for messages fetched
//! whole, what that brings ([`GraphFetchResult`](super::GraphFetchResult)).
//!
//! **Sync state.** Where Graph and JMAP continue a folder from a link or a window, Exchange
//! continues from the **sync state** the server gave at the end of the last read
//! (`SyncFolderHierarchy`, `SyncFolderItems`): an opaque string. It is kept in the mailbox file,
//! with what it brought, in one step: the account's is [`crate::EwsServer::hierarchy`], a folder's
//! is [`crate::ServerFolder::sync_state`]. An answer carries them in
//! [`EwsMailResult::hierarchy`] and, one to each page, [`EwsMessagePage::state`], and taking a piece in puts a state
//! and the folders and messages it brought in together, like Graph's links; `link` and
//! `caught_up` of Graph's [`MessagePage`](super::MessagePage) are never used for Exchange, which
//! has pages of its own ([`EwsMessagePage`]). A state the server no longer knows
//! (`ErrorInvalidSyncStateData`) is not sent again: the host reads afresh and says so
//! (`afresh`), and what the fresh read doesn't have is removed when it ends.
//!
//! **Folders** come as deltas (`SyncFolderHierarchy` returns created, updated and deleted
//! folders), not as a complete listing: [`EwsFolderDeltas`], keyed by the folders' opaque ids.
//!
//! **Server ids.** An Exchange item is named by an `Id` and a `ChangeKey`, and the change key
//! changes with every edit. A message is matched by its `Id` alone (`id` of
//! [`ServerMessage`](super::ServerMessage)), so that an edit made elsewhere is the same message; the
//! change key is kept apart (`change_key` of the same, where a later step's changes up read it).
//! A folder's `id` ([`GraphFolder`]) is its `Id`. Both are opaque: only `mailcraft-ews` knows what
//! they are made of, and nothing else relies on their shape. Each is at most [`MAX_EWS_ID`]
//! bytes, with no control character.
//!
//! No type shows the server's address, the user name, the account's address, a sync state or a
//! message in debug output: counts only. The password that opens the server is handed to the host
//! beside the request and is in neither.

use serde::{Deserialize, Serialize};

use super::{
    DraftDone, DraftUp, FolderChange, FolderChangeDone, GraphFolder, GraphMessage, GraphProgress, MAX_LISTED_FOLDERS, MAX_THREAD_ASKS, MessageChange,
    MessageChangeDone, PlaceDone, PlaceUp, ReadState, SendDone, SendUp, ThreadOf, Timings, is_false,
};
use crate::Id;
use crate::contact_sync::{ContactsUpload, ContactsUploaded};
use crate::remote::{CalendarsDownload, ContactsDownload, EventsUpload, EventsUploaded};

/// Longest server id of a folder or an item, in bytes ([`crate::AccountKind::Exchange`]'s ids hold
/// an id and a change key in one opaque string).
pub const MAX_EWS_ID: usize = 1024;

/// Most messages one page of an answer holds.
pub const MAX_EWS_PAGE_MESSAGES: usize = 2000;

/// Most pages one piece of an answer holds.
pub const MAX_EWS_PAGES: usize = 10_000;

/// Most problems one piece of an answer reports, and the longest, in characters.
pub const MAX_EWS_ERRORS: usize = 100;
pub const MAX_EWS_ERROR: usize = 1000;

/// Most folders whose sync state a request or an answer carries.
pub const MAX_EWS_STATES: usize = 10_000;

/// Longest sync state, in bytes, that is kept or handed back. The server's own grow with the
/// folder (a compressed record of the items it has told of, some tens of kilobytes for a large
/// folder), so the limit is a megabyte; a longer one is not one, and the folder is read afresh.
pub const MAX_EWS_STATE: usize = 1 << 20;

/// Most sync-state bytes one piece of an answer carries in all.
pub const MAX_EWS_STATE_BYTES: usize = 32 << 20;

/// Which folders a run reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EwsScope {
    /// The Inbox and the folders named (the server ids of those on screen): the cheap run that
    /// keeps what the owner is looking at fresh.
    Light {
        #[serde(default)]
        also: Vec<String>,
    },
    /// Every folder of the account.
    #[default]
    All,
}

impl EwsScope {
    /// A word for it that names no folder.
    fn describe(&self) -> String {
        match self {
            EwsScope::All => "all".into(),
            EwsScope::Light { also } => format!("light+{}", also.len()),
        }
    }
}

/// Where a folder's mail goes on from: the sync state the server gave at the end of the last read
/// of the folder (`SyncFolderItems`), by the folder's server id ([`crate::ServerFolder::sync_state`]).
/// In an answer, the state to keep now, taken in together with the page that brought it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsFolderState {
    /// The folder's server id.
    pub folder: String,
    /// The sync state: opaque.
    pub state: String,
}

/// Where one calendar of an Exchange server account was read up to (#2594): the server's sync
/// state of its items once it was read, and the stretch it was read for. While the server says
/// nothing in it changed since, and the stretch asked for lies within it and starts less than a
/// day later, it isn't read again.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsCalendarState {
    /// The calendar, as its download names it (empty: the account's main one).
    pub calendar: String,
    /// The sync state: opaque.
    pub state: String,
    /// The stretch it was read for (Unix seconds, UTC).
    pub from: i64,
    pub to: i64,
}

impl std::fmt::Debug for EwsCalendarState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsCalendarState").field("from", &self.from).field("to", &self.to).finish()
    }
}

impl EwsCalendarState {
    /// Whether a calendar read for this stretch may stand for a read of `from..to` now: that
    /// stretch lies within this one (a day further on was never read, #3027 review), and starts
    /// less than a day after it (the stretch a Send/Receive reads moves a day at a time).
    pub fn covers(&self, from: i64, to: i64) -> bool {
        const DAY: i64 = 86_400;
        from >= self.from && from.saturating_sub(self.from) < DAY && to <= self.to
    }
}

/// Where an Exchange server run reads its calendar and address books ([`EwsMailRequest::directory`]).
///
/// The calendar is read for a stretch of time; the contacts are read whole. What was changed here
/// goes up first, as mail does, and what the server says of each change comes back in
/// [`EwsDirectoryResult`].
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsDirectoryRequest {
    /// The account whose directory it is.
    pub account: Id,
    /// The account's address, as a run's is.
    pub email: String,
    /// The name the account's owner goes by: the organizer's name on an appointment made there.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The address of the Exchange Web Services endpoint. Never logged.
    pub url: String,
    /// The name the password is sent with; empty means `email`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// The mailbox the folders are in, when it is not the account's own (a shared mailbox opened
    /// under this account). Empty for the account's own mailbox.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mailbox: String,
    /// The fingerprint of the one certificate the owner trusts; empty when none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trusted: String,
    /// The series the mailbox has in each calendar and expects in the stretch: one the read
    /// doesn't bring is asked about by name, and goes here when the server has no such item.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub series: Vec<crate::remote::CalendarAsk>,
    /// Read the account's calendars: their lists and the events in the stretch.
    #[serde(skip_serializing_if = "is_false")]
    pub calendars: bool,
    /// Read the account's address books: every contacts folder and the contacts in it, whole.
    #[serde(skip_serializing_if = "is_false")]
    pub contacts: bool,
    /// The stretch of the calendar to read (Unix seconds, UTC): from, and up to.
    #[serde(skip_serializing_if = "is_zero")]
    pub from: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub to: i64,
    /// The calendar changes made here, first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<EventsUpload>,
    /// The contact changes made here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_changes: Option<ContactsUpload>,
    /// The contacts the mailbox holds in each of the account's own books, by the id the run
    /// names the book under (empty: the main one): a listing of several pages asks about a
    /// contact it steps over before it lets the merge remove the copy. None: the caller
    /// doesn't say, and a listing of several pages then takes nothing for gone (#1270 review).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_held: Option<Vec<BookHeld>>,
    /// Nobody is waiting: it gets the share of requests background work has.
    #[serde(skip_serializing_if = "is_false")]
    pub background: bool,
    /// When the run started here (Unix seconds, this computer's clock): every contacts list it
    /// reads says so ([`crate::remote::ContactsDownload::read_at`]), which is how a lost answer
    /// to a new contact is found again, and every calendar
    /// ([`crate::remote::EventsDownload::read_at`]).
    #[serde(skip_serializing_if = "is_zero")]
    pub read_at: i64,
    /// The number of this request, counted up through a session, which its answer says again
    /// ([`EwsDirectoryResult::turn`]): it tells which of two was asked for later, whatever the
    /// clock did meanwhile.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub turn: u64,
    /// Where each calendar was read up to by the last run that read it (#2594): one the server
    /// says nothing changed in since isn't read again ([`EwsCalendarState::covers`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calendar_states: Vec<EwsCalendarState>,
    /// Where each contacts folder was read up to (its [`crate::contact_sync::ContactFolder::delta`],
    /// the folder named as its download names it: empty for the main one): one the server says
    /// nothing changed in since isn't read again (#2594).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contact_states: Vec<EwsFolderState>,
    /// Where the server was when it was last asked about each calendar and each contacts folder
    /// (named as `calendar_states` and `contact_states` name them): one that isn't in those is
    /// read whatever changed in it, and where it is at now is asked from here, not by going
    /// through everything in it from the start. Nothing is said of what was read (#3027 review).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calendar_places: Vec<EwsFolderState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contact_places: Vec<EwsFolderState>,
}

/// The contacts the mailbox holds in one of the account's own address books, as the engine says
/// them to a directory run ([`EwsDirectoryRequest::contact_held`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BookHeld {
    /// The book as the run names it: empty for the account's main one.
    pub book: String,
    /// The ids of the contacts the mailbox holds there.
    pub ids: Vec<String>,
    /// How many by-id confirmation windows this book has spent: the engine steps it with every
    /// read of this book alone, so the window slides along the book's cached contacts whatever
    /// other reads run between two of its own (#1270 review round 37).
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub cursor: u64,
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

/// What an Exchange server run brought for its calendar and address books.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsDirectoryResult {
    pub account: Id,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The user name the run signed in as (empty: not said).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// Which request it answers ([`EwsDirectoryRequest::turn`]); 0 when not said. Of an address
    /// book nothing is taken in after what a later request brought of it (CodeRabbit on #3093).
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub turn: u64,
    /// The account's calendars, when they were listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calendars: Option<CalendarsDownload>,
    /// The events of each calendar read: the main one (no calendar name), then the others.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<crate::remote::EventsDownload>,
    /// The contacts of each contacts folder read: one list per folder, each saying what it is
    /// and whose it is ([`crate::remote::ContactsDownload::folder`]); empty when not read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contacts: Vec<ContactsDownload>,
    /// The account's address books as the server listed them, whole: set when the folder listing
    /// was complete, naming every book by its id (empty id: the main one). A book the mailbox
    /// keeps that isn't here is gone from the server; empty when the folders weren't listed whole.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contact_listed: Vec<crate::sync::JmapContactPlace>,
    /// What became of the calendar changes sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploaded: Option<EventsUploaded>,
    /// What became of the contact changes sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contacts_uploaded: Option<ContactsUploaded>,
    /// Problems worth telling the owner; empty when all went well.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// The server said it was busy and to stay away this many seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busy_for: Option<u32>,
    /// The server turned the password down (a 401).
    #[serde(skip_serializing_if = "is_false")]
    pub auth_refused: bool,
    /// A certificate the system doesn't trust and the account doesn't either.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub untrusted: String,
    /// How the run signed in, `basic` or `ntlm`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub signed_in_with: String,
    /// Where each calendar it read, or found unchanged, is read up to now (#2594).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calendar_states: Vec<EwsCalendarState>,
    /// Where each calendar found unchanged was asked from (its [`EwsDirectoryRequest::calendar_states`]
    /// entry, as it was asked with): what the server said of it is taken in only while that is still
    /// where the calendar is read up to here (#3027 review).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calendars_unchanged_since: Vec<EwsCalendarState>,
    /// Where each contacts folder found unchanged was asked from (its
    /// [`EwsDirectoryRequest::contact_states`], the folder named as its download names it): what
    /// the server said of it is taken in only while the folder is still at that position
    /// (#3027 review).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contacts_unchanged_since: Vec<EwsFolderState>,
    /// Where the server is now with each calendar and contacts folder asked about, for the next
    /// request ([`EwsDirectoryRequest::calendar_places`], [`EwsDirectoryRequest::contact_places`]);
    /// an empty state for one it wouldn't answer for from where it was asked.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calendar_places: Vec<EwsFolderState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contact_places: Vec<EwsFolderState>,
}

impl EwsDirectoryResult {
    /// Whether this answer is within what is taken in, or why not.
    pub fn check(&self) -> Result<(), &'static str> {
        const TOO_MANY: &str = "has more in it than is taken in";
        // (Counted in characters, as a mail run's are, #2416.)
        let too_long = |name: &str| name.chars().take(crate::EwsServer::MAX_USERNAME + 1).count() > crate::EwsServer::MAX_USERNAME;
        if too_long(&self.email) || too_long(&self.username) || self.url.len() > crate::EwsServer::MAX_URL {
            return Err("names an account or a server that is too long");
        }
        if self.errors.len() > MAX_EWS_ERRORS || self.errors.iter().any(|e| e.chars().take(MAX_EWS_ERROR + 1).count() > MAX_EWS_ERROR) {
            return Err("has a problem told at too great a length");
        }
        if crate::EwsServer::check_fingerprint(&self.untrusted).is_err() {
            return Err("has a certificate fingerprint that can't be one");
        }
        if !matches!(self.signed_in_with.as_str(), "" | "basic" | "ntlm") {
            return Err("has a way of signing in that MailCraft doesn't speak");
        }
        // The caps for calendars and contacts folders hold for one account: a run reads the
        // account's own folders, and two accounts in one mailbox each bring their own — a
        // combined count over all of them would turn away what every single account is within.
        let mut calendars = std::collections::HashMap::<Id, usize>::new();
        for download in &self.events {
            bump(&mut calendars, download.account);
        }
        if calendars.values().any(|n| *n > crate::remote::MAX_REMOTE_CALENDARS) {
            return Err(TOO_MANY);
        }
        let mut folders = std::collections::HashMap::<Id, usize>::new();
        for download in &self.contacts {
            bump(&mut folders, download.account);
        }
        if folders.values().any(|n| *n > crate::contact_sync::MAX_CONTACT_FOLDERS) {
            return Err(TOO_MANY);
        }
        for states in [&self.calendar_states, &self.calendars_unchanged_since] {
            if states.len() > crate::remote::MAX_REMOTE_CALENDARS
                || states.iter().any(|c| c.calendar.len() > MAX_EWS_ID || c.state.is_empty() || !state_ok(&c.state))
            {
                return Err(TOO_MANY);
            }
        }
        if self.contacts_unchanged_since.len() > crate::contact_sync::MAX_CONTACT_FOLDERS
            || self.contacts_unchanged_since.iter().any(|c| c.folder.len() > MAX_EWS_ID || c.state.is_empty() || !state_ok(&c.state))
        {
            return Err(TOO_MANY);
        }
        for (places, most) in
            [(&self.calendar_places, crate::remote::MAX_REMOTE_CALENDARS), (&self.contact_places, crate::contact_sync::MAX_CONTACT_FOLDERS)]
        {
            if places.len() > most || places.iter().any(|c| c.folder.len() > MAX_EWS_ID || !state_ok(&c.state)) {
                return Err(TOO_MANY);
            }
        }
        // (One run reads one owner's books, and no more of them than a folder listing may hold.)
        if self.contact_listed.len() > 1 || self.contact_listed.iter().any(|p| p.books.len() > crate::contact_sync::MAX_CONTACT_FOLDERS) {
            return Err(TOO_MANY);
        }
        // (A calendar or contacts folder with more items than are taken is taken as far as they
        // go, and not as whole, by the merge: never refused here with what became of the changes
        // sent.)
        Ok(())
    }

    /// Nothing went wrong in this part of the run.
    pub fn whole(&self) -> bool {
        self.errors.is_empty() && !self.auth_refused && self.busy_for.is_none() && self.untrusted.is_empty()
    }
}

/// One more folder of `account` in a running count. A map rather than a scanned list: the count
/// runs over every list of an answer, and a hostile answer may spread its lists over many
/// accounts — scanning the accounts for each one would cost the square of their number.
fn bump(counts: &mut std::collections::HashMap<Id, usize>, account: Id) {
    let n = counts.entry(account).or_default();
    *n = n.saturating_add(1);
}

impl std::fmt::Debug for EwsDirectoryRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsDirectoryRequest")
            .field("account", &self.account)
            .field("calendars", &self.calendars)
            .field("contacts", &self.contacts)
            .field("changes", &self.changes.as_ref().map(|upload| upload.ops.len()))
            .field("contact_changes", &self.contact_changes.as_ref().map(|upload| upload.ops.len()))
            .field("contact_held", &self.contact_held.as_ref().map(|books| books.iter().map(|b| b.ids.len()).sum::<usize>()))
            .field("background", &self.background)
            .finish()
    }
}

impl std::fmt::Debug for EwsDirectoryResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsDirectoryResult")
            .field("account", &self.account)
            .field("calendars", &self.calendars.as_ref().map(|list| list.calendars.len()))
            .field("events", &self.events.len())
            .field("contacts", &self.contacts.iter().map(|list| list.contacts.len()).sum::<usize>())
            .field("uploaded", &self.uploaded.as_ref().map(|upload| upload.outcomes.len()))
            .field("contacts_uploaded", &self.contacts_uploaded.as_ref().map(|upload| upload.outcomes.len()))
            .field("errors", &self.errors.len())
            .field("busy_for", &self.busy_for)
            .field("auth_refused", &self.auth_refused)
            .field("untrusted", &!self.untrusted.is_empty())
            .finish()
    }
}

/// What a run for a [`crate::AccountKind::Exchange`] account is asked to do: the changes made here
/// go up, what waits in the Outbox is sent, the server's folders are listed if they should be, and
/// the folders in `scope` are read from their sync states.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsMailRequest {
    pub account: Id,
    /// The account's address: what the answer is checked against, and the mailbox whose requests
    /// are counted together.
    pub email: String,
    /// The address of the Exchange Web Services endpoint ([`crate::EwsServer::url`]). Never logged.
    pub url: String,
    /// The name the password is sent with ([`crate::EwsServer::username`]); empty means `email`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// The fingerprint of the one certificate the owner trusts for this account besides the
    /// system's ([`crate::EwsServer::trusted`]); empty when none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trusted: String,
    /// Read the server's folder hierarchy in this run (`SyncFolderHierarchy` from `hierarchy`): the
    /// first run, a run that reads every folder, and the run after one that brought no folders.
    #[serde(skip_serializing_if = "is_false")]
    pub list_folders: bool,
    /// Where the folder hierarchy goes on from ([`crate::EwsServer::hierarchy`]); empty reads it
    /// from its start.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hierarchy: String,
    /// Which folders are read.
    pub scope: EwsScope,
    /// The folder on screen when the run was asked for (its server id; empty for none): in a run
    /// of every folder it is read right after the Inbox, as the folder the owner is looking at
    /// comes first. A host may say a later one while the run is under way.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub on_screen: String,
    /// Where each folder's mail goes on from; a folder that isn't here is read from its start.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<EwsFolderState>,
    /// The changes of folders made here, first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FolderChange>,
    /// The changes of messages made here, after the folder changes and before the folders are read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<MessageChange>,
    /// The drafts saved here that the server hasn't all of.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<DraftUp>,
    /// What waits in the Outbox, sent after the drafts.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sends: Vec<SendUp>,
    /// The markers whose clear copies are looked for in Drafts and moved to Deleted Items, as for
    /// a Microsoft account ([`crate::sync::GraphMailRequest::clear_copies`], #30 part 7).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clear_copies: Vec<String>,
    /// Messages to make in its folders, moved or copied here from another mailbox of the same
    /// owner's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<PlaceUp>,
    /// The Inbox pass: the run is only the Inbox's changes from its sync state, and nothing else.
    #[serde(skip_serializing_if = "is_false")]
    pub inbox_pass: bool,
    /// A full sweep: every folder is read, none is passed over for having the same counts as
    /// before.
    #[serde(skip_serializing_if = "is_false")]
    pub full: bool,
    /// Nobody is waiting for this run: it gets the share of requests background work has.
    #[serde(skip_serializing_if = "is_false")]
    pub background: bool,
    /// The calendars and address books to keep in step after the mail: none in a light run or an
    /// Inbox pass, and none when the account has no such work waiting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<Box<EwsDirectoryRequest>>,
    /// Only what was done here goes up (changes, drafts, what waits in the Outbox): nothing is read
    /// afterwards. A run of this kind goes beside a long read of another account's mail, so that
    /// a message deleted or sent meanwhile doesn't wait for it.
    #[serde(skip_serializing_if = "is_false")]
    pub push_only: bool,
    /// Messages listed before their conversation ids were asked for, by server id: the server is
    /// asked for those ids after the rest of the run, at most [`MAX_THREAD_ASKS`] (#795).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<String>,
    /// Ask for the signature the server keeps for the owner (Outlook on the web's, #484), after
    /// the rest of the run. Asked with a run that lists the folders, never in the Inbox pass.
    #[serde(skip_serializing_if = "is_false")]
    pub signature: bool,
    /// The run is of an online archive (#1818): its folders are those under the archive's top of
    /// the mail, and `account` is the archive's; the address, the user name and the certificate
    /// are its owner's ([`crate::Account::archive_of`]).
    #[serde(skip_serializing_if = "is_false")]
    pub archive: bool,
    /// Ask the server, after the rest of the run, whether the mailbox has an online archive
    /// ([`EwsMailResult::archive`]). Only in a run of the mailbox itself.
    #[serde(skip_serializing_if = "is_false")]
    pub probe_archive: bool,
    /// [`crate::EwsServer::archive_asked`] when the run was asked for: said back with the answer
    /// ([`EwsMailResult::archive_asked`]).
    #[serde(skip_serializing_if = "super::is_zero")]
    pub archive_asked: u32,
}

/// What asking the server about an online archive found (#1818).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveSeen {
    /// Nothing could be said (the server couldn't be reached, was busy, answered with nothing
    /// that is an answer): what was known before stays.
    #[default]
    Unknown,
    /// The mailbox has an online archive.
    Present,
    /// The server says it has none.
    Absent,
}

/// The signature an Exchange server keeps for its owner (Outlook on the web's options, #484): the
/// HTML one and the plain one, and whether the server adds it to new messages and to replies.
/// Hostile input: it is held to [`MAX_SIGNATURE_HTML`] and [`MAX_SIGNATURE_TEXT`] and then shown
/// through the same reader as any other signature (nothing in it runs).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsSignature {
    /// The HTML signature; empty for none.
    pub html: String,
    /// The plain-text signature; empty for none.
    pub text: String,
    /// The server adds it to new messages.
    pub on_new: bool,
    /// The server adds it to replies and forwards.
    pub on_reply: bool,
}

/// Longest HTML signature taken from a server, in bytes (a signature of the owner's own is held
/// to the same size).
pub const MAX_SIGNATURE_HTML: usize = 64 * 1024;
/// Longest plain-text signature taken from a server, in characters.
pub const MAX_SIGNATURE_TEXT: usize = 10_000;

impl EwsSignature {
    /// Neither an HTML nor a plain-text signature.
    pub fn is_empty(&self) -> bool {
        self.html.trim().is_empty() && self.text.trim().is_empty()
    }
}

impl EwsSignature {
    /// Whether it is within [`MAX_SIGNATURE_HTML`] and [`MAX_SIGNATURE_TEXT`].
    pub fn within_bounds(&self) -> bool {
        self.html.len() <= MAX_SIGNATURE_HTML && self.text.chars().take(MAX_SIGNATURE_TEXT + 1).count() <= MAX_SIGNATURE_TEXT
    }
}

/// Only sizes: a signature is the owner's own text.
impl std::fmt::Debug for EwsSignature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsSignature").field("html", &self.html.len()).field("text", &self.text.len()).finish()
    }
}

/// Messages of an Exchange server account to fetch whole (their MIME content), by server id, in
/// this order: the counterpart of [`GraphFetchRequest`](super::GraphFetchRequest).
///
/// It says where the server is, as an [`EwsMailRequest`] does, because a host that has to connect
/// for it has no other way to know. What it brings back is the same
/// [`GraphFetchResult`](super::GraphFetchResult) a Microsoft account's fetch brings. The password
/// goes beside the request and is not in it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsFetchRequest {
    pub account: Id,
    /// The account's address: what the answer is checked against.
    pub email: String,
    /// The address of the Exchange Web Services endpoint. Never logged.
    pub url: String,
    /// The name the password is sent with; empty means `email`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// The fingerprint of the one certificate the owner trusts for this account; empty when none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trusted: String,
    /// The server ids of the messages to fetch, in the order they are wanted.
    pub ids: Vec<String>,
    /// The change key each draft among `ids` has here, by its id (#3129): the answer says it back
    /// ([`GraphFetchResult::versions`](super::GraphFetchResult::versions)).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub versions: std::collections::BTreeMap<String, String>,
    /// Nobody is waiting: it gets the share of requests background work has.
    #[serde(skip_serializing_if = "is_false")]
    pub background: bool,
}

/// What `SyncFolderHierarchy` brought: the folders created or updated (the server's whole record of
/// each, by its opaque id) and the ids of the folders deleted since the state the run began from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsFolderDeltas {
    /// Folders created or updated.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<GraphFolder>,
    /// The ids of the folders deleted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<String>,
    /// Of `deleted`, the folders the server still has that the list leaves out: its Outbox while
    /// it is empty (#747). What only this computer has in such a folder here goes to a folder on
    /// this computer, so that the folder isn't kept for it and made on the server again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// The state the run began from was lost (the server no longer knew it, or there was none): this
    /// is every folder the server has, and a folder of the account that isn't in `changed` is
    /// removed when the run ends (but see `named_only`). One that the list named again while it was read is here
    /// as what the list said last, a mail folder, another kind (so in neither) or deleted (#3189): not in
    /// `deleted` and `changed` both, but for the server's Outbox while it holds mail. Of two places in `changed`
    /// the last counts. Otherwise it is a delta and nothing is removed for not being in it.
    #[serde(skip_serializing_if = "is_false")]
    pub afresh: bool,
    /// Read afresh past mail folders that couldn't be read (#1108): the server ids of the folders
    /// they lie in, empty for the top of the mail. A folder of the account that isn't in `changed`
    /// is kept rather than removed while it lies directly in one of them, for it may be one of
    /// those; everything else the list doesn't have is removed as for any read afresh.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable_in: Vec<String>,
    /// One of them lay where that couldn't be told either, or an answer of the list wasn't whole, so that
    /// any folder may be missing in it (#3189): a read afresh then removes nothing.
    #[serde(skip_serializing_if = "is_false")]
    pub unreadable_anywhere: bool,
    /// Read afresh: the server ids of the folders that the list has only as the place of another, a mail
    /// folder or not, or as a mail folder that couldn't be read (#3189). The server has them then, so those that
    /// are here aren't removed. The place of a folder in `changed` is among them when the list doesn't have it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub named_only: Vec<String>,
    /// The server has more folders than are listed, and these are some of them (#3144): a delta that
    /// ends in no state. The next run reads the list from its start, whatever state was kept.
    #[serde(skip_serializing_if = "is_false")]
    pub in_part: bool,
    /// The ids of the server's own folders (its distinguished ones: the Inbox and the other
    /// special folders, Conversation History, Sync Issues and the like, #779), whether or not the
    /// delta brings them: such a folder is never renamed, moved or deleted
    /// ([`crate::Folder::server_owned`]). A folder that isn't in it keeps the mark it had.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub well_known: Vec<String>,
}

/// One page of a folder's changes (`SyncFolderItems`). The state to go on from is not here but in
/// [`EwsMessagePage::state`], taken in with it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsMessagePage {
    /// The folder's server id.
    pub folder: String,
    /// Messages created or updated, whole as the server has them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<GraphMessage>,
    /// The server ids of the messages deleted from the folder.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// Messages whose read state alone changed (`SyncFolderItems`' `ReadFlagChange`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<ReadState>,
    /// This page reaches the last change the server has (`IncludesLastItemInRange`): the folder is
    /// up to date after it.
    #[serde(skip_serializing_if = "is_false")]
    pub last: bool,
    /// The folder's state was lost (`ErrorInvalidSyncStateData`): this page begins a fresh read of
    /// the folder, and what the fresh read doesn't have is removed when it ends (`last`).
    #[serde(skip_serializing_if = "is_false")]
    pub afresh: bool,
    /// The sync state this page was read from (empty: from the folder's start). A page is taken in
    /// only when the folder is at that state (or the page is the start of a fresh read), so that a
    /// page whose predecessor was refused or cut can never move the folder past what was lost.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// The sync state that goes on from this page: kept with it, in one step. Empty: none is kept.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub state: String,
}

/// What a run for an Exchange server account brought back, or a piece of it.
///
/// A run arrives in pieces, in the order things were done (`partial` on all but the last), each
/// whole in itself: taking the pieces in one after the other, as far as they come, leaves the
/// mailbox as far along as the run got.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EwsMailResult {
    pub account: Id,
    /// What the server said of the conversations of the messages the run asked about
    /// ([`EwsMailRequest::threads`], #795).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ThreadOf>,
    /// The signature the server keeps for the owner, when the run asked for it
    /// ([`EwsMailRequest::signature`], #484) and the server has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<EwsSignature>,

    /// The address of the account the run was for: an answer is not taken in by another account
    /// that happens to have the id.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    /// The address of the endpoint the run read (its request's): an answer is not taken in once
    /// the account names another server. Never logged.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The name the run signed in as (its request's user name, or its address when it named none):
    /// an answer is not taken in once the account signs in as another, which may open another
    /// mailbox. Empty: not said. Never logged.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// What became of the changes of folders sent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FolderChangeDone>,
    /// What became of the changes of messages sent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<MessageChangeDone>,
    /// What became of the drafts taken up.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<DraftDone>,
    /// What became of the messages sent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<SendDone>,
    /// The sends that were to be Digitally signed or Encrypted and couldn't be: not sent, and held
    /// in the Outbox with why, as an IMAP run's are (#2424).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unsigned: Vec<crate::signing::Unsigned>,
    /// What became of each look for clear copies ([`EwsMailRequest::clear_copies`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cleared: Vec<crate::sync::ClearCopies>,
    /// What became of the messages put into its folders from another mailbox of the same owner's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub placed: Vec<PlaceDone>,
    /// What changed in the server's folders since the hierarchy's state of the request, when they
    /// could be read at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folders: Option<EwsFolderDeltas>,
    /// Where the folder hierarchy goes on from now ([`crate::EwsServer::hierarchy`]): taken in
    /// with `folders`, and empty when this piece read none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hierarchy: String,
    /// What was asked of the folders needs the folder list read from its start: a list that goes on
    /// from where it was wouldn't name all of what the server has. The run reads it so itself; when
    /// it stops before that, the next one that lists the folders does.
    #[serde(skip_serializing_if = "is_false")]
    pub reread_folders: bool,
    /// The pages of messages read, in the order they came: each is taken in by itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<EwsMessagePage>,
    /// The folders (server ids) whose pages hold a change that can't be taken in: each stays where
    /// it was, is read again next time, and blocks the end of the run that would sweep.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<String>,
    /// Problems worth telling the owner; empty when all went well.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// The server said it was busy and to stay away this many seconds (`ErrorServerBusy`): all
    /// work for the account waits that long.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busy_for: Option<u32>,
    /// More of this run comes after this piece.
    #[serde(skip_serializing_if = "is_false")]
    pub partial: bool,
    /// Nothing went wrong in the run and it was not stopped: every folder it meant to read was
    /// read to its end.
    #[serde(skip_serializing_if = "is_false")]
    pub whole: bool,
    /// The owner stopped the run (Cancel) after the piece in hand: the next one goes on from there.
    #[serde(skip_serializing_if = "is_false")]
    pub stopped: bool,
    /// How far the run has got, for the status bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<GraphProgress>,
    /// The server turned the password down (a 401): the owner is asked for it again, and the run
    /// is not repeated by itself.
    #[serde(skip_serializing_if = "is_false")]
    pub auth_refused: bool,
    /// The SHA-256 fingerprint (64 hexadecimal digits) of a certificate the system doesn't trust
    /// and the account doesn't either: the run stopped there, and the owner is asked whether to
    /// trust it for this account.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub untrusted: String,
    /// How the run signed in, `basic` or `ntlm` (what File › Info says of the account); empty when
    /// it never got as far as the server's offer.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub signed_in_with: String,
    /// How long this piece's part of the run took, and how many requests it made (#276, #748):
    /// measured by the host, which makes the requests.
    #[serde(skip_serializing_if = "Timings::is_empty")]
    pub timings: Timings,
    /// What the calendars came to, when the run was asked for them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<Box<EwsDirectoryResult>>,
    /// What the server said of an online archive, when the request asked
    /// ([`EwsMailRequest::probe_archive`]): in the last piece.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<ArchiveSeen>,
    /// The request's [`EwsMailRequest::archive_asked`], with `archive`: an answer from before the
    /// owner last asked to show the archive counts for nothing (#2683).
    #[serde(skip_serializing_if = "super::is_zero")]
    pub archive_asked: u32,
}

/// Whether `id` may be a server id of a folder or an item: not empty, at most [`MAX_EWS_ID`] bytes,
/// no control character. Nothing else is assumed of it.
fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_EWS_ID && !id.chars().any(char::is_control)
}

/// Whether `state` may be a sync state: at most [`MAX_EWS_STATE`] bytes, no control character.
fn state_ok(state: &str) -> bool {
    state.len() <= MAX_EWS_STATE && !state.chars().any(char::is_control)
}

/// Longest subject, `Message-ID`, preview, name and address, in bytes, and the most people in a
/// list and categories, that are taken in at all (they are cut to what is shown after that): a
/// server's answer is held to what any real message has, generously.
const MAX_TEXT: usize = 16 * 1024;
const MAX_PEOPLE: usize = 1_000;
const MAX_CATEGORIES: usize = 200;

/// Whether a message of a page is within the sizes of its text: the subject, the preview, the
/// `Message-ID`, the names and addresses, the categories and the change key.
fn message_content_ok(m: &GraphMessage) -> bool {
    let person = |a: &crate::Address| a.name.len() <= MAX_TEXT && a.email.len() <= MAX_TEXT;
    m.subject.len() <= MAX_TEXT
        && m.preview.len() <= MAX_TEXT
        && m.message_id.len() <= MAX_TEXT
        && m.server.change_key.len() <= MAX_EWS_ID
        && m.server.categories.len() <= MAX_CATEGORIES
        && m.server.categories.iter().all(|c| c.len() <= MAX_TEXT)
        && person(&m.from)
        && m.to.len() <= MAX_PEOPLE
        && m.cc.len() <= MAX_PEOPLE
        && m.to.iter().chain(&m.cc).all(person)
}

impl EwsMailResult {
    /// Whether the server answered a request of the run's with what it holds (its folders, or a
    /// page of a folder's messages): it took the password the run went with (#802). Not
    /// [`signed_in_with`](Self::signed_in_with), which the server's offer sets before it has
    /// taken anything.
    pub fn server_answered(&self) -> bool {
        self.folders.is_some() || !self.pages.is_empty()
    }

    /// Whether this piece of an answer is within what is taken in, or why not. An answer comes
    /// from a host and may say anything: every list, string and id is held to a size here, before
    /// any of it is used. A piece that is refused is taken in by no part, so a cut-short answer
    /// removes nothing.
    pub fn check(&self) -> Result<(), &'static str> {
        const TOO_MANY: &str = "has more in it than is taken in";
        const ODD_ID: &str = "has a server id that can't be one";
        // (Counted in characters, as the account's own settings are: a name they take is never
        // one whose every run is refused.)
        let too_long = |name: &str| name.chars().take(crate::EwsServer::MAX_USERNAME + 1).count() > crate::EwsServer::MAX_USERNAME;
        if too_long(&self.email) || too_long(&self.username) || self.url.len() > crate::EwsServer::MAX_URL {
            return Err("names an account or a server that is too long");
        }
        if self.pages.len() > MAX_EWS_PAGES || self.errors.len() > MAX_EWS_ERRORS {
            return Err(TOO_MANY);
        }
        if self.changes.len() > super::MAX_FOLDER_CHANGES
            || self.messages.len() > super::MAX_MESSAGE_CHANGES
            || self.drafts.len() > MAX_EWS_PAGE_MESSAGES
            || self.sent.len() > MAX_EWS_PAGE_MESSAGES
            || self.unsigned.len() > MAX_EWS_PAGE_MESSAGES
            || self.placed.len() > MAX_EWS_PAGE_MESSAGES
        {
            return Err(TOO_MANY);
        }
        if self.blocked.len() > MAX_LISTED_FOLDERS || !self.blocked.iter().all(|id| id_ok(id)) {
            return Err(ODD_ID);
        }
        if self.threads.len() > MAX_THREAD_ASKS {
            return Err(TOO_MANY);
        }
        // (The looks for clear copies: as many as are asked for, each marker as long as one made
        // here, CodeRabbit on #1116.)
        if self.cleared.len() > crate::sync::MAX_CLEAR_MARKERS || self.cleared.iter().any(|c| c.taken.len() > MAX_EWS_PAGE_MESSAGES) {
            return Err(TOO_MANY);
        }
        if self
            .cleared
            .iter()
            .any(|c| c.marker.is_empty() || c.marker.len() > 256 || c.marker.chars().any(char::is_control) || !c.taken.iter().all(|id| id_ok(id)))
        {
            return Err(ODD_ID);
        }
        if !self.threads.iter().all(|t| id_ok(&t.id) && t.thread.len() <= super::MAX_THREAD_ID) {
            return Err(ODD_ID);
        }
        if self.signature.as_ref().is_some_and(|signature| !signature.within_bounds()) {
            return Err(TOO_MANY);
        }
        if !state_ok(&self.hierarchy) {
            return Err("has a folder state that can't be one");
        }
        if self.errors.iter().any(|e| e.chars().take(MAX_EWS_ERROR + 1).count() > MAX_EWS_ERROR) {
            return Err("has a problem told at too great a length");
        }
        if crate::EwsServer::check_fingerprint(&self.untrusted).is_err() {
            return Err("has a certificate fingerprint that can't be one");
        }
        if !matches!(self.signed_in_with.as_str(), "" | "basic" | "ntlm") {
            return Err("has a way of signing in that MailCraft doesn't speak");
        }
        if self.pages.iter().map(|p| p.state.len().saturating_add(p.from.len())).fold(0usize, usize::saturating_add) > MAX_EWS_STATE_BYTES {
            return Err(TOO_MANY);
        }
        if self.pages.iter().any(|p| !state_ok(&p.state) || !state_ok(&p.from)) {
            return Err("has a sync state that can't be one");
        }
        if let Some(directory) = &self.directory {
            directory.check()?;
        }
        if let Some(folders) = &self.folders {
            if folders.changed.len() > MAX_LISTED_FOLDERS
                || folders.deleted.len() > MAX_LISTED_FOLDERS
                || folders.well_known.len() > MAX_LISTED_FOLDERS
                || folders.unreadable_in.len() > MAX_LISTED_FOLDERS
                || folders.left_out.len() > MAX_LISTED_FOLDERS
                || folders.named_only.len() > MAX_LISTED_FOLDERS
            {
                return Err(TOO_MANY);
            }
            let odd = |f: &GraphFolder| !id_ok(&f.id) || (!f.parent.is_empty() && !id_ok(&f.parent)) || f.name.len() > 4096;
            let parent_ok = |id: &String| id.is_empty() || id_ok(id);
            if folders.changed.iter().any(odd)
                || !folders.deleted.iter().all(|id| id_ok(id))
                || !folders.well_known.iter().all(|id| id_ok(id))
                || !folders.left_out.iter().all(|id| id_ok(id))
                || !folders.named_only.iter().all(|id| id_ok(id))
                || !folders.unreadable_in.iter().all(parent_ok)
            {
                return Err(ODD_ID);
            }
        }
        for page in &self.pages {
            if page.messages.len() > MAX_EWS_PAGE_MESSAGES || page.removed.len() > MAX_EWS_PAGE_MESSAGES || page.read.len() > MAX_EWS_PAGE_MESSAGES {
                return Err(TOO_MANY);
            }
            let message_odd = |m: &GraphMessage| !id_ok(&m.server.id) || (!m.server.folder.is_empty() && !id_ok(&m.server.folder));
            if page.messages.iter().any(|m| !message_content_ok(m)) {
                return Err("has a message whose text is longer than is taken in");
            }
            if !id_ok(&page.folder)
                || page.messages.iter().any(message_odd)
                || !page.removed.iter().all(|id| id_ok(id))
                || !page.read.iter().all(|r| id_ok(&r.id))
            {
                return Err(ODD_ID);
            }
        }
        Ok(())
    }

    /// Take in the next piece of the same run, for a caller that takes a run in at once: the pages
    /// and the rest in the order they came, and what the last piece says of the end.
    pub fn absorb(&mut self, piece: EwsMailResult) {
        self.account = piece.account;
        if !piece.email.is_empty() {
            self.email = piece.email;
        }
        if !piece.url.is_empty() {
            self.url = piece.url;
        }
        if !piece.username.is_empty() {
            self.username = piece.username;
        }
        self.changes.extend(piece.changes);
        self.messages.extend(piece.messages);
        self.drafts.extend(piece.drafts);
        self.sent.extend(piece.sent);
        self.unsigned.extend(piece.unsigned);
        self.cleared.extend(piece.cleared);
        self.placed.extend(piece.placed);
        if let Some(more) = piece.folders {
            let folders = self.folders.get_or_insert_with(EwsFolderDeltas::default);
            folders.changed.extend(more.changed);
            folders.deleted.extend(more.deleted);
            folders.left_out.extend(more.left_out);
            folders.afresh |= more.afresh;
            folders.unreadable_in.extend(more.unreadable_in);
            folders.unreadable_anywhere |= more.unreadable_anywhere;
            folders.named_only.extend(more.named_only);
            folders.in_part |= more.in_part;
            folders.well_known.extend(more.well_known);
        }
        if !piece.hierarchy.is_empty() {
            self.hierarchy = piece.hierarchy;
        }
        self.reread_folders |= piece.reread_folders;
        self.pages.extend(piece.pages);
        self.blocked.extend(piece.blocked);
        self.threads.extend(piece.threads);
        if piece.signature.is_some() {
            self.signature = piece.signature;
        }
        self.errors.extend(piece.errors);
        self.busy_for = piece.busy_for.or(self.busy_for);
        (self.partial, self.whole, self.stopped) = (piece.partial, piece.whole, piece.stopped);
        if piece.progress.is_some() {
            self.progress = piece.progress;
        }
        self.auth_refused |= piece.auth_refused;
        if !piece.untrusted.is_empty() {
            self.untrusted = piece.untrusted;
        }
        if piece.directory.is_some() {
            self.directory = piece.directory;
        }
        if piece.archive.is_some() {
            (self.archive, self.archive_asked) = (piece.archive, piece.archive_asked);
        }
    }
}

/// Counts and flags: neither a server's id nor a sync state is ever shown.
impl std::fmt::Debug for EwsMessagePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsMessagePage")
            .field("messages", &self.messages.len())
            .field("removed", &self.removed.len())
            .field("read", &self.read.len())
            .field("last", &self.last)
            .field("afresh", &self.afresh)
            .field("state", &!self.state.is_empty())
            .finish()
    }
}

/// A folder's sync state is the server's to say and never ours to show.
impl std::fmt::Debug for EwsFolderState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsFolderState").field("state", &!self.state.is_empty()).finish()
    }
}

/// Counts only: the server's address, the user name, the account's address, every id and sync
/// state, and every word of a message stay out of debug output.
impl std::fmt::Debug for EwsMailRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsMailRequest")
            .field("account", &self.account)
            .field("trusted", &!self.trusted.is_empty())
            .field("list_folders", &self.list_folders)
            .field("scope", &self.scope.describe())
            .field("on_screen", &!self.on_screen.is_empty())
            .field("changes", &self.changes.len())
            .field("messages", &self.messages.len())
            .field("drafts", &self.drafts.len())
            .field("sends", &self.sends.len())
            .field("places", &self.places.len())
            .field("inbox_pass", &self.inbox_pass)
            .field("full", &self.full)
            .field("background", &self.background)
            .field("directory", &self.directory.is_some())
            .field("signature", &self.signature)
            .field("archive", &self.archive)
            .field("probe_archive", &self.probe_archive)
            .finish()
    }
}

/// Counts only, as a run's request: no address, and no id of a message.
impl std::fmt::Debug for EwsFetchRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EwsFetchRequest")
            .field("account", &self.account)
            .field("trusted", &!self.trusted.is_empty())
            .field("ids", &self.ids.len())
            .field("background", &self.background)
            .finish()
    }
}

/// Counts only, as the request's.
impl std::fmt::Debug for EwsMailResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let messages: usize = self.pages.iter().map(|page| page.messages.len()).sum();
        f.debug_struct("EwsMailResult")
            .field("account", &self.account)
            .field("changes", &self.changes.len())
            .field("messages_changed", &self.messages.len())
            .field("drafts", &self.drafts.len())
            .field("sent", &self.sent.len())
            .field("placed", &self.placed.len())
            .field("folders", &self.folders.as_ref().map(|folders| (folders.changed.len(), folders.deleted.len(), folders.afresh)))
            .field("pages", &self.pages.len())
            .field("blocked", &self.blocked.len())
            .field("messages", &messages)
            .field("errors", &self.errors.len())
            .field("busy_for", &self.busy_for)
            .field("partial", &self.partial)
            .field("whole", &self.whole)
            .field("stopped", &self.stopped)
            .field("signature", &self.signature.is_some())
            .field("progress", &self.progress.is_some())
            .field("auth_refused", &self.auth_refused)
            .field("untrusted", &!self.untrusted.is_empty())
            .field("signed_in_with", &self.signed_in_with)
            .field("timings", &self.timings)
            .field("directory", &self.directory.is_some())
            .field("archive", &self.archive)
            .finish()
    }
}

#[cfg(test)]
#[path = "ews_tests.rs"]
mod tests;

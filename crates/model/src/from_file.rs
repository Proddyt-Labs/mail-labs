// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a mailbox file had queued for servers besides what waits in its Outbox: changes to events,
//! contacts, to-dos and rules, and those of its mail. Confirming where the file's accounts connect
//! says nothing about those, and some of them write to other people (a meeting's invitations),
//! change what others share or delete the owner's mail, so each waits, neither sent nor dropped,
//! until the owner says it may go ([`Mailbox::send_changes_from_file`]).
//!
//! An event, contact, to-do or rule is held by its id rather than by its note: a note that is
//! written anew (the owner changes the held event once more, a download goes over it) is still held.
//! The changes of its mail are mostly no notes at all but what a comparison with the server's last
//! word finds, and a listing may make more of them out of what the file says: they are held by one
//! switch for the whole mailbox ([`FromFile::mail`]), behind which nothing of any account's mail goes
//! up but what is sent. Kept in the mailbox, so that it holds at the next start as well.
//!
//! What the file would do to mail as it comes is off as well until the owner turns it on
//! ([`FromFile::rules_off`]): its rules on this computer, and its Safe and Blocked Senders.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{Account, AccountKind, Folder, FolderKind, FollowUp, GraphSwitch, Mailbox, Pending, Queued, ServerFolder};
use crate::remote::{EventChange, EventChangeKind};
use crate::sync::{RemoteFlags, ServerDraft, ServerMessage};
use crate::{Address, Event, FlagStatus, Id, Message, Response, Rule, Task, category_key, keywords};

/// The most changes of one group a question shows ([`Mailbox::held_groups`]), how many it has beside
/// them being said: as many as a mailbox has rules, so that none of those is ever only counted.
pub const HELD_SHOWN: usize = super::MAX_RULES;

/// The most people shown of one change, the characters of a name, a place or an address, and those of
/// a text that goes to people.
const PEOPLE_SHOWN: usize = 50;
const NAME_SHOWN: usize = 500;
const TEXT_SHOWN: usize = crate::remote::MAX_COMMENT;

/// What a message waiting in an Outbox of a mailbox from a file is held with: it goes only when
/// the owner says so, whoever queued it ([`Message::held_from`]). Kept in the message as it is here;
/// whoever shows it puts it into the owner's language.
pub const CAME_WITH_FILE: &str = "It came with a mailbox opened from a file, so it wasn't sent. Send Again sends it";

/// What a draft waiting there says instead ([`CAME_WITH_FILE`]): a draft goes with Send, with its
/// questions, never with Send Again (#1747).
pub const DRAFT_CAME_WITH_FILE: &str = "It came with a mailbox opened from a file, so it wasn't sent. Open the draft and send it";

/// What both say in the owner's own mailbox, where it is an earlier state of it or a version before this
/// one left it: nothing of it is somebody else's.
pub const WAITED: &str = "It was waiting in this mailbox when MailCraft opened it, so it wasn't sent. Send Again sends it";
pub const DRAFT_WAITED: &str = "It was waiting in this mailbox when MailCraft opened it, so it wasn't sent. Open the draft and send it";

/// What a message held for a reason of its own before the mailbox was written somewhere else is held
/// with: the reason is the file's word, that there was one is enough to let it stay.
pub const HELD_BEFORE: &str = "It was held for another reason before. Look at it before you send it again.";

/// What a message that came with a mailbox, as `why` says, is held with.
pub fn came_said(why: CameFrom, draft: bool) -> &'static str {
    match (why, draft) {
        (CameFrom::Elsewhere, false) => CAME_WITH_FILE,
        (CameFrom::Elsewhere, true) => DRAFT_CAME_WITH_FILE,
        (CameFrom::Earlier | CameFrom::Update, false) => WAITED,
        (CameFrom::Earlier | CameFrom::Update, true) => DRAFT_WAITED,
    }
}

/// Whose word a message held with `held` came with, when those are the words of [`came_said`].
pub fn came_by(held: &str) -> Option<CameFrom> {
    match held {
        CAME_WITH_FILE | DRAFT_CAME_WITH_FILE => Some(CameFrom::Elsewhere),
        WAITED | DRAFT_WAITED => Some(CameFrom::Earlier),
        _ => None,
    }
}

/// Whose word what waits is, which the owner is told when asked about it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CameFrom {
    /// Something else than this installation wrote the file last.
    #[default]
    Elsewhere,
    /// An earlier state of the owner's own mailbox, or a copy: some of it may have been done since.
    Earlier,
    /// The owner's own mailbox, as a version that noted nothing of its saves left it.
    Update,
}

/// The items whose waiting changes came with a mailbox file and are held (the deletions of rules
/// and to-dos, whose items are gone, say so themselves: [`crate::RuleGone::held`],
/// [`crate::TaskGone::held`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FromFile {
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub events: BTreeSet<Id>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub contacts: BTreeSet<Id>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub tasks: BTreeSet<Id>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub rules: BTreeSet<Id>,
    /// Something of its mail waited (marks, moves, deletions, copies, drafts, folders, categories,
    /// reminders, snoozes): none of that goes, whatever account it is of.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mail: bool,
    /// Its rules on this computer and its Safe and Blocked Senders leave mail that comes alone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rules_off: bool,
    /// Every item with a lower id came with the file: a change that is only found later, by what the
    /// file said of it, is held too ([`Mailbox::came_with_file`]). 0: none did.
    #[serde(skip_serializing_if = "is_no_id")]
    pub before: Id,
    #[serde(skip_serializing_if = "is_elsewhere")]
    pub why: CameFrom,
    /// How many changes there were beyond the most a mailbox keeps waiting: they never go.
    #[serde(skip_serializing_if = "is_none_left")]
    pub left_out: usize,
}

fn is_elsewhere(why: &CameFrom) -> bool {
    *why == CameFrom::Elsewhere
}

fn is_none_left(n: &usize) -> bool {
    *n == 0
}

fn is_no_id(id: &Id) -> bool {
    *id == 0
}

/// Whether the reminder `f` will flag its message when its time comes.
fn will_flag(f: FollowUp) -> bool {
    f.if_no_reply && f.raised.is_none() && !f.dismissed
}

impl FromFile {
    pub fn is_empty(&self) -> bool {
        *self == FromFile::default()
    }
}

/// What a held change is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HeldKind {
    Event,
    Contact,
    Task,
    Rule,
    Mail,
    Draft,
    Folder,
    Category,
    Reminder,
}

/// What a held change does to what it is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HeldAct {
    Make,
    Change,
    Delete,
    /// Into [`HeldChange::into`].
    Move,
    /// The answer to somebody's meeting.
    Accept,
    Tentative,
    Decline,
    /// The people invited are told that it is off.
    Cancel,
    Forward,
    Title,
    Time,
    Place,
    People,
    Text,
    TurnOn,
    TurnOff,
    /// Where a rule stands among the others.
    Order,
    MarkRead,
    MarkUnread,
    Flag,
    ClearFlag,
    Answered,
    Forwarded,
    Importance,
    Categories,
    /// Moved to another of Gmail's categories.
    GmailCategory,
    /// It comes back when its time comes.
    Return,
    /// Flagged when its time comes, should nobody have answered.
    FlagLater,
}

/// What held changes do, as the question groups them, what matters most first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HeldGroup {
    /// A rule on the server does from then on what it didn't before.
    StartsRule,
    StopsRule,
    /// The server writes to people because of it.
    Writes,
    Deletes,
    Moves,
    Changes,
}

/// What an event is with a held change, for the owner to see what goes to the people invited.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldEvent {
    pub start: mailcraft_time::DateTime,
    pub end: mailcraft_time::DateTime,
    pub all_day: bool,
    pub place: String,
    pub text: String,
}

/// One change that is held, for the owner to see what a yes sends. Each text of it is the file's, cut
/// to a length that can be shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldChange {
    pub kind: HeldKind,
    /// The rule, event or message it is about, where it is here; else 0.
    pub id: Id,
    /// The item's title or name. Empty for a deleted item of which only the server's id is known.
    pub name: String,
    /// The account whose server it goes to; 0 when that isn't known.
    pub account: Id,
    pub acts: Vec<HeldAct>,
    /// The people the server may write to because of it, the first of them, and how many more.
    pub to: Vec<Address>,
    pub more_to: usize,
    /// What is written to them with it.
    pub note: String,
    /// The folder a message goes into; 0 when it isn't moved.
    pub into: Id,
    pub event: Option<HeldEvent>,
}

impl HeldChange {
    /// It deletes the item on the server.
    pub fn deletes(&self) -> bool {
        self.acts.contains(&HeldAct::Delete)
    }
}

/// A change that waits, as the mailbox has it: nothing of it is copied, so that any number of them
/// costs no more than the mailbox they are in.
#[derive(Clone)]
struct Waits<'a> {
    kind: HeldKind,
    id: Id,
    account: Id,
    name: &'a str,
    /// (An event's are worked out when it is shown, [`Shown::event`].)
    acts: Vec<HeldAct>,
    into: Id,
    event: Option<&'a EventChange>,
    /// A contact's name is put together when it is shown.
    contact: Option<&'a crate::Contact>,
}

impl<'a> Waits<'a> {
    fn new(kind: HeldKind, id: Id, account: Id, name: &'a str, act: HeldAct) -> Waits<'a> {
        Waits { kind, id, account, name, acts: vec![act], into: 0, event: None, contact: None }
    }
}

/// `text`, cut after `most` characters.
fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", text.get(..at).unwrap_or_default()),
        None => text.to_string(),
    }
}

fn cut_address(a: &Address) -> Address {
    Address::new("", cut(&a.email, NAME_SHOWN))
}

/// The people of one event: each once, by address, and the first of them as they are shown. Made once
/// for an event, however many changes it has.
struct People {
    all: HashSet<String>,
    first: Vec<Address>,
}

impl People {
    fn of(event: Option<&Event>) -> People {
        let mut people = People { all: HashSet::new(), first: Vec::new() };
        for a in event.into_iter().flat_map(|e| &e.attendees) {
            if people.all.insert(a.address.email.to_lowercase()) && people.first.len() < PEOPLE_SHOWN {
                people.first.push(cut_address(&a.address));
            }
        }
        people
    }
}

/// Puts [`Waits`] into what the owner is shown.
#[derive(Default)]
struct Shown {
    people: HashMap<Id, People>,
}

impl Shown {
    fn change(&mut self, mb: &Mailbox, w: Waits<'_>) -> HeldChange {
        let name = w.contact.map_or_else(|| cut(w.name, NAME_SHOWN), |c| cut(&c.name(), NAME_SHOWN));
        let Waits { kind, id, account, acts, into, .. } = w;
        let mut shown = HeldChange { kind, id, name, account, acts, to: Vec::new(), more_to: 0, note: String::new(), into, event: None };
        if let Some(change) = w.event {
            self.event(mb, change, &mut shown);
        }
        shown
    }

    /// What a waiting change of an event does, who the server writes to because of it (the people
    /// invited before it and after, those it is forwarded to, the organizer an answer goes to), and
    /// what they read.
    fn event(&mut self, mb: &Mailbox, change: &EventChange, shown: &mut HeldChange) {
        let (here, was) = (mb.event(change.event), change.base.as_deref());
        let event = here.or(was);
        let people = self.people.entry(change.event).or_insert_with(|| People::of(here));
        let mut same_people = true;
        match change.kind {
            EventChangeKind::Forward => {
                shown.to = change.to.iter().take(PEOPLE_SHOWN).map(cut_address).collect();
                shown.more_to = change.to.len().saturating_sub(PEOPLE_SHOWN);
            }
            EventChangeKind::Respond => shown.to = event.and_then(|e| e.organizer.as_ref()).map(cut_address).into_iter().collect(),
            EventChangeKind::Create | EventChangeKind::Update | EventChangeKind::Delete => {
                shown.to.clone_from(&people.first);
                let before = People::of(was);
                let gone = before.all.iter().filter(|who| !people.all.contains(*who)).count();
                same_people = gone == 0 && before.all.len() == people.all.len();
                let more = before.first.into_iter().filter(|a| !people.all.contains(&a.email.to_lowercase()));
                shown.to.extend(more.take(PEOPLE_SHOWN.saturating_sub(people.first.len())));
                shown.more_to = people.all.len().saturating_add(gone).saturating_sub(shown.to.len());
            }
        }
        shown.acts = match change.kind {
            EventChangeKind::Create => vec![HeldAct::Make],
            EventChangeKind::Delete if !shown.to.is_empty() => vec![HeldAct::Delete, HeldAct::Cancel],
            EventChangeKind::Delete => vec![HeldAct::Delete],
            EventChangeKind::Respond => vec![match change.response {
                Response::None => HeldAct::Change,
                Response::Accepted => HeldAct::Accept,
                Response::Tentative => HeldAct::Tentative,
                Response::Declined => HeldAct::Decline,
            }],
            EventChangeKind::Forward => vec![HeldAct::Forward],
            EventChangeKind::Update => {
                let mut acts = vec![HeldAct::Change];
                if let (Some(now), Some(was)) = (event, was) {
                    let same_time = (now.start, now.end, now.all_day) == (was.start, was.end, was.all_day) && now.recurrence == was.recurrence;
                    let parts = [
                        (now.title != was.title, HeldAct::Title),
                        (!same_time, HeldAct::Time),
                        (now.location != was.location, HeldAct::Place),
                        (!same_people, HeldAct::People),
                        (now.description != was.description, HeldAct::Text),
                    ];
                    acts.extend(parts.into_iter().filter_map(|(is, act)| is.then_some(act)));
                }
                acts
            }
        };
        shown.note = cut(&change.comment, TEXT_SHOWN);
        shown.event = event.map(|e| HeldEvent {
            start: e.start,
            end: e.end,
            all_day: e.all_day,
            place: cut(&e.location, NAME_SHOWN),
            text: cut(&e.description, TEXT_SHOWN),
        });
    }
}

impl Mailbox {
    /// What the file says of its mail that a run would take for its own word later on goes: that a
    /// message waits for its copy on a server, was sent from here or put there. The server's copy,
    /// when there is one, comes down as a message of its own, as the server has it. Each field of a
    /// message, an account and a folder is named here, so that a new one doesn't build until it is
    /// decided: nothing a file says makes a run change a server unless it is held and shown
    /// ([`Mailbox::each_mail_waiting`]) or goes here.
    pub(crate) fn take_back_claims(&mut self) {
        // (Of what waits by a note of its own, that it does is held and shown with the note.)
        let noted: BTreeSet<Id> = self
            .pending
            .iter()
            .filter_map(|p| match p {
                Pending::Move { message, .. } => Some(*message),
                Pending::Delete { .. } => None,
            })
            .chain(self.queued.iter().filter_map(|q| match q {
                Queued::CopyMessage { copy: id, .. } | Queued::PlaceMessage { message: id, .. } => Some(*id),
                Queued::DeleteFolder { .. } | Queued::DeleteMessage { .. } => None,
            }))
            .collect();
        let claiming: Vec<Id> = self.messages.values().filter(|m| claims(m, noted.contains(&m.id))).map(|m| m.id).collect();
        for id in claiming {
            if let Ok(m) = self.message_mut(id) {
                take_back(m, noted.contains(&id));
            }
        }
    }

    /// The answers in the file to what only the owner can be asked go: whether an account switches to
    /// Microsoft Graph, and what may go to its servers. They are asked again.
    pub fn take_back_answers(&mut self) {
        self.accounts.iter_mut().for_each(take_back_answers);
    }
}

/// The account's answers to questions only the owner can be asked go: whether it switches to
/// Microsoft Graph, and what may go to its servers.
fn take_back_answers(a: &mut Account) {
    let Account {
        // Where it connects and how it signs in: the owner is asked, by all of it.
        // How its mail is written and shown: seen in each message before it goes.
        // What its server said, and what is kept here of its mail.
        graph_switch,
        keep_categories,
        dav,
        // (Said by its servers, or so the file says: asked again once the owner confirms them.)
        sign_in_waits: _,
        // (Held and shown with its mail.)
        snoozes_kept: _,
        id: _,
        name: _,
        email: _,
        display_name: _,
        kind: _,
        incoming: _,
        outgoing: _,
        username: _,
        outgoing_without_sign_in: _,
        outgoing_username: _,
        outgoing_own_sign_in: _,
        skip_sent_append: _,
        signature: _,
        reply_signature: _,
        always_cc: _,
        oauth: _,
        goa: _,
        retired_favorites_choice: _,
        download_in_full: _,
        keep_offline: _,
        shared_of: _,
        archive_of: _,
        opened_calendars: _,
        listed_twice: _,
        sender_addresses: _,
        server_addresses: _,
        server_addresses_looked_up: _,
        sender_state: _,
        quota: _,
        jmap: _,
        encrypted_bodies: _,
        ews: _,
        zimbra: _,
        skip_conversation_question: _,
        skip_sync_question: _,
        color: _,
        time_zone: _,
        hide_gmail_categories: _,
        alert_primary_only: _,
        signing: _,
        encryption: _,
        mute_desktop_mail: _,
        as_written: _,
        snoozed_folder: _,
        sign_in_needed: _,
    } = a;
    (*graph_switch, *keep_categories) = (GraphSwitch::default(), None);
    if let Some(d) = dav {
        (d.send_calendars, d.send_contacts) = (None, None);
    }
}

/// Nothing of a folder makes a run change a server but that no server has it, or has it elsewhere or
/// under another name, which is held and shown ([`Mailbox::each_mail_waiting`]): the rest is where it is
/// there, how far it was read, and how it is shown here.
fn harmless(f: &Folder) {
    let Folder {
        id: _,
        account: _,
        parent: _,
        name: _,
        kind: _,
        favorite: _,
        remote: _,
        uid_validity: _,
        uid_seen: _,
        uid_from: _,
        categories_stay: _,
        uid_gaps: _,
        imap_status: _,
        gmail_sorted_at: _,
        not_here: _,
        older_there: _,
        not_opened: _,
        failing: _,
        whole: _,
        server: _,
        awaiting_listing: _,
        unlisted: _,
        unlisted_runs: _,
        theirs: _,
        place: _,
        favorite_place: _,
        place_before_move: _,
        move_waiting: _,
        holds_only: _,
    } = f;
    if let Some(s) = &f.server {
        let ServerFolder {
            id: _,
            name: _,
            parent: _,
            delta: _,
            caught_up: _,
            round_ended: _,
            counts: _,
            sync_state: _,
            well_known: _,
            relist: _,
            relist_gen: _,
        } = s;
    }
}

/// Whether the message `m` claims anything of a server that is taken back
/// ([`Mailbox::take_back_claims`]). `noted`: a note of its own says it waits.
fn claims(m: &Message, noted: bool) -> bool {
    let Message {
        uid,
        synced,
        placed,
        vanished,
        returned,
        original_placed,
        sent_clear,
        sent_moved_from,
        server,
        // Held and shown where it isn't as its server last had it, or waits for its time
        // ([`Mailbox::message_waiting`]).
        moving_out: _,
        snooze: _,
        follow_up: _,
        server_draft: _,
        read: _,
        flag: _,
        flag_due: _,
        answered: _,
        forwarded: _,
        categories: _,
        importance: _,
        keywords: _,
        gmail_category: _,
        gmail_synced: _,
        encrypt: _,
        encrypt_with: _,
        sealed_draft: _,
        local_only: _,
        draft: _,
        folder: _,
        account: _,
        subject: _,
        id: _,
        // Of a message in an Outbox, which is held whole, whatever the file says in these
        // (`from_file::hold`).
        held: _,
        held_unsent: _,
        held_from: _,
        goes: _,
        sending: _,
        send_at: _,
        sign: _,
        sign_with: _,
        unsigned_at_send: _,
        blind_copies: _,
        blind_sent: _,
        sealed: _,
        answers: _,
        read_receipt: _,
        delivery_receipt: _,
        reaction: _,
        bcc: _,
        // That a run leaves it alone where its server filed it itself.
        sent_here: _,
        sent_kept: _,
        sent_kept_by: _,
        // (What it was sent as, when its server files it under another id.)
        sent_id: _,
        // Who sent it, or put it there, for the warnings about senders; what a file says a server took from
        // here is taken back (`from_file::hold`).
        by_agent: _,
        sent_by_owner: _,
        went_from_here: _,
        // What it says, how it is shown, and what of it is asked of a server to be read again.
        message_id: _,
        in_reply_to: _,
        references: _,
        from: _,
        reply_to: _,
        to: _,
        cc: _,
        date: _,
        received: _,
        body: _,
        hidden_text: _,
        attachments: _,
        links_inert: _,
        draft_plain: _,
        agent_started: _,
        // (A draft is held whole; this only has an agent ask once more.)
        brought_in: _,
        always_cc: _,
        pinned: _,
        warnings_dismissed: _,
        headers: _,
        header_block: _,
        read_header: _,
        read_header_cut: _,
        fresh_stamps: _,
        hops_kept: _,
        results_ends_kept: _,
        results_asides_kept: _,
        not_downloaded: _,
        gmail_refusals: _,
        gmail_id: _,
        gmail_labels: _,
        unfetched: _,
        refetch: _,
        refetched: _,
        attachments_on_server: _,
        parts_sealed: _,
        sealed_listing: _,
        server_attachments: _,
        attachments_changed_here: _,
        sent_signed: _,
        incomplete: _,
        headers_cut: _,
        parts_cut: _,
        categories_cut: _,
        stale: _,
        rules_waiting: _,
        signature: _,
        kept: _,
        rule_alert: _,
        original: _,
        parts_removed: _,
        original_wanted: _,
        original_asked: _,
        original_tries: _,
        original_refused: _,
        original_retry: _,
        original_no_room: _,
    } = m;
    let filed = server.as_ref().is_some_and(|s| {
        let ServerMessage {
            filing,
            // What the server last said of it, compared with what it is here.
            id: _,
            folder: _,
            read: _,
            answered: _,
            forwarded: _,
            flag: _,
            categories: _,
            importance: _,
            gone: _,
            size: _,
            flag_start: _,
            flag_due: _,
            flag_completed: _,
            change_key: _,
            thread: _,
            thread_asked: _,
            thread_tries: _,
            refused_move: _,
        } = s;
        filing.is_some()
    });
    (*uid == 0 && !noted && (synced.is_some() || !placed.is_empty()))
        || *vanished
        || *returned != 0
        || *original_placed != 0
        || *sent_clear
        || sent_moved_from.is_some()
        || filed
}

/// What [`claims`] finds goes.
fn take_back(m: &mut Message, noted: bool) {
    // (One with a UID has its marks compared with what the server last said of them.)
    if m.uid == 0 && !noted {
        m.synced = None;
        m.placed.clear();
    }
    (m.vanished, m.returned, m.original_placed, m.sent_clear, m.sent_moved_from) = (false, 0, 0, false, None);
    if let Some(s) = &mut m.server {
        s.filing = None;
    }
}

/// Whether a run would tell the to-do's server something of it.
fn task_waits(t: &Task) -> bool {
    t.origin.account != 0 && !t.local_only && (t.origin.id.is_empty() || t.patch().is_some())
}

fn rule_waits(r: &Rule) -> bool {
    r.account != 0 && (r.waiting() || r.changed_here())
}

/// What a run would do to the rule on its server ([`rule_waits`]).
fn rule_acts(r: &Rule) -> Vec<HeldAct> {
    let Some(s) = r.server.as_ref().filter(|s| !s.id.is_empty() && !r.waiting()) else { return vec![HeldAct::Make] };
    let mut acts = Vec::new();
    if r.enabled != s.synced_enabled {
        acts.push(if r.enabled { HeldAct::TurnOn } else { HeldAct::TurnOff });
    }
    if s.sequence != s.synced_sequence {
        acts.push(HeldAct::Order);
    }
    if !r.changed_parts().is_empty() || acts.is_empty() {
        acts.push(HeldAct::Change);
    }
    acts
}

impl Mailbox {
    /// Hold every change that waits for a server: the mailbox has just come from a file, `why` says
    /// whose. What its rules do to mail that comes is off besides, when `rules_off` and there is
    /// anything of it ([`Mailbox::may_sort_mail`]). How many changes are held.
    pub fn hold_changes_from_file(&mut self, rules_off: bool, why: CameFrom) -> usize {
        let updated = why == CameFrom::Update;
        // (The version before acted on all of this itself, at every run.)
        if !updated {
            self.take_back_claims();
            // (An answer that would send its to-dos here to an account at a later opening.)
            if self.task_place.is_none() && matches!(self.local_tasks, crate::LocalTasks::SendTo(_)) {
                self.local_tasks = crate::LocalTasks::Unasked;
            }
        }
        // (Said before what waits is looked for: [`Mailbox::each_mail_waiting`] goes by it.)
        self.from_file.why = why;
        let mut events: BTreeSet<Id> = self.event_changes.iter().map(|c| c.event).collect();
        // (What a server said it took and no download has shown: one that shows otherwise puts the
        // event back, or deletes the copy a move left, with no word from the owner.)
        if !updated {
            events.extend(self.event_checks.iter().map(|check| check.event));
            let moved: HashSet<&str> = self.event_checks.iter().map(|c| c.moved.as_str()).filter(|id| !id.is_empty()).collect();
            if !moved.is_empty() {
                events.extend(self.events.values().filter(|e| moved.contains(e.origin.id.as_str())).map(|e| e.id));
            }
        }
        // (A snooze or a reminder that waits for its time alone is nothing that waited to be sent.)
        let mut mail = false;
        self.each_mail_waiting(&mut |w| mail |= !updated || !w.acts.iter().all(|a| matches!(a, HeldAct::Return | HeldAct::FlagLater)));
        self.from_file = FromFile {
            events,
            contacts: self.contact_changes.iter().map(|c| c.contact).collect(),
            tasks: self.tasks.values().filter(|t| task_waits(t)).map(|t| t.id).collect(),
            // (One with nothing known of what the server last had may differ once that is read.)
            rules: self.rules.iter().filter(|r| rule_waits(r) || (!updated && r.synced_empty())).map(|r| r.id).collect(),
            mail,
            rules_off: rules_off && self.may_sort_mail(),
            before: if updated { 0 } else { self.next_id },
            why,
            left_out: 0,
        };
        for gone in &mut self.rule_gone {
            gone.held = true;
        }
        for gone in &mut self.task_gone {
            gone.held = true;
        }
        self.held_count()
    }

    /// How many changes [`Mailbox::hold_changes_from_file`] would hold.
    pub fn count_changes_from_file(&self) -> usize {
        let tasks = self.tasks.values().filter(|t| task_waits(t)).count() + self.task_gone.len();
        let rules = self.rules.iter().filter(|r| rule_waits(r)).count() + self.rule_gone.len();
        let mut mail = 0usize;
        self.each_mail_waiting(&mut |_| mail += 1);
        self.event_changes.len() + self.contact_changes.len() + tasks + rules + mail
    }

    /// The owner's yes: what [`Mailbox::hold_changes_from_file`] held goes with the next run of
    /// its account. How many changes that is. (Not a yes to its rules.)
    pub fn send_changes_from_file(&mut self) -> usize {
        let held = self.held_count();
        let was = std::mem::take(&mut self.from_file);
        self.from_file = FromFile { rules_off: was.rules_off, before: was.before, why: was.why, ..Default::default() };
        for gone in &mut self.rule_gone {
            gone.held = false;
        }
        for gone in &mut self.task_gone {
            gone.held = false;
        }
        held
    }

    /// Whether the item `id` came with a mailbox file ([`FromFile::before`]).
    pub fn came_with_file(&self, id: Id) -> bool {
        id < self.from_file.before
    }

    /// From now on no message that is here goes out without the owner's yes to it, wherever it lies and
    /// wherever it is put later: in a folder of any kind, or kept with a change that waits for a
    /// server. The mailbox has just come from a file. What the file says of a yes, and words that
    /// would end a hold by themselves, go.
    pub fn no_mail_goes_unasked(&mut self, why: CameFrom) {
        let unasked = |m: &mut Message| {
            m.goes = None;
            m.held_unsent = false;
            if m.held == super::UNREADABLE_HELD {
                m.held = m.held_from.map(|why| came_said(why, m.draft)).unwrap_or_default().to_string();
            }
        };
        let claims = |m: &Message| m.goes.is_some() || m.held_unsent || m.held == super::UNREADABLE_HELD;
        let claimed: Vec<Id> = self.messages.values().filter(|m| claims(m)).map(|m| m.id).collect();
        for id in claimed {
            if let Ok(m) = self.message_mut(id) {
                unasked(m);
            }
        }
        for q in &mut self.queued {
            if let Queued::DeleteMessage { kept: Some(m), .. } = q {
                unasked(m);
                // (Its id is the file's word, and is none of those given out here.)
                (m.goes, m.sending) = (Some(false), false);
            }
        }
        if why != CameFrom::Update {
            self.count_from_items();
        }
        self.mail_from_file = Some((self.next_id, why));
    }

    /// Whether `m`, a message of this mailbox, came with a file this installation didn't write last
    /// ([`Mailbox::no_mail_goes_unasked`]), or is a copy of one.
    pub fn mail_came(&self, m: &Message) -> bool {
        m.goes.is_some() || self.mail_from_file.is_some_and(|(before, _)| m.id < before)
    }

    /// The owner's yes to sending message `id` from where it lies: nothing holds it any more. Called for
    /// that alone.
    pub fn let_go(&mut self, id: Id) {
        let came = self.message(id).is_some_and(|m| self.mail_came(m));
        if let Ok(m) = self.message_mut(id) {
            m.let_go(came);
        }
    }

    /// Whether `m` came with a file and its owner hasn't let it go: no run sends it, wherever it lies.
    pub fn came_unasked(&self, m: &Message) -> bool {
        self.mail_came(m) && m.goes != Some(true)
    }

    /// Whether a run may send `m` from its Outbox: nothing holds it, and it is the owner's, or the
    /// owner let it go. The one question everything that takes mail to send asks.
    pub fn may_go(&self, m: &Message) -> bool {
        !m.on_hold() && !self.came_unasked(m)
    }

    /// Hold `id` when it lies in an Outbox and nobody let it go ([`Mailbox::came_unasked`]), so that
    /// its owner sees that it waits. Whether it is newly held.
    pub fn hold_unasked(&mut self, id: Id) -> bool {
        let why = self.mail_from_file.map(|(_, why)| why).unwrap_or_default();
        if !self.message(id).is_some_and(|m| !m.on_hold() && self.came_unasked(m) && self.is_send_queue(m.folder)) {
            return false;
        }
        let Ok(m) = self.message_mut(id) else { return false };
        m.held_from = Some(why);
        m.set_held(came_said(why, m.draft).to_string(), false);
        true
    }

    /// Whether anything here sorts mail as it comes: a rule that runs on this computer, or Safe or
    /// Blocked Senders. (A rule the server has runs there, and here only says which come after it.)
    pub fn sorts_mail(&self) -> bool {
        self.rules.iter().any(|r| !r.on_server() && r.enabled) || !self.junk.is_empty() || self.junk_accounts.values().any(|l| !l.is_empty())
    }

    /// Whether anything here sorts mail ([`Mailbox::sorts_mail`]), or would once a rule is switched on.
    pub fn may_sort_mail(&self) -> bool {
        self.sorts_mail() || self.rules.iter().any(|r| !r.on_server())
    }

    /// Each change held since the mailbox came from a file.
    fn each_held<'a>(&'a self, see: &mut dyn FnMut(Waits<'a>)) {
        for change in self.event_changes.iter().filter(|c| self.from_file.events.contains(&c.event)) {
            let event = self.event(change.event).or(change.base.as_deref());
            let act = if change.kind == EventChangeKind::Delete { HeldAct::Delete } else { HeldAct::Change };
            let name = event.map(|e| e.title.as_str()).unwrap_or_default();
            see(Waits { event: Some(change), ..Waits::new(HeldKind::Event, change.event, change.account, name, act) });
        }
        for change in self.contact_changes.iter().filter(|c| self.from_file.contacts.contains(&c.contact)) {
            use crate::contact_sync::ContactChangeKind;
            let contact = self.contact(change.contact).or(change.base.as_deref());
            let act = match change.kind {
                ContactChangeKind::Create => HeldAct::Make,
                ContactChangeKind::Change => HeldAct::Change,
                ContactChangeKind::Delete => HeldAct::Delete,
            };
            see(Waits { contact, ..Waits::new(HeldKind::Contact, change.contact, change.account, "", act) });
        }
        for t in self.from_file.tasks.iter().filter_map(|id| self.task(*id)).filter(|t| task_waits(t)) {
            let act = if t.origin.id.is_empty() { HeldAct::Make } else { HeldAct::Change };
            see(Waits::new(HeldKind::Task, t.id, t.origin.account, &t.title, act));
        }
        for g in self.task_gone.iter().filter(|g| g.held) {
            see(Waits::new(HeldKind::Task, 0, g.account, "", HeldAct::Delete));
        }
        for r in self.rules.iter().filter(|r| self.from_file.rules.contains(&r.id) && rule_waits(r)) {
            see(Waits { acts: rule_acts(r), ..Waits::new(HeldKind::Rule, r.id, r.account, &r.name, HeldAct::Make) });
        }
        for g in self.rule_gone.iter().filter(|g| g.held) {
            let name = g.made.as_deref().map_or("", |r| r.name.as_str());
            see(Waits::new(HeldKind::Rule, 0, g.account, name, HeldAct::Delete));
        }
        if self.from_file.mail {
            self.each_mail_waiting(see);
        }
    }

    /// How many changes are held since the mailbox came from a file.
    pub fn held_count(&self) -> usize {
        if self.from_file.is_empty() && !self.task_gone.iter().any(|g| g.held) && !self.rule_gone.iter().any(|g| g.held) {
            return 0;
        }
        let mut n = 0usize;
        self.each_held(&mut |_| n += 1);
        n
    }

    /// The changes held since the mailbox came from a file, as the owner is shown them: of each group
    /// the first [`HELD_SHOWN`], and how many more there are.
    pub fn held_groups(&self) -> Vec<(HeldGroup, Vec<HeldChange>, usize)> {
        let mut groups: std::collections::BTreeMap<HeldGroup, (Vec<Waits<'_>>, usize)> = Default::default();
        self.each_held(&mut |w| {
            let (first, more) = groups.entry(self.group_of(&w)).or_default();
            if first.len() < HELD_SHOWN { first.push(w) } else { *more += 1 }
        });
        let mut shown = Shown::default();
        groups.into_iter().map(|(group, (first, more))| (group, first.into_iter().map(|w| shown.change(self, w)).collect(), more)).collect()
    }

    /// The changes of [`Mailbox::held_groups`], one after the other.
    pub fn held_from_file(&self) -> Vec<HeldChange> {
        self.held_groups().into_iter().flat_map(|(_, changes, _)| changes).collect()
    }

    /// Tells `see` of everything that is held, each in a few words: the same words for the same
    /// changes, whether or not [`Mailbox::held_groups`] shows them.
    pub fn held_in_words(&self, see: &mut dyn FnMut(&dyn std::fmt::Debug)) {
        self.each_held(&mut |w| see(&(w.kind, w.id, w.account, cut(w.name, NAME_SHOWN), w.acts, w.into)));
    }

    fn group_of(&self, w: &Waits<'_>) -> HeldGroup {
        let acts = |of: &[HeldAct]| w.acts.iter().any(|a| of.contains(a));
        let writes = w.event.is_some_and(|c| {
            let (here, was) = (self.event(c.event), c.base.as_deref());
            match c.kind {
                EventChangeKind::Forward => !c.to.is_empty(),
                EventChangeKind::Respond => here.or(was).is_some_and(|e| e.organizer.is_some()),
                EventChangeKind::Create | EventChangeKind::Update | EventChangeKind::Delete => {
                    here.into_iter().chain(was).any(|e| !e.attendees.is_empty())
                }
            }
        });
        match w.kind {
            HeldKind::Rule if acts(&[HeldAct::Make, HeldAct::Change, HeldAct::TurnOn]) => HeldGroup::StartsRule,
            HeldKind::Rule => HeldGroup::StopsRule,
            _ if writes => HeldGroup::Writes,
            _ if acts(&[HeldAct::Delete]) => HeldGroup::Deletes,
            _ if w.into != 0 => HeldGroup::Moves,
            _ => HeldGroup::Changes,
        }
    }

    /// What of the mailbox waits for a server, or for its time to change what one has, besides what
    /// is sent and the changes to events, contacts, to-dos and rules. By what the mailbox says alone,
    /// whether or not the next run would take it: one that can't go yet may go once a folder is
    /// listed.
    fn each_mail_waiting<'a>(&'a self, see: &mut dyn FnMut(Waits<'a>)) {
        // Each list of the mailbox is named here, so that a new one doesn't build until it is
        // looked at: does it have a server told anything, or anything done to the owner's mail?
        let Mailbox {
            // Told of below.
            clear_markers,
            accounts,
            folders,
            messages,
            pending,
            reminder_actions,
            queued,
            account_categories,
            synced_categories,
            category_sweeps,
            category_renames,
            sent_copies_unwanted,
            follow_ups_pending,
            // Held by themselves ([`Mailbox::hold_changes_from_file`]).
            contacts: _,
            contact_changes: _,
            events: _,
            event_changes: _,
            event_checks: _,
            tasks: _,
            task_gone: _,
            rules: _,
            rule_gone: _,
            junk: _,
            junk_accounts: _,
            from_file: _,
            mail_from_file: _,
            // What is here alone, what a server said, and how things are shown.
            version: _,
            draft_tag: _,
            account_order: _,
            default_account_id: _,
            contact_folders: _,
            contact_place: _,
            calendars: _,
            notes: _,
            journal: _,
            categories: _,
            signatures: _,
            dav_said: _,
            shared_task_lists: _,
            local_tasks: _,
            task_place: _,
            search_favorites: _,
            all_accounts_favorites: _,
            favorites_from_server: _,
            server_categories: _,
            local_categories: _,
            category_writes: _,
            own_lists_began: _,
            zone: _,
            redecoded: _,
            unhollowed: _,
            imap_windowed: _,
            public_keys: _,
            device_limits: _,
            next_id: _,
            organisation_domains: _,
            // Drafts and copies on a server that are hidden here; nothing is asked of it for them.
            refused_copies: _,
            sent_drafts_left: _,
            // Not in the file.
            categories_found: _,
            category_stamp: _,
            rule_work: _,
            tasks_awaiting_message: _,
            moved_across: _,
            gone_with_folders: _,
        } = self;
        let places = Places::of(self);
        for m in messages.values() {
            self.message_waiting(m, &places, see);
        }
        for p in pending {
            see(match p {
                Pending::Delete { account, seen, .. } => {
                    Waits::new(HeldKind::Mail, 0, *account, seen.as_ref().map_or("", |s| s.subject.as_str()), HeldAct::Delete)
                }
                Pending::Move { message, to, .. } => self.moved(*message, *to),
            });
        }
        for q in queued {
            see(match q {
                Queued::DeleteFolder { account, shown, .. } => Waits::new(HeldKind::Folder, 0, *account, &shown.name, HeldAct::Delete),
                Queued::DeleteMessage { account, kept, .. } => {
                    Waits::new(HeldKind::Mail, 0, *account, kept.as_deref().map_or("", |m| m.subject.as_str()), HeldAct::Delete)
                }
                Queued::CopyMessage { copy, .. } => self.moved(*copy, self.message(*copy).map_or(0, |m| m.folder)),
                Queued::PlaceMessage { message, .. } => self.moved(*message, self.message(*message).map_or(0, |m| m.folder)),
            });
        }
        for f in folders {
            harmless(f);
            // (An IMAP or JMAP server is told nothing of a folder by itself.)
            let kind = places.accounts.get(&f.account).map(|a| a.kind);
            if !matches!(kind, Some(AccountKind::Microsoft | AccountKind::Exchange)) {
                continue;
            }
            let waits = match &f.server {
                // (One the file says waits for its server's listing is made there all the same once
                // that doesn't have it.)
                None if f.awaiting_listing && self.from_file.why == CameFrom::Update => None,
                None => {
                    (f.kind == FolderKind::Custom || (f.kind == FolderKind::Archive && kind == Some(AccountKind::Exchange))).then_some(HeldAct::Make)
                }
                Some(s) if s.well_known || f.kind != FolderKind::Custom => None,
                Some(s) => {
                    let parent = f.parent.and_then(|p| places.folders.get(&p));
                    (f.name != s.name || parent.map_or("", |p| p.server.as_ref().map_or("", |s| s.id.as_str())) != s.parent)
                        .then_some(HeldAct::Change)
                }
            };
            // (That Archive is made only for mail put into it.)
            if let Some(act) = waits
                && (f.kind == FolderKind::Custom || places.with_mail.contains(&f.id))
            {
                see(Waits::new(HeldKind::Folder, 0, f.account, &f.name, act));
            }
        }
        for (owner, synced) in synced_categories.iter().filter(|(owner, _)| places.accounts.get(owner).is_some_and(|a| a.kind.has_server())) {
            // (By the names' keys, once each: a file's lists may be long.)
            let local: HashSet<String> = self.local_categories.get(owner).into_iter().flatten().map(|name| category_key(name)).collect();
            let there: HashMap<String, Vec<&crate::Category>> = by_key(synced.iter());
            let here = account_categories.get(owner).map(Vec::as_slice).unwrap_or_default();
            let here: Vec<(String, &crate::Category)> =
                here.iter().map(|c| (category_key(&c.name), c)).filter(|(_, c)| !local.contains(&category_key(c.name.trim()))).collect();
            for (key, c) in &here {
                let same = there.get(key).map(Vec::as_slice).unwrap_or_default();
                if !same.contains(c) {
                    see(Waits::new(HeldKind::Category, 0, *owner, &c.name, if same.is_empty() { HeldAct::Make } else { HeldAct::Change }));
                }
            }
            let here: HashSet<&str> = here.iter().map(|(key, _)| key.as_str()).collect();
            for s in synced.iter().filter(|s| !here.contains(category_key(&s.name).as_str())) {
                see(Waits::new(HeldKind::Category, 0, *owner, &s.name, HeldAct::Delete));
            }
        }
        let swept = category_sweeps.iter().flat_map(|(owner, all)| all.iter().map(|s| (*owner, &s.to)));
        for (owner, name) in swept.chain(category_renames.iter().flat_map(|(owner, all)| all.values().map(|to| (*owner, to)))) {
            see(Waits::new(HeldKind::Category, 0, owner, name, HeldAct::Change));
        }
        if !reminder_actions.is_empty() {
            let titles: HashMap<(Id, &str), &str> =
                self.events.values().map(|e| ((e.origin.account, e.origin.id.as_str()), e.title.as_str())).collect();
            for a in reminder_actions {
                let title = titles.get(&(a.account, a.remote.as_str())).copied().unwrap_or_default();
                see(Waits::new(HeldKind::Reminder, 0, a.account, title, HeldAct::Change));
            }
        }
        for c in clear_markers {
            see(Waits::new(HeldKind::Draft, 0, c.account, "", HeldAct::Delete));
        }
        // (A reminder "if nobody replies" flags the mail it is for, on its server too.)
        for _ in follow_ups_pending {
            see(Waits::new(HeldKind::Reminder, 0, 0, "", HeldAct::FlagLater));
        }
        for (account, ..) in sent_copies_unwanted {
            see(Waits::new(HeldKind::Mail, 0, *account, "", HeldAct::Delete));
        }
        for a in accounts {
            for kept in &a.snoozes_kept {
                see(Waits { into: kept.snooze.from, ..Waits::new(HeldKind::Mail, 0, a.id, &kept.seen.subject, HeldAct::Return) });
            }
        }
    }

    fn moved(&self, id: Id, to: Id) -> Waits<'_> {
        let (account, subject) = self.message(id).map_or((0, ""), |m| (m.account, m.subject.as_str()));
        Waits { into: to, ..Waits::new(HeldKind::Mail, id, account, subject, HeldAct::Move) }
    }

    /// What of the message `m` waits, of [`Mailbox::each_mail_waiting`].
    fn message_waiting<'a>(&'a self, m: &'a Message, places: &Places<'a>, see: &mut dyn FnMut(Waits<'a>)) {
        if m.moving_out.is_some() {
            see(self.moved(m.id, m.folder));
        }
        let Some(account) = places.accounts.get(&m.account) else { return };
        // (What is in an Outbox is sent, and held as that.)
        let folder = places.folders.get(&m.folder);
        let queued = folder.is_some_and(|f| f.kind == FolderKind::Outbox);
        if let Some(draft) = &m.server_draft {
            // (Each field is named, so that a new one is looked at here.)
            let ServerDraft {
                pending: _,
                marker: _,
                clear_looked: _,
                // What the server had of it, and how often it was saved here.
                of: _,
                synced: _,
                saves: _,
                theirs: _,
                earlier: _,
                other: _,
            } = draft;
            if draft.pending && !queued {
                see(Waits::new(HeldKind::Draft, m.id, m.account, &m.subject, HeldAct::Change));
            }
            // (A copy a save may have left on the server of one that goes Encrypted, looked for there.)
            let sealed = m.encrypt == Some(true) || m.encrypt_with.is_some() || m.sealed_draft || m.local_only || account.encryption.when_possible;
            if sealed && !draft.clear_looked && !draft.marker.is_empty() && (!m.draft || m.local_only) {
                see(Waits::new(HeldKind::Draft, m.id, m.account, &m.subject, HeldAct::Delete));
            }
        }
        if let Some(z) = m.snooze.filter(|z| z.waiting()) {
            see(Waits { acts: vec![HeldAct::Return], ..self.moved(m.id, z.from) });
        }
        if m.follow_up.is_some_and(will_flag) {
            see(Waits::new(HeldKind::Reminder, m.id, m.account, &m.subject, HeldAct::FlagLater));
        }
        if queued {
            return;
        }
        let mut marks = Vec::new();
        let mut mark = |is: bool, act: HeldAct| {
            if is && !marks.contains(&act) {
                marks.push(act);
            }
        };
        mark(m.gmail_move_waiting().is_some(), HeldAct::GmailCategory);
        let (read, flag) = (
            if m.read { HeldAct::MarkRead } else { HeldAct::MarkUnread },
            if m.flag == FlagStatus::None { HeldAct::ClearFlag } else { HeldAct::Flag },
        );
        if let Some(base) = m.synced.filter(|base| base.uid == m.uid) {
            let here = RemoteFlags::of(m, base.uid);
            mark(here.read != base.read, read);
            mark(here.flagged != base.flagged, flag);
            mark(here.answered != base.answered, HeldAct::Answered);
            if account.kind == AccountKind::Imap {
                let (add, remove) = keywords::changes(m, |name| places.listed(self, m.account, name));
                mark(!add.is_empty() || !remove.is_empty(), HeldAct::Categories);
            }
        }
        // (One the file says is gone from there too: a listing may find it there after all.)
        if let Some(s) = m.server.as_ref().filter(|s| !s.id.is_empty()) {
            let jmap = account.kind == AccountKind::Jmap;
            mark(m.read != s.read.unwrap_or(false), read);
            if jmap {
                mark(m.answered != s.answered, HeldAct::Answered);
                mark(m.forwarded != s.forwarded, HeldAct::Forwarded);
                mark((m.flag == FlagStatus::Flagged) != (s.flag == FlagStatus::Flagged), flag);
            } else {
                mark(m.flag != s.flag || (m.flag == FlagStatus::Flagged && m.flag_due != s.flag_due), flag);
                mark(m.categories != s.categories && keys(&m.categories) != keys(&s.categories), HeldAct::Categories);
                mark(m.server_draft.is_none() && m.importance != s.importance, HeldAct::Importance);
            }
            let there = folder.and_then(|f| f.server.as_ref()).is_some_and(|f| f.id == s.folder);
            // (Refused before, or filed there by the server itself: not asked for.)
            let sent = m.sent_here && folder.is_some_and(|f| f.kind == FolderKind::Sent) && places.drafts.contains(s.folder.as_str());
            if !there && (jmap || (s.refused_move != Some(m.folder) && !sent)) {
                see(self.moved(m.id, m.folder));
            }
        }
        if let Some(first) = marks.first().copied() {
            see(Waits { acts: marks, ..Waits::new(HeldKind::Mail, m.id, m.account, &m.subject, first) });
        }
    }

    /// The owner won't have what is held of the mail sent: it is as its server has it again, as far
    /// as that is known here, and each folder is read afresh for the rest. What no server has stays
    /// on this computer.
    pub fn drop_held_mail(&mut self) {
        // (Looked up, not looked for: a file may have any number of moves.)
        let mut named: HashMap<(Id, String), Id> = HashMap::new();
        for f in self.folders.iter().filter(|f| !self.pending.is_empty() && !f.remote.is_empty()) {
            named.entry((f.account, f.remote.clone())).or_insert(f.id);
        }
        let mut taken: HashSet<(Id, u32)> = self.messages.values().filter(|_| !named.is_empty()).map(|m| (m.folder, m.uid)).collect();
        for p in std::mem::take(&mut self.pending) {
            let Pending::Move { account, message, from, uid, synced, .. } = p else { continue };
            let Some(back) = named.get(&(account, from)).copied() else { continue };
            if !taken.contains(&(back, uid))
                && let Ok(m) = self.message_mut(message)
                && m.account == account
                && m.uid == 0
            {
                (m.folder, m.uid, m.synced) = (back, uid, synced);
                taken.insert((back, uid));
            }
        }
        let queued = std::mem::take(&mut self.queued);
        self.drop_queued(queued);
        let there: HashMap<(Id, String), Id> =
            self.folders.iter().filter_map(|f| f.server.as_ref().map(|s| ((f.account, s.id.clone()), f.id))).collect();
        let outboxes: BTreeSet<Id> = self.folders.iter().filter(|f| f.kind == FolderKind::Outbox).map(|f| f.id).collect();
        let waiting: Vec<Id> = self.messages.values().filter(|m| !outboxes.contains(&m.folder)).map(|m| m.id).collect();
        for id in waiting {
            let Some(mut m) = self.message(id).cloned() else { continue };
            let was = m.clone();
            (m.moving_out, m.snooze) = (None, m.snooze.filter(|z| !z.waiting()));
            m.follow_up = m.follow_up.filter(|f| !will_flag(*f));
            if let Some(draft) = m.server_draft.as_mut() {
                (draft.pending, draft.clear_looked) = (false, true);
            }
            if m.gmail_move_waiting().is_some() {
                m.gmail_category = m.gmail_synced;
            }
            if let Some(base) = m.synced.filter(|base| m.uid != 0 && base.uid == m.uid) {
                (m.read, m.answered) = (base.read, base.answered);
                if base.flagged != (m.flag == FlagStatus::Flagged) {
                    m.flag = if base.flagged { FlagStatus::Flagged } else { FlagStatus::None };
                }
                // (A category put on here stays here; one taken off comes back with the server's word.)
                let (add, remove) = keywords::changes(&m, |_| true);
                m.keywords.took(&[], &remove, &add);
            }
            if let Some(s) = m.server.clone().filter(|s| !s.id.is_empty()) {
                (m.read, m.flag, m.flag_due) = (s.read.unwrap_or(false), s.flag, s.flag_due);
                if self.account(m.account).is_some_and(|a| a.kind == AccountKind::Jmap) {
                    (m.answered, m.forwarded) = (s.answered, s.forwarded);
                } else {
                    (m.categories, m.importance) = (s.categories.clone(), s.importance);
                }
                match there.get(&(m.account, s.folder.clone())) {
                    Some(folder) => m.folder = *folder,
                    // (Nothing here is that folder: the message is this computer's own, and the
                    // server's comes down again where it is.)
                    None => (m.server, m.server_draft) = (None, None),
                }
            }
            if m != was
                && let Ok(now) = self.message_mut(id)
            {
                *now = m;
            }
        }
        let moved: Vec<(Id, Option<Id>)> = self
            .folders
            .iter()
            .filter_map(|f| f.server.as_ref().filter(|s| !s.well_known).map(|s| (f.id, there.get(&(f.account, s.parent.clone())).copied())))
            .collect();
        for (id, parent) in moved {
            if let Ok(f) = self.folder_mut(id)
                && f.kind == FolderKind::Custom
                && let Some(s) = &f.server
            {
                (f.name, f.parent) = (s.name.clone(), parent);
            }
        }
        for f in &mut self.folders {
            // (Read again from its start: what was deleted here comes back.)
            f.imap_status = None;
            if let Some(s) = f.server.as_mut() {
                s.sync_state.clear();
                (s.counts, s.relist, s.relist_gen) = (None, true, s.relist_gen.wrapping_add(1));
            }
        }
        self.keep_unsent_folders_here();
        for (owner, synced) in &self.synced_categories {
            let local: Vec<_> =
                self.account_categories.get(owner).into_iter().flatten().filter(|c| self.category_is_local(*owner, &c.name)).cloned().collect();
            self.account_categories.insert(*owner, synced.iter().cloned().chain(local).collect());
        }
        self.category_sweeps.clear();
        self.category_renames.clear();
        self.reminder_actions.clear();
        self.clear_markers.clear();
        self.sent_copies_unwanted.clear();
        self.follow_ups_pending.clear();
        self.accounts.iter_mut().for_each(|a| a.snoozes_kept.clear());
        // (Should anything of it be left, it is still held, and still shown.)
        let mut left = false;
        self.each_mail_waiting(&mut |_| left = true);
        self.from_file.mail = left;
    }

    /// What `queued` says of mail, which waits no more, goes undone.
    fn drop_queued(&mut self, queued: Vec<Queued>) {
        for q in queued {
            // (A copy the server never made is no message of its folder there: it is one of this
            // computer's own.)
            if let Queued::CopyMessage { copy: id, .. } | Queued::PlaceMessage { message: id, .. } = q
                && let Ok(m) = self.message_mut(id)
            {
                m.placed.clear();
            }
        }
    }

    /// The folders no server has, of an account whose server would be told to make them, go; the mail
    /// in them goes into the folder for imported mail on this computer.
    fn keep_unsent_folders_here(&mut self) {
        let makes: BTreeSet<Id> =
            self.accounts.iter().filter(|a| matches!(a.kind, AccountKind::Microsoft | AccountKind::Exchange)).map(|a| a.id).collect();
        let updated = self.from_file.why == CameFrom::Update;
        let unsent = |f: &&Folder| makes.contains(&f.account) && f.server.is_none() && !(f.awaiting_listing && updated);
        let custom: Vec<Id> = self.folders.iter().filter(unsent).filter(|f| f.kind == FolderKind::Custom).map(|f| f.id).collect();
        let from: BTreeSet<Id> =
            self.folders.iter().filter(unsent).filter(|f| f.kind == FolderKind::Archive).map(|f| f.id).chain(custom.iter().copied()).collect();
        let mail: Vec<Id> = self.messages.values().filter(|m| from.contains(&m.folder)).map(|m| m.id).collect();
        if !mail.is_empty() {
            let Ok(into) = self.imported_folder(false) else { return };
            let local = self.local_account();
            for id in mail {
                if let Ok(m) = self.message_mut(id) {
                    (m.account, m.folder, m.uid, m.synced, m.server, m.server_draft) = (local, into, 0, None, None, None);
                }
            }
        }
        self.remove_folders(&custom);
        for a in &mut self.accounts {
            a.snoozed_folder = a.snoozed_folder.filter(|f| !custom.contains(f));
        }
    }
}

/// The mailbox's accounts and folders by what a message names them with, each found once.
struct Places<'a> {
    accounts: HashMap<Id, &'a Account>,
    folders: HashMap<Id, &'a Folder>,
    with_mail: HashSet<Id>,
    /// What the servers call the Drafts folders.
    drafts: HashSet<&'a str>,
    /// The keys of the categories an account's items use, of each account asked about.
    categories: std::cell::RefCell<HashMap<Id, HashSet<String>>>,
}

impl<'a> Places<'a> {
    fn of(mb: &'a Mailbox) -> Places<'a> {
        let drafts = mb.folders.iter().filter(|f| f.kind == FolderKind::Drafts).filter_map(|f| f.server.as_ref());
        Places {
            // (The first of an id, as everywhere.)
            accounts: mb.accounts.iter().rev().map(|a| (a.id, a)).collect(),
            folders: mb.folders.iter().rev().map(|f| (f.id, f)).collect(),
            with_mail: mb.messages.values().map(|m| m.folder).collect(),
            drafts: drafts.map(|s| s.id.as_str()).collect(),
            categories: Default::default(),
        }
    }

    /// [`Mailbox::category_of`] finds one.
    fn listed(&self, mb: &Mailbox, account: Id, name: &str) -> bool {
        let mut known = self.categories.borrow_mut();
        let keys = known.entry(account).or_insert_with(|| mb.categories_of(account).iter().map(|c| category_key(&c.name)).collect());
        keys.contains(&category_key(name.trim()))
    }
}

fn keys(names: &[String]) -> HashSet<String> {
    names.iter().map(|name| category_key(name)).collect()
}

fn by_key<'a>(of: impl Iterator<Item = &'a crate::Category>) -> HashMap<String, Vec<&'a crate::Category>> {
    let mut all: HashMap<String, Vec<&crate::Category>> = HashMap::new();
    for c in of {
        all.entry(category_key(&c.name)).or_default().push(c);
    }
    all
}

#[cfg(test)]
#[path = "from_file_tests.rs"]
mod tests;

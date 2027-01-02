// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars over Exchange Web Services ([MS-OXWSCORE], [MS-OXWSCAL]): `FindFolder`, `FindItem`,
//! `CreateItem`, `UpdateItem` and `DeleteItem`.
//!
//! The shapes are the service's own: a calendar item is a `t:CalendarItem`. What is read goes into
//! the model's own remote shape ([`RemoteEvent`]) so that the engine merges it exactly as a
//! Microsoft account's calendar is merged.
//!
//! **What the server says is hostile.** Every text is cut as it is read, every list is capped,
//! every id is held to what an id may be, and a folder or item that can't be read is passed over
//! rather than taken for something else. Nothing here runs, fetches or follows anything.
//!
//! A folder is read in the mailbox the request names (a shared mailbox open under the account):
//! `t:DistinguishedFolderId` carries a `t:Mailbox` and every item is then read in that mailbox
//! with the owner's own sign-in.

use mailcraft_model::contact_sync::{self, ContactField};
use mailcraft_model::remote::{RemoteContact, RemoteEvent, RemoteEventKind};
use mailcraft_model::{Address, Attendee, Freq, Importance, Labeled, PostalAddress, Recurrence, Response, ResponseOptions, ShowAs};
use mailcraft_time::{Date, DateTime, Timestamp, Weekday};

use crate::error::Error;
use crate::reply::Reply;
use crate::soap::{Element, MESSAGES, TYPES};
use crate::xml::Node;

/// The most items one page asks for.
pub const MAX_PAGE: u32 = 512;
/// The longest text kept in a field that is one line, in characters.
const MAX_LINE: usize = 500;
/// The longest description or note kept: as much as the mailbox keeps.
const MAX_TEXT: usize = 100_000;
const MAX_PEOPLE: usize = 500;
/// Most people a meeting is forwarded to at once.
pub(crate) const MAX_FORWARD: usize = 100;
const MAX_CATEGORIES: usize = 50;
const MAX_CATEGORY: usize = 255;

/// The folder class of a calendar.
pub const CALENDAR_CLASS: &str = "IPF.Appointment";
/// The folder class of a contacts folder.
pub const CONTACTS_CLASS: &str = "IPF.Contact";
/// Most entries one of a contact's dictionaries keeps: e-mail addresses, numbers, addresses.
const MAX_ENTRIES: usize = 50;

/// A page of a calendar folder's items.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ItemsPage {
    /// The items of the page.
    pub items: Vec<RemoteEvent>,
    /// This page reaches the end (`IncludesLastItemInRange`).
    pub last: bool,
    /// How many items the server put in the page, read or not: what the next page's offset moves
    /// by, so that an item that can't be read is neither read twice nor ends the listing.
    pub listed: usize,
}

impl std::fmt::Debug for ItemsPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemsPage").field("items", &self.items.len()).field("last", &self.last).finish()
    }
}

/// `SyncFolderItems` for a calendar or contacts folder, asking only how many of its items changed
/// since a state, by their ids ([MS-OXWSSYNC]): what a run reads of those folders is read by
/// `FindItem` and `GetItem`, and this says whether there is anything to read again (#2594).
#[derive(Clone, PartialEq, Eq)]
pub struct ChangesSince {
    folder: String,
    state: String,
}

/// One page of [`ChangesSince`]: the state to go on from, whether it reaches the last change, and
/// how many changes of any kind it holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// The state to go on from.
    pub state: String,
    /// The page reaches the last change the server has (`IncludesLastItemInRange`).
    pub last: bool,
    /// How many changes the page holds.
    pub changes: usize,
}

impl ChangesSince {
    /// The changes of `folder` (its server id) since `state` (empty: from its start).
    pub fn new(folder: &str, state: &str) -> Self {
        Self { folder: folder.to_owned(), state: state.to_owned() }
    }

    /// The operation: the items' ids alone, as many changes as a page may hold.
    pub fn element(&self) -> Element {
        let shape = Element::new("m:ItemShape").child(Element::new("t:BaseShape").text("IdOnly"));
        let folder = Element::new("m:SyncFolderId").child(Element::new("t:FolderId").attr("Id", &self.folder));
        let mut operation = Element::new("m:SyncFolderItems").child(shape).child(folder);
        if !self.state.is_empty() {
            operation = operation.child(Element::new("m:SyncState").text(&self.state));
        }
        operation.child(Element::new("m:MaxChangesReturned").text(&MAX_PAGE.to_string())).child(Element::new("m:SyncScope").text("NormalItems"))
    }

    /// The server's answer: a state it no longer knows is [`Error::Server`], as any refusal.
    pub fn answer(&self, reply: &Reply) -> Result<Changed, Error> {
        let messages = reply.messages("SyncFolderItems")?;
        let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
        let node = message.ok()?;
        let state = node.child_in(MESSAGES, "SyncState").map(|n| n.text.trim().to_owned()).filter(|s| !s.is_empty()).ok_or(Error::Unexpected)?;
        let last = node.child_in(MESSAGES, "IncludesLastItemInRange").is_none_or(|n| n.text.trim() != "false");
        let changes = node.child_in(MESSAGES, "Changes").map_or(0, |changes| changes.children.iter().filter(|c| *c.namespace == *TYPES).count());
        Ok(Changed { state, last, changes })
    }
}

/// The request `FindItem` for a folder, with all of an item's properties.
#[derive(Clone, PartialEq, Eq)]
pub struct FindItems {
    folder: String,
    /// A calendar stretch (from, up to), as instants: read as a `CalendarView`.
    view: Option<(Timestamp, Timestamp)>,
    offset: u32,
    max: u32,
    /// Ask for no properties beyond the shape's own: a server that answers a calendar view of
    /// another mailbox's folder with nothing when it is asked for added properties (Grommunio
    /// does) still gives the items.
    plain: bool,
    /// The mailbox whose default calendar an empty `folder` is (a shared mailbox's address).
    mailbox: String,
    /// Only the item that carries this mark ([`RemoteEvent::token`]), anywhere in the folder.
    marked: Option<String>,
}

impl std::fmt::Debug for FindItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FindItems").field("view", &self.view.is_some()).field("offset", &self.offset).finish()
    }
}

impl FindItems {
    /// Reads `max` items of `folder` (its server id; empty: the account's default calendar) from
    /// `offset`.
    pub fn new(folder: &str, offset: u32, max: u32) -> Self {
        Self { folder: folder.to_owned(), view: None, offset, max: max.clamp(1, MAX_PAGE), plain: false, mailbox: String::new(), marked: None }
    }

    /// An empty folder is the default calendar of `mailbox` (a shared mailbox's address).
    #[must_use]
    pub fn in_mailbox(mut self, mailbox: &str) -> Self {
        mailbox.trim().clone_into(&mut self.mailbox);
        self
    }

    /// Only the item that carries `token`, wherever in the folder it is: a new event whose
    /// making may have reached the server is looked for so, and not made twice.
    #[must_use]
    pub fn marked(mut self, token: &str) -> Self {
        self.marked = Some(token.to_owned());
        self.view = None;
        self.offset = 0;
        self
    }

    /// Asks for nothing beyond `BaseShape` (for a folder of another mailbox, where a server may
    /// answer an added property with an empty page).
    #[must_use]
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    /// Reads the calendar stretch `from` to `to` instead of a page: a `CalendarView` expands a
    /// recurring series into the occurrences that fall in it.
    #[must_use]
    pub fn view(mut self, from: Timestamp, to: Timestamp) -> Self {
        self.view = Some((from, to.max(from.saturating_add(1))));
        self.offset = 0;
        self
    }

    /// The operation as the schema has it. A list gives a summary of each item, never its body,
    /// its people or its rule (Exchange Server refuses those in `FindItem`,
    /// `ErrorInvalidPropertyForOperation`): only what tells the items apart and where they fall.
    /// The rest comes with [`GetCalendarItems`].
    pub fn element(&self) -> Element {
        let mut shape = Element::new("m:ItemShape").child(Element::new("t:BaseShape").text("IdOnly"));
        if !self.plain {
            shape = shape.child(
                LIST_FIELDS
                    .iter()
                    .fold(Element::new("t:AdditionalProperties"), |list, uri| list.child(Element::new("t:FieldURI").attr("FieldURI", uri))),
            );
        }
        let page = match self.view {
            Some((from, to)) => Element::new("m:CalendarView")
                .attr("StartDate", &mailcraft_time::format_iso_utc(from))
                .attr("EndDate", &mailcraft_time::format_iso_utc(to))
                .attr("MaxEntriesReturned", &self.max.to_string()),
            None => Element::new("m:IndexedPageItemView")
                .attr("MaxEntriesReturned", &self.max.to_string())
                .attr("Offset", &self.offset.to_string())
                .attr("BasePoint", "Beginning"),
        };
        let folder = folder_element(&self.folder, &self.mailbox);
        let mut find = Element::new("m:FindItem").attr("Traversal", "Shallow").child(shape).child(page);
        if let Some(token) = &self.marked {
            let constant = Element::new("t:FieldURIOrConstant").child(Element::new("t:Constant").attr("Value", token));
            find = find.child(Element::new("m:Restriction").child(Element::new("t:IsEqualTo").child(token_uri()).child(constant)));
        }
        find.child(Element::new("m:ParentFolderIds").child(folder))
    }

    /// The server's answer.
    pub fn answer(&self, reply: &Reply) -> Result<ItemsPage, Error> {
        let messages = reply.messages("FindItem")?;
        let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
        let node = message.ok()?;
        let root = node.child_in(MESSAGES, "RootFolder").ok_or(Error::Unexpected)?;
        let mut page = ItemsPage::default();
        if let Some(items) = root.child_in(TYPES, "Items") {
            for item in &items.children {
                if *item.namespace != *TYPES {
                    continue;
                }
                page.listed = page.listed.saturating_add(1);
                if let Some(read) = read_listed(item) {
                    page.items.push(read);
                }
            }
        }
        page.last = crate::reply::includes_last(root.attribute("IncludesLastItemInRange"));
        Ok(page)
    }
}

/// What a list asks of each item: enough to tell it apart and place it.
const LIST_FIELDS: [&str; 6] =
    ["calendar:Start", "calendar:End", "calendar:IsAllDayEvent", "calendar:CalendarItemType", "calendar:UID", "item:LastModifiedTime"];

/// What [`GetCalendarItems`] asks of each item beyond `AllProperties`: what a server leaves out of
/// it (Grommunio's leaves out the body and the people invited) and what is MailCraft's own.
const ITEM_FIELDS: [&str; 18] = [
    "item:Body",
    "item:Categories",
    "item:ReminderIsSet",
    "item:ReminderMinutesBeforeStart",
    "item:Sensitivity",
    "item:HasAttachments",
    "item:LastModifiedTime",
    "calendar:UID",
    "calendar:RequiredAttendees",
    "calendar:OptionalAttendees",
    "calendar:StartTimeZone",
    "calendar:EndTimeZone",
    "calendar:OriginalStart",
    "calendar:Recurrence",
    "calendar:IsResponseRequested",
    "calendar:AllowNewTimeProposal",
    "calendar:MyResponseType",
    "calendar:IsCancelled",
];

/// Most items one `GetItem` asks for: with notes of up to [`MAX_TEXT`] characters each, an
/// answer stays well within what one answer may weigh.
pub const GET_BATCH: usize = 25;

/// What a server gave of one item asked for whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    /// The item.
    Item(Box<RemoteEvent>),
    /// There is no such item (`ErrorItemNotFound`).
    Gone,
    /// It couldn't be read: any other answer.
    Failed,
}

impl Got {
    /// The item, when it was read.
    pub fn event(self) -> Option<RemoteEvent> {
        match self {
            Got::Item(event) => Some(*event),
            Got::Gone | Got::Failed => None,
        }
    }
}

/// `GetItem` of calendar items, whole: at most [`GET_BATCH`] to a request.
#[derive(Clone, PartialEq, Eq)]
pub struct GetCalendarItems {
    ids: Vec<String>,
}

impl std::fmt::Debug for GetCalendarItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GetCalendarItems").field("ids", &self.ids.len()).finish()
    }
}

impl GetCalendarItems {
    /// The first [`GET_BATCH`] of `ids` that can be ids.
    pub fn new(ids: &[String]) -> Self {
        Self { ids: ids.iter().filter(|id| crate::folder::valid_id(id)).take(GET_BATCH).cloned().collect() }
    }

    /// The ids asked for, in order.
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// The operation as the schema has it.
    pub fn element(&self) -> Element {
        let listed =
            ITEM_FIELDS.iter().fold(Element::new("t:AdditionalProperties"), |list, uri| list.child(Element::new("t:FieldURI").attr("FieldURI", uri)));
        let shape = Element::new("m:ItemShape")
            .child(Element::new("t:BaseShape").text("AllProperties"))
            .child(Element::new("t:BodyType").text("Text"))
            .child(listed.child(token_uri()));
        let ids = self.ids.iter().fold(Element::new("m:ItemIds"), |list, id| list.child(Element::new("t:ItemId").attr("Id", id)));
        Element::new("m:GetItem").child(shape).child(ids)
    }

    /// Whether the answer's successes name items other than the ones asked at their places: a
    /// server that answers out of order pairs every message with the wrong id, and then neither
    /// a success naming another item nor a "not found" is the word of the item standing at its
    /// place. Such an answer is worth nothing per item; the read asks the items one at a time,
    /// where the pairing can't be mixed up (#1270 review).
    pub fn misaligned(&self, reply: &Reply) -> bool {
        match reply.messages("GetItem") {
            Ok(messages) => misordered(&messages, &self.ids),
            Err(_) => false,
        }
    }

    /// Whether the answer carried more than the items asked: an extra row, or a success row
    /// with a second container, a second item, or a lone item whose id the request never named
    /// — an item nobody asked for, possibly one the listing left out while it still stands on
    /// the server. The rows fail and the asked items are read again one at a time, where the
    /// stranger's word is lost, so a read that retries must not take its inventory as settled
    /// on these answers' strength (#1270 review rounds 33 and 34).
    pub fn carries_extra(&self, reply: &Reply) -> bool {
        let Ok(messages) = reply.messages("GetItem") else { return false };
        messages.len() > self.ids.len() || messages.iter().any(|message| message.ok().is_ok_and(|node| carries_unasked(node, &self.ids)))
    }

    /// Each item asked for, in order: one the server answered with an error for fails alone.
    pub fn answer(&self, reply: &Reply) -> Result<Vec<Got>, Error> {
        let messages = reply.messages("GetItem")?;
        // (Out of order, no row of the answer is any one item's word — least of all a "not
        // found", which could take a living item away on another id's account. Those rows fail;
        // only a one-item answer, which can't be mispaired, settles them (#1270 review).)
        let ordered = !misordered(&messages, &self.ids);
        let too_many = messages.len() > self.ids.len();
        let mut out: Vec<Got> = messages
            .iter()
            .zip(self.ids.iter())
            .map(|(message, asked)| match message.ok() {
                // (An answer with more rows than were asked carried items nobody asked for:
                // place by place it can't be paired, and a stranger it dropped may be an item
                // the listing left out that still stands on the server — answering as if the
                // fetch settled only what was asked would let the merge take it away. The rows
                // fail and are asked again one at a time, where an answer can't carry a
                // stranger along (#1270 review round 28).)
                Ok(_) if too_many => Got::Failed,
                Ok(node) => sole_items(node)
                    // (A success row holds one container with one item: a second of either is a
                    // stranger the read didn't ask for, with the same gap (#1270 review round
                    // 28, containers round 32).)
                    .and_then(|items| {
                        let mut typed = items.children.iter().filter(|c| *c.namespace == *TYPES);
                        let (Some(only), None) = (typed.next(), typed.next()) else { return None };
                        read_calendar(only)
                    })
                    // (An item under another id than was asked for is not this one's answer: it
                    // may not stand in for the asked item, and the read of the asked one isn't
                    // whole (#1365 review).)
                    .filter(|event| event.id == *asked)
                    .map_or(Got::Failed, |event| Got::Item(Box::new(event))),
                // (A "not found" only settles the item it stands alone for: in an answer of
                // several rows the successes prove their own places, never an error row's —
                // the server may answer errors out of step with the request, and one row's
                // "not found" would take a living item away on another id's account. The row
                // fails, and the read asks it again on its own, where an answer can't be
                // mispaired (#1270 review round 21).)
                Err(Error::Server(crate::error::ResponseCode::ItemNotFound)) if ordered && self.ids.len() == 1 => Got::Gone,
                Err(_) => Got::Failed,
            })
            .collect();
        // (A server that answers for fewer than were asked: the rest are unread.)
        out.resize(self.ids.len(), Got::Failed);
        Ok(out)
    }
}

/// The one `m:Items` container of a success row: a row with a second container carries an
/// item nobody asked for besides the one in the first — taking the first alone would answer
/// the ask while a stranger rides along unread, which is what the single-container rule for
/// typed items guards against one level in (#1270 review round 32).
fn sole_items(node: &Node) -> Option<&Node> {
    let mut containers = node.children.iter().filter(|child| child.is(MESSAGES, "Items"));
    let (Some(only), None) = (containers.next(), containers.next()) else { return None };
    Some(only)
}

/// Whether a success row carries more than the one item asked: a second `m:Items` container,
/// or a second typed item standing in the first one. The row fails the sole-item check and the
/// asked items are read again one at a time, where the stranger's word is lost — a read that
/// retries must not take its inventory as settled on such answers' strength (#1270 review
/// round 33).
fn carries_stranger(node: &Node) -> bool {
    let mut containers = node.children.iter().filter(|child| child.is(MESSAGES, "Items"));
    let Some(first) = containers.next() else { return false };
    containers.next().is_some() || first.children.iter().filter(|child| *child.namespace == *TYPES).take(2).count() > 1
}

/// Whether a success row carries an item the request never named: the shapes
/// [`carries_stranger`] knows, or a lone item whose id stands outside the whole ask. An
/// answer that swaps C into B's place keeps the row count and every row's layout intact, so
/// only a check against the whole request notices it — and a pure reorder of the asked ids
/// stays recoverable on this check, because each named id was asked for (#1270 review
/// round 34).
fn carries_unasked(node: &Node, asked: &[String]) -> bool {
    if carries_stranger(node) {
        return true;
    }
    let Some(items) = sole_items(node) else { return false };
    let mut typed = items.children.iter().filter(|child| *child.namespace == *TYPES);
    let (Some(only), None) = (typed.next(), typed.next()) else { return false };
    item_id(only).is_some_and(|(named, _)| !asked.contains(&named))
}

/// Whether the success row at `place` can't be paired with the id asked there: it holds no
/// single item, or an item whose id can't be read, or one named otherwise than the id asked at
/// its place. An error row is no row to pair.
fn row_misplaced(place: usize, message: &crate::reply::Message<'_>, ids: &[String]) -> bool {
    let Ok(node) = message.ok() else { return false };
    // (A success row holds exactly one item in one container: one with none, with several, or
    // with a second container, can't say which of the asked ids it stands for, and no "not
    // found" elsewhere in the answer may be paired with a place on its strength - the row may be
    // the very item another row says is gone (#1270 review, containers round 33).)
    let Some(items) = sole_items(node) else { return true };
    let mut typed = items.children.iter().filter(|c| *c.namespace == *TYPES);
    let (Some(only), None) = (typed.next(), typed.next()) else { return true };
    // (An item whose id can't be read names nobody: the row is no proof of its place either — a
    // "not found" elsewhere in the answer may be this very item's (#1270 review).)
    match item_id(only) {
        None => true,
        Some((named, _)) => ids.get(place).is_some_and(|asked| *asked != named),
    }
}

/// Whether a `GetItem` answer can't be paired with the ids asked, place by place: a success
/// naming an item other than the one asked at its place, or an answer for another number of
/// items than were asked. The id a success names is read on its own — a body the calendar
/// reader won't take still says whose it is, and an unreadable event may not stand in for the
/// order. An error carries no id to misplace, but the places it stands in count as nobody's when
/// the answer is shorter or longer than the request (#1270 review).
fn misordered(messages: &[crate::reply::Message<'_>], ids: &[String]) -> bool {
    messages.len() != ids.len()
        // (An answer of nothing but errors identifies nothing: no row says which id its "not
        // found" stands for, and the places are no proof of order. Only a one-row answer, which
        // can't be mispaired, settles an error by itself; a longer one leaves the rows unread,
        // and the by-name look asks about them one at a time (#1270 review round 20).)
        || (messages.len() > 1 && messages.iter().all(|message| message.ok().is_err()))
        || messages.iter().enumerate().any(|(place, message)| row_misplaced(place, message, ids))
}

/// A page of a contacts folder: the ids the list gave, the contacts themselves coming with
/// [`GetContactItems`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ContactsPage {
    /// What the server listed: each contact's id and change key, from the item id.
    pub ids: Vec<(String, String)>,
    /// This page reaches the end (`IncludesLastItemInRange`).
    pub last: bool,
    /// How many items the server put in the page, read or not: what the next page's offset
    /// moves by, so that an item that can't be read is neither read twice nor ends the listing.
    pub listed: usize,
    /// How many of them were contacts: whether the page's ids are all of its contacts. An item
    /// that isn't one — a distribution list — takes its place in the listing but is none.
    pub contacts: usize,
    /// The id of the first item the server put in the page, contact or not.
    pub first_listed: Option<String>,
    /// Every item id the server put in the page, contacts and distribution lists alike, in the
    /// order listed: a distribution list is no contact and takes no place in `ids`, yet its
    /// reappearance on a later page shows the listing moved exactly as a repeated contact does
    /// — a contact moved up with it (#1270 review round 28).
    pub raw: Vec<String>,
    /// The id of the last item the server put in the page, contact or not: the page-boundary
    /// check of a run compares these two, since the step back re-lists the page's last item
    /// whatever it was (#1365 review).
    pub last_listed: Option<String>,
    /// `TotalItemsInView` as the server said it: how many items the whole listing holds. A
    /// page that ends the listing while naming a listing fuller than what it reached is no
    /// evidence of what the book holds, the folder walk's reason for the same page (#1270
    /// review).
    pub total: Option<u32>,
    /// The server gave a `TotalItemsInView` that isn't a count: said, but unreadable — not the
    /// same as leaving it out. The page's contacts stand, but nothing is taken for gone on the
    /// strength of a listing whose count can't be checked (#1270 review).
    pub total_invalid: bool,
    /// The answer carried neither an `Items` container nor a `TotalItemsInView`: it listed no
    /// entries and counted nothing — which is not the server's word that the book is empty. An
    /// explicit empty `Items` with a total of zero says that; a page that says neither says
    /// nothing, and no absence follows from it (#1270 review round 32).
    pub payload_missing: bool,
}

impl std::fmt::Debug for ContactsPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactsPage").field("ids", &self.ids.len()).field("last", &self.last).finish()
    }
}

/// The request `FindItem` for a contacts folder. A listing never carries a body or a dictionary
/// the server protects against `FindItem` — and the id is all a list needs to tell the contacts
/// apart: each comes whole with [`GetContactItems`], as a calendar's events do.
#[derive(Clone, PartialEq, Eq)]
pub struct FindContacts {
    folder: String,
    offset: u32,
    max: u32,
    /// The mailbox whose default contacts folder an empty `folder` is.
    mailbox: String,
}

impl std::fmt::Debug for FindContacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FindContacts").field("offset", &self.offset).field("max", &self.max).finish()
    }
}

impl FindContacts {
    /// Reads `max` contacts of `folder` (its server id; empty: the account's default contacts
    /// folder) from `offset`.
    pub fn new(folder: &str, offset: u32, max: u32) -> Self {
        Self { folder: folder.to_owned(), offset, max: max.clamp(1, MAX_PAGE), mailbox: String::new() }
    }

    /// An empty folder is the default contacts folder of `mailbox`.
    #[must_use]
    pub fn in_mailbox(mut self, mailbox: &str) -> Self {
        mailbox.trim().clone_into(&mut self.mailbox);
        self
    }

    /// The operation as the schema has it.
    pub fn element(&self) -> Element {
        let shape = Element::new("m:ItemShape").child(Element::new("t:BaseShape").text("IdOnly"));
        let page = Element::new("m:IndexedPageItemView")
            .attr("MaxEntriesReturned", &self.max.to_string())
            .attr("Offset", &self.offset.to_string())
            .attr("BasePoint", "Beginning");
        let folder = contacts_folder_element(&self.folder, &self.mailbox);
        Element::new("m:FindItem").attr("Traversal", "Shallow").child(shape).child(page).child(Element::new("m:ParentFolderIds").child(folder))
    }

    /// The server's answer.
    pub fn answer(&self, reply: &Reply) -> Result<ContactsPage, Error> {
        let messages = reply.messages("FindItem")?;
        let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
        let node = message.ok()?;
        let root = node.child_in(MESSAGES, "RootFolder").ok_or(Error::Unexpected)?;
        let containers = root.children.iter().filter(|child| child.is(TYPES, "Items")).count();
        let mut page = ContactsPage { payload_missing: containers != 1, ..Default::default() };
        if let Some(items) = root.child_in(TYPES, "Items") {
            for item in &items.children {
                if *item.namespace != *TYPES {
                    continue;
                }
                page.listed = page.listed.saturating_add(1);
                let raw = item_id(item).map(|(id, _)| id);
                if page.listed == 1 {
                    // (The first item's id, or none: a later item's id must never stand in for
                    // an id-less first one — a run checks the overlap against it (#1365 review).)
                    page.first_listed = raw.clone();
                }
                if let Some(id) = raw.as_deref() {
                    page.raw.push(id.to_owned());
                }
                page.last_listed = raw;
                if item.is(TYPES, "Contact") {
                    page.contacts = page.contacts.saturating_add(1);
                    if let Some(id) = item_id(item) {
                        page.ids.push(id);
                    }
                }
            }
        }
        page.last = crate::reply::includes_last(root.attribute("IncludesLastItemInRange"));
        let said = root.attribute("TotalItemsInView");
        // (A page that left out its Items but counted the listing says the same thing an empty
        // Items would; only the answer that says neither lists nothing and counts nothing.
        // Several `t:Items` containers are two answers in one envelope — which one holds the
        // listing can't be known, and the page says nothing whatever the count says: an empty
        // first container would else read as a whole empty book while the second names its
        // contacts (#1270 review round 33).)
        page.payload_missing &= containers > 1 || said.is_none();
        page.total = said.and_then(|total| total.trim().parse().ok());
        page.total_invalid = said.is_some() && page.total.is_none();
        Ok(page)
    }
}

/// What [`GetContactItems`] asks of each contact beyond `AllProperties`: what a server leaves out
/// of it (Grommunio's calendar answers leave out the body and the people; its contacts likewise
/// the notes and the dictionaries) — asked for by name, a server that has them answers both ways.
const CONTACT_FIELDS: [&str; 16] = [
    "item:Body",
    "item:Categories",
    "item:LastModifiedTime",
    "contacts:DisplayName",
    "contacts:GivenName",
    "contacts:MiddleName",
    "contacts:Surname",
    "contacts:Nickname",
    "contacts:CompanyName",
    "contacts:JobTitle",
    "contacts:Department",
    "contacts:EmailAddresses",
    "contacts:PhoneNumbers",
    "contacts:PhysicalAddresses",
    "contacts:Birthday",
    "contacts:BusinessHomePage",
];

/// What a server gave of one contact asked for whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GotContact {
    /// The contact.
    Item(Box<RemoteContact>),
    /// There is no such contact (`ErrorItemNotFound`).
    Gone,
    /// It couldn't be read: any other answer.
    Failed,
}

/// `GetItem` of contacts, whole: at most [`GET_BATCH`] to a request.
#[derive(Clone, PartialEq, Eq)]
pub struct GetContactItems {
    ids: Vec<String>,
}

impl std::fmt::Debug for GetContactItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GetContactItems").field("ids", &self.ids.len()).finish()
    }
}

impl GetContactItems {
    /// The first [`GET_BATCH`] of `ids` (pairs of id and change key, as [`FindContacts`] gives
    /// them) that can be ids.
    pub fn new(ids: &[(String, String)]) -> Self {
        Self { ids: ids.iter().filter(|(id, _)| crate::folder::valid_id(id)).take(GET_BATCH).map(|(id, _)| id.clone()).collect() }
    }

    /// The ids asked for, in order.
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// The operation as the schema has it.
    pub fn element(&self) -> Element {
        let listed = CONTACT_FIELDS
            .iter()
            .fold(Element::new("t:AdditionalProperties"), |list, uri| list.child(Element::new("t:FieldURI").attr("FieldURI", uri)));
        let shape = Element::new("m:ItemShape")
            .child(Element::new("t:BaseShape").text("AllProperties"))
            .child(Element::new("t:BodyType").text("Text"))
            .child(listed);
        let ids = self.ids.iter().fold(Element::new("m:ItemIds"), |list, id| list.child(Element::new("t:ItemId").attr("Id", id)));
        Element::new("m:GetItem").child(shape).child(ids)
    }

    /// Whether the answer carried more than the contacts asked: an extra row, or a success row
    /// with a second container, a second contact, or a lone contact whose id the request never
    /// named — a contact nobody asked for, possibly one the listing left out while it still
    /// stands on the server. The rows fail and the asked ones are read again one at a time,
    /// where each answer can settle its one contact; the stranger's word is lost there — even a
    /// row-counted answer hides one in a second container or answers a asked id's place with an
    /// id no one asked for — so a read that retries must not take its inventory as settled on
    /// these answers' strength (#1270 review rounds 32, 33 and 34).
    pub fn carries_extra(&self, reply: &Reply) -> bool {
        let Ok(messages) = reply.messages("GetItem") else { return false };
        messages.len() > self.ids.len() || messages.iter().any(|message| message.ok().is_ok_and(|node| carries_unasked(node, &self.ids)))
    }

    /// Each contact asked for, in order: one the server answered with an error for fails alone.
    pub fn answer(&self, reply: &Reply) -> Result<Vec<GotContact>, Error> {
        let messages = reply.messages("GetItem")?;
        // (Out of order, or answered for another number of contacts than were asked, no row of
        // the answer is any one contact's word — least of all a "not found", which could take a
        // living contact away on another id's account. Those rows are unread; only a correctly
        // paired answer settles them (#1270 review).)
        let ordered = !contacts_misordered(&messages, &self.ids);
        let too_many = messages.len() > self.ids.len();
        let mut out: Vec<GotContact> = messages
            .iter()
            .take(self.ids.len())
            .zip(&self.ids)
            .map(|(message, asked)| match message.ok() {
                // (As the calendar's read: an answer longer than the ask carried a contact
                // nobody asked for — one may be the contact the listing left out that still
                // stands on the server, and answering as if the fetch settled only what was
                // asked would let the merge take it away (#1270 review round 28).)
                Ok(_) if too_many => GotContact::Failed,
                Ok(node) => sole_items(node)
                    // (A success row holds one container with one contact: a second of either is
                    // a stranger the read didn't ask for, with the same gap (#1270 review round
                    // 28, containers round 32).)
                    .and_then(|items| {
                        let mut typed = items.children.iter().filter(|c| *c.namespace == *TYPES);
                        let (Some(only), None) = (typed.next(), typed.next()) else { return None };
                        read_contact(only)
                    })
                    // (The item that came back is the one that was asked for: an answer naming
                    // another one is no answer for this, and the merge may not replace or drop
                    // the copy held on the strength of it (#1365 review).)
                    .filter(|contact| contact.id == *asked)
                    .map_or(GotContact::Failed, |contact| GotContact::Item(Box::new(contact))),
                // (As the calendar's read: a "not found" only settles the contact it stands
                // alone for; in an answer of several rows the error rows fail and are asked
                // again one at a time (#1270 review round 21).)
                Err(Error::Server(crate::error::ResponseCode::ItemNotFound)) if ordered && self.ids.len() == 1 => GotContact::Gone,
                Err(_) => GotContact::Failed,
            })
            .collect();
        // (A server that answers for fewer than were asked: the rest are unread.)
        out.resize(self.ids.len(), GotContact::Failed);
        Ok(out)
    }
}

/// Whether a contacts `GetItem` answer can't be paired with the ids asked, place by place: it
/// answers for another number of contacts than were asked, or a success names another contact
/// than the one asked at its place (read from the item id alone, whatever else the body says).
fn contacts_misordered(messages: &[crate::reply::Message<'_>], ids: &[String]) -> bool {
    messages.len() != ids.len() || messages.iter().enumerate().any(|(place, message)| row_misplaced(place, message, ids))
}

/// An item as a list gives it: its id, and what the list says of it. One without its time
/// (a list that asked for nothing more) has none here; [`GetCalendarItems`] reads it whole.
fn read_listed(node: &Node) -> Option<RemoteEvent> {
    if !node.is(TYPES, "CalendarItem") {
        return None;
    }
    if node.child_in(TYPES, "Start").is_some() {
        return read_calendar(node);
    }
    let (id, change_key) = item_id(node)?;
    Some(RemoteEvent { id, change_key, ..RemoteEvent::default() })
}

/// A contact as a server has it: the names, then its dictionaries — each entry keeps the label
/// its server key stands for, so a number read as a business one is sent back as one ([`crate::contact_sync::ews_places`]).
/// What the dictionaries hold in an order the server has no key for stays on this computer
/// ([`crate::contact_sync::keep_ews_overflow`]).
fn read_contact(node: &Node) -> Option<RemoteContact> {
    if !node.is(TYPES, "Contact") {
        return None;
    }
    let (id, change_key) = item_id(node)?;
    let labeled = |name: &str, label: fn(&str) -> &'static str| -> Vec<Labeled> {
        let Some(dict) = node.child_in(TYPES, name) else { return Vec::new() };
        dict.children
            .iter()
            .take(MAX_ENTRIES)
            .filter_map(|entry| {
                let value = line(entry.text.trim(), MAX_LINE);
                if value.is_empty() {
                    return None;
                }
                Some(Labeled { label: label(entry.attribute("Key").unwrap_or("")).to_string(), value })
            })
            .collect()
    };
    let addresses = node
        .child_in(TYPES, "PhysicalAddresses")
        .map(|dict| {
            dict.children
                .iter()
                .take(MAX_ENTRIES)
                .map(|entry| PostalAddress {
                    label: contact_sync::ews_address_label(entry.attribute("Key").unwrap_or("")).to_string(),
                    street: text(child_text(entry, "Street"), MAX_LINE),
                    city: line(child_text(entry, "City"), MAX_LINE),
                    region: line(child_text(entry, "State"), MAX_LINE),
                    postal_code: line(child_text(entry, "PostalCode"), MAX_LINE),
                    country: line(child_text(entry, "CountryOrRegion"), MAX_LINE),
                    ..Default::default()
                })
                .filter(|address| !address.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let websites: Vec<String> =
        node.child_in(TYPES, "BusinessHomePage").map(|n| line(&n.text, MAX_LINE)).filter(|site| !site.is_empty()).into_iter().collect();
    Some(RemoteContact {
        id,
        change_key,
        display_name: line(child_text(node, "DisplayName"), MAX_LINE),
        first: line(child_text(node, "GivenName"), MAX_LINE),
        middle: line(child_text(node, "MiddleName"), MAX_LINE),
        last: line(child_text(node, "Surname"), MAX_LINE),
        nickname: line(child_text(node, "Nickname"), MAX_LINE),
        company: line(child_text(node, "CompanyName"), MAX_LINE),
        title: line(child_text(node, "JobTitle"), MAX_LINE),
        department: line(child_text(node, "Department"), MAX_LINE),
        emails: labeled("EmailAddresses", contact_sync::ews_email_label),
        phones: labeled("PhoneNumbers", contact_sync::ews_phone_label),
        addresses,
        websites,
        birthday: child_day(node, "Birthday"),
        notes: body_text(node),
        modified: child_time(node, "LastModifiedTime").unwrap_or(0),
        categories: Some(categories(node)),
    })
}

/// `text` on one line, `most` characters at the most.
fn line(text: &str, most: usize) -> String {
    let mut out = String::new();
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() >= most {
            break;
        }
    }
    out.chars().take(most).collect()
}

/// `text` with its control characters other than line breaks taken out and cut to `most`
/// characters: a description or a note keeps its lines.
fn text(text: &str, most: usize) -> String {
    text.chars().filter(|c| *c == '\n' || *c == '\t' || !c.is_control()).take(most).collect()
}

/// The text of a child element, trimmed.
fn child_text<'n>(node: &'n Node, name: &str) -> &'n str {
    node.child_in(TYPES, name).map_or("", |child| child.text.trim())
}

/// Whether a child element says true.
fn child_true(node: &Node, name: &str) -> bool {
    node.child_in(TYPES, name).is_some_and(|child| child.text.trim().eq_ignore_ascii_case("true"))
}

/// The first number a child element says.
fn child_number<T: std::str::FromStr>(node: &Node, name: &str) -> Option<T> {
    node.child_in(TYPES, name).and_then(|child| child.text.trim().parse().ok())
}

/// An instant a child element says.
fn child_time(node: &Node, name: &str) -> Option<Timestamp> {
    node.child_in(TYPES, name).and_then(|child| mailcraft_time::iso_to_timestamp(child.text.trim(), 0))
}

/// The day a date-time says, without its time or zone.
fn day_of(text: &str) -> Option<Date> {
    let text = text.trim();
    let mut parts = text.get(..10)?.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    Date::new(year, month, day)
}

/// The day of an all-day event whose `Start` is an instant: the day it is in its own zone when
/// its midnight is that instant there (`2026-11-22T23:00Z` for the 23rd in Europe), else the
/// nearest midnight; without a zone, the day the mailbox's own clock makes of it.
fn all_day_day(text: &str, zone: &str) -> Option<Date> {
    let instant = mailcraft_time::iso_to_timestamp(text, 0)?;
    if let Some(zone) = mailcraft_time::Zone::named(zone) {
        let wall = zone.wall(instant);
        if wall.seconds_of_day() == 0 {
            return Some(wall.date);
        }
        return Some(if wall.hour >= 12 { wall.date.add_days(1) } else { wall.date });
    }
    Some(DateTime::from_timestamp(instant, 0).date)
}

/// A child's day.
fn child_day(node: &Node, name: &str) -> Option<Date> {
    node.child_in(TYPES, name).and_then(|child| day_of(&child.text))
}

/// The name a `Mailbox` element gives, and its address when it is an SMTP one.
fn mailbox_of(node: &Node) -> Option<Address> {
    let name = line(child_text(node, "Name"), 256);
    let routing = node.child_in(TYPES, "RoutingType").map_or("SMTP", |n| n.text.trim());
    let email = if routing.eq_ignore_ascii_case("SMTP") { line(child_text(node, "EmailAddress"), 320) } else { String::new() };
    (!name.is_empty() || !email.is_empty()).then_some(Address { name, email })
}

/// A `t:Mailbox` or `t:SingleRecipient` element's `Mailbox`.
fn recipient(node: &Node) -> Option<Address> {
    if node.is(TYPES, "Mailbox") { mailbox_of(node) } else { node.child_in(TYPES, "Mailbox").and_then(mailbox_of) }
}

/// The one person of `Organizer`.
fn organizer(node: &Node) -> Option<Address> {
    node.child_in(TYPES, "Organizer").and_then(recipient)
}

/// The people in a recipient list (`RequiredAttendees`), with whether each is optional and what
/// they answered.
fn attendees(node: &Node, name: &str, optional: bool) -> Vec<Attendee> {
    let Some(list) = node.child_in(TYPES, name) else { return Vec::new() };
    list.children
        .iter()
        .take(MAX_PEOPLE)
        .filter_map(|holder| {
            let address = recipient(holder)?;
            let response = match holder.child_in(TYPES, "ResponseType").map_or("", |n| n.text.trim()) {
                "Accept" | "Accepted" => Response::Accepted,
                "Tentative" => Response::Tentative,
                "Decline" | "Declined" => Response::Declined,
                _ => Response::None,
            };
            Some(Attendee { address, optional, response })
        })
        .collect()
}

/// The categories a `Categories` element names.
fn categories(node: &Node) -> Vec<String> {
    let Some(list) = node.child_in(TYPES, "Categories") else { return Vec::new() };
    list.children.iter().take(MAX_CATEGORIES).map(|child| line(&child.text, MAX_CATEGORY)).filter(|name| !name.is_empty()).collect()
}

/// The body of an item as plain text.
fn body_text(node: &Node) -> String {
    if let Some(text_body) = node.child_in(TYPES, "TextBody")
        && !text_body.text.trim().is_empty()
    {
        return text(&text_body.text, MAX_TEXT);
    }
    let Some(body) = node.child_in(TYPES, "Body") else { return String::new() };
    let is_html = body.attribute("BodyType").is_some_and(|kind| kind.eq_ignore_ascii_case("HTML"));
    if is_html {
        // (The text of an HTML body is not read here: the engine's calendar keeps plain text, and
        // a message's HTML is nobody's to run. What plain text the server kept is above.)
        String::new()
    } else {
        text(&body.text, MAX_TEXT)
    }
}

/// Why an item's notes or people, as the server has them, can't be written back from what is
/// kept here (it keeps less than the server has): notes longer than are kept, or not in plain
/// text; somebody invited with no address that can be written back; more people than are kept.
/// `None` when they can.
pub fn not_kept_whole(node: &Node, notes: bool, people: bool) -> Option<&'static str> {
    if notes && let Some(body) = node.child_in(TYPES, "Body") {
        let html = body.attribute("BodyType").is_some_and(|kind| kind.eq_ignore_ascii_case("HTML"));
        // (A body the server says it cut is not whole either, though nothing here asks it to cut.)
        // `xs:boolean`: "true" or "1".
        let truncated = body.attribute("IsTruncated").is_some_and(|said| {
            let said = said.trim();
            said.eq_ignore_ascii_case("true") || said == "1"
        });
        if truncated || body.text_cut || body.text.chars().count() > MAX_TEXT || (html && !body.text.trim().is_empty()) {
            return Some("its notes on the server are longer than are kept here");
        }
    }
    if people {
        for name in ["RequiredAttendees", "OptionalAttendees"] {
            let Some(list) = node.child_in(TYPES, name) else { continue };
            if list.children.len() > MAX_PEOPLE {
                return Some("it has more people invited than are kept here");
            }
            let unwritable = |holder: &Node| {
                let mailbox = if holder.is(TYPES, "Mailbox") { Some(holder) } else { holder.child_in(TYPES, "Mailbox") };
                mailbox.and_then(mailbox_of).is_none_or(|address| routing(&address).is_none())
            };
            if list.children.iter().any(unwritable) {
                return Some("somebody invited has no address that can be written back from here");
            }
        }
    }
    None
}

/// The importance an item says.
fn importance(node: &Node) -> Importance {
    match child_text(node, "Importance") {
        "Low" => Importance::Low,
        "High" => Importance::High,
        _ => Importance::Normal,
    }
}

/// The id and change key of an item.
fn item_id(node: &Node) -> Option<(String, String)> {
    let id = node.child_in(TYPES, "ItemId")?;
    let value = id.attribute("Id").filter(|id| crate::folder::valid_id(id))?.to_owned();
    let key = id.attribute("ChangeKey").filter(|key| crate::folder::valid_id(key)).unwrap_or_default().to_owned();
    Some((value, key))
}

/// A calendar item as a server has it.
fn read_calendar(node: &Node) -> Option<RemoteEvent> {
    if !node.is(TYPES, "CalendarItem") {
        return None;
    }
    let (id, change_key) = item_id(node)?;
    let all_day = child_true(node, "IsAllDayEvent");
    let start_text = node.child_in(TYPES, "Start").map(|n| n.text.trim()).unwrap_or("");
    let end_text = node.child_in(TYPES, "End").map(|n| n.text.trim()).unwrap_or("");
    let start_zone = node
        .child_in(TYPES, "StartTimeZone")
        .and_then(|zone| zone.attribute("Id"))
        .or_else(|| node.child_in(TYPES, "StartTimeZoneId").map(|n| n.text.trim()))
        .unwrap_or("")
        .to_owned();
    let end_zone = node
        .child_in(TYPES, "EndTimeZone")
        .and_then(|zone| zone.attribute("Id"))
        .or_else(|| node.child_in(TYPES, "EndTimeZoneId").map(|n| n.text.trim()))
        .unwrap_or("")
        .to_owned();
    let (start, end) = if all_day {
        // The instants as the server gives them: an all-day event at midnight in its own zone is
        // often the evening before in UTC (`2026-11-22T23:00Z` for the 23rd), and which day it is
        // is read in its own zone (or here) by the mailbox (`whole_day`), never by UTC's date.
        let start = mailcraft_time::iso_to_timestamp(start_text, 0)?;
        let end = mailcraft_time::iso_to_timestamp(end_text, 0).unwrap_or(start);
        (start, end.max(start))
    } else {
        let start = mailcraft_time::iso_to_timestamp(start_text, 0)?;
        let end = mailcraft_time::iso_to_timestamp(end_text, 0).unwrap_or(start);
        (start, end.max(start))
    };
    let kind = match child_text(node, "CalendarItemType") {
        "Occurrence" => RemoteEventKind::Occurrence,
        "Exception" => RemoteEventKind::Exception,
        "RecurringMaster" => RemoteEventKind::SeriesMaster,
        _ => RemoteEventKind::Single,
    };
    let response = match child_text(node, "MyResponseType") {
        "Accept" | "Accepted" => Response::Accepted,
        "Tentative" => Response::Tentative,
        "Decline" | "Declined" => Response::Declined,
        _ => Response::None,
    };
    let show_as = match child_text(node, "LegacyFreeBusyStatus") {
        "Free" => ShowAs::Free,
        "Tentative" => ShowAs::Tentative,
        "OOF" => ShowAs::OutOfOffice,
        "WorkingElsewhere" => ShowAs::WorkingElsewhere,
        _ => ShowAs::Busy,
    };
    let reminder_minutes = if child_true(node, "ReminderIsSet") {
        child_number::<u32>(node, "ReminderMinutesBeforeStart").map(|minutes| minutes.min(40_320))
    } else {
        None
    };
    let recurrence = child_in_types(node, "Recurrence").and_then(read_recurrence);
    let mut event = RemoteEvent {
        id,
        change_key,
        uid: line(child_text(node, "UID"), 1_024),
        title: line(child_text(node, "Subject"), MAX_LINE),
        location: line(child_text(node, "Location"), MAX_LINE),
        description: body_text(node),
        start,
        end,
        all_day,
        start_zone: line(&start_zone, 64),
        end_zone: line(&end_zone, 64),
        organizer: organizer(node),
        attendees: attendees(node, "RequiredAttendees", false).into_iter().chain(attendees(node, "OptionalAttendees", true)).collect(),
        response,
        show_as,
        private: child_text(node, "Sensitivity") == "Private",
        cancelled: child_true(node, "IsCancelled"),
        kind,
        reminder_minutes,
        modified: child_time(node, "LastModifiedTime").unwrap_or(0),
        is_organizer: Some(child_text(node, "MyResponseType") == "Organizer"),
        recurrence,
        // (A timed series' first day is the day its rule starts on, in its own zone, as the
        // server says it: its start's day in UTC can be the day before or after.)
        series_day: if all_day { all_day_day(start_text, &start_zone) } else { rule_start(node).or_else(|| child_day(node, "Start")) },
        original: child_time(node, "OriginalStart"),
        categories: categories(node),
        importance: importance(node),
        options: ResponseOptions {
            request_responses: node.child_in(TYPES, "IsResponseRequested").is_none_or(|n| n.text.trim() != "false"),
            // (Not said: the schema's default, which lets them.)
            allow_proposals: node.child_in(TYPES, "AllowNewTimeProposal").is_none_or(|n| n.text.trim() != "false"),
        },
        attachments: child_true(node, "HasAttachments"),
        token: read_token(node),
        ..RemoteEvent::default()
    };
    if event.kind == RemoteEventKind::SeriesMaster {
        event.series_day = event.series_day.or_else(|| day_of(start_text));
    } else {
        event.series_day = None;
    }
    Some(event)
}

/// The day a `Recurrence`'s range says the rule starts on (`StartDate`, a day in the series' own
/// zone).
fn rule_start(node: &Node) -> Option<Date> {
    child_in_types(node, "Recurrence")?.children.get(1).and_then(|range| child_day(range, "StartDate"))
}

/// A child element in the types' namespace.
fn child_in_types<'n>(node: &'n Node, name: &str) -> Option<&'n Node> {
    node.child_in(TYPES, name)
}

/// The rule a `Recurrence` element says, when the mailbox can keep it whole: `None` for one it
/// can't (a relative pattern on "a weekday", a weekend day or any day; days it doesn't know; a day
/// of the month or a month other than the rule's first day has). The series' occurrences are then
/// events of their own, and its rule is never written back as something else.
fn read_recurrence(node: &Node) -> Option<Recurrence> {
    let pattern = node.children.first()?;
    let range = node.children.get(1);
    let first = range.and_then(|range| child_day(range, "StartDate"));
    let interval = match pattern.child_in(TYPES, "Interval") {
        Some(n) => n.text.trim().parse::<u32>().ok().filter(|n| (1..=MAX_INTERVAL).contains(n))?,
        None => 1,
    };
    let mut rule = Recurrence { interval, ..Recurrence::default() };
    // (The day of the month and the month a pattern says are the rule's first day's: the model
    // counts from that day, so one that says another is not kept.)
    let on_first = |name: &str, of: fn(Date) -> u8| match (child_number::<u8>(pattern, name), first) {
        (Some(said), Some(first)) => said == of(first),
        (Some(_), None) => true,
        (None, _) => false,
    };
    match pattern.name.as_str() {
        "DailyRecurrence" => rule.freq = Freq::Daily,
        "WeeklyRecurrence" => {
            rule.freq = Freq::Weekly;
            // (The days it falls on: a series on Mondays and Wednesdays is not one on Mondays.)
            rule.by_day = days_of_week(child_text(pattern, "DaysOfWeek"))?;
            // Weeks are counted from Monday here; every other week is another series when the
            // server's weeks start on another day that falls between its days. (Not said, as
            // Exchange 2010 doesn't: Sunday, as what is written here is taken.)
            let week_start = match child_text(pattern, "FirstDayOfWeek") {
                "" => Weekday::Sun,
                named => weekday_named(named)?,
            };
            if !rule.same_weeks(first, week_start) {
                return None;
            }
        }
        "AbsoluteMonthlyRecurrence" => {
            rule.freq = Freq::Monthly;
            if !on_first("DayOfMonth", |day| day.day) {
                return None;
            }
        }
        "AbsoluteYearlyRecurrence" => {
            rule.freq = Freq::Yearly;
            if !on_first("DayOfMonth", |day| day.day) || !month_is_first(pattern, first) {
                return None;
            }
        }
        "RelativeMonthlyRecurrence" | "RelativeYearlyRecurrence" => {
            let yearly = pattern.name == "RelativeYearlyRecurrence";
            rule.freq = if yearly { Freq::Yearly } else { Freq::Monthly };
            if yearly && !month_is_first(pattern, first) {
                return None;
            }
            // One weekday, counted: "the last weekday" (any of Monday to Friday) is not "the
            // last Friday", and the model has no way of saying it.
            let mut days = child_text(pattern, "DaysOfWeek").split([' ', ',', ';']).filter(|day| !day.trim().is_empty());
            let (Some(day), None) = (days.next().and_then(|day| weekday_named(day.trim())), days.next()) else { return None };
            rule.by_day = vec![day];
            rule.nth = Some(match child_text(pattern, "DayOfWeekIndex") {
                "First" => 1,
                "Second" => 2,
                "Third" => 3,
                "Fourth" => 4,
                "Last" => -1,
                _ => return None,
            });
        }
        _ => return None,
    }
    if let Some(range) = range {
        match range.name.as_str() {
            "EndDateRecurrence" => rule.until = Some(child_day(range, "EndDate")?),
            "NumberedRecurrence" => {
                rule.count = Some(range.child_in(TYPES, "NumberOfOccurrences").and_then(|n| n.text.trim().parse::<u32>().ok()).filter(|n| *n > 0)?)
            }
            "NoEndRecurrence" => {}
            _ => return None,
        }
    }
    Some(rule)
}

/// Whether a yearly pattern's `Month` is the month of the rule's first day (when that is known).
fn month_is_first(pattern: &Node, first: Option<Date>) -> bool {
    let said = (1u8..).zip(MONTHS).find(|(_, name)| *name == child_text(pattern, "Month")).map(|(month, _)| month);
    match (said, first) {
        (Some(said), Some(first)) => said == first.month,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The weekdays a `DaysOfWeek` text names (`Monday Wednesday`, or `Monday,Wednesday`; `Weekday`
/// is Monday to Friday, `WeekendDay` Saturday and Sunday, `Day` all seven), in order; `None` when
/// it names none, or one this program doesn't know.
fn days_of_week(text: &str) -> Option<Vec<Weekday>> {
    const WEEK: [Weekday; 7] = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun];
    let mut days = Vec::new();
    for (n, name) in text.split([' ', ',', ';']).map(str::trim).filter(|name| !name.is_empty()).enumerate() {
        // (More names than there are ways of naming days: not a list this program reads.)
        if n >= 16 {
            return None;
        }
        match name {
            "Day" => days.extend(WEEK),
            "Weekday" => days.extend(&WEEK[..5]),
            "WeekendDay" => days.extend(&WEEK[5..]),
            _ => days.push(weekday_named(name)?),
        }
    }
    days.sort();
    days.dedup();
    (!days.is_empty()).then_some(days)
}

/// The weekday a `DayOfWeekType` names, when it is one day.
fn weekday_named(name: &str) -> Option<Weekday> {
    WEEKDAYS.iter().find(|(said, _)| *said == name).map(|(_, day)| *day)
}

/// The days of the week as the schema names them.
const WEEKDAYS: [(&str, Weekday); 7] = [
    ("Sunday", Weekday::Sun),
    ("Monday", Weekday::Mon),
    ("Tuesday", Weekday::Tue),
    ("Wednesday", Weekday::Wed),
    ("Thursday", Weekday::Thu),
    ("Friday", Weekday::Fri),
    ("Saturday", Weekday::Sat),
];

/// The months as the schema names them.
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// The most days, weeks or months between a series' occurrences (read or written), and the most
/// occurrences written: as many as Exchange's own forms offer.
const MAX_INTERVAL: u32 = 999;
const MAX_OCCURRENCES: u32 = 999;

// ---- what goes up ----

/// The property set of the mark a new event is made with ([`RemoteEvent::token`]): a name of
/// MailCraft's own, so that an event whose making was not answered is found again rather than
/// made twice ([`FindItems::marked`]).
const TOKEN_SET: &str = "6f1c3d2e-8a4b-4c5d-9e7f-1a2b3c4d5e6f";
const TOKEN_NAME: &str = "MailCraftToken";

/// The `ExtendedFieldURI` of the mark.
fn token_uri() -> Element {
    Element::new("t:ExtendedFieldURI").attr("PropertySetId", TOKEN_SET).attr("PropertyName", TOKEN_NAME).attr("PropertyType", "String")
}

/// The mark an item carries, when it is one of ours.
fn read_token(node: &Node) -> String {
    node.children
        .iter()
        .filter(|child| child.is(TYPES, "ExtendedProperty"))
        .take(64)
        .find(|property| {
            property.child_in(TYPES, "ExtendedFieldURI").is_some_and(|uri| {
                uri.attribute("PropertyName") == Some(TOKEN_NAME)
                    && uri.attribute("PropertySetId").is_some_and(|set| set.eq_ignore_ascii_case(TOKEN_SET))
            })
        })
        .map(|property| child_text(property, "Value"))
        .filter(|value| !value.is_empty() && value.len() <= 64 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .unwrap_or("")
        .to_owned()
}

/// The name a server takes for this zone in `StartTimeZone`/`EndTimeZone`: EWS wants the Windows
/// id (`W. Europe Standard Time`) and refuses an IANA name with "A time zone with the specified
/// ID could not be found." A zone Windows has no name for goes out as it came.
fn server_zone(zone: &str) -> String {
    let zone = zone.trim();
    mailcraft_time::Zone::named(zone).and_then(mailcraft_time::Zone::windows_name).unwrap_or(zone).to_owned()
}

/// The `t:CalendarItem` element of a new event, whole. Its parts are in the schema's order (the
/// item's own, then the calendar's): a server that validates the order (Exchange Server) refuses
/// anything else. `None` when its rule can't be said to the server as it is ([`UNKEPT_REPEAT`]).
pub fn calendar_item(event: &RemoteEvent, zone: &str, sender: Option<&Address>) -> Option<Element> {
    let mut item = Element::new("t:CalendarItem").child(Element::new("t:Subject").text(&line(&event.title, MAX_LINE)));
    if event.private {
        item = item.child(Element::new("t:Sensitivity").text("Private"));
    }
    item = item.child(Element::new("t:Body").attr("BodyType", "Text").text(&text(&event.description, MAX_TEXT)));
    if !event.categories.is_empty() {
        item = item.child(categories_element(&event.categories));
    }
    item = item.child(Element::new("t:Importance").text(importance_name(event.importance)));
    // (Without one that is said too, and not left to the server.)
    item = item.child(Element::new("t:ReminderIsSet").text(if event.reminder_minutes.is_some() { "true" } else { "false" }));
    if let Some(minutes) = event.reminder_minutes {
        item = item.child(Element::new("t:ReminderMinutesBeforeStart").text(&minutes.min(MAX_REMINDER).to_string()));
    }
    // The extended properties belong to the item's own part, before the calendar's.
    if let Some(sender) = sender {
        for property in sender_properties(sender) {
            item = item.child(property);
        }
    }
    // An appointment with nobody invited is not a meeting, and says so: a server does not set
    // the flag by itself for one made over EWS, and older Grommunio versions throw when they
    // read it back (see `appointment_state_flags`).
    if !event.attendees.iter().any(|attendee| routing(&attendee.address).is_some()) {
        item = item.child(appointment_state_flags());
    }
    if !event.token.is_empty() {
        item = item.child(Element::new("t:ExtendedProperty").child(token_uri()).child(Element::new("t:Value").text(&event.token)));
    }
    item = item
        .child(Element::new("t:Start").text(&mailcraft_time::format_iso_utc(event.start)))
        .child(Element::new("t:End").text(&mailcraft_time::format_iso_utc(event.end.max(event.start))))
        .child(Element::new("t:IsAllDayEvent").text(if event.all_day { "true" } else { "false" }))
        .child(Element::new("t:LegacyFreeBusyStatus").text(show_as_name(event.show_as)))
        .child(Element::new("t:Location").text(&line(&event.location, MAX_LINE)))
        .child(Element::new("t:IsResponseRequested").text(if event.options.request_responses { "true" } else { "false" }));
    for (name, people) in attendee_lists(&event.attendees) {
        item = item.child(people.into_iter().fold(Element::new(name), Element::child));
    }
    if let Some(rule) = &event.recurrence {
        item = item.child(recurrence_element(rule, anchor_day(event.series_day, event.start, event.all_day, zone))?);
    }
    if !zone.trim().is_empty() {
        let zone = server_zone(zone);
        item = item.child(Element::new("t:StartTimeZone").attr("Id", &zone)).child(Element::new("t:EndTimeZone").attr("Id", &zone));
    }
    Some(item.child(Element::new("t:AllowNewTimeProposal").text(if event.options.allow_proposals { "true" } else { "false" })))
}

/// The longest reminder written, in minutes (four weeks).
const MAX_REMINDER: u32 = 40_320;

fn importance_name(importance: Importance) -> &'static str {
    match importance {
        Importance::Low => "Low",
        Importance::Normal => "Normal",
        Importance::High => "High",
    }
}

fn show_as_name(show_as: ShowAs) -> &'static str {
    match show_as {
        ShowAs::Free => "Free",
        ShowAs::Tentative => "Tentative",
        ShowAs::OutOfOffice => "OOF",
        ShowAs::WorkingElsewhere => "WorkingElsewhere",
        ShowAs::Busy => "Busy",
    }
}

fn categories_element(categories: &[String]) -> Element {
    categories
        .iter()
        .take(MAX_CATEGORIES)
        .fold(Element::new("t:Categories"), |list, name| list.child(Element::new("t:String").text(&line(name, MAX_CATEGORY))))
}

/// The people invited, as the two lists a server keeps (required, then optional), each only when
/// it has somebody the server can name.
fn attendee_lists(people: &[Attendee]) -> Vec<(&'static str, Vec<Element>)> {
    [("t:RequiredAttendees", false), ("t:OptionalAttendees", true)]
        .into_iter()
        .map(|(name, optional)| {
            (name, people.iter().filter(|a| a.optional == optional).take(MAX_PEOPLE).filter_map(|a| attendee_element(&a.address)).collect())
        })
        .filter(|(_, list): &(&str, Vec<Element>)| !list.is_empty())
        .collect()
}

/// The day a series is anchored on: the first day it says it has, else the day its start falls
/// on (in `zone` for a whole-day one, whose midnight there may be the evening before in UTC).
fn anchor_day(series_day: Option<Date>, start: Timestamp, all_day: bool, zone: &str) -> Option<Date> {
    if series_day.is_some() {
        return series_day;
    }
    if all_day {
        return all_day_day(&mailcraft_time::format_iso_utc(start), zone);
    }
    match mailcraft_time::Zone::named(zone) {
        Some(zone) => Some(zone.wall(start).date),
        None => day_of(&mailcraft_time::format_iso_utc(start)),
    }
}

/// How a name goes to a server as one of the people invited: an address in SMTP form, or a
/// directory name (Exchange's `/o=…`), which goes as `EX`. Anything else — an empty field, a bare
/// name — is not sent: a server would answer that the people couldn't be resolved (Grommunio
/// says so in its window).
fn routing(address: &Address) -> Option<(&'static str, &str)> {
    let email = address.email.trim();
    if email.is_empty() {
        return None;
    }
    if Address::new("", email).is_valid() {
        return Some(("SMTP", email));
    }
    if email.starts_with('/') {
        return Some(("EX", email));
    }
    None
}

/// One of the people invited, when the server can name them.
fn attendee_element(address: &Address) -> Option<Element> {
    let (kind, email) = routing(address)?;
    let mut mailbox = Element::new("t:Mailbox");
    if !address.name.trim().is_empty() {
        mailbox = mailbox.child(Element::new("t:Name").text(&line(&address.name, 256)));
    }
    mailbox = mailbox.child(Element::new("t:EmailAddress").text(email)).child(Element::new("t:RoutingType").text(kind));
    Some(Element::new("t:Attendee").child(mailbox))
}

/// The `PR_SENT_REPRESENTING_*` properties, saying whose appointment it is: the account's own
/// address. A server that keeps an organizer for it (as Grommunio keeps none for a plain
/// appointment made over EWS, and then its window says the participants can't be resolved).
fn sender_properties(sender: &Address) -> Vec<Element> {
    sender_values(sender)
        .into_iter()
        .map(|(tag, value)| {
            Element::new("t:ExtendedProperty")
                .child(Element::new("t:ExtendedFieldURI").attr("PropertyTag", tag).attr("PropertyType", "String"))
                .child(Element::new("t:Value").text(value))
        })
        .collect()
}

/// The tags and values of the sender's properties ([`sender_properties`]).
fn sender_values(sender: &Address) -> [(&'static str, &str); 8] {
    let email = sender.email.trim();
    let name = if sender.name.trim().is_empty() { email } else { sender.name.trim() };
    // Who sent it and whom it represents: the same account. A server that keeps no organizer of
    // its own for a plain appointment over EWS (Grommunio) then has both, as one made in its
    // window has.
    [
        ("0x0042", name),
        ("0x0065", email),
        ("0x0064", "SMTP"),
        ("0x5D02", email),
        ("0x0C1A", name),
        ("0x0C1F", email),
        ("0x0C1E", "SMTP"),
        ("0x5D01", email),
    ]
}

/// `UpdateItem` setting only the sender's properties on the item the server just made: a server
/// that ignored them in the create (some Grommunio versions do) still takes them here.
pub fn sender_change(id: &str, change_key: &str, sender: &Address) -> Option<Element> {
    if change_key.trim().is_empty() {
        return None;
    }
    let mut updates = Element::new("t:Updates");
    for (tag, value) in sender_values(sender) {
        let property = Element::new("t:ExtendedProperty")
            .child(Element::new("t:ExtendedFieldURI").attr("PropertyTag", tag).attr("PropertyType", "String"))
            .child(Element::new("t:Value").text(value));
        updates = updates.child(
            Element::new("t:SetItemField")
                .child(Element::new("t:ExtendedFieldURI").attr("PropertyTag", tag).attr("PropertyType", "String"))
                .child(Element::new("t:CalendarItem").child(property)),
        );
    }
    let id = Element::new("t:ItemId").attr("Id", id).attr("ChangeKey", change_key.trim());
    Some(
        Element::new("m:UpdateItem")
            .attr("ConflictResolution", "NeverOverwrite")
            .attr("SendMeetingInvitationsOrCancellations", "SendToNone")
            .child(Element::new("m:ItemChanges").child(Element::new("t:ItemChange").child(id).child(updates))),
    )
}

/// `PidLidAppointmentStateFlags` (0x8217 in `PSETID_Appointment`), an appointment that is not a
/// meeting. A server keeps no such value for a plain appointment made over EWS, and Grommunio
/// before gromox commit 0029bc246 reads it with `getItemProp`, which fails with
/// `E-3127: failed to get item property` when it is absent — the item is then left out of
/// `FindItem` ("FindItem skipped an item"), and the event seems to have vanished.
fn appointment_state_flags() -> Element {
    Element::new("t:ExtendedProperty")
        .child(
            Element::new("t:ExtendedFieldURI")
                .attr("PropertySetId", "00062002-0000-0000-C000-000000000046")
                .attr("PropertyId", "33303")
                .attr("PropertyType", "Integer"),
        )
        .child(Element::new("t:Value").text("0"))
}

/// The `t:Recurrence` element of a rule, counted from `first`, the day of its first occurrence
/// (in the series' own zone). Its dates are days (`xs:date`), as the schema has them. `None` for
/// a rule the schema has no way of saying as it is ([`UNKEPT_REPEAT`]): it is refused rather
/// than sent as another series.
fn recurrence_element(rule: &Recurrence, first: Option<Date>) -> Option<Element> {
    let first = first.unwrap_or(Date { year: 1970, month: 1, day: 1 });
    // (0 reads as 1, as the model has it.)
    let interval = rule.interval.max(1);
    if interval > MAX_INTERVAL || !rule.as_outlook_counts(first) {
        return None;
    }
    let mut days = if rule.by_day.is_empty() { vec![first.weekday()] } else { rule.by_day.clone() };
    days.sort();
    days.dedup();
    let names = || days.iter().map(|day| weekday_name(*day)).collect::<Vec<_>>().join(" ");
    let interval_element = || Element::new("t:Interval").text(&interval.to_string());
    let weekly = |every: u32| {
        // The schema's oldest versions can't say which day the weeks are counted from: a server
        // counts them from Sunday, and what comes back is read as weeks from Monday
        // ([`read_recurrence`]). Every other week on a Sunday and another day would fall on
        // other days by one of the two.
        if every > 1 && ![Weekday::Sun, Weekday::Mon].iter().all(|day| rule.same_weeks(Some(first), *day)) {
            return None;
        }
        Some(
            Element::new("t:WeeklyRecurrence")
                .child(Element::new("t:Interval").text(&every.to_string()))
                .child(Element::new("t:DaysOfWeek").text(&names())),
        )
    };
    let pattern = match (rule.freq, rule.nth.filter(|nth| *nth != 0)) {
        (Freq::Daily, _) if rule.by_day.is_empty() => Element::new("t:DailyRecurrence").child(interval_element()),
        // "Every weekday": the schema has no daily pattern on some days, and says it as a week
        // with those days in it. Every other day on some days has no such way.
        (Freq::Daily, _) if interval == 1 => weekly(1)?,
        (Freq::Daily, _) => return None,
        (Freq::Weekly, _) => weekly(interval)?,
        (Freq::Monthly, None) => {
            Element::new("t:AbsoluteMonthlyRecurrence").child(interval_element()).child(Element::new("t:DayOfMonth").text(&first.day.to_string()))
        }
        // (The yearly patterns have no interval: every other year has no way of being said.)
        (Freq::Yearly, _) if interval != 1 => return None,
        (Freq::Yearly, None) => Element::new("t:AbsoluteYearlyRecurrence")
            .child(Element::new("t:DayOfMonth").text(&first.day.to_string()))
            .child(Element::new("t:Month").text(month_name(first.month)?)),
        // One weekday, counted first to fourth or last (a fifth has no name).
        (Freq::Monthly | Freq::Yearly, Some(_)) if days.len() != 1 => return None,
        (Freq::Monthly, Some(nth)) => Element::new("t:RelativeMonthlyRecurrence")
            .child(interval_element())
            .child(Element::new("t:DaysOfWeek").text(&names()))
            .child(Element::new("t:DayOfWeekIndex").text(nth_name(nth)?)),
        (Freq::Yearly, Some(nth)) => Element::new("t:RelativeYearlyRecurrence")
            .child(Element::new("t:DaysOfWeek").text(&names()))
            .child(Element::new("t:DayOfWeekIndex").text(nth_name(nth)?))
            .child(Element::new("t:Month").text(month_name(first.month)?)),
    };
    let start = Element::new("t:StartDate").text(&first.iso());
    // (A range ends one way: a rule with both a count and a last day has no way of being said.)
    if rule.count.is_some() && rule.until.is_some() {
        return None;
    }
    let range = if let Some(count) = rule.count {
        if !(1..=MAX_OCCURRENCES).contains(&count) {
            return None;
        }
        Element::new("t:NumberedRecurrence").child(start).child(Element::new("t:NumberOfOccurrences").text(&count.to_string()))
    } else if let Some(until) = rule.until {
        Element::new("t:EndDateRecurrence").child(start).child(Element::new("t:EndDate").text(&until.iso()))
    } else {
        Element::new("t:NoEndRecurrence").child(start)
    };
    Some(Element::new("t:Recurrence").child(pattern).child(range))
}

/// Why a change to a series is refused when its rule can't be said to an Exchange server as it is.
pub const UNKEPT_REPEAT: &str = "it repeats in a way the server has no way of keeping";

/// Whether a series' rule, counted from `first`, can be said to an Exchange server as it is.
pub fn repeat_kept(rule: &Recurrence, first: Option<Date>) -> bool {
    recurrence_element(rule, first).is_some()
}

fn weekday_name(day: Weekday) -> &'static str {
    WEEKDAYS.iter().find(|(_, known)| *known == day).map_or("Monday", |(name, _)| *name)
}

fn nth_name(nth: i8) -> Option<&'static str> {
    match nth {
        1 => Some("First"),
        2 => Some("Second"),
        3 => Some("Third"),
        4 => Some("Fourth"),
        -1 => Some("Last"),
        _ => None,
    }
}

fn month_name(month: u8) -> Option<&'static str> {
    MONTHS.get(usize::from(month).checked_sub(1)?).copied()
}

/// `CreateItem` with one calendar item in `folder` (empty: the default calendar of `mailbox`, the
/// account's own when that is empty).
pub fn create_item(folder: &str, mailbox: &str, item: Element, send: bool) -> Element {
    let operation = Element::new("m:CreateItem").attr("SendMeetingInvitations", if send { "SendToAllAndSaveCopy" } else { "SendToNone" });
    let folder = Element::new("m:SavedItemFolderId").child(folder_element(folder, mailbox));
    operation.child(folder).child(Element::new("m:Items").child(item))
}

/// A calendar folder by its id; empty: the default calendar of `mailbox` (a shared mailbox's,
/// named by its address), or of the account's own when that is empty.
fn folder_element(folder: &str, mailbox: &str) -> Element {
    if !folder.is_empty() {
        return Element::new("t:FolderId").attr("Id", folder);
    }
    let calendar = Element::new("t:DistinguishedFolderId").attr("Id", "calendar");
    match mailbox.trim() {
        "" => calendar,
        address => calendar.child(Element::new("t:Mailbox").child(Element::new("t:EmailAddress").text(address))),
    }
}

/// A contacts folder by its id; empty: the default contacts folder of `mailbox`, the account's
/// own when that is empty.
fn contacts_folder_element(folder: &str, mailbox: &str) -> Element {
    if !folder.is_empty() {
        return Element::new("t:FolderId").attr("Id", folder);
    }
    let contacts = Element::new("t:DistinguishedFolderId").attr("Id", "contacts");
    match mailbox.trim() {
        "" => contacts,
        address => contacts.child(Element::new("t:Mailbox").child(Element::new("t:EmailAddress").text(address))),
    }
}

/// `CreateItem` with one contact in `folder` (empty: the account's default contacts folder).
pub fn create_contact(folder: &str, mailbox: &str, contact: &RemoteContact) -> Element {
    let operation = Element::new("m:CreateItem").attr("SendMeetingInvitations", "SendToNone");
    let folder = Element::new("m:SavedItemFolderId").child(contacts_folder_element(folder, mailbox));
    operation.child(folder).child(Element::new("m:Items").child(contact_item(contact)))
}

/// `item` with a `name` of `value`, when that says anything: what a contact hasn't is left out of
/// it, never written empty (the reference says these elements can't be).
fn with(item: Element, name: &str, value: &str) -> Element {
    if value.trim().is_empty() { item } else { item.child(Element::new(name).text(value)) }
}

/// The full name a server keeps of a contact ([MS-OXOCNTC] 2.2.1.1.8, `DisplayName` here): the one
/// it has, else what its first, middle and last names make. The client works it out: one with
/// name parts alone, as the contact form makes them, had none there (#2747).
fn full_name(contact: &RemoteContact) -> String {
    match contact.display_name.trim() {
        "" => mailcraft_model::full_name(&contact.first, &contact.middle, &contact.last),
        name => name.to_owned(),
    }
}

/// The `t:Contact` element of a contact, whole: what the server has places for, in the order the
/// schema has them. Entries beyond its places are left out here and kept on this computer
/// ([`crate::contact_sync::ews_places`]).
pub fn contact_item(contact: &RemoteContact) -> Element {
    let places = mailcraft_model::contact_sync::ews_places(&contact.emails, &contact.phones, &contact.addresses, &contact.websites);
    // `Body` and `Categories` are inherited item fields: a server that validates the schema wants
    // them before the contact's own.
    let mut item = Element::new("t:Contact");
    if !contact.notes.trim().is_empty() {
        item = item.child(Element::new("t:Body").attr("BodyType", "Text").text(&text(&contact.notes, MAX_TEXT)));
    }
    if let Some(list) = contact.categories.as_ref().filter(|list| !list.is_empty()) {
        item = item.child(
            list.iter()
                .take(MAX_CATEGORIES)
                .fold(Element::new("t:Categories"), |list, name| list.child(Element::new("t:String").text(&line(name, MAX_CATEGORY)))),
        );
    }
    // The contact's own fields in the order the schema has them: the names, the ways to reach
    // them, birthday and web page, then the rest of the labels.
    item = with(item, "t:DisplayName", &line(&full_name(contact), MAX_LINE));
    item = with(item, "t:GivenName", &line(&contact.first, MAX_LINE));
    item = with(item, "t:MiddleName", &line(&contact.middle, MAX_LINE));
    item = with(item, "t:Nickname", &line(&contact.nickname, MAX_LINE));
    item = with(item, "t:CompanyName", &line(&contact.company, MAX_LINE));
    let entries = |list: &[mailcraft_model::Labeled], places: &[(usize, &'static str)]| {
        let filled = places.iter().filter_map(|(at, key)| Some((*key, line(&list.get(*at)?.value, MAX_LINE)))).filter(|(_, value)| !value.is_empty());
        filled.map(|(key, value)| Element::new("t:Entry").attr("Key", key).text(&value)).collect::<Vec<_>>()
    };
    let addresses = places.addresses.iter().filter_map(|(at, key)| Some(address_entry(key, contact.addresses.get(*at)?))).collect();
    for (name, list) in [
        ("t:EmailAddresses", entries(&contact.emails, &places.emails)),
        ("t:PhysicalAddresses", addresses),
        ("t:PhoneNumbers", entries(&contact.phones, &places.phones)),
    ] {
        if !list.is_empty() {
            item = item.child(list.into_iter().fold(Element::new(name), Element::child));
        }
    }
    if let Some(day) = contact.birthday {
        item = item.child(Element::new("t:Birthday").text(&format!("{}T00:00:00Z", day.iso())));
    }
    if let Some(site) = places.website.and_then(|at| contact.websites.get(at)) {
        item = with(item, "t:BusinessHomePage", &line(site, MAX_LINE));
    }
    item = with(item, "t:Department", &line(&contact.department, MAX_LINE));
    item = with(item, "t:JobTitle", &line(&contact.title, MAX_LINE));
    with(item, "t:Surname", &line(&contact.last, MAX_LINE))
}

/// One postal address of the dictionary, under its server key.
fn address_entry(key: &str, address: &PostalAddress) -> Element {
    let mut entry = Element::new("t:Entry").attr("Key", key);
    entry = with(entry, "t:Street", &text(&address.street, MAX_LINE));
    entry = with(entry, "t:City", &line(&address.city, MAX_LINE));
    entry = with(entry, "t:State", &line(&address.region, MAX_LINE));
    // The schema's order in an address entry: the country stands before the postal code.
    entry = with(entry, "t:CountryOrRegion", &line(&address.country, MAX_LINE));
    with(entry, "t:PostalCode", &line(&address.postal_code, MAX_LINE))
}

/// The keys an Exchange server has for one contact's phone numbers.
const PHONE_KEYS: &[&str] = &[
    "BusinessPhone",
    "BusinessPhone2",
    "HomePhone",
    "HomePhone2",
    "MobilePhone",
    "OtherTelephone",
    "BusinessFax",
    "HomeFax",
    "OtherFax",
    "Pager",
    "AssistantPhone",
    "CompanyMainPhone",
    "CarPhone",
    "Callback",
    "Isdn",
    "PrimaryPhone",
    "RadioPhone",
    "Telex",
    "TtyTddPhone",
];
/// The keys an Exchange server has for one contact's e-mail addresses.
const EMAIL_KEYS: &[&str] = &["EmailAddress1", "EmailAddress2", "EmailAddress3"];
/// The keys an Exchange server has for one contact's postal addresses.
const ADDRESS_KEYS: &[&str] = &["Business", "Home", "Other"];

/// A `SetItemField` of one dictionary member, written through its indexed field URI, with the
/// value the contact has: a member left empty is deleted ([`delete_indexed`]), never written empty.
fn set_indexed(uri: &str, index: &str, holder: Element) -> Element {
    Element::new("t:SetItemField")
        .child(Element::new("t:IndexedFieldURI").attr("FieldURI", uri).attr("FieldIndex", index))
        .child(Element::new("t:Contact").child(holder))
}

/// A `DeleteItemField` of one dictionary member, named by its indexed field URI: how a member the
/// contact leaves empty is cleared, as a strict server may refuse an empty `SetItemField`.
fn delete_indexed(uri: &str, index: &str) -> Element {
    Element::new("t:DeleteItemField").child(Element::new("t:IndexedFieldURI").attr("FieldURI", uri).attr("FieldIndex", index))
}

/// The five parts of a postal address: the dictionary URI the server writes each under
/// ([MS-OXWSCDATA] `DictionaryURIType`), and the element it is named in the entry. The country's
/// URI is `contacts:PhysicalAddress:CountryOrRegion`, as its element is: the shorter
/// `contacts:PhysicalAddress:Country` the `IndexedFieldURI` reference page lists isn't in the
/// schema, and a server that checks requests against the schema would refuse the change.
const ADDRESS_PARTS: [(&str, &str); 5] = [
    ("contacts:PhysicalAddress:Street", "t:Street"),
    ("contacts:PhysicalAddress:City", "t:City"),
    ("contacts:PhysicalAddress:State", "t:State"),
    ("contacts:PhysicalAddress:PostalCode", "t:PostalCode"),
    ("contacts:PhysicalAddress:CountryOrRegion", "t:CountryOrRegion"),
];

/// `UpdateItem` of a contact, with only the fields the change names: a field it doesn't name is
/// never written, so what another client put on the server between two reads stands. A field the
/// owner emptied is cleared — but only one this side read from the server: a dictionary is
/// rewritten whole from the places [`crate::contact_sync::ews_places`] gives, so a number the
/// server never returned isn't cleared by an unrelated edit; a member it leaves empty (a key no
/// entry takes, a value that cleans to nothing, a part of an address) is deleted, not written
/// empty. Made to the version `change_key` names: `NeverOverwrite` holds the write to it, and a
/// newer copy on the server is refused (`ErrorIrresolvableConflict`) rather than buried. `None`
/// without a version to name.
pub fn update_contact(
    fields: &std::collections::BTreeSet<mailcraft_model::contact_sync::ContactField>,
    contact: &RemoteContact,
    id: &str,
    change_key: &str,
) -> Option<Element> {
    if change_key.trim().is_empty() {
        return None;
    }
    let places = mailcraft_model::contact_sync::ews_places(&contact.emails, &contact.phones, &contact.addresses, &contact.websites);
    let mut updates = Element::new("t:Updates");
    let mut put = |field: Element| updates = std::mem::take(&mut updates).child(field);
    let mut fields = fields.clone();
    // A full name made of the name parts changes with them ([MS-OXOCNTC] 3.1.5.1).
    if contact.display_name.trim().is_empty() && [ContactField::First, ContactField::Middle, ContactField::Last].iter().any(|f| fields.contains(f)) {
        fields.insert(ContactField::DisplayName);
    }
    let named = |field: mailcraft_model::contact_sync::ContactField| fields.contains(&field);
    let mut simple = |field: mailcraft_model::contact_sync::ContactField, uri: &str, name: &str, value: &str| {
        if named(field) {
            match value.trim().is_empty() {
                true => put(delete_field(uri)),
                false => put(set_field("t:Contact", uri, Element::new(name).text(&line(value, MAX_LINE)))),
            }
        }
    };
    simple(ContactField::DisplayName, "contacts:DisplayName", "t:DisplayName", &full_name(contact));
    simple(ContactField::First, "contacts:GivenName", "t:GivenName", &contact.first);
    simple(ContactField::Middle, "contacts:MiddleName", "t:MiddleName", &contact.middle);
    simple(ContactField::Last, "contacts:Surname", "t:Surname", &contact.last);
    simple(ContactField::Nickname, "contacts:Nickname", "t:Nickname", &contact.nickname);
    simple(ContactField::Company, "contacts:CompanyName", "t:CompanyName", &contact.company);
    simple(ContactField::Title, "contacts:JobTitle", "t:JobTitle", &contact.title);
    simple(ContactField::Department, "contacts:Department", "t:Department", &contact.department);
    if named(ContactField::Notes) {
        match contact.notes.trim().is_empty() {
            true => put(delete_field("item:Body")),
            false => put(set_field("t:Contact", "item:Body", Element::new("t:Body").attr("BodyType", "Text").text(&text(&contact.notes, MAX_TEXT)))),
        }
    }
    if named(ContactField::Categories) {
        match &contact.categories {
            // the server never said what its categories are: leave them as they are
            None => {}
            Some(list) if list.is_empty() => put(delete_field("item:Categories")),
            Some(list) => put(set_field(
                "t:Contact",
                "item:Categories",
                list.iter()
                    .take(MAX_CATEGORIES)
                    .fold(Element::new("t:Categories"), |list, name| list.child(Element::new("t:String").text(&line(name, MAX_CATEGORY)))),
            )),
        }
    }
    if named(ContactField::Birthday) {
        match contact.birthday {
            Some(day) => put(set_field("t:Contact", "contacts:Birthday", Element::new("t:Birthday").text(&format!("{}T00:00:00Z", day.iso())))),
            None => put(delete_field("contacts:Birthday")),
        }
    }
    if named(ContactField::Websites) {
        match places.website.and_then(|at| contact.websites.get(at)).filter(|site| !site.trim().is_empty()) {
            Some(site) => put(set_field("t:Contact", "contacts:BusinessHomePage", Element::new("t:BusinessHomePage").text(&line(site, MAX_LINE)))),
            None => put(delete_field("contacts:BusinessHomePage")),
        }
    }
    let email_holder = |key: &str, value: &str| Element::new("t:EmailAddresses").child(Element::new("t:Entry").attr("Key", key).text(value));
    let phone_holder = |key: &str, value: &str| Element::new("t:PhoneNumbers").child(Element::new("t:Entry").attr("Key", key).text(value));
    if named(ContactField::Emails) {
        for (at, key) in &places.emails {
            if let Some(email) = contact.emails.get(*at) {
                // A value made only of control characters takes a key but cleans to nothing.
                let value = line(&email.value, MAX_LINE);
                match value.is_empty() {
                    true => put(delete_indexed("contacts:EmailAddress", key)),
                    false => put(set_indexed("contacts:EmailAddress", key, email_holder(key, &value))),
                }
            }
        }
        for key in EMAIL_KEYS {
            if !places.emails.iter().any(|(_, place)| place == key) {
                put(delete_indexed("contacts:EmailAddress", key));
            }
        }
    }
    if named(ContactField::Phones) {
        for (at, key) in &places.phones {
            if let Some(phone) = contact.phones.get(*at) {
                let value = line(&phone.value, MAX_LINE);
                match value.is_empty() {
                    true => put(delete_indexed("contacts:PhoneNumber", key)),
                    false => put(set_indexed("contacts:PhoneNumber", key, phone_holder(key, &value))),
                }
            }
        }
        for key in PHONE_KEYS {
            if !places.phones.iter().any(|(_, place)| place == key) {
                put(delete_indexed("contacts:PhoneNumber", key));
            }
        }
    }
    if named(ContactField::Addresses) {
        for (at, key) in &places.addresses {
            let Some(address) = contact.addresses.get(*at) else { continue };
            let parts =
                [address.street.as_str(), address.city.as_str(), address.region.as_str(), address.postal_code.as_str(), address.country.as_str()];
            for ((uri, element), value) in ADDRESS_PARTS.into_iter().zip(parts) {
                let value = text(value, MAX_LINE);
                let holder =
                    || Element::new("t:PhysicalAddresses").child(Element::new("t:Entry").attr("Key", key).child(Element::new(element).text(&value)));
                match value.trim().is_empty() {
                    true => put(delete_indexed(uri, key)),
                    false => put(set_indexed(uri, key, holder())),
                }
            }
        }
        for key in ADDRESS_KEYS {
            if !places.addresses.iter().any(|(_, place)| place == key) {
                for (uri, _) in ADDRESS_PARTS {
                    put(delete_indexed(uri, key));
                }
            }
        }
    }
    let item_id = Element::new("t:ItemId").attr("Id", id).attr("ChangeKey", change_key.trim());
    Some(
        Element::new("m:UpdateItem")
            .attr("ConflictResolution", "NeverOverwrite")
            .child(Element::new("m:ItemChanges").child(Element::new("t:ItemChange").child(item_id).child(updates))),
    )
}

/// A `SetItemField` of the item's own type.
fn set_field(holder: &str, uri: &str, field: Element) -> Element {
    Element::new("t:SetItemField").child(Element::new("t:FieldURI").attr("FieldURI", uri)).child(Element::new(holder).child(field))
}

/// A `DeleteItemField`.
fn delete_field(uri: &str) -> Element {
    Element::new("t:DeleteItemField").child(Element::new("t:FieldURI").attr("FieldURI", uri))
}

/// `UpdateItem` of an event, with only the fields the upload says (`None` leaves a field as the
/// server has it), made to the version `change_key` names: a server that has a newer one refuses
/// it (`ErrorIrresolvableConflict`, `NeverOverwrite`) rather than lose what was changed there. `None` when there is
/// no such version to name: nothing is overwritten blind; nor is a rule the server can't keep as
/// it is ([`repeat_kept`], which the caller asks first to say why).
pub fn update_event(fields: &mailcraft_model::remote::EventFields, id: &str, change_key: &str, send: bool, zone: &str) -> Option<Element> {
    if change_key.trim().is_empty() {
        return None;
    }
    let mut updates = Element::new("t:Updates");
    let mut put = |field: Element| updates = std::mem::take(&mut updates).child(field);
    let set = |uri: &str, field: Element| set_field("t:CalendarItem", uri, field);
    if let Some(title) = &fields.title {
        put(set("item:Subject", Element::new("t:Subject").text(&line(title, MAX_LINE))));
    }
    if let Some(location) = &fields.location {
        put(set("calendar:Location", Element::new("t:Location").text(&line(location, MAX_LINE))));
    }
    if let Some(description) = &fields.description {
        put(set("item:Body", Element::new("t:Body").attr("BodyType", "Text").text(&text(description, MAX_TEXT))));
    }
    let zone = fields.zones.as_ref().map(|zones| zones.start.as_str()).filter(|zone| !zone.trim().is_empty()).unwrap_or(zone).trim();
    if let Some(time) = fields.time {
        put(set("calendar:Start", Element::new("t:Start").text(&mailcraft_time::format_iso_utc(time.start))));
        put(set("calendar:End", Element::new("t:End").text(&mailcraft_time::format_iso_utc(time.end.max(time.start)))));
        put(set("calendar:IsAllDayEvent", Element::new("t:IsAllDayEvent").text(if time.all_day { "true" } else { "false" })));
        if !zone.is_empty() {
            let zone = server_zone(zone);
            put(set("calendar:StartTimeZone", Element::new("t:StartTimeZone").attr("Id", &zone)));
            put(set("calendar:EndTimeZone", Element::new("t:EndTimeZone").attr("Id", &zone)));
        }
    }
    if let Some(show_as) = fields.show_as {
        put(set("calendar:LegacyFreeBusyStatus", Element::new("t:LegacyFreeBusyStatus").text(show_as_name(show_as))));
    }
    if let Some(private) = fields.private {
        put(set("item:Sensitivity", Element::new("t:Sensitivity").text(if private { "Private" } else { "Normal" })));
    }
    if let Some(reminder) = &fields.reminder {
        put(set("item:ReminderIsSet", Element::new("t:ReminderIsSet").text(if reminder.on { "true" } else { "false" })));
        if reminder.on {
            put(set(
                "item:ReminderMinutesBeforeStart",
                Element::new("t:ReminderMinutesBeforeStart").text(&reminder.minutes.min(MAX_REMINDER).to_string()),
            ));
        }
    }
    if let Some(repeat) = &fields.repeat {
        match &repeat.rule {
            // (Counted from the first day the series has here, whether its time changed or not.)
            Some(rule) => put(set("calendar:Recurrence", recurrence_element(rule, Some(repeat.first))?)),
            None => put(delete_field("calendar:Recurrence")),
        }
    }
    if let Some(people) = &fields.attendees {
        let mut lists = attendee_lists(people);
        for (name, uri) in [("t:RequiredAttendees", "calendar:RequiredAttendees"), ("t:OptionalAttendees", "calendar:OptionalAttendees")] {
            let field = match lists.iter().position(|(list, _)| *list == name) {
                Some(at) => set(uri, lists.swap_remove(at).1.into_iter().fold(Element::new(name), Element::child)),
                None => delete_field(uri),
            };
            put(field);
        }
    }
    if let Some(categories) = &fields.categories {
        put(if categories.is_empty() { delete_field("item:Categories") } else { set("item:Categories", categories_element(categories)) });
    }
    if let Some(importance) = fields.importance {
        put(set("item:Importance", Element::new("t:Importance").text(importance_name(importance))));
    }
    if let Some(request) = fields.request_responses {
        put(set("calendar:IsResponseRequested", Element::new("t:IsResponseRequested").text(if request { "true" } else { "false" })));
    }
    if let Some(allow) = fields.allow_proposals {
        put(set("calendar:AllowNewTimeProposal", Element::new("t:AllowNewTimeProposal").text(if allow { "true" } else { "false" })));
    }
    let item_id = Element::new("t:ItemId").attr("Id", id).attr("ChangeKey", change_key.trim());
    Some(
        Element::new("m:UpdateItem")
            .attr("ConflictResolution", "NeverOverwrite")
            .attr("SendMeetingInvitationsOrCancellations", if send { "SendToAllAndSaveCopy" } else { "SendToNone" })
            .child(Element::new("m:ItemChanges").child(Element::new("t:ItemChange").child(item_id).child(updates))),
    )
}

/// `DeleteItem` of an item, as the version `change_key` names: to Deleted Items, or (a calendar
/// item) with a cancellation. `None` without a version to name: nothing is deleted blind.
pub fn delete_item(id: &str, change_key: &str, send: bool, soft: bool) -> Option<Element> {
    if change_key.trim().is_empty() {
        return None;
    }
    let delete_type = if soft { "SoftDelete" } else { "MoveToDeletedItems" };
    let operation = Element::new("m:DeleteItem")
        .attr("DeleteType", delete_type)
        .attr("SendMeetingCancellations", if send { "SendToAllAndSaveCopy" } else { "SendToNone" });
    let item_id = Element::new("t:ItemId").attr("Id", id).attr("ChangeKey", change_key.trim());
    Some(operation.child(Element::new("m:ItemIds").child(item_id)))
}

/// The id a `CreateItem`/`UpdateItem` answer gives the item.
pub fn saved(reply: &Reply, operation: &str) -> Result<(String, String), Error> {
    let messages = reply.messages(operation)?;
    let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
    let node = message.ok()?;
    let items = node.child_in(MESSAGES, "Items").ok_or(Error::Unexpected)?;
    let item = items.children.iter().find(|c| *c.namespace == *TYPES).ok_or(Error::Unexpected)?;
    item_id(item).ok_or(Error::Unexpected)
}

/// Check the single response to a write that need not return an item.
pub fn acknowledged(reply: &Reply, operation: &str) -> Result<(), Error> {
    let messages = reply.messages(operation)?;
    let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
    message.ok().map(|_| ())
}

/// Whether a `DeleteItem` answer says it was done.
pub fn deleted(reply: &Reply) -> Result<(), Error> {
    acknowledged(reply, "DeleteItem")
}

/// The response the owner makes to somebody else's invitation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Accept it.
    Accept,
    /// Accept it tentatively.
    Tentative,
    /// Decline it.
    Decline,
}

/// `CreateItem` with an `AcceptItem`/`TentativeItem`/`DeclineItem` for a meeting the owner was
/// invited to, as the version `change_key` names (a server that has a newer one refuses it). With
/// `send`, the server sends the answer, with `comment`, to the organizer; without, it only saves
/// it ([`answered`] gives what it saved, which is then deleted: nobody is written to).
pub fn meeting_answer(answer: Answer, id: &str, change_key: &str, comment: &str, send: bool) -> Element {
    let name = match answer {
        Answer::Accept => "AcceptItem",
        Answer::Tentative => "TentativeItem",
        Answer::Decline => "DeclineItem",
    };
    let reference = match change_key.trim() {
        "" => Element::new("t:ReferenceItemId").attr("Id", id),
        key => Element::new("t:ReferenceItemId").attr("Id", id).attr("ChangeKey", key),
    };
    let mut item = Element::new(&format!("t:{name}"));
    if send && !comment.trim().is_empty() {
        item = item.child(Element::new("t:Body").attr("BodyType", "Text").text(&text(comment, 2_000)));
    }
    item = item.child(reference);
    Element::new("m:CreateItem")
        .attr("MessageDisposition", if send { "SendAndSaveCopy" } else { "SaveOnly" })
        .child(Element::new("m:Items").child(item))
}

/// `GetItem` of an item's `UID`, the name its series and their occurrences share.
pub fn get_uid(id: &str) -> Element {
    Element::new("m:GetItem")
        .child(
            Element::new("m:ItemShape")
                .child(Element::new("t:BaseShape").text("IdOnly"))
                .child(Element::new("t:AdditionalProperties").child(Element::new("t:FieldURI").attr("FieldURI", "calendar:UID"))),
        )
        .child(Element::new("m:ItemIds").child(Element::new("t:ItemId").attr("Id", id)))
}

/// The `UID` a [`get_uid`] answer gives (empty when it gives none), and the item's version.
pub fn read_uid(reply: &Reply) -> Result<(String, String), Error> {
    let messages = reply.messages("GetItem")?;
    let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
    let node = message.ok()?;
    let items = node.child_in(MESSAGES, "Items").ok_or(Error::Unexpected)?;
    let item = items.children.iter().find(|c| *c.namespace == *TYPES).ok_or(Error::Unexpected)?;
    let key = item_id(item).map(|(_, key)| key).unwrap_or_default();
    Ok((line(child_text(item, "UID"), 1_024), key))
}

/// `GetItem` of an item's notes and people, as plain text: whether they can be written back
/// ([`not_kept_whole`]).
pub fn get_kept(id: &str) -> Element {
    get_plain(id, &["item:Body", "calendar:RequiredAttendees", "calendar:OptionalAttendees"])
}

/// `GetItem` of a contact's notes, as plain text: whether they can be written back
/// ([`read_kept`] with notes only).
pub fn get_notes(id: &str) -> Element {
    get_plain(id, &["item:Body"])
}

/// `GetItem` of an item's `fields`, its body as plain text.
fn get_plain(id: &str, fields: &[&str]) -> Element {
    let fields = fields.iter().fold(Element::new("t:AdditionalProperties"), |list, uri| list.child(Element::new("t:FieldURI").attr("FieldURI", uri)));
    Element::new("m:GetItem")
        .child(
            Element::new("m:ItemShape")
                .child(Element::new("t:BaseShape").text("IdOnly"))
                .child(Element::new("t:BodyType").text("Text"))
                .child(fields),
        )
        .child(Element::new("m:ItemIds").child(Element::new("t:ItemId").attr("Id", id)))
}

/// What a [`get_kept`] answer says: why the notes or the people can't be written back, if so.
pub fn read_kept(reply: &Reply, notes: bool, people: bool) -> Result<Option<&'static str>, Error> {
    let messages = reply.messages("GetItem")?;
    let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
    let node = message.ok()?;
    let items = node.child_in(MESSAGES, "Items").ok_or(Error::Unexpected)?;
    let item = items.children.iter().find(|c| *c.namespace == *TYPES).ok_or(Error::Unexpected)?;
    Ok(not_kept_whole(item, notes, people))
}

/// What a server saved of an answer that was not sent (some answer with none).
pub fn answered(reply: &Reply) -> Result<Option<(String, String)>, Error> {
    let messages = reply.messages("CreateItem")?;
    let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
    let node = message.ok()?;
    Ok(node.child_in(MESSAGES, "Items").and_then(|items| items.children.iter().find(|c| *c.namespace == *TYPES)).and_then(item_id))
}

#[cfg(test)]
#[path = "directory_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "recurrence_tests.rs"]
mod recurrence_tests;
